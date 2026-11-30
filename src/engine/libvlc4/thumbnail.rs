//! The libVLC 4 frame grabber: pictures of a video at chosen times, for the library's
//! thumbnails (S4.4.1) and the seek bar's preview strip (S2.3.3), in a process that plays
//! through libVLC 4.
//!
//! - One picture, or a few, comes from libVLC 4's parser (`libvlc_parser_task_new_thumbnail`):
//!   it opens the file, seeks, decodes one picture on the CPU and scales it, with no media
//!   player and no video output. That costs about 0.1 s a picture for 1080p video and half a
//!   second, on several processor cores, for 4K.
//! - Many pictures of one file ([`FrameGrabber::grab_each`]) come from a player that stays
//!   open on it and decodes on the GPU ([`Scrubber`]): under 0.1 s a keyframe picture and a
//!   third of a second an exact one, whatever the video's size, on hardly any CPU. Keyframe
//!   pictures (a long video's strip) all come from it; exact ones come from the parser until
//!   one takes it [`SLOW_GRAB`], as 4K does. Where no player can start (no graphics device),
//!   the parser makes them all.
//!
//! The parser and its libVLC instance are created on the thread that first grabs.

use std::ffi::{CString, c_void};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use image::RgbaImage;
use image::imageops::{self, FilterType};

use super::api::{Instance, LibVlc, Media, Parser, ParserTask, Picture};
use super::parser_types::{
    PICTURE_RGBA, ParserConfig, SEEK_BY_TIME, SEEK_FAST, SEEK_PRECISE, STRUCT_VERSION,
    ThumbnailCallbacks, ThumbnailRequest, ThumbnailSeek,
};
use super::scrub::Scrubber;
use crate::engine::preview;
use crate::engine::thumbnail::{Frame, FrameGrabber, Grab, GrabSettings};

/// How long libVLC may take over one picture, opening the file included.
const GRAB_TIMEOUT: Duration = Duration::from_secs(8);
/// How much longer the grabber waits for libVLC to say a request ended.
const PATIENCE: Duration = Duration::from_secs(2);
/// Bytes per pixel of the pictures asked for, and of a [`Frame`].
const PIXEL: usize = 4;
/// From this many pictures of one file, a player is worth opening for them.
const SCRUB_FROM: usize = 8;
/// A parser's picture that took this long says the file is heavy enough for a player's exact
/// pictures (a third of a second each) to be quicker.
const SLOW_GRAB: Duration = Duration::from_millis(350);

/// The callbacks every request names; libVLC reads them until the request ends.
static CALLBACKS: ThumbnailCallbacks =
    ThumbnailCallbacks { version: STRUCT_VERSION, on_ended: Some(on_ended) };

/// What a request's end tells the grabber: which request, and its picture if it made one.
type Ended = (usize, Option<Frame>);

/// A [`FrameGrabber`] on libVLC 4, set up the first time it grabs.
pub struct LibVlc4Thumbnails {
    settings: GrabSettings,
    state: State,
}

/// Whether the grabber has its parser yet.
enum State {
    /// Nothing grabbed yet.
    Unloaded,
    /// Ready to grab.
    Loaded(Grabber),
    /// The parser couldn't be made (logged once); nothing can be grabbed.
    Failed,
}

impl LibVlc4Thumbnails {
    /// A grabber that grabs as `settings` say.
    pub fn new(settings: GrabSettings) -> Self {
        Self { settings, state: State::Unloaded }
    }
}

impl FrameGrabber for LibVlc4Thumbnails {
    fn grab(&mut self, path: &Path, at: Duration) -> Grab {
        if matches!(self.state, State::Unloaded) {
            self.state = match Grabber::new(self.settings) {
                Ok(grabber) => State::Loaded(grabber),
                Err(error) => {
                    tracing::warn!("libvlc4: no thumbnails: {error:#}");
                    State::Failed
                }
            };
        }
        match &self.state {
            State::Loaded(grabber) => grabber.grab(path, at).map_or(Grab::Nothing, Grab::Frame),
            State::Unloaded | State::Failed => Grab::Unavailable,
        }
    }

    fn grab_each(
        &mut self,
        path: &Path,
        times: &[Duration],
        each: &mut dyn FnMut(Duration, Grab) -> bool,
    ) {
        let mut scrubber = None;
        // Keyframe pictures come from a player from the start; exact ones once the parser
        // shows it is slow on this file. A player is tried once.
        let (mut wanted, mut tried) = (self.settings.keyframes, false);
        for (index, &at) in times.iter().enumerate() {
            if wanted && !tried && times.len() - index >= SCRUB_FROM {
                (scrubber, tried) = (self.scrubber(path), true);
            }
            let grab = if let Some(scrubber) = &mut scrubber {
                let frame = scrubber.picture_at(at);
                frame
                    .and_then(|frame| fit(frame, self.settings.bounds))
                    .map_or(Grab::Nothing, Grab::Frame)
            } else {
                let started = Instant::now();
                let grab = self.grab(path, at);
                // The first grab also sets the parser up, so its time says nothing of the file.
                wanted = index > 0 && started.elapsed() > SLOW_GRAB;
                grab
            };
            if !each(at, grab) {
                break;
            }
        }
    }
}

impl LibVlc4Thumbnails {
    /// A player for the pictures of the file at `path`; `None` (logged) when it can't start.
    fn scrubber(&self, path: &Path) -> Option<Scrubber> {
        Scrubber::open(path, self.settings)
            .inspect_err(|error| {
                tracing::warn!("libvlc4: no player for a file's pictures: {error:#}");
            })
            .ok()
    }
}

/// libVLC 4, the grabber's instance and parser, and where its requests' ends arrive.
struct Grabber {
    vlc: Arc<LibVlc>,
    instance: *mut Instance,
    parser: *mut Parser,
    settings: GrabSettings,
    ended: Receiver<Ended>,
    /// Kept alive until the parser is destroyed: every request's callback points at it.
    sender: Box<Sender<Ended>>,
}

// SAFETY: libVLC handles are thread-safe objects, and only the grabber's owner uses them, one
// call at a time.
unsafe impl Send for Grabber {}

impl Grabber {
    fn new(settings: GrabSettings) -> Result<Self> {
        let Some(vlc) = super::runtime::chosen() else { bail!("no libVLC 4 runtime is loaded") };
        let instance = super::new_instance(&vlc)?;
        let config = ParserConfig {
            version: STRUCT_VERSION,
            parser_threads: 0,
            thumbnailer_threads: 1,
            timeout: i64::try_from(GRAB_TIMEOUT.as_micros()).unwrap_or(0),
        };
        // SAFETY: the instance is live, and libVLC copies the configuration during the call.
        let parser = unsafe { (vlc.api.libvlc_parser_new)(instance, &raw const config) };
        if parser.is_null() {
            let error = vlc.last_error();
            // SAFETY: the instance is live and released once.
            unsafe { (vlc.api.libvlc_release)(instance) };
            bail!("libvlc_parser_new: {error}");
        }
        let (sender, ended) = mpsc::channel();
        Ok(Self { vlc, instance, parser, settings, ended, sender: Box::new(sender) })
    }

    /// The picture of the file at `path` at `at`, if libVLC makes one in time.
    fn grab(&self, path: &Path, at: Duration) -> Option<Frame> {
        // Ends of requests given up on earlier may still arrive: they are not this one's.
        while self.ended.try_recv().is_ok() {}
        let task = self.submit(path, at)?;
        let frame = self.wait(task);
        // SAFETY: the task is live, and this is the caller's one reference to it.
        unsafe { (self.vlc.api.libvlc_parser_task_release)(task) };
        frame.and_then(|frame| fit(frame, self.settings.bounds))
    }

    /// Asks libVLC for the picture; the task it answers by, or `None` when it refuses.
    fn submit(&self, path: &Path, at: Duration) -> Option<*mut ParserTask> {
        let media = self.media(path)?;
        let request = ThumbnailRequest {
            version: STRUCT_VERSION,
            media,
            width: self.settings.bounds.0,
            height: 0,
            crop: false,
            picture: PICTURE_RGBA,
            seek: ThumbnailSeek {
                kind: SEEK_BY_TIME,
                time: i64::try_from(at.as_micros()).unwrap_or(i64::MAX),
                speed: if self.settings.keyframes { SEEK_FAST } else { SEEK_PRECISE },
            },
            hardware: false,
        };
        let opaque: *mut c_void =
            std::ptr::from_ref::<Sender<Ended>>(&self.sender).cast_mut().cast();
        let api = &self.vlc.api;
        // SAFETY: the parser and the media are live and the request is read during the call;
        // the callbacks are static and `opaque` outlives the parser (destroyed first in `drop`).
        // The task takes its own reference to the media, so ours is released.
        let task = unsafe {
            let task = (api.libvlc_parser_task_new_thumbnail)(
                self.parser,
                &raw const request,
                &raw const CALLBACKS,
                opaque,
            );
            (api.libvlc_media_release)(media);
            task
        };
        if task.is_null() {
            return None;
        }
        // SAFETY: the parser and the task are live, and the task was not submitted before.
        if unsafe { (api.libvlc_parser_submit)(self.parser, task) } != 0 {
            // SAFETY: a task that failed to start is still the caller's to release.
            unsafe { (api.libvlc_parser_task_release)(task) };
            return None;
        }
        Some(task)
    }

    /// The file at `path` as a media; the caller releases it. It gets no options: with one
    /// (`:avcodec-threads=1` was tried), the pinned nightly's thumbnailer ignores the seek and
    /// answers with the file's first picture.
    fn media(&self, path: &Path) -> Option<*mut Media> {
        let text = CString::new(path.to_string_lossy().into_owned()).ok()?;
        // SAFETY: the string is NUL-terminated and outlives the call.
        let media = unsafe { (self.vlc.api.libvlc_media_new_path)(text.as_ptr()) };
        (!media.is_null()).then_some(media)
    }

    /// Waits for `task` to end: its picture, or `None`. libVLC gives up after
    /// [`GRAB_TIMEOUT`]; a request it never ends is cancelled.
    fn wait(&self, task: *mut ParserTask) -> Option<Frame> {
        let deadline = Instant::now() + GRAB_TIMEOUT + PATIENCE;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.ended.recv_timeout(left) {
                Ok((ended, frame)) if ended == task as usize => return frame,
                Ok(_) => {}
                Err(_) => {
                    // SAFETY: the parser and the task are live. The end this causes arrives
                    // later and is dropped by the next grab.
                    unsafe { (self.vlc.api.libvlc_parser_cancel_request)(self.parser, task) };
                    return None;
                }
            }
        }
    }
}

impl Drop for Grabber {
    fn drop(&mut self) {
        // SAFETY: the handles are live and released once. Destroying the parser cancels its
        // requests and joins its threads, so no callback runs afterwards and the sender they
        // point at may then be dropped.
        unsafe {
            (self.vlc.api.libvlc_parser_destroy)(self.parser);
            (self.vlc.api.libvlc_release)(self.instance);
        }
    }
}

/// libVLC's callback for a request that ended: copies its picture, which is only valid now,
/// and tells the grabber. It never calls back into the parser.
unsafe extern "C" fn on_ended(opaque: *mut c_void, task: *mut ParserTask, picture: *mut Picture) {
    let Some(vlc) = super::runtime::chosen() else { return };
    // SAFETY: `opaque` is the boxed sender the grabber owns until after it destroys the
    // parser, and libVLC passes a live picture or NULL.
    let (grabber, frame) = unsafe { (&*opaque.cast::<Sender<Ended>>(), copy(&vlc, picture)) };
    // An error means the grabber is being dropped.
    let _ = grabber.send((task as usize, frame));
}

/// `picture` (red, green, blue, alpha) as a frame (blue first), rows packed.
///
/// # Safety
///
/// `picture` is NULL or a live `libvlc_picture_t` of the RGBA type.
unsafe fn copy(vlc: &LibVlc, picture: *mut Picture) -> Option<Frame> {
    if picture.is_null() {
        return None;
    }
    let api = &vlc.api;
    let mut size = 0;
    // SAFETY: the picture is live; libVLC owns the buffer, `size` bytes long, for as long.
    let (bytes, width, height, stride) = unsafe {
        let buffer = (api.libvlc_picture_get_buffer)(picture, &raw mut size);
        let bytes = (!buffer.is_null()).then(|| std::slice::from_raw_parts(buffer, size))?;
        let width = (api.libvlc_picture_get_width)(picture);
        let height = (api.libvlc_picture_get_height)(picture);
        (bytes, width, height, (api.libvlc_picture_get_stride)(picture) as usize)
    };
    let row = width as usize * PIXEL;
    let rows = height as usize;
    if row == 0 || rows == 0 || stride < row || bytes.len() < stride * (rows - 1) + row {
        return None;
    }
    let mut bgra = Vec::with_capacity(row * rows);
    for line in bytes.chunks(stride).take(rows) {
        let (pixels, _) = line[..row].as_chunks::<PIXEL>();
        bgra.extend(pixels.iter().flat_map(|&[red, green, blue, alpha]| [blue, green, red, alpha]));
    }
    Some(Frame { width, height, bgra })
}

/// `frame` shrunk to fit `bounds`: libVLC sizes a parser's picture by its width alone, so a
/// tall video's comes out too high, and a player's first pictures are the video's own size.
/// `None` when its bytes don't match its size.
fn fit(frame: Frame, bounds: (u32, u32)) -> Option<Frame> {
    if frame.width <= bounds.0 && frame.height <= bounds.1 {
        return Some(frame);
    }
    let (width, height) = preview::fit_within(frame.width, frame.height, bounds);
    let pixels = RgbaImage::from_raw(frame.width, frame.height, frame.bgra)?;
    let bgra = imageops::resize(&pixels, width, height, FilterType::Triangle).into_raw();
    Some(Frame { width, height, bgra })
}

#[cfg(test)]
mod tests;
