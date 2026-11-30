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

use std::ffi::c_void;
use std::sync::{Mutex, PoisonError};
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
#[derive(Default)]
pub struct RenderSize {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The video's display size; `None` until the tracks say, and between videos.
    video: Option<VideoSize>,
    /// Since when the video's size is unknown.
    unknown_since: Option<Instant>,
    /// The size the window last showed the picture at, in device pixels.
    shown: Option<(u32, u32)>,
    /// The size last reported to the open window.
    reported: Option<(u32, u32)>,
    /// A size the picture should be rendered at, and since when.
    settling: Option<((u32, u32), Instant)>,
    /// libVLC's callback and its opaque pointer, kept as an address so the state is `Send`.
    to: Option<(ReportSize, usize)>,
}

impl RenderSize {
    /// libVLC opened a window with this size reporter, or closed it (`None`). The reporter and
    /// `opaque` must stay valid until the next call; libVLC promises that.
    pub fn set_reporter(&self, reporter: Option<ReportSize>, opaque: *mut c_void) {
        let mut state = self.state();
        state.to = reporter.map(|reporter| (reporter, opaque as usize));
        state.reported = None;
        state.settle(Instant::now(), Duration::ZERO);
    }

    /// The video playing is `video` large.
    pub fn set_video(&self, video: VideoSize) {
        let mut state = self.state();
        if state.video != Some(video) {
            state.video = Some(video);
            state.settle(Instant::now(), Duration::ZERO);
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

    /// The window shows the picture `width` × `height` device pixels large at `now`.
    pub fn shown_at(&self, width: u32, height: u32, now: Instant) {
        let mut state = self.state();
        state.shown = Some((width, height));
        state.settle(now, SETTLE);
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    /// Reports the size to render at once it has been wanted for `patience`.
    fn settle(&mut self, now: Instant, patience: Duration) {
        let (Some(video), Some((report, opaque))) = (self.video, self.to) else {
            self.settling = None;
            return;
        };
        let wanted = fitted(video, self.shown);
        if self.reported == Some(wanted) {
            self.settling = None;
            return;
        }
        let since = match self.settling {
            Some((size, since)) if size == wanted => since,
            _ => now,
        };
        if now.duration_since(since) < patience {
            self.settling = Some((wanted, since));
            return;
        }
        self.settling = None;
        self.reported = Some(wanted);
        // SAFETY: libVLC gave this callback and pointer for exactly this call, valid until it
        // sets another; the lock around `self` serializes the calls, as libVLC asks.
        unsafe { report(opaque as *mut c_void, wanted.0, wanted.1) };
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

    fn listening(reported: &AtomicU64) -> RenderSize {
        let size = RenderSize::default();
        size.set_reporter(Some(record), std::ptr::from_ref(reported).cast_mut().cast());
        size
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
        let size = listening(&reported);
        assert_eq!(last(&reported), (0, 0), "nothing is known of the video yet");
        size.set_video(UHD);
        assert_eq!(last(&reported), (3840, 2160));
        reported.store(0, Ordering::Relaxed);
        size.set_video(UHD);
        assert_eq!(last(&reported), (0, 0));
    }

    #[test]
    fn pictures_shaped_like_the_video_before_are_kept_back() {
        let size = RenderSize::default();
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
    fn a_shown_size_is_reported_once_it_stays() {
        let reported = AtomicU64::new(0);
        let size = listening(&reported);
        size.set_video(UHD);
        let start = Instant::now();
        size.shown_at(1920, 1080, start);
        size.shown_at(1280, 720, start + SETTLE);
        assert_eq!(last(&reported), (3840, 2160), "a size that just changed waits");
        size.shown_at(1280, 720, start + SETTLE * 2);
        assert_eq!(last(&reported), (1280, 720));
    }

    #[test]
    fn a_new_window_is_told_the_size_again() {
        let reported = AtomicU64::new(0);
        let size = listening(&reported);
        size.set_video(UHD);
        reported.store(0, Ordering::Relaxed);
        size.set_reporter(None, std::ptr::null_mut());
        assert_eq!(last(&reported), (0, 0), "a closed window is told nothing");
        size.set_reporter(Some(record), std::ptr::from_ref(&reported).cast_mut().cast());
        assert_eq!(last(&reported), (3840, 2160));
    }
}
