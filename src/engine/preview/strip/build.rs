//! Making a preview strip: one grab per planned time, apart from any decoder, so it can be
//! tested with a grabber that makes pictures up.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use super::plan::Plan;
use super::{Strip, Tile};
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

/// Makes the strip `plan` describes of the file at `path`, grabbing with `grabber`, several
/// pictures at once when it can. It hands `report` the strip before the first grab (empty) and
/// after every picture, and looks at `cancelled` after every grab.
pub fn build(
    path: &Path,
    plan: &Plan,
    grabber: &mut dyn FrameGrabber,
    cancelled: &AtomicBool,
    mut report: impl FnMut(&Strip),
) -> Built {
    let mut strip = Strip::default();
    report(&strip);
    if cancelled.load(Ordering::Relaxed) {
        return Built::Stopped;
    }
    let (mut misses, mut unavailable) = (0, false);
    grabber.grab_each(path, &plan.times, &mut |time, grab| {
        let tile = match grab {
            Grab::Frame(frame) => Tile::new(time, &frame),
            Grab::Nothing => None,
            Grab::Unavailable => {
                unavailable = true;
                return false;
            }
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
    if unavailable || strip.tiles().is_empty() {
        return Built::Nothing;
    }
    Built::Strip(strip)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::engine::preview::PreviewImage;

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
        let built = build(Path::new("video.mkv"), &plan, &mut grabber, &stop, report);
        (built, grabber.grabs, reports)
    }

    #[test]
    fn every_planned_picture_is_made_and_reported() {
        let (built, grabs, reports) = made(4, |_| true);
        let Built::Strip(strip) = built else { panic!("a strip") };
        let millis: Vec<_> = strip.tiles().iter().map(|tile| tile.time.as_millis()).collect();
        assert_eq!(millis, [0, 500, 1000, 1500, 2000, 2500, 3000, 3500]);
        assert_eq!(grabs, 8);
        assert_eq!(reports, [0, 1, 2, 3, 4, 5, 6, 7, 8], "empty first, then after each picture");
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
        assert_eq!((built, grabs, reports), (Built::Nothing, MAX_MISSES, vec![0]));
        let plan = Plan::new(Duration::from_secs(60));
        let stop = AtomicBool::new(false);
        let mut none = crate::engine::thumbnail::NoFrames;
        assert_eq!(build(Path::new("video.mkv"), &plan, &mut none, &stop, |_| {}), Built::Nothing);
    }

    #[test]
    fn a_cancelled_job_stops_before_the_next_grab() {
        let plan = Plan::new(Duration::from_secs(60));
        let mut grabber = Fake { has: |_| true, grabs: 0 };
        let stop = AtomicBool::new(false);
        let report = |strip: &Strip| stop.store(strip.tiles().len() == 3, Ordering::Relaxed);
        let built = build(Path::new("video.mkv"), &plan, &mut grabber, &stop, report);
        assert_eq!((built, grabber.grabs), (Built::Stopped, 3));
    }
}
