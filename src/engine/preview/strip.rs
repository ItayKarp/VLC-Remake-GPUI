//! The seek bar's preview strip (S2.3.3): a video's pictures made ahead of time, a few hundred
//! along its length, so pointing at the seek bar shows one at once and no video is decoded
//! while the pointer moves. Streaming services ship such strips with the video; here one is
//! made when a file first plays, and kept in the cache.
//!
//! - [`plan`] chooses the times and the order to make them in: coarse first, so a strip being
//!   made covers the whole length early and gets finer as it grows.
//! - [`StripJob::start`] looks in the [`cache`], else grabs each picture ([`build`]) on a thread
//!   of its own, reporting the strip so far after every picture. Dropping the job stops it.
//! - [`Strip::nearest`] finds the picture for a time.

pub mod build;
pub mod cache;
pub mod plan;
mod tile;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use futures::channel::mpsc;

use self::build::Built;
use self::plan::Plan;
pub use self::tile::Tile;
use super::{MAX_HEIGHT, MAX_WIDTH};
use crate::engine::thumbnail::{self, GrabSettings};

/// The pictures of one media, in time order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Strip {
    tiles: Vec<Tile>,
}

impl Strip {
    /// A strip of `tiles`; `None` unless there are some, in time order.
    pub fn from_tiles(tiles: Vec<Tile>) -> Option<Self> {
        let ordered = tiles.windows(2).all(|pair| pair[0].time < pair[1].time);
        (ordered && !tiles.is_empty()).then_some(Self { tiles })
    }

    /// Adds `tile` in its place; a tile already at that time is replaced.
    pub fn insert(&mut self, tile: Tile) {
        match self.tiles.binary_search_by_key(&tile.time, |tile| tile.time) {
            Ok(index) => self.tiles[index] = tile,
            Err(index) => self.tiles.insert(index, tile),
        }
    }

    /// The pictures, in time order.
    pub fn tiles(&self) -> &[Tile] {
        &self.tiles
    }

    /// The picture that stands for `time`: the nearest one, if there is any. In a strip still
    /// being made that may be far off; it gets nearer as the strip fills.
    pub fn nearest(&self, time: Duration) -> Option<&Tile> {
        let after = self.tiles.partition_point(|tile| tile.time < time);
        let before = after.checked_sub(1).and_then(|index| self.tiles.get(index));
        [before, self.tiles.get(after)]
            .into_iter()
            .flatten()
            .min_by_key(|tile| tile.time.abs_diff(time))
    }
}

/// What a [`StripJob`] reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StripEvent {
    /// The strip so far, empty at first: it wasn't cached and is being made. More follows.
    Progress(Arc<Strip>),
    /// The whole strip.
    Done(Arc<Strip>),
    /// No strip can be made: nothing to grab with, or the file gave no pictures.
    Unavailable,
}

/// The receiving end of a job's reports.
pub type StripReceiver = mpsc::UnboundedReceiver<StripEvent>;

/// A strip being loaded or made for one file; dropping it stops the work.
#[derive(Debug)]
pub struct StripJob {
    cancelled: Arc<AtomicBool>,
}

impl StripJob {
    /// Starts getting the strip of the file at `path`, `length` long, on a thread of its own.
    pub fn start(path: PathBuf, length: Duration) -> (Self, StripReceiver) {
        let (sender, receiver) = mpsc::unbounded();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = cancelled.clone();
        let started = thread::Builder::new()
            .name("preview-strip".into())
            .spawn(move || run(&path, length, &flag, &sender));
        if let Err(error) = started {
            tracing::warn!("preview strip: couldn't start a thread: {error}");
        }
        (Self { cancelled }, receiver)
    }
}

impl Drop for StripJob {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

/// Loads or makes the strip of `path` and reports it through `events`, unless `cancelled`
/// first.
fn run(
    path: &Path,
    length: Duration,
    cancelled: &AtomicBool,
    events: &mpsc::UnboundedSender<StripEvent>,
) {
    let cached = cache::file_for(path);
    let last = if let Some(strip) = cached.as_deref().and_then(cache::load) {
        Some(StripEvent::Done(Arc::new(strip)))
    } else {
        // An error on a send means the seek bar is gone; nobody is left to tell.
        let report = |strip: &Strip| {
            let _ = events.unbounded_send(StripEvent::Progress(Arc::new(strip.clone())));
        };
        make(path, &Plan::new(length), cancelled, report, cached.as_deref())
    };
    if let Some(event) = last {
        let _ = events.unbounded_send(event);
    }
}

/// Makes the strip `plan` describes of `path`, handing `report` what there is as it grows, and
/// caches it at `cached`. Answers the last thing to report; nothing when `cancelled`.
fn make(
    path: &Path,
    plan: &Plan,
    cancelled: &AtomicBool,
    report: impl FnMut(&Strip),
    cached: Option<&Path>,
) -> Option<StripEvent> {
    let settings = GrabSettings { bounds: (MAX_WIDTH, MAX_HEIGHT), keyframes: plan.keyframes };
    let mut grabber = thumbnail::grabber(settings);
    let started = Instant::now();
    match build::build(path, plan, grabber.as_mut(), cancelled, report) {
        Built::Strip(strip) => Some(made(strip, started.elapsed(), cached)),
        Built::Nothing => Some(none_of(path)),
        Built::Stopped => None,
    }
}

/// What to report of a `strip` that took `took` to make, once it is cached at `cached`.
fn made(strip: Strip, took: Duration, cached: Option<&Path>) -> StripEvent {
    tracing::info!("preview strip: made {} pictures in {took:.1?}", strip.tiles().len());
    if let Some(file) = cached {
        keep(file, &strip);
    }
    StripEvent::Done(Arc::new(strip))
}

/// What to report when the file at `path` gave no strip.
fn none_of(path: &Path) -> StripEvent {
    tracing::info!("preview strip: no pictures for {}", crate::logging::path(path));
    StripEvent::Unavailable
}

/// Caches `strip` at `file`; a failure only costs making it again.
fn keep(file: &Path, strip: &Strip) {
    if let Err(error) = cache::save(file, strip) {
        tracing::warn!("preview strip: couldn't cache the strip: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile(secs: u64) -> Tile {
        Tile { time: Duration::from_secs(secs), jpeg: Arc::from(vec![secs as u8]) }
    }

    #[test]
    fn tiles_stay_in_time_order_and_a_repeat_replaces() {
        let mut strip = Strip::default();
        for secs in [0, 40, 20, 10, 30, 20] {
            strip.insert(tile(secs));
        }
        let times: Vec<u64> = strip.tiles().iter().map(|tile| tile.time.as_secs()).collect();
        assert_eq!(times, [0, 10, 20, 30, 40]);
    }

    #[test]
    fn the_nearest_picture_stands_for_a_time() {
        assert_eq!(Strip::default().nearest(Duration::from_secs(3)), None);
        let strip = Strip::from_tiles(vec![tile(0), tile(10), tile(40)]).expect("a strip");
        let at = |secs| strip.nearest(Duration::from_secs(secs)).map(|tile| tile.time.as_secs());
        assert_eq!(at(0), Some(0));
        assert_eq!(at(4), Some(0));
        assert_eq!(at(6), Some(10));
        assert_eq!(at(24), Some(10), "a missing picture is stood in for by its neighbour");
        assert_eq!(at(26), Some(40));
        assert_eq!(at(500), Some(40));
    }

    #[test]
    fn a_strip_from_tiles_needs_some_in_order() {
        assert_eq!(Strip::from_tiles(Vec::new()), None);
        assert_eq!(Strip::from_tiles(vec![tile(10), tile(0)]), None);
        assert_eq!(Strip::from_tiles(vec![tile(10), tile(10)]), None);
    }
}
