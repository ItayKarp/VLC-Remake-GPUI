//! libVLC 4's player callbacks: the table given to `libvlc_media_player_new`, where libVLC 3
//! had an event manager. They run on libVLC's threads with the player's lock held, so they
//! never call libVLC and never wait: each translates what it is told and passes it on, straight
//! to the player or, when answering needs a libVLC query, to the backend's worker thread.

use std::ffi::{c_char, c_double, c_float, c_int, c_uint, c_void};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU8, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant};

use super::api::Media;
use super::fine_timer::FineTimers;
use super::pause::Pause;
use super::types::{
    CAPABILITY_PAUSE, CAPABILITY_SEEK, PlayerCallbacks, STATE_ERROR, STATE_OPENING, STATE_PAUSED,
    STATE_PLAYING, STATE_STOPPED, STOPPING_EOS, STOPPING_ERROR,
};
use super::worker::{Message, Refresh};
use crate::engine::backend::{BackendEvent, EventSender};
use crate::engine::repeats::Repeats;
use crate::engine::state::PlaybackState;
use crate::engine::values::Generation;

/// A full buffer, in the percent the player takes.
const BUFFER_FULL: f32 = 100.0;
/// Why the media is stopping, as [`Shared::ending`] keeps it; the higher one wins.
const ENDING_BY_COMMAND: u8 = 0;
const ENDING_AT_ITS_END: u8 = 1;
const ENDING_ON_ERROR: u8 = 2;

/// What the callbacks need, shared with the worker. libVLC holds a raw pointer to it, so it
/// must outlive every callback: the worker drops it only after releasing the media player.
pub struct Shared {
    /// Events for the player.
    pub events: EventSender,
    /// Messages for the worker.
    pub worker: mpsc::Sender<Message>,
    /// The generation of the open libVLC is playing. Set by the worker once the media before
    /// has stopped, so that media's last events keep its generation.
    pub generation: Mutex<Generation>,
    /// Whether this open has reached `Playing` or `Paused`.
    pub started: AtomicBool,
    /// Whether the player counts as paused, to return there after buffering, and what a seek
    /// does to it then.
    pub pause: Pause,
    /// Whether a seek waits for libVLC's next position report to complete.
    pub seeking: AtomicBool,
    /// Whether a request to read the tracks again is already queued for the worker.
    pub tracks_asked: AtomicBool,
    /// Whether the media is between its start and the beginning of its stop: its tracks are
    /// worth reading. libVLC takes them away one by one as it stops.
    live: AtomicBool,
    /// Whether the worker is reopening the media where it was (after a lost device): its
    /// stopping and opening are hidden until it plays again.
    pub reopening: AtomicBool,
    /// The last position libVLC reported, in microseconds.
    pub position: AtomicI64,
    /// Why the media is stopping: one of the `ENDING_` values.
    ending: AtomicU8,
    /// Whether the player has stopped since [`Self::expect_stop`], and its wake-up.
    stopped: (Mutex<bool>, Condvar),
    /// Fine Windows timers, held while the media plays.
    pub fine_timers: FineTimers,
    /// Which pictures are worth showing while paused; the video output asks it.
    pub repeats: Arc<Repeats>,
}

impl Shared {
    /// The callbacks' state for a new player, reporting through `events` and `worker`.
    pub fn new(events: EventSender, worker: mpsc::Sender<Message>) -> Self {
        Self {
            events,
            worker,
            generation: Mutex::new(Generation::default()),
            started: AtomicBool::new(false),
            pause: Pause::default(),
            seeking: AtomicBool::new(false),
            tracks_asked: AtomicBool::new(false),
            live: AtomicBool::new(false),
            reopening: AtomicBool::new(false),
            position: AtomicI64::new(0),
            ending: AtomicU8::new(ENDING_BY_COMMAND),
            stopped: (Mutex::new(true), Condvar::new()),
            fine_timers: FineTimers::default(),
            repeats: Arc::default(),
        }
    }

    /// The generation events are tagged with now.
    pub fn generation(&self) -> Generation {
        *self.generation.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Sends `event` to the player, tagged with the current generation.
    pub fn send(&self, event: BackendEvent) {
        self.events.send(self.generation(), event);
    }

    /// Forgets what the callbacks learned about the media before; the worker calls it once
    /// that media has stopped.
    pub fn forget_media(&self) {
        for flag in [&self.started, &self.seeking, &self.tracks_asked] {
            flag.store(false, Ordering::Relaxed);
        }
        self.pause.forget();
        self.position.store(0, Ordering::Relaxed);
        self.ending.store(ENDING_BY_COMMAND, Ordering::Relaxed);
    }

    /// The worker is about to start the media: from now until libVLC reports it stopped, it
    /// is not stopped. Call it before `play`, which may report before it returns.
    pub fn starting(&self) {
        *self.stopped.0.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.live.store(true, Ordering::Relaxed);
    }

    /// The start [`Self::starting`] announced failed: nothing plays, and no stop will come.
    pub fn nothing_started(&self) {
        self.live.store(false, Ordering::Relaxed);
        self.mark_stopped();
    }

    /// Whether the media plays and isn't stopping yet.
    pub fn is_live(&self) -> bool {
        self.live.load(Ordering::Relaxed)
    }

    /// The worker is about to have the player play on. A `Playing` kept back during a seek
    /// is passed on now.
    pub fn playing_on(&self) {
        if self.pause.playing_on() {
            self.state(PlaybackState::Playing);
        }
    }

    fn mark_stopped(&self) {
        *self.stopped.0.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.stopped.1.notify_all();
    }

    /// Waits until libVLC reports the player stopped, `limit` at most. `false` when it didn't.
    pub fn wait_stopped(&self, limit: Duration) -> bool {
        let (stopped, wake) = &self.stopped;
        let guard = stopped.lock().unwrap_or_else(PoisonError::into_inner);
        let (guard, _) = wake
            .wait_timeout_while(guard, limit, |stopped| !*stopped)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }

    fn state(&self, state: PlaybackState) {
        self.send(BackendEvent::State(state));
    }

    fn ask_worker(&self, message: Message) {
        // An error means the worker exited during shutdown; nothing is left to do.
        let _ = self.worker.send(message);
    }

    /// libVLC moved to the `libvlc_state_t` `state`.
    fn state_changed(&self, state: c_int) {
        self.repeats.set_paused(state == STATE_PAUSED, Instant::now());
        match state {
            STATE_OPENING if self.reopening.load(Ordering::Relaxed) => {}
            STATE_OPENING => self.state(PlaybackState::Opening),
            STATE_PLAYING => self.playing(),
            STATE_PAUSED => self.paused(),
            STATE_STOPPED => self.stopped(),
            // The stop that follows reports it, once.
            STATE_ERROR => _ = self.ending.fetch_max(ENDING_ON_ERROR, Ordering::Relaxed),
            _ => {}
        }
    }

    fn playing(&self) {
        if !self.pause.playing() {
            return;
        }
        self.reopening.store(false, Ordering::Relaxed);
        // Not for a report that comes after the media began to stop.
        if self.is_live() {
            self.fine_timers.hold();
        }
        let first = !self.started.swap(true, Ordering::Relaxed);
        self.state(PlaybackState::Playing);
        if first {
            self.ask_worker(Message::Refresh(Refresh::Everything));
        }
    }

    /// Paused, which media opened with `start-paused` is before it ever plays: that counts as
    /// started too, so its tracks are read.
    fn paused(&self) {
        self.pause.paused();
        self.reopening.store(false, Ordering::Relaxed);
        // A picture that stays has no deadline to meet.
        self.fine_timers.release();
        let first = !self.started.swap(true, Ordering::Relaxed);
        self.state(PlaybackState::Paused);
        if first {
            self.ask_worker(Message::Refresh(Refresh::Everything));
        }
    }

    /// Stopped: by a command, at the media's end, or on an error, which the worker names.
    fn stopped(&self) {
        // Not for the late stop of the media before, once the next one is starting.
        if !self.is_live() {
            self.fine_timers.release();
        }
        match self.ending.swap(ENDING_BY_COMMAND, Ordering::Relaxed) {
            ENDING_ON_ERROR => self.ask_worker(Message::Failed(self.generation())),
            ENDING_AT_ITS_END => self.ask_worker(Message::Ended(self.generation())),
            _ if self.reopening.load(Ordering::Relaxed) => {}
            _ => {
                self.state(PlaybackState::Stopped);
                self.ask_worker(Message::Stopped);
            }
        }
        self.mark_stopped();
    }

    /// The media is stopping for the `libvlc_stopping_reason_t` `reason`.
    fn media_stopping(&self, reason: c_int) {
        let ending = match reason {
            STOPPING_ERROR => ENDING_ON_ERROR,
            STOPPING_EOS => ENDING_AT_ITS_END,
            _ => ENDING_BY_COMMAND,
        };
        self.ending.fetch_max(ending, Ordering::Relaxed);
        self.live.store(false, Ordering::Relaxed);
    }

    /// The buffer is `fill` full, 0.0 to 1.0.
    fn buffering(&self, fill: f32) {
        let percent = (fill * BUFFER_FULL).clamp(0.0, BUFFER_FULL);
        self.send(BackendEvent::Buffering(percent));
        if percent < BUFFER_FULL {
            self.pause.buffering();
            self.state(PlaybackState::Buffering);
        } else if self.started.load(Ordering::Relaxed) {
            let paused = self.pause.is_paused();
            self.state(if paused { PlaybackState::Paused } else { PlaybackState::Playing });
        }
    }

    fn capabilities(&self, capabilities: c_int) {
        self.send(BackendEvent::Seekable(capabilities & CAPABILITY_SEEK != 0));
        self.send(BackendEvent::Pausable(capabilities & CAPABILITY_PAUSE != 0));
    }

    fn position(&self, micros: i64) {
        self.pause.moved(Instant::now());
        self.position.store(micros, Ordering::Relaxed);
        self.send(BackendEvent::Position(Duration::from_micros(micros.max(0) as u64)));
        if self.seeking.swap(false, Ordering::Relaxed) {
            self.send(BackendEvent::SeekCompleted);
        }
    }

    /// Asks the worker to read the tracks again, unless it was asked and hasn't yet.
    fn tracks_changed(&self) {
        if self.is_live() && !self.tracks_asked.swap(true, Ordering::Relaxed) {
            self.ask_worker(Message::Refresh(Refresh::Tracks));
        }
    }
}

/// A length libVLC reports in microseconds; 0 and -1 mean unknown.
pub fn micros(value: i64) -> Option<Duration> {
    (value > 0).then(|| Duration::from_micros(value as u64))
}

/// What a callback reports to. Any report may come with a changed picture, so each one has
/// the pictures after it shown, also while paused ([`Repeats`]).
///
/// # Safety
///
/// `opaque` is the pointer given to `libvlc_media_player_new`: a [`Shared`] the worker keeps
/// alive until the player is released.
unsafe fn shared<'a>(opaque: *mut c_void) -> &'a Shared {
    // SAFETY: the caller's promise.
    let shared = unsafe { &*opaque.cast::<Shared>() };
    shared.repeats.changed(Instant::now());
    shared
}

/// SAFETY (every callback below): libVLC passes the opaque pointer the player was created
/// with, which [`shared`] documents.
unsafe extern "C" fn on_state_changed(opaque: *mut c_void, state: c_int) {
    unsafe { shared(opaque) }.state_changed(state);
}

unsafe extern "C" fn on_media_stopping(opaque: *mut c_void, _: *mut Media, reason: c_int) {
    unsafe { shared(opaque) }.media_stopping(reason);
}

unsafe extern "C" fn on_buffering_changed(opaque: *mut c_void, fill: c_float) {
    unsafe { shared(opaque) }.buffering(fill);
}

unsafe extern "C" fn on_capabilities_changed(opaque: *mut c_void, _: c_int, new: c_int) {
    unsafe { shared(opaque) }.capabilities(new);
}

unsafe extern "C" fn on_position_changed(opaque: *mut c_void, time: i64, _: c_double) {
    unsafe { shared(opaque) }.position(time);
}

unsafe extern "C" fn on_length_changed(opaque: *mut c_void, length: i64) {
    unsafe { shared(opaque) }.send(BackendEvent::Duration(micros(length)));
}

unsafe extern "C" fn on_track_list_changed(
    opaque: *mut c_void,
    _: c_int,
    _: c_int,
    _: *const c_char,
) {
    unsafe { shared(opaque) }.tracks_changed();
}

unsafe extern "C" fn on_track_selection_changed(
    opaque: *mut c_void,
    _: c_int,
    _: *const c_char,
    _: *const c_char,
) {
    unsafe { shared(opaque) }.tracks_changed();
}

unsafe extern "C" fn on_vout_changed(opaque: *mut c_void, _: c_uint) {
    unsafe { shared(opaque) }.tracks_changed();
}

unsafe extern "C" fn on_titles_changed(opaque: *mut c_void) {
    unsafe { shared(opaque) }.ask_worker(Message::Refresh(Refresh::Chapters));
}

unsafe extern "C" fn on_media_described(opaque: *mut c_void, _: *mut Media) {
    unsafe { shared(opaque) }.ask_worker(Message::Refresh(Refresh::Metadata));
}

/// A frame step was carried out or refused; either way the step is over.
unsafe extern "C" fn on_frame_status(opaque: *mut c_void, _: c_int) {
    unsafe { shared(opaque) }.send(BackendEvent::FrameStepped);
}

unsafe extern "C" fn on_cork_changed(opaque: *mut c_void, corked: bool) {
    unsafe { shared(opaque) }.send(BackendEvent::Corked(corked));
}

/// The callbacks every player is created with; its opaque pointer is a [`Shared`].
pub static CALLBACKS: PlayerCallbacks = PlayerCallbacks {
    version: 0,
    on_media_changed: None,
    on_media_stopping: Some(on_media_stopping),
    on_state_changed: Some(on_state_changed),
    on_buffering_changed: Some(on_buffering_changed),
    on_rate_changed: None,
    on_capabilities_changed: Some(on_capabilities_changed),
    on_position_changed: Some(on_position_changed),
    on_length_changed: Some(on_length_changed),
    on_track_list_changed: Some(on_track_list_changed),
    on_track_selection_changed: Some(on_track_selection_changed),
    on_program_list_changed: None,
    on_program_selection_changed: None,
    on_titles_changed: Some(on_titles_changed),
    on_title_selection_changed: None,
    on_chapter_selection_changed: None,
    on_recording_changed: None,
    on_screenshot_taken: None,
    on_media_parsed: Some(on_media_described),
    on_media_meta_changed: Some(on_media_described),
    on_media_subitems_changed: None,
    on_media_attachments_added: None,
    on_next_frame_status: Some(on_frame_status),
    on_prev_frame_status: Some(on_frame_status),
    on_vout_changed: Some(on_vout_changed),
    on_cork_changed: Some(on_cork_changed),
    on_audio_volume_changed: None,
    on_audio_mute_changed: None,
    on_audio_device_changed: None,
};
