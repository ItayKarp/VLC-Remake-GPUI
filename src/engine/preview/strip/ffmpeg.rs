//! Making a strip's pictures with FFmpeg, run as helper programs beside the app.
//!
//! libVLC can only make a picture by opening the file for it, or by seeking a whole player to
//! it. FFmpeg visits every point in one run, decoding nothing but the keyframe at each, so a
//! film's pictures take seconds; and the points are independent, so several helpers share
//! them ([`workers`]). libVLC stays the player: FFmpeg only makes these pictures, and what it
//! can't make (it is missing, the file isn't one it reads, a helper fails) is left to the
//! frame grabber.
//!
//! - [`program`] finds FFmpeg and starts it quietly; [`probe`] asks it about the file.
//! - [`script`] is what a helper is told, and how its pictures' names are read.
//! - [`crew`] runs the helpers and picks their pictures up as they appear.
//!
//! A picture is the keyframe before its point, and its tile carries the keyframe's own time,
//! which FFmpeg reports. So this is for strips whose pictures may be keyframes.

mod crew;
mod probe;
pub mod program;
mod script;
mod workers;

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use self::crew::{Crew, Order};
use self::workers::Worker;
use super::{Strip, Work};
use crate::engine::preview::{MAX_HEIGHT, MAX_WIDTH};

/// How often the helpers' folders are looked at for new pictures.
const POLL: Duration = Duration::from_millis(50);
/// How long the helpers may go without a new picture before they are given up.
const STALL: Duration = Duration::from_secs(15);

/// Makes the pictures of the work's file at `times` with FFmpeg helpers, as many as its
/// options ask for, into `strip`, handing `report` the strip as it grows and stopping when
/// the work is cancelled. Answers the times no picture was made for: all of them when FFmpeg
/// is missing or can't read the file.
pub fn fill(
    strip: &mut Strip,
    work: &Work<'_>,
    times: &[Duration],
    report: &mut dyn FnMut(&Strip),
) -> Vec<Duration> {
    let started = Instant::now();
    let Some((mut crew, team)) = start(work, times) else { return times.to_vec() };
    let made = follow(&mut crew, strip, work.cancelled, report);
    let missing: Vec<Duration> =
        times.iter().copied().filter(|time| !made.contains(time)).collect();
    let (count, took) = (times.len() - missing.len(), started.elapsed());
    tracing::info!("preview strip: FFmpeg made {count} pictures with {team:?} in {took:.1?}");
    if !missing.is_empty() && !work.cancelled.load(Ordering::Relaxed) {
        say_left_out(&crew, missing.len());
    }
    missing
}

/// Starts the helpers on the work's file, if there is an FFmpeg and it reads the file: the
/// crew and what each member decodes with.
fn start(work: &Work<'_>, times: &[Duration]) -> Option<(Crew, Vec<Worker>)> {
    let program = program::located()?;
    let probe = probe::probe(program, work.path)?;
    let threads = thread::available_parallelism().map_or(1, usize::from);
    let team = workers::team(work.options.workers, threads, gpu_is_idle());
    let order = Order { program, path: work.path, probe, bounds: (MAX_WIDTH, MAX_HEIGHT) };
    match Crew::start(&order, &team, times) {
        Ok(crew) => Some((crew, team)),
        Err(error) => {
            tracing::warn!("preview strip: FFmpeg's helpers have no folder to work in: {error}");
            None
        }
    }
}

/// Logs that the helpers left `count` pictures out, with what they complained of.
fn say_left_out(crew: &Crew, count: usize) {
    let complaints = crew.complaints();
    tracing::warn!("preview strip: FFmpeg left {count} pictures out: {complaints}");
}

/// Puts the helpers' pictures into `strip` as they appear, until the helpers end, stall or are
/// `cancelled`. Answers the points pictures were made for.
fn follow(
    crew: &mut Crew,
    strip: &mut Strip,
    cancelled: &AtomicBool,
    report: &mut dyn FnMut(&Strip),
) -> HashSet<Duration> {
    let mut made = HashSet::new();
    let mut progressed = Instant::now();
    loop {
        // The helpers are asked before their folders are read: what a helper wrote before it
        // ended is then still picked up.
        let working = crew.is_working();
        let found = crew.gather();
        if !found.is_empty() {
            progressed = Instant::now();
            for (asked, tile) in found {
                made.insert(asked);
                strip.insert(tile);
            }
            report(strip);
        }
        if !working || cancelled.load(Ordering::Relaxed) || progressed.elapsed() > STALL {
            return made;
        }
        thread::sleep(POLL);
    }
}

/// Whether the film that plays leaves the GPU's decoder free: on Windows through libVLC 3 it
/// decodes on the processor. Elsewhere the helpers keep to the processor.
#[cfg(target_os = "windows")]
fn gpu_is_idle() -> bool {
    !crate::engine::libvlc4::is_chosen()
}

#[cfg(not(target_os = "windows"))]
fn gpu_is_idle() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::engine::preview::strip::StripOptions;

    fn work<'a>(path: &'a Path, workers: usize, stop: &'a AtomicBool) -> Work<'a> {
        Work { path, options: StripOptions { ffmpeg: true, workers }, cancelled: stop }
    }

    #[test]
    #[ignore = "needs FFmpeg (on the PATH or in RVLC_FFMPEG) and the S1.1 test media"]
    fn helpers_make_the_keyframes_before_the_points_and_say_where_they_are() {
        let video =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/spike-media/1080p60-h264.mp4");
        // Keyframes are 250 frames apart at 60 a second: every 4.1667 s.
        let times: Vec<Duration> = [5, 45, 25, 65, 15, 55, 35, 10].map(Duration::from_secs).into();
        let mut strip = Strip::default();
        let mut reports = 0;
        let stop = AtomicBool::new(false);
        let missing = fill(&mut strip, &work(&video, 2, &stop), &times, &mut |_| reports += 1);
        assert_eq!(missing, [], "every point got a picture");
        assert!(reports > 0);
        let shown: Vec<u128> = strip.tiles().iter().map(|tile| tile.time.as_millis()).collect();
        assert_eq!(shown, [4167, 8333, 12500, 25000, 33333, 41667, 54167, 62500]);
        for tile in strip.tiles() {
            let picture = tile.picture().expect("a JPEG");
            assert_eq!((picture.width, picture.height), (480, 270));
        }
    }

    #[test]
    #[ignore = "needs FFmpeg (on the PATH or in RVLC_FFMPEG)"]
    fn a_file_ffmpeg_cannot_read_leaves_every_point_to_others() {
        let times = [Duration::ZERO, Duration::from_secs(10)];
        let stop = AtomicBool::new(false);
        let mut strip = Strip::default();
        let missing =
            fill(&mut strip, &work(Path::new("no such file.mkv"), 0, &stop), &times, &mut |_| {});
        assert_eq!(missing, times);
        assert_eq!(strip.tiles(), []);
    }
}
