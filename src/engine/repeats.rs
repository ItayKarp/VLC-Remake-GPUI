//! Which of the pictures libVLC finishes while paused are worth showing.
//!
//! While paused, libVLC draws its picture again every 80 ms (`VOUT_REDISPLAY_DELAY`, in libVLC 3
//! and 4, with no option against it). Showing each costs a wait for the GPU or an upload, and
//! a redraw of the window: 12 a second, 6 to 11% of a processor core for a picture that stays
//! the same (measured 2026-12-06). libVLC doesn't say which pictures are repeats, so
//! [`Repeats`] goes by what may have changed the picture: a command, a report from libVLC, a
//! new video output, a window that was hidden. Every picture finished within [`SETTLE`] of
//! one of those is shown. Of the others one is shown every [`REFRESH`], which catches a
//! picture that took longer to arrive.

use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// How long after something may have changed the picture every picture is shown. The picture
/// a seek, a step or a new track leads to may follow its command and libVLC's reports by
/// some hundred milliseconds; one that takes longer than this shows with the next refresh.
const SETTLE: Duration = Duration::from_secs(1);
/// How often a paused picture is shown that nothing is known to have changed.
const REFRESH: Duration = Duration::from_secs(1);

/// Tells the repeats of a paused picture from the pictures worth showing.
#[derive(Default)]
pub struct Repeats {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Whether libVLC is paused: only then does it repeat its picture.
    paused: bool,
    /// When something last may have changed the picture.
    changed: Option<Instant>,
    /// When a picture was last shown.
    shown: Option<Instant>,
}

impl Repeats {
    /// libVLC paused, or left pause, at `now`. Paused, it repeats its picture from here on.
    pub fn set_paused(&self, paused: bool, now: Instant) {
        let mut state = self.state();
        state.paused = paused;
        state.changed = Some(now);
    }

    /// Something may have changed the picture at `now`: the pictures finished soon after it
    /// are shown.
    pub fn changed(&self, now: Instant) {
        self.state().changed = Some(now);
    }

    /// Whether to show a picture finished at `now`. One this admits counts as shown.
    pub fn admits(&self, now: Instant) -> bool {
        let mut state = self.state();
        let since = |then: Option<Instant>| then.map(|then| now.saturating_duration_since(then));
        let worth_showing = !state.paused
            || since(state.changed).is_some_and(|ago| ago < SETTLE)
            || since(state.shown).is_none_or(|ago| ago >= REFRESH);
        if worth_showing {
            state.shown = Some(now);
        }
        worth_showing
    }

    /// Whether libVLC is taken to be paused.
    #[cfg(test)]
    pub fn is_paused(&self) -> bool {
        self.state().paused
    }

    /// When something last may have changed the picture.
    #[cfg(test)]
    pub fn last_change(&self) -> Option<Instant> {
        self.state().changed
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// libVLC's own pace while paused.
    const REPEAT: Duration = Duration::from_millis(80);

    /// How many of the repeats finished from `from` for `span` are shown.
    fn shown(repeats: &Repeats, from: Instant, span: Duration) -> u32 {
        let count = u32::try_from(span.as_millis() / REPEAT.as_millis()).unwrap();
        (0..count).map(|index| u32::from(repeats.admits(from + REPEAT * index))).sum()
    }

    #[test]
    fn every_picture_is_shown_while_playing() {
        let (repeats, start) = (Repeats::default(), Instant::now());
        assert_eq!(shown(&repeats, start, Duration::from_secs(10)), 125);
        repeats.set_paused(true, start);
        repeats.set_paused(false, start + Duration::from_secs(20));
        assert_eq!(shown(&repeats, start + Duration::from_secs(30), Duration::from_secs(10)), 125);
    }

    #[test]
    fn a_paused_picture_is_shown_while_it_may_have_changed_and_then_once_a_refresh() {
        let (repeats, start) = (Repeats::default(), Instant::now());
        repeats.set_paused(true, start);
        // 80 ms apart, 13 pictures are finished within the second after the pause.
        assert_eq!(shown(&repeats, start, SETTLE + REPEAT), 13);
        // After that, the first picture a second after the last one shown comes 1.04 s
        // after it.
        let quiet = start + SETTLE + REPEAT;
        assert_eq!(shown(&repeats, quiet, Duration::from_secs(10)), 9);
    }

    #[test]
    fn a_change_while_paused_shows_the_pictures_after_it() {
        let (repeats, start) = (Repeats::default(), Instant::now());
        repeats.set_paused(true, start);
        let quiet = start + Duration::from_secs(60);
        assert!(repeats.admits(quiet));
        assert!(!repeats.admits(quiet + REPEAT));
        repeats.changed(quiet + REPEAT * 2);
        assert!(repeats.admits(quiet + REPEAT * 2));
        assert!(repeats.admits(quiet + REPEAT * 3));
        // The last picture within a second of the change, and the first one past it.
        assert!(repeats.admits(quiet + REPEAT + SETTLE));
        assert!(!repeats.admits(quiet + REPEAT * 2 + SETTLE));
    }

    #[test]
    fn a_clock_reading_older_than_the_last_change_counts_as_just_after_it() {
        let (repeats, start) = (Repeats::default(), Instant::now());
        repeats.set_paused(true, start + SETTLE);
        // Two threads read the clock: a picture's reading may be the older one.
        assert!(repeats.admits(start));
    }
}
