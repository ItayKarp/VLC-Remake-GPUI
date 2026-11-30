//! One picture of a video at a chosen time: for the library's thumbnails (S4.4.1) and the seek
//! bar's preview strip (S2.3.3). A [`FrameGrabber`] blocks while it decodes, so it runs on its
//! user's own thread; [`default_grabber`] and [`grabber`] grab with libVLC, loaded the first
//! time it is used.

use std::path::Path;
use std::time::Duration;

pub use super::preview::PreviewImage as Frame;

/// The largest picture a grab asks for: the grid tile at 2× scale (`library::thumbnail_cache`).
pub const MAX_WIDTH: u32 = 640;
/// The largest grab height.
pub const MAX_HEIGHT: u32 = 360;

/// How one grab went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grab {
    /// The picture at the asked time, fitting [`MAX_WIDTH`] × [`MAX_HEIGHT`].
    Frame(Frame),
    /// No picture: the file has no video, ends before that time, is damaged, or took too long.
    Nothing,
    /// There is no backend to grab with: nothing should be marked as tried.
    Unavailable,
}

/// Grabs pictures from video files. Every call blocks until the picture arrives or it gives up.
pub trait FrameGrabber: Send {
    /// The picture of the file at `path`, `at` from its start.
    fn grab(&mut self, path: &Path, at: Duration) -> Grab;

    /// The pictures of the file at `path` at each of `times`, handed to `each` with their time
    /// as they arrive, until it answers `false`. A grabber that can work on several pictures at
    /// once does, so they may arrive in any order; this one grabs them one after another.
    fn grab_each(
        &mut self,
        path: &Path,
        times: &[Duration],
        each: &mut dyn FnMut(Duration, Grab) -> bool,
    ) {
        for &at in times {
            if !each(at, self.grab(path, at)) {
                break;
            }
        }
    }
}

/// How a grabber finds and sizes its pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GrabSettings {
    /// The largest picture, width and height.
    pub bounds: (u32, u32),
    /// How far from the asked time a picture may be, when that makes it quicker to grab: a
    /// grabber may then take a keyframe near the time instead of decoding up to the time.
    pub slack: Duration,
}

/// From this much slack, a keyframe before the asked time will do: keyframes are seldom
/// further apart than twice this.
pub const KEYFRAME_SLACK: Duration = Duration::from_millis(2500);

impl GrabSettings {
    /// Whether the keyframe before the asked time may be taken in place of the frame at it:
    /// much faster, and up to the file's keyframe distance early.
    pub fn keyframes(&self) -> bool {
        self.slack >= KEYFRAME_SLACK
    }
}

impl Default for GrabSettings {
    /// The library's thumbnails: the picture at the asked time, to fit a grid tile.
    fn default() -> Self {
        Self { bounds: (MAX_WIDTH, MAX_HEIGHT), slack: Duration::ZERO }
    }
}

/// The library's grabber: libVLC's, which loads libVLC the first time it grabs.
pub fn default_grabber() -> Box<dyn FrameGrabber> {
    grabber(GrabSettings::default())
}

/// A grabber that grabs as `settings` say, with the libVLC the process plays through: a
/// process holds one libVLC, so one that plays through libVLC 4 grabs with its parser.
pub fn grabber(settings: GrabSettings) -> Box<dyn FrameGrabber> {
    #[cfg(target_os = "windows")]
    if super::libvlc4::is_chosen() {
        return Box::new(super::libvlc4::thumbnail::LibVlc4Thumbnails::new(settings));
    }
    Box::new(super::libvlc::thumbnail::LibVlcThumbnails::new(settings))
}

/// A grabber without a backend: every grab is [`Grab::Unavailable`].
pub struct NoFrames;

impl FrameGrabber for NoFrames {
    fn grab(&mut self, _: &Path, _: Duration) -> Grab {
        Grab::Unavailable
    }
}
