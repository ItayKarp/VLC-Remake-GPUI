//! One libVLC 4 instance playing one file into an [`Output`].

use std::ffi::{CString, c_char, c_int};
use std::path::Path;
use std::ptr;
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};

use crate::libvlc::{ENGINE_D3D11, Instance, LibVlc, Media, MediaPlayer, MediaStats, TRACK_TEXT};
use crate::options::Options;
use crate::output::Output;

/// Arguments every run uses: no file name drawn over the first seconds of video.
const ARGUMENTS: [&str; 1] = ["--no-video-title-show"];
/// libVLC reports times in microseconds.
const MICROS_PER_SECOND: f64 = 1_000_000.0;

/// A playing file. Dropping it stops playback and releases libVLC's objects.
pub struct Player {
    vlc: Arc<LibVlc>,
    instance: *mut Instance,
    media: *mut Media,
    handle: *mut MediaPlayer,
    /// What the output callbacks point at; it must outlive the player.
    _output: Arc<Output>,
}

impl Player {
    /// Opens `options.file`, routing its video into `output`.
    pub fn open(vlc: Arc<LibVlc>, options: &Options, output: &Arc<Output>) -> Result<Self> {
        let instance = new_instance(&vlc, &options.vlc_arguments)?;
        let media = match new_media(&vlc, &options.file, options.start_seconds) {
            Ok(media) => media,
            Err(error) => {
                // SAFETY: the instance is live and released once.
                unsafe { (vlc.api.libvlc_release)(instance) };
                return Err(error);
            }
        };
        // SAFETY: the instance and media are live; no event callbacks are asked for.
        let player = unsafe {
            (vlc.api.libvlc_media_player_new_from_media)(
                instance,
                media,
                ptr::null(),
                ptr::null_mut(),
            )
        };
        let this = Self { vlc, instance, media, handle: player, _output: output.clone() };
        if player.is_null() {
            bail!("libvlc_media_player_new_from_media: {}", this.vlc.last_error());
        }
        this.attach(output)?;
        Ok(this)
    }

    /// Registers the Direct3D 11 output callbacks, with `output` as their opaque pointer.
    fn attach(&self, output: &Arc<Output>) -> Result<()> {
        let callbacks = Output::callbacks();
        // SAFETY: the player is live, and `output` outlives it (`self` holds it and releases
        // the player first).
        let set = unsafe {
            (self.vlc.api.libvlc_video_set_output_callbacks)(
                self.handle,
                ENGINE_D3D11,
                Some(callbacks.setup),
                Some(callbacks.cleanup),
                Some(callbacks.set_window),
                Some(callbacks.update_output),
                Some(callbacks.swap),
                Some(callbacks.make_current),
                ptr::null(),
                Some(callbacks.metadata),
                Some(callbacks.select_plane),
                Arc::as_ptr(output).cast_mut().cast(),
            )
        };
        if !set {
            bail!("libVLC refused the Direct3D 11 output callbacks");
        }
        Ok(())
    }

    /// Starts playback.
    pub fn play(&self) -> Result<()> {
        // SAFETY: the player is live.
        if unsafe { (self.vlc.api.libvlc_media_player_play)(self.handle) } != 0 {
            bail!("libvlc_media_player_play: {}", self.vlc.last_error());
        }
        Ok(())
    }

    /// The playback position in seconds.
    pub fn position_seconds(&self) -> f64 {
        // SAFETY: the player is live.
        let micros = unsafe { (self.vlc.api.libvlc_media_player_get_time)(self.handle) };
        micros as f64 / MICROS_PER_SECOND
    }

    /// Turns on the subtitle track at `index`, counting from 0. `false` while the track isn't
    /// there: libVLC only knows the tracks once playback has started.
    pub fn select_subtitle(&self, index: usize) -> bool {
        let api = &self.vlc.api;
        // SAFETY: the player is live; the list is checked for NULL, read within its length
        // and deleted once. `select_track` takes its own reference to the track.
        unsafe {
            let list = (api.libvlc_media_player_get_tracklist)(self.handle, TRACK_TEXT, false);
            if list.is_null() {
                return false;
            }
            let found = index < (api.libvlc_media_tracklist_count)(list);
            if found {
                let track = (api.libvlc_media_tracklist_at)(list, index);
                (api.libvlc_media_player_select_track)(self.handle, track);
            }
            (api.libvlc_media_tracklist_delete)(list);
            found
        }
    }

    /// libVLC's counters for the media.
    pub fn stats(&self) -> MediaStats {
        let mut stats = MediaStats::default();
        // SAFETY: the media is live and `stats` is writable. On failure it stays zeroed.
        unsafe { (self.vlc.api.libvlc_media_get_stats)(self.media, &raw mut stats) };
        stats
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let api = &self.vlc.api;
        // SAFETY: the handles are live (the player may be NULL after a failed open) and
        // released once; releasing the player waits for its output to close.
        unsafe {
            if !self.handle.is_null() {
                (api.libvlc_media_player_stop_async)(self.handle);
                (api.libvlc_media_player_release)(self.handle);
            }
            (api.libvlc_media_release)(self.media);
            (api.libvlc_release)(self.instance);
        }
    }
}

/// A libVLC instance started with [`ARGUMENTS`] and `extra`.
fn new_instance(vlc: &LibVlc, extra: &[String]) -> Result<*mut Instance> {
    let arguments = ARGUMENTS
        .iter()
        .copied()
        .chain(extra.iter().map(String::as_str))
        .map(CString::new)
        .collect::<Result<Vec<_>, _>>()
        .context("a libVLC argument holds a NUL")?;
    let pointers: Vec<*const c_char> = arguments.iter().map(|argument| argument.as_ptr()).collect();
    let count = c_int::try_from(pointers.len()).context("too many libVLC arguments")?;
    // SAFETY: `pointers` holds `count` NUL-terminated strings that outlive the call.
    let instance = unsafe { (vlc.api.libvlc_new)(count, pointers.as_ptr()) };
    if instance.is_null() {
        bail!("libvlc_new failed: {}", vlc.last_error());
    }
    Ok(instance)
}

/// The media for `file`, starting `start_seconds` in.
fn new_media(vlc: &LibVlc, file: &Path, start_seconds: u64) -> Result<*mut Media> {
    let path = CString::new(file.to_string_lossy().as_bytes()).context("the path holds a NUL")?;
    // SAFETY: `path` is NUL-terminated.
    let media = unsafe { (vlc.api.libvlc_media_new_path)(path.as_ptr()) };
    if media.is_null() {
        bail!("libvlc_media_new_path: {}", vlc.last_error());
    }
    if start_seconds > 0 {
        let option = CString::new(format!(":start-time={start_seconds}"))
            .expect("a formatted number holds no NUL");
        // SAFETY: the media is live and the option NUL-terminated.
        unsafe { (vlc.api.libvlc_media_add_option)(media, option.as_ptr()) };
    }
    Ok(media)
}
