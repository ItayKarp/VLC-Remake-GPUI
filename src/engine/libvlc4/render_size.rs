//! The size libVLC renders at.
//!
//! libVLC scales the video to the size its "window" reports and letterboxes it there. The app
//! frames the picture itself, so it asks for the video's own shape: the video's display size,
//! or smaller when the picture is shown smaller (a 4K film in a 1440p window is rendered at
//! 1440p, which libVLC scales better than the window's renderer would, in less GPU memory).
//! It never asks for more than the video has.
//!
//! libVLC keeps its video output open from one media to the next, at the size last reported.
//! Until the next video's size is known and reported, its pictures have the shape of the video
//! before, with bars inside: [`RenderSize::fits`] says which pictures to keep off the screen.
//!
//! Reporting a size waits inside libVLC until its video thread has finished the picture it is
//! rendering. So only the worker thread reports ([`RenderSize::report`]), never the window's
//! thread, and the lock held meanwhile is one libVLC's video thread never takes: its callbacks
//! read the state under another.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use super::types::ReportSize;
use crate::engine::media_info::VideoSize;

/// How long the shown size must stay the same before libVLC is told: a window being dragged
/// larger or smaller changes it every frame, and each change makes new textures.
const SETTLE: Duration = Duration::from_millis(150);
/// How long pictures are kept back while the video's size is unknown. Media whose size never
/// becomes known shows after this.
const HOLD: Duration = Duration::from_millis(300);
/// How far a picture's width-to-height ratio may be from the video's and still be its shape:
/// sizes are whole pixels.
const SHAPE_TOLERANCE: f64 = 0.02;

/// What decides the render size, and libVLC's callback to report it with.
pub struct RenderSize {
    state: Mutex<State>,
    /// libVLC's callback and its opaque pointer (kept as an address, to be `Send`), locked for
    /// as long as it is being called: libVLC wants the calls serialized, and the callback is
    /// valid until libVLC sets another.
    reporter: Mutex<Option<(ReportSize, usize)>>,
    /// Asks the worker thread to call [`Self::report`].
    ask: Box<dyn Fn() + Send + Sync>,
}

#[derive(Default)]
struct State {
    /// The video's display size; `None` until the tracks say, and between videos.
    video: Option<VideoSize>,
    /// Since when the video's size is unknown.
    unknown_since: Option<Instant>,
    /// The size the window last showed the picture at, in device pixels.
    shown: Option<(u32, u32)>,
    /// The size the open window was last told for the video playing.
    reported: Option<(u32, u32)>,
    /// A size the picture should be rendered at, and since when.
    settling: Option<((u32, u32), Instant)>,
}

impl RenderSize {
    /// A render size that calls `ask`, from any thread, when there is a size to report.
    pub fn new(ask: impl Fn() + Send + Sync + 'static) -> Self {
        Self { state: Mutex::default(), reporter: Mutex::default(), ask: Box::new(ask) }
    }

    /// libVLC opened a window with this size reporter, or closed it (`None`). The reporter and
    /// `opaque` must stay valid until the next call; libVLC promises that.
    pub fn set_reporter(&self, reporter: Option<ReportSize>, opaque: *mut c_void) {
        *self.reporter.lock().unwrap_or_else(PoisonError::into_inner) =
            reporter.map(|reporter| (reporter, opaque as usize));
        self.state().reported = None;
        (self.ask)();
    }

    /// The video playing is `video` large. Follow it with [`Self::report`].
    pub fn set_video(&self, video: VideoSize) {
        let mut state = self.state();
        if state.video != Some(video) {
            state.video = Some(video);
            state.reported = None;
        }
    }

    /// Another media starts at `now`, or the output closed: nothing is known of the video.
    pub fn forget_video(&self, now: Instant) {
        let mut state = self.state();
        state.video = None;
        state.unknown_since = Some(now);
        state.settling = None;
    }

    /// Whether a `width` × `height` picture finished at `now` has the video's shape, so it may
    /// be shown. While the video's size is unknown, pictures wait [`HOLD`] for it.
    pub fn fits(&self, width: u32, height: u32, now: Instant) -> bool {
        let state = self.state();
        match state.video {
            Some(video) => {
                let shape = |width: u32, height: u32| f64::from(width) / f64::from(height.max(1));
                let video = shape(video.width, video.height);
                (shape(width, height) / video - 1.0).abs() <= SHAPE_TOLERANCE
            }
            None => state.unknown_since.is_none_or(|since| now.duration_since(since) >= HOLD),
        }
    }

    /// The window shows the picture `width` × `height` device pixels large at `now`. Never
    /// waits on libVLC: it asks the worker to report when a size is due.
    pub fn shown_at(&self, width: u32, height: u32, now: Instant) {
        let due = {
            let mut state = self.state();
            state.shown = Some((width, height));
            state.due(now).is_some()
        };
        if due {
            (self.ask)();
        }
    }

    /// Tells libVLC the size to render at, if one is due at `now`. May wait for libVLC's video
    /// thread to finish a picture: call it on the worker thread only.
    pub fn report(&self, now: Instant) {
        let reporter = self.reporter.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((report, opaque)) = *reporter else { return };
        let Some((width, height)) = self.state().take_due(now) else { return };
        // SAFETY: libVLC gave this callback and pointer for exactly this call, valid until it
        // sets another, which waits for the lock on `reporter`. That lock also serializes the
        // calls, as libVLC asks. The state's lock is not held: libVLC's video thread takes it.
        unsafe { report(opaque as *mut c_void, width, height) };
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// The size libVLC should be told at `now`, if any: the video's at once when the window
    /// was told nothing for it yet, a shown size once it has stayed [`SETTLE`].
    fn due(&mut self, now: Instant) -> Option<(u32, u32)> {
        let wanted = fitted(self.video?, self.shown);
        if self.reported == Some(wanted) {
            self.settling = None;
            return None;
        }
        if self.reported.is_none() {
            return Some(wanted);
        }
        let since = match self.settling {
            Some((size, since)) if size == wanted => since,
            _ => now,
        };
        self.settling = Some((wanted, since));
        (now.duration_since(since) >= SETTLE).then_some(wanted)
    }

    /// Like [`Self::due`], and counts the size as told.
    fn take_due(&mut self, now: Instant) -> Option<(u32, u32)> {
        let wanted = self.due(now)?;
        self.reported = Some(wanted);
        self.settling = None;
        Some(wanted)
    }
}

/// The size to render `video` at when the picture is `shown` so large: the video's shape, as
/// large as it is shown on its tighter side, and never larger than the video.
fn fitted(video: VideoSize, shown: Option<(u32, u32)>) -> (u32, u32) {
    let whole = (video.width.max(1), video.height.max(1));
    let Some((width, height)) = shown else { return whole };
    let scale = (f64::from(width) / f64::from(whole.0)).max(f64::from(height) / f64::from(whole.1));
    if scale >= 1.0 {
        return whole;
    }
    let side = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
    (side(whole.0), side(whole.1))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    const UHD: VideoSize = VideoSize { width: 3840, height: 2160 };

    /// Packs the last size reported into the `AtomicU64` behind `opaque`.
    unsafe extern "C" fn record(opaque: *mut c_void, width: u32, height: u32) {
        // SAFETY: the tests pass a live `AtomicU64`.
        let last = unsafe { &*opaque.cast::<AtomicU64>() };
        last.store(u64::from(width) << 32 | u64::from(height), Ordering::Relaxed);
    }

    fn last(reported: &AtomicU64) -> (u32, u32) {
        let packed = reported.load(Ordering::Relaxed);
        ((packed >> 32) as u32, packed as u32)
    }

    /// A render size reporting into `reported`, and how often it asked to report.
    fn listening(reported: &AtomicU64) -> (RenderSize, Arc<AtomicU64>) {
        let asked = Arc::new(AtomicU64::new(0));
        let size = RenderSize::new({
            let asked = asked.clone();
            move || _ = asked.fetch_add(1, Ordering::Relaxed)
        });
        size.set_reporter(Some(record), std::ptr::from_ref(reported).cast_mut().cast());
        (size, asked)
    }

    #[test]
    fn a_picture_is_rendered_at_the_video_size_or_the_smaller_shown_size() {
        assert_eq!(fitted(UHD, None), (3840, 2160));
        assert_eq!(fitted(UHD, Some((2560, 1440))), (2560, 1440));
        assert_eq!(fitted(UHD, Some((5120, 2880))), (3840, 2160), "never larger than the video");
        // A picture stretched to another shape keeps the video's, sized by its tighter side.
        assert_eq!(fitted(UHD, Some((1920, 1440))), (2560, 1440));
        assert_eq!(fitted(UHD, Some((0, 0))), (1, 1));
    }

    #[test]
    fn the_video_size_is_reported_at_once_and_only_when_it_changes() {
        let reported = AtomicU64::new(0);
        let (size, _) = listening(&reported);
        let now = Instant::now();
        size.report(now);
        assert_eq!(last(&reported), (0, 0), "nothing is known of the video yet");
        size.set_video(UHD);
        size.report(now);
        assert_eq!(last(&reported), (3840, 2160));
        reported.store(0, Ordering::Relaxed);
        size.set_video(UHD);
        size.report(now);
        assert_eq!(last(&reported), (0, 0));
    }

    #[test]
    fn pictures_shaped_like_the_video_before_are_kept_back() {
        let size = RenderSize::new(|| {});
        let start = Instant::now();
        assert!(size.fits(1920, 1080, start), "the first video's pictures are its own");
        size.forget_video(start);
        assert!(!size.fits(1920, 1080, start), "the size may come any moment");
        assert!(size.fits(1920, 1080, start + HOLD), "it never came: better shown than not");
        size.set_video(VideoSize { width: 720, height: 1280 });
        assert!(!size.fits(1920, 1080, start), "a portrait video in a landscape picture");
        assert!(size.fits(392, 697, start), "the same shape, a pixel off");
    }

    #[test]
    fn a_shown_size_is_asked_for_and_reported_once_it_stays() {
        let reported = AtomicU64::new(0);
        let (size, asked) = listening(&reported);
        size.set_video(UHD);
        let start = Instant::now();
        size.report(start);
        let asked_before = asked.load(Ordering::Relaxed);
        size.shown_at(1920, 1080, start);
        size.shown_at(1280, 720, start + SETTLE);
        size.report(start + SETTLE);
        assert_eq!(last(&reported), (3840, 2160), "a size that just changed waits");
        assert_eq!(asked.load(Ordering::Relaxed), asked_before, "and nothing is asked yet");
        size.shown_at(1280, 720, start + SETTLE * 2);
        assert_eq!(asked.load(Ordering::Relaxed), asked_before + 1);
        assert_eq!(last(&reported), (3840, 2160), "the window's thread never reports itself");
        size.report(start + SETTLE * 2);
        assert_eq!(last(&reported), (1280, 720));
    }

    #[test]
    fn a_new_window_is_told_the_size_again() {
        let reported = AtomicU64::new(0);
        let (size, asked) = listening(&reported);
        let now = Instant::now();
        size.set_video(UHD);
        size.report(now);
        reported.store(0, Ordering::Relaxed);
        size.set_reporter(None, std::ptr::null_mut());
        size.report(now);
        assert_eq!(last(&reported), (0, 0), "a closed window is told nothing");
        let asked_before = asked.load(Ordering::Relaxed);
        size.set_reporter(Some(record), std::ptr::from_ref(&reported).cast_mut().cast());
        assert_eq!(asked.load(Ordering::Relaxed), asked_before + 1);
        size.report(now);
        assert_eq!(last(&reported), (3840, 2160));
    }
}
