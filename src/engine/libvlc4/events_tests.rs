//! What the player callbacks make of libVLC 4's reports, without libVLC: the callbacks are
//! called as libVLC would call them.

use std::ffi::c_void;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use super::events::{CALLBACKS, Shared, micros};
use super::pause::{AUDIO_START, Place};
use super::types::{
    CAPABILITY_PAUSE, CAPABILITY_SEEK, STATE_ERROR, STATE_OPENING, STATE_PAUSED, STATE_PLAYING,
    STATE_STOPPED, STOPPING_EOS, STOPPING_ERROR,
};
use super::worker::{Message, Refresh};
use crate::engine::backend::{self, BackendEvent, EventReceiver};
use crate::engine::state::PlaybackState;
use crate::engine::values::{BackendSeek, Generation};

/// `libvlc_stopping_reason_user`.
const STOPPING_USER: i32 = 2;

struct Fixture {
    shared: Arc<Shared>,
    events: EventReceiver,
    worker: Receiver<Message>,
}

impl Fixture {
    fn new() -> Self {
        let (sender, events) = backend::channel();
        let (worker, inbox) = mpsc::channel();
        Self { shared: Arc::new(Shared::new(sender, worker)), events, worker: inbox }
    }

    fn opaque(&self) -> *mut c_void {
        Arc::as_ptr(&self.shared).cast_mut().cast()
    }

    fn state(&self, state: i32) {
        // SAFETY: the opaque pointer is the fixture's live `Shared`.
        unsafe { CALLBACKS.on_state_changed.unwrap()(self.opaque(), state) };
    }

    fn stopping(&self, reason: i32) {
        // SAFETY: as above; the media pointer is unread.
        unsafe {
            CALLBACKS.on_media_stopping.unwrap()(self.opaque(), std::ptr::null_mut(), reason);
        };
    }

    fn sent(&mut self) -> Vec<BackendEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).map(|tagged| tagged.event).collect()
    }

    fn asked(&self) -> Vec<String> {
        self.worker.try_iter().map(|message| format!("{message:?}")).collect()
    }
}

#[test]
fn lengths_and_positions_arrive_in_microseconds() {
    assert_eq!(micros(-1), None);
    assert_eq!(micros(0), None);
    assert_eq!(micros(1_500_000), Some(Duration::from_millis(1500)));
    let mut fixture = Fixture::new();
    // SAFETY: the opaque pointer is the fixture's live `Shared`.
    unsafe {
        CALLBACKS.on_length_changed.unwrap()(fixture.opaque(), 90_000_000);
        CALLBACKS.on_position_changed.unwrap()(fixture.opaque(), 2_500_000, 0.5);
    }
    let expected = [
        BackendEvent::Duration(Some(Duration::from_secs(90))),
        BackendEvent::Position(Duration::from_millis(2500)),
    ];
    assert_eq!(fixture.sent(), expected);
}

#[test]
fn the_first_play_reads_everything_and_later_ones_do_not() {
    let mut fixture = Fixture::new();
    fixture.state(STATE_OPENING);
    fixture.state(STATE_PLAYING);
    fixture.state(STATE_PAUSED);
    fixture.state(STATE_PLAYING);
    let states = [
        PlaybackState::Opening,
        PlaybackState::Playing,
        PlaybackState::Paused,
        PlaybackState::Playing,
    ];
    assert_eq!(fixture.sent(), states.map(BackendEvent::State));
    assert_eq!(fixture.asked(), [format!("{:?}", Message::Refresh(Refresh::Everything))]);
}

#[test]
fn fine_timers_are_held_only_while_libvlc_says_the_media_plays() {
    let fixture = Fixture::new();
    let held = || fixture.shared.fine_timers.are_held();
    // The worker announces a start before it asks libVLC for it.
    fixture.shared.starting();
    fixture.state(STATE_PLAYING);
    assert!(held());
    fixture.state(STATE_PAUSED);
    assert!(!held(), "a paused picture has no deadline");
    fixture.state(STATE_PLAYING);
    assert!(held());
    // The late stop of the media before, while this one plays, takes nothing away.
    fixture.state(STATE_STOPPED);
    assert!(held());
    fixture.stopping(STOPPING_USER);
    fixture.state(STATE_STOPPED);
    assert!(!held());
    // Nor does a late report of playing bring them back for media that stopped.
    fixture.state(STATE_PLAYING);
    assert!(!held());
}

#[test]
fn a_stop_is_named_by_why_the_media_stopped() {
    let mut fixture = Fixture::new();
    fixture.stopping(STOPPING_USER);
    fixture.state(STATE_STOPPED);
    assert_eq!(fixture.sent(), [BackendEvent::State(PlaybackState::Stopped)]);
    assert_eq!(fixture.asked(), [format!("{:?}", Message::Stopped)]);

    fixture.stopping(STOPPING_EOS);
    fixture.state(STATE_STOPPED);
    fixture.stopping(STOPPING_ERROR);
    fixture.state(STATE_STOPPED);
    // An error state without a stopping reason is an error all the same.
    fixture.state(STATE_ERROR);
    fixture.stopping(STOPPING_USER);
    fixture.state(STATE_STOPPED);
    let generation = Generation::default();
    let asked =
        [Message::Ended(generation), Message::Failed(generation), Message::Failed(generation)];
    assert_eq!(fixture.asked(), asked.map(|message| format!("{message:?}")));
    assert!(fixture.sent().is_empty(), "the worker names ends and failures");
}

#[test]
fn ends_carry_the_generation_they_happened_in() {
    let fixture = Fixture::new();
    let old = fixture.shared.generation();
    fixture.stopping(STOPPING_EOS);
    fixture.state(STATE_STOPPED);
    *fixture.shared.generation.lock().unwrap_or_else(PoisonError::into_inner) = old.next();
    assert_eq!(fixture.asked(), [format!("{:?}", Message::Ended(old))]);
}

#[test]
fn the_worker_can_wait_for_the_stop() {
    let fixture = Fixture::new();
    assert!(fixture.shared.wait_stopped(Duration::ZERO), "nothing played yet");
    fixture.shared.starting();
    assert!(!fixture.shared.wait_stopped(Duration::ZERO));
    fixture.state(STATE_STOPPED);
    assert!(fixture.shared.wait_stopped(Duration::ZERO));
    fixture.shared.starting();
    fixture.shared.nothing_started();
    assert!(fixture.shared.wait_stopped(Duration::ZERO), "a failed start needs no stop");
}

#[test]
fn a_reopening_hides_its_stop_and_opening() {
    let mut fixture = Fixture::new();
    fixture.shared.reopening.store(true, std::sync::atomic::Ordering::Relaxed);
    fixture.stopping(STOPPING_USER);
    fixture.state(STATE_STOPPED);
    fixture.state(STATE_OPENING);
    assert_eq!(fixture.sent(), []);
    fixture.state(STATE_PLAYING);
    fixture.state(STATE_STOPPED);
    let states = [PlaybackState::Playing, PlaybackState::Stopped];
    assert_eq!(fixture.sent(), states.map(BackendEvent::State));
    let asked = [Message::Refresh(Refresh::Everything), Message::Stopped];
    assert_eq!(fixture.asked(), asked.map(|message| format!("{message:?}")));
}

#[test]
fn buffering_is_reported_in_percent_and_returns_to_the_state_before() {
    let mut fixture = Fixture::new();
    fixture.state(STATE_PAUSED);
    fixture.sent();
    // SAFETY: the opaque pointer is the fixture's live `Shared`.
    unsafe {
        CALLBACKS.on_buffering_changed.unwrap()(fixture.opaque(), 0.25);
        CALLBACKS.on_buffering_changed.unwrap()(fixture.opaque(), 1.0);
    }
    let expected = [
        BackendEvent::Buffering(25.0),
        BackendEvent::State(PlaybackState::Buffering),
        BackendEvent::Buffering(100.0),
        BackendEvent::State(PlaybackState::Paused),
    ];
    assert_eq!(fixture.sent(), expected);
}

#[test]
fn capabilities_say_whether_seeking_and_pausing_work() {
    let mut fixture = Fixture::new();
    // SAFETY: the opaque pointer is the fixture's live `Shared`.
    unsafe {
        let changed = CALLBACKS.on_capabilities_changed.unwrap();
        changed(fixture.opaque(), 0, CAPABILITY_SEEK | CAPABILITY_PAUSE);
        changed(fixture.opaque(), 0, CAPABILITY_PAUSE);
    }
    let expected = [
        BackendEvent::Seekable(true),
        BackendEvent::Pausable(true),
        BackendEvent::Seekable(false),
        BackendEvent::Pausable(true),
    ];
    assert_eq!(fixture.sent(), expected);
}

#[test]
fn a_position_report_completes_a_seek_once() {
    let mut fixture = Fixture::new();
    fixture.shared.seeking.store(true, std::sync::atomic::Ordering::Relaxed);
    // SAFETY: the opaque pointer is the fixture's live `Shared`.
    unsafe {
        CALLBACKS.on_position_changed.unwrap()(fixture.opaque(), 1_000_000, 0.1);
        CALLBACKS.on_position_changed.unwrap()(fixture.opaque(), 1_040_000, 0.1);
    }
    let completions =
        fixture.sent().iter().filter(|event| **event == BackendEvent::SeekCompleted).count();
    assert_eq!(completions, 1);
}

#[test]
fn a_seek_while_paused_shows_the_player_none_of_its_playing() {
    let mut fixture = Fixture::new();
    let position = |fixture: &Fixture| {
        // SAFETY: the opaque pointer is the fixture's live `Shared`.
        unsafe { CALLBACKS.on_position_changed.unwrap()(fixture.opaque(), 30_000_000, 0.3) };
    };
    let pause = &fixture.shared.pause;
    let there = Place { at: BackendSeek::Time(Duration::from_secs(30)), exact: false };
    fixture.state(STATE_PAUSED);
    assert!(pause.plays_to_seek(there));
    fixture.sent();
    fixture.state(STATE_PLAYING);
    position(&fixture);
    fixture.state(STATE_PAUSED);
    let expected = [
        BackendEvent::Position(Duration::from_secs(30)),
        BackendEvent::State(PlaybackState::Paused),
    ];
    assert_eq!(fixture.sent(), expected, "it played only for the seek");
    assert_eq!(fixture.shared.pause.stands_at(), Some(there), "paused, it stands where sought");

    fixture.shared.playing_on();
    fixture.state(STATE_PLAYING);
    assert!(fixture.sent().contains(&BackendEvent::State(PlaybackState::Playing)));
}

#[test]
fn position_reports_say_when_media_has_played_on_from_where_it_was_put() {
    let fixture = Fixture::new();
    let position = || {
        // SAFETY: the opaque pointer is the fixture's live `Shared`.
        unsafe { CALLBACKS.on_position_changed.unwrap()(fixture.opaque(), 30_000_000, 0.3) };
    };
    let pause = &fixture.shared.pause;
    let there = Place { at: BackendSeek::Time(Duration::from_secs(30)), exact: false };
    assert!(!pause.plays_to_seek(there), "a seek while playing");
    position();
    pause.pausing();
    assert_eq!(pause.stands_at(), Some(there), "paused as its sound started");
    fixture.shared.playing_on();
    position();
    std::thread::sleep(AUDIO_START);
    position();
    pause.pausing();
    assert_eq!(pause.stands_at(), None, "it played on from there");
}

#[test]
fn a_play_during_a_seek_while_paused_passes_the_playing_kept_back_on() {
    let mut fixture = Fixture::new();
    fixture.state(STATE_PAUSED);
    let there = Place { at: BackendSeek::Fraction(0.5), exact: false };
    assert!(fixture.shared.pause.plays_to_seek(there));
    fixture.state(STATE_PLAYING);
    fixture.sent();
    fixture.shared.playing_on();
    assert_eq!(fixture.sent(), [BackendEvent::State(PlaybackState::Playing)]);
}

#[test]
fn track_changes_ask_once_and_only_while_the_media_plays() {
    let fixture = Fixture::new();
    let changed = CALLBACKS.on_vout_changed.unwrap();
    // SAFETY: the opaque pointer is the fixture's live `Shared`.
    unsafe { changed(fixture.opaque(), 1) };
    assert!(fixture.asked().is_empty(), "nothing plays yet");
    fixture.shared.starting();
    // SAFETY: as above.
    unsafe {
        changed(fixture.opaque(), 1);
        changed(fixture.opaque(), 1);
    }
    assert_eq!(fixture.asked(), [format!("{:?}", Message::Refresh(Refresh::Tracks))]);
    fixture.shared.tracks_asked.store(false, std::sync::atomic::Ordering::Relaxed);
    fixture.stopping(STOPPING_USER);
    // SAFETY: as above.
    unsafe { changed(fixture.opaque(), 0) };
    assert!(fixture.asked().is_empty(), "a stopping media loses its tracks one by one");
}

#[test]
fn libvlc_repeats_its_picture_only_while_it_reports_paused() {
    let fixture = Fixture::new();
    let paused = || fixture.shared.repeats.is_paused();
    fixture.state(STATE_PLAYING);
    assert!(!paused());
    fixture.state(STATE_PAUSED);
    assert!(paused());
    fixture.state(STATE_STOPPED);
    assert!(!paused(), "nothing repeats once the media stopped");
}

#[test]
fn every_report_may_come_with_a_changed_picture() {
    let fixture = Fixture::new();
    fixture.state(STATE_PAUSED);
    let before = Instant::now();
    // SAFETY: the opaque pointer is the fixture's live `Shared`.
    unsafe { CALLBACKS.on_position_changed.unwrap()(fixture.opaque(), 2_500_000, 0.5) };
    assert!(fixture.shared.repeats.last_change() >= Some(before));
    assert!(fixture.shared.repeats.is_paused(), "only a state report ends the pause");
}
