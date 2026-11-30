//! Making a preview strip's pictures with a frame grabber: one grab per time, apart from any
//! decoder, so it can be tested with a grabber that makes pictures up.

use std::sync::atomic::Ordering;

use std::time::Duration;

use super::{Strip, Tile, Work};
use crate::engine::thumbnail::{FrameGrabber, Grab};

/// After this many grabs in a row without a picture (as they arrive), the rest aren't tried:
/// the file isn't giving pictures, and every miss may have waited out the grabber's timeout.
pub const MAX_MISSES: u32 = 5;

/// How making a strip ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Built {
    /// The finished strip.
    Strip(Strip),
    /// The file gave no picture at all, or there is nothing to grab with.
    Nothing,
    /// Cut short: no longer wanted.
    Stopped,
}

/// Adds the pictures of the work's file at `times` to `strip`, grabbing with `grabber`,
/// several at once when it can. It hands `report` the strip after every picture, and looks
/// whether the work was cancelled after every grab.
pub fn build(
    mut strip: Strip,
    work: &Work<'_>,
    times: &[Duration],
    grabber: &mut dyn FrameGrabber,
    mut report: impl FnMut(&Strip),
) -> Built {
    let cancelled = work.cancelled;
    if cancelled.load(Ordering::Relaxed) {
        return Built::Stopped;
    }
    let mut misses = 0;
    grabber.grab_each(work.path, times, &mut |time, grab| {
        let tile = match grab {
            Grab::Frame(frame) => Tile::new(time, &frame),
            Grab::Nothing => None,
            Grab::Unavailable => return false,
        };
        if let Some(tile) = tile {
            misses = 0;
            strip.insert(tile);
            report(&strip);
        } else {
            misses += 1;
        }
        misses < MAX_MISSES && !cancelled.load(Ordering::Relaxed)
    });
    if cancelled.load(Ordering::Relaxed) {
        return Built::Stopped;
    }
    if strip.tiles().is_empty() {
        return Built::Nothing;
    }
    Built::Strip(strip)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::engine::preview::PreviewImage;
    use crate::engine::preview::strip::StripOptions;
    use crate::engine::preview::strip::plan::Plan;

    /// The work of one test: any file, FFmpeg aside, stopped when `stop` says.
    fn work(stop: &AtomicBool) -> Work<'_> {
        let options = StripOptions { ffmpeg: false, workers: 0 };
        Work { path: Path::new("video.mkv"), options, cancelled: stop }
    }

    /// Makes a picture for every time `has` accepts, and counts the grabs.
    struct Fake<F: Fn(Duration) -> bool + Send> {
        has: F,
        grabs: u32,
    }

    impl<F: Fn(Duration) -> bool + Send> FrameGrabber for Fake<F> {
        fn grab(&mut self, _: &Path, at: Duration) -> Grab {
            self.grabs += 1;
            if (self.has)(at) {
                Grab::Frame(PreviewImage { width: 2, height: 2, bgra: vec![0; 16] })
            } else {
                Grab::Nothing
            }
        }
    }

    fn made(length: u64, has: impl Fn(Duration) -> bool + Send) -> (Built, u32, Vec<usize>) {
        let plan = Plan::new(Duration::from_secs(length));
        let mut grabber = Fake { has, grabs: 0 };
        let mut reports = Vec::new();
        let report = |strip: &Strip| reports.push(strip.tiles().len());
        let stop = AtomicBool::new(false);
        let times = &plan.times;
        let built = build(Strip::default(), &work(&stop), times, &mut grabber, report);
        (built, grabber.grabs, reports)
    }

    #[test]
    fn every_planned_picture_is_made_and_reported() {
        let (built, grabs, reports) = made(4, |_| true);
        let Built::Strip(strip) = built else { panic!("a strip") };
        let millis: Vec<_> = strip.tiles().iter().map(|tile| tile.time.as_millis()).collect();
        assert_eq!(millis, [0, 500, 1000, 1500, 2000, 2500, 3000, 3500]);
        assert_eq!(grabs, 8);
        assert_eq!(reports, [1, 2, 3, 4, 5, 6, 7, 8], "after each picture");
    }

    #[test]
    fn missing_pictures_are_left_out_of_a_finished_strip() {
        let (built, grabs, _) = made(4, |at| at != Duration::from_secs(2));
        let Built::Strip(strip) = built else { panic!("a strip") };
        assert_eq!(strip.tiles().len(), 7);
        assert_eq!(grabs, 8);
        let stand_in = strip.nearest(Duration::from_secs(2)).expect("a neighbour");
        assert_eq!(stand_in.time, Duration::from_millis(1500));
    }

    #[test]
    fn a_file_that_stops_giving_pictures_ends_the_strip_early() {
        let (built, grabs, _) = made(600, |at| at.is_zero());
        let Built::Strip(strip) = built else { panic!("a strip") };
        assert_eq!(strip.tiles().len(), 1);
        assert_eq!(grabs, 1 + MAX_MISSES);
    }

    #[test]
    fn no_pictures_at_all_or_no_grabber_makes_nothing() {
        let (built, grabs, reports) = made(600, |_| false);
        assert_eq!((built, grabs, reports), (Built::Nothing, MAX_MISSES, Vec::new()));
        let plan = Plan::new(Duration::from_secs(60));
        let stop = AtomicBool::new(false);
        let mut none = crate::engine::thumbnail::NoFrames;
        let built = build(Strip::default(), &work(&stop), &plan.times, &mut none, |_| {});
        assert_eq!(built, Built::Nothing);
    }

    #[test]
    fn pictures_already_there_are_kept_and_count_as_a_strip() {
        let mut strip = Strip::default();
        strip.insert(Tile { time: Duration::from_secs(30), jpeg: vec![1].into() });
        let stop = AtomicBool::new(false);
        let mut none = crate::engine::thumbnail::NoFrames;
        let times = [Duration::ZERO, Duration::from_secs(60)];
        let built = build(strip, &work(&stop), &times, &mut none, |_| {});
        let Built::Strip(strip) = built else { panic!("a strip") };
        assert_eq!(strip.tiles().len(), 1, "what couldn't be grabbed is left out");
    }

    #[test]
    fn a_cancelled_job_stops_before_the_next_grab() {
        let plan = Plan::new(Duration::from_secs(60));
        let mut grabber = Fake { has: |_| true, grabs: 0 };
        let stop = AtomicBool::new(false);
        let report = |strip: &Strip| stop.store(strip.tiles().len() == 3, Ordering::Relaxed);
        let times = &plan.times;
        let built = build(Strip::default(), &work(&stop), times, &mut grabber, report);
        assert_eq!((built, grabber.grabs), (Built::Stopped, 3));
    }
}
