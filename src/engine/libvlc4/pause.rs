//! Whether the player counts as paused, what a seek does to a paused player, and where paused
//! media stands.
//!
//! A seek while paused is not left to libVLC. The pinned nightly counts the time it stood
//! paused before the seek as lateness: it reads the file on at full speed, to the end if the
//! pause was long, and once resumed plays from the wrong place or shows no picture (measured
//! 2026-12-06: paused 5 s, seek, play gave one second of pictures, then none). Told that the
//! pause is new, it shows no picture of the place sought in a third of the seeks. A seek while
//! playing and a pause right after it work: libVLC pauses on the first picture. So the worker
//! has the paused player play for a seek and pauses it again (`control.rs`). Until libVLC
//! reports that pause, 0.1 to 0.3 s later, [`Pause`] keeps its `Playing` back: to the player
//! the media stays paused.
//!
//! A pause can land as libVLC's audio output starts: the pause of such a seek, the pause of
//! media opened paused, and one the user makes while the media opens or right after a seek
//! (libVLC applies a pause that comes while it buffers when the buffering ends, after the
//! first sound). Its WASAPI module gets that wrong one time in five: the output then plays
//! by itself, the next resume fails ("stream failed to start"), and the sound stays off or
//! libVLC aborts. A seek empties the output, which puts it right. Media paused that early
//! still stands where its open or its last seek put it. So [`Pause`] keeps that place until
//! libVLC's position reports show the media playing on from it for [`AUDIO_START`], and
//! `play` seeks to [`Pause::stands_at`] before it resumes, when the output does play by
//! itself. Windows says whether it does ([`super::audio_session`]), once the start that the
//! pause left armed has had [`STRAY_START`] to come. A `play` that seeks starts as a seek
//! does: 0.2 to 1.3 s after the order, by how far the place lies behind a key frame, against
//! 0.04 s (measured 2026-12-06).

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::engine::values::{BackendSeek, StepDirection};

/// How long media plays on before its audio output counts as started: twice the longest
/// libVLC puts that start off (0.1 s, measured 2026-12-06). libVLC reports a position about
/// four times a second, so the place is kept for about the first half second of playing.
pub const AUDIO_START: Duration = Duration::from_millis(200);

/// How long after a pause an audio start it left armed has come: three times the longest
/// libVLC puts that start off.
pub const STRAY_START: Duration = Duration::from_millis(300);

/// Where an open or a seek put the media.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    /// The time, or the part of the media.
    pub at: BackendSeek,
    /// Whether the media was put exactly there, as an open puts it, or on a keyframe near it.
    pub exact: bool,
}

/// What the callbacks and the worker know about the player's pause.
#[derive(Default)]
pub struct Pause {
    state: Mutex<State>,
    /// Wakes [`Pause::wait_for_seek`] when a seek no longer has the player play.
    seek_over: Condvar,
}

#[derive(Clone, Copy, Default)]
struct State {
    /// Whether the player counts as paused: libVLC last reported `Paused`, or the worker is
    /// about to pause it.
    paused: bool,
    /// Whether a seek has the paused player play, until libVLC reports it paused again.
    seeking: bool,
    /// Where the media was put last, until it has played on from there for [`AUDIO_START`].
    put: Option<Place>,
    /// When libVLC first reported a position of the media playing on from there.
    playing_since: Option<Instant>,
    /// When libVLC reported the pause the media stands in.
    landed: Option<Instant>,
}

impl Pause {
    /// Whether the player counts as paused. Buffering returns there, and a seek goes by it.
    pub fn is_paused(&self) -> bool {
        self.state().paused
    }

    /// The worker is about to pause the player: a seek that comes before libVLC reports the
    /// pause is one made while paused all the same.
    pub fn pausing(&self) {
        self.state().paused = true;
    }

    /// The worker is about to have the player play on. Returns whether a `Playing` was kept
    /// back during a seek: libVLC may not report another, so the caller passes it on.
    pub fn playing_on(&self) -> bool {
        let mut state = self.state();
        let kept_back = state.seeking;
        state.paused = false;
        state.seeking = false;
        state.playing_since = None;
        state.landed = None;
        self.seek_over.notify_all();
        kept_back
    }

    /// An open put the media at `place`.
    pub fn opened(&self, place: Place) {
        let mut state = self.state();
        state.put = Some(place);
        state.playing_since = None;
    }

    /// A seek puts the media at `place`. Returns whether the player counts as paused: if so
    /// the worker has it play for the seek and pause again, and from here its `Playing` is
    /// kept back.
    pub fn plays_to_seek(&self, place: Place) -> bool {
        let mut state = self.state();
        state.seeking = state.paused;
        state.put = Some(place);
        state.playing_since = None;
        state.landed = None;
        state.paused
    }

    /// Where paused media stands, when it has not played on from where it was put: `play`
    /// seeks there again.
    pub fn stands_at(&self) -> Option<Place> {
        let state = self.state();
        state.put.filter(|_| state.paused)
    }

    /// How long from `now` until Windows can say whether the audio output plays by itself
    /// under the pause, [`STRAY_START`] after libVLC reported it. `None` before that report.
    pub fn settles_in(&self, now: Instant) -> Option<Duration> {
        let landed = self.state().landed?;
        Some(STRAY_START.saturating_sub(now.saturating_duration_since(landed)))
    }

    /// The paused media shows the frame after or before: where it stands moves by `frame`,
    /// the length of one. Without a length it counts as standing where it was put.
    pub fn stepped(&self, direction: StepDirection, frame: Option<Duration>) {
        let mut state = self.state();
        let Some(place) = state.put.as_mut() else { return };
        if let (BackendSeek::Time(at), Some(frame)) = (place.at, frame) {
            place.at = BackendSeek::Time(match direction {
                StepDirection::Forward => at.saturating_add(frame),
                StepDirection::Backward => at.saturating_sub(frame),
            });
        }
    }

    /// libVLC fills its buffer, as it does when a seek lands: a position it reported before
    /// was one of the place the media left.
    pub fn buffering(&self) {
        self.state().playing_since = None;
    }

    /// libVLC reports a position, at `now`. Media that has played on for [`AUDIO_START`] no
    /// longer stands where it was put.
    pub fn moved(&self, now: Instant) {
        let mut state = self.state();
        if state.paused {
            return;
        }
        let since = *state.playing_since.get_or_insert(now);
        if now.saturating_duration_since(since) >= AUDIO_START {
            state.put = None;
        }
    }

    /// libVLC reports `Playing`. Returns whether to pass that on: not while the player plays
    /// only for a seek.
    pub fn playing(&self) -> bool {
        let mut state = self.state();
        if !state.seeking {
            state.paused = false;
            state.landed = None;
        }
        !state.seeking
    }

    /// libVLC reports `Paused`: a seek that had the player play is over.
    pub fn paused(&self) {
        let mut state = self.state();
        state.paused = true;
        state.seeking = false;
        state.landed = Some(Instant::now());
        self.seek_over.notify_all();
    }

    /// Forgets the media before.
    pub fn forget(&self) {
        *self.state() = State::default();
        self.seek_over.notify_all();
    }

    /// Waits while a seek has the player play, `limit` at most.
    pub fn wait_for_seek(&self, limit: Duration) {
        let seeking = |state: &mut State| state.seeking;
        // Poisoned or timed out, the wait is over either way.
        drop(self.seek_over.wait_timeout_while(self.state(), limit, seeking));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use super::*;

    /// Longer than any wait a test expects to end early.
    const LONG: Duration = Duration::from_secs(30);
    /// Where the tests seek.
    const THERE: Place = Place { at: BackendSeek::Time(Duration::from_secs(30)), exact: false };
    /// One frame of 25 a second.
    const FRAME: Duration = Duration::from_millis(40);

    fn paused_and_sought() -> Pause {
        let pause = Pause::default();
        pause.paused();
        assert!(pause.plays_to_seek(THERE));
        pause
    }

    /// Has `pause` play on, with libVLC's position reports at `after` since it began to.
    fn plays_on(pause: &Pause, after: &[Duration]) {
        let began = Instant::now();
        pause.playing_on();
        for after in after {
            pause.moved(began + *after);
        }
    }

    #[test]
    fn a_player_counts_as_paused_from_the_command_until_it_plays_on() {
        let pause = Pause::default();
        assert!(!pause.is_paused());
        assert!(!pause.plays_to_seek(THERE), "a playing player just seeks");
        pause.pausing();
        assert!(pause.is_paused());
        assert!(!pause.playing_on(), "no Playing was kept back");
        assert!(!pause.is_paused());
        pause.paused();
        assert!(pause.is_paused());
        assert!(pause.playing(), "its Playing is passed on");
        assert!(!pause.is_paused());
    }

    #[test]
    fn a_seek_keeps_the_playing_of_a_paused_player_back_until_it_pauses_again() {
        let pause = paused_and_sought();
        assert!(!pause.playing(), "it plays only for the seek");
        assert!(pause.is_paused(), "to the player it stays paused");
        pause.paused();
        assert!(pause.playing(), "the next Playing is a real one");
    }

    #[test]
    fn playing_on_during_a_seek_says_a_playing_was_kept_back() {
        let pause = paused_and_sought();
        assert!(!pause.playing());
        assert!(pause.playing_on());
        assert!(!pause.is_paused());
        assert!(pause.playing(), "from here libVLC's reports pass again");
    }

    #[test]
    fn paused_media_stands_where_it_was_put_until_its_sound_has_started() {
        let pause = paused_and_sought();
        pause.moved(Instant::now() + LONG);
        assert_eq!(pause.stands_at(), Some(THERE), "a position reported while paused");
        plays_on(&pause, &[Duration::ZERO, AUDIO_START / 2]);
        assert_eq!(pause.stands_at(), None, "media that plays does not stand");
        pause.pausing();
        assert_eq!(pause.stands_at(), Some(THERE), "paused as its sound started");
        plays_on(&pause, &[AUDIO_START, AUDIO_START * 2]);
        pause.pausing();
        assert_eq!(pause.stands_at(), None, "it played on from there");
    }

    #[test]
    fn media_paused_as_it_opens_or_right_after_a_seek_stands_there() {
        let pause = Pause::default();
        let opened = Place { at: BackendSeek::Time(Duration::from_secs(20)), exact: true };
        pause.opened(opened);
        pause.pausing();
        assert_eq!(pause.stands_at(), Some(opened));
        plays_on(&pause, &[Duration::ZERO, AUDIO_START]);
        assert!(!pause.plays_to_seek(THERE), "a seek while playing");
        pause.moved(Instant::now() + LONG);
        pause.pausing();
        assert_eq!(pause.stands_at(), Some(THERE), "the seek began the wait anew");
    }

    #[test]
    fn a_position_reported_before_a_seek_landed_is_not_one_of_playing_on_from_there() {
        let pause = Pause::default();
        let ordered = Instant::now();
        assert!(!pause.plays_to_seek(THERE), "a seek while playing");
        pause.moved(ordered);
        pause.buffering();
        pause.moved(ordered + AUDIO_START);
        pause.pausing();
        assert_eq!(pause.stands_at(), Some(THERE), "its sound has only just started");
    }

    #[test]
    fn a_pause_settles_some_time_after_libvlc_reported_it() {
        let pause = Pause::default();
        pause.pausing();
        assert_eq!(pause.settles_in(Instant::now()), None, "libVLC has not paused yet");
        pause.paused();
        let reported = Instant::now();
        assert!(pause.settles_in(reported).is_some_and(|wait| !wait.is_zero()));
        assert_eq!(pause.settles_in(reported + STRAY_START), Some(Duration::ZERO));
        assert!(pause.plays_to_seek(THERE));
        assert_eq!(pause.settles_in(reported), None, "the seek has it play and pause anew");
        pause.paused();
        pause.playing_on();
        assert_eq!(pause.settles_in(reported), None, "media that plays is not paused");
    }

    #[test]
    fn a_frame_step_moves_where_the_media_stands_by_one_frame() {
        let pause = paused_and_sought();
        pause.stepped(StepDirection::Forward, Some(FRAME));
        pause.stepped(StepDirection::Forward, Some(FRAME));
        pause.stepped(StepDirection::Backward, Some(FRAME));
        let stepped = Place { at: BackendSeek::Time(Duration::from_millis(30_040)), ..THERE };
        assert_eq!(pause.stands_at(), Some(stepped));
        pause.stepped(StepDirection::Forward, None);
        assert_eq!(pause.stands_at(), Some(stepped));
    }

    #[test]
    fn a_frame_step_leaves_media_that_was_not_put_anywhere_alone() {
        let pause = Pause::default();
        pause.paused();
        pause.stepped(StepDirection::Forward, Some(FRAME));
        assert_eq!(pause.stands_at(), None);
        let part = Place { at: BackendSeek::Fraction(0.5), exact: false };
        assert!(pause.plays_to_seek(part));
        pause.stepped(StepDirection::Forward, Some(FRAME));
        assert_eq!(pause.stands_at(), Some(part), "a part of the media has no frames to count");
    }

    #[test]
    fn a_new_media_forgets_the_pause_and_the_seek() {
        let pause = paused_and_sought();
        pause.forget();
        assert!(!pause.is_paused());
        pause.pausing();
        assert_eq!(pause.stands_at(), None);
        assert!(pause.playing());
    }

    #[test]
    fn a_wait_ends_when_the_player_has_paused_again() {
        let pause = Arc::new(Pause::default());
        let started = Instant::now();
        pause.wait_for_seek(LONG);
        assert!(started.elapsed() < LONG, "no seek has the player play");
        pause.paused();
        assert!(pause.plays_to_seek(THERE));
        let reporter = {
            let pause = Arc::clone(&pause);
            thread::spawn(move || pause.paused())
        };
        pause.wait_for_seek(LONG);
        assert!(started.elapsed() < LONG);
        reporter.join().unwrap();
    }

    #[test]
    fn a_wait_gives_up_at_its_limit() {
        let pause = paused_and_sought();
        let limit = Duration::from_millis(20);
        let started = Instant::now();
        pause.wait_for_seek(limit);
        assert!(started.elapsed() >= limit);
    }
}
