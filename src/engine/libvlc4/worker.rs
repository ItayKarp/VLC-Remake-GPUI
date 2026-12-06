//! The backend's worker thread: the only thread that calls libVLC after setup. Commands from
//! the player and follow-up work from the callbacks queue here, so nothing calls libVLC from
//! inside its own callbacks and the UI never waits on a libVLC call.

use std::ffi::CString;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use super::api::{Instance, LibVlc, Media, MediaPlayer};
use super::events::Shared;
use super::keep_awake::KeepAwake;
use super::output::{Notice, Output};
use super::recover::PlayerSettings;
use super::types::MediaStats;
use crate::app::media::Media as Source;
use crate::engine::backend::{BackendEvent, Command};
use crate::engine::libvlc::failure;
use crate::engine::media_options::MediaOptions;
use crate::engine::state::{ErrorKind, PlaybackState};
use crate::engine::values::{Generation, Start};

/// How long a seek may wait for libVLC to report the new position before it counts as done
/// anyway (a paused or broken input may never report).
const SEEK_SETTLE: Duration = Duration::from_millis(300);
/// The longest an open waits for the media before to stop. libVLC stops in the background; a
/// hung network source may take longer, and its last events then reach the new open.
const STOP_LIMIT: Duration = Duration::from_secs(5);

/// Which part of the media's description to read again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    /// Tracks, selection and video size.
    Tracks,
    /// The chapter list.
    Chapters,
    /// The metadata tags.
    Metadata,
    /// All of it, once playback started.
    Everything,
}

/// Work for the worker thread.
#[derive(Debug)]
pub enum Message {
    /// A command from the player.
    Command(Command),
    /// A callback saw something that needs libVLC queries to describe.
    Refresh(Refresh),
    /// The media of this open played to its end.
    Ended(Generation),
    /// The media of this open stopped on an error, which the worker classifies.
    Failed(Generation),
    /// The player stopped on a command.
    Stopped,
    /// The video output needs the worker to act.
    Output(Notice),
    /// Stop, release everything, and exit.
    Shutdown,
}

/// The libVLC handles the worker owns. libVLC objects may be used from any thread; after setup
/// only the worker uses these.
pub struct Handles {
    /// The libVLC instance.
    pub instance: *mut Instance,
    /// The one media player, reused for every open.
    pub player: *mut MediaPlayer,
}

// SAFETY: libVLC handles are thread-safe objects; ownership moves to the worker thread whole.
unsafe impl Send for Handles {}

/// The worker's state.
pub struct Worker {
    pub(super) vlc: Arc<LibVlc>,
    pub(super) handles: Handles,
    pub(super) shared: Arc<Shared>,
    /// Where video goes. Dropped after the player: its callbacks point at it.
    pub(super) output: Arc<Output>,
    /// The media libVLC is playing, holding our reference to it.
    pub(super) media: *mut Media,
    pub(super) source: Option<Source>,
    /// The options each new media opens with.
    pub(super) media_options: MediaOptions,
    /// Whether the open media has shown any track yet: media that ends without one had nothing
    /// to play.
    pub(super) had_tracks: bool,
    /// The speed, volume and mute the media player was told.
    pub(super) settings: PlayerSettings,
    /// Keeps a slow sound output awake while media is loaded.
    pub(super) keep_awake: KeepAwake,
}

impl Worker {
    /// A worker for `handles`, whose player renders into `output` and reports through
    /// `shared`; call [`Self::run`] on its own thread.
    pub fn new(
        vlc: Arc<LibVlc>,
        handles: Handles,
        shared: Arc<Shared>,
        output: Arc<Output>,
        keep_awake: KeepAwake,
    ) -> Self {
        Self {
            vlc,
            handles,
            shared,
            output,
            media: std::ptr::null_mut(),
            source: None,
            media_options: MediaOptions::default(),
            had_tracks: false,
            settings: PlayerSettings::default(),
            keep_awake,
        }
    }

    /// Handles messages until [`Message::Shutdown`], then releases everything. The output
    /// device list is not reported yet: it comes with the audio stage, and an empty list would
    /// read as "no audio device".
    pub fn run(mut self, inbox: &Receiver<Message>) {
        while let Some(message) = self.next_message(inbox) {
            match message {
                Message::Command(command) => {
                    self.execute(command);
                    // What it changed shows in the pictures after it, also while paused.
                    self.shared.repeats.changed(Instant::now());
                }
                Message::Refresh(what) => self.refresh(what),
                Message::Ended(generation) => self.ended(generation),
                Message::Failed(generation) => self.failed(generation),
                Message::Stopped => self.blank_unless_playing(),
                Message::Output(Notice::DeviceLost) => self.recover_device(),
                Message::Output(Notice::SizeDue) => self.output.report_size(),
                Message::Shutdown => break,
            }
        }
        self.release();
    }

    /// The next message; a seek libVLC never confirmed is settled after [`SEEK_SETTLE`]
    /// without one. `None` once every sender is gone.
    fn next_message(&self, inbox: &Receiver<Message>) -> Option<Message> {
        loop {
            if !self.shared.seeking.load(Ordering::Relaxed) {
                return inbox.recv().ok();
            }
            match inbox.recv_timeout(SEEK_SETTLE) {
                Ok(message) => return Some(message),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => self.settle_seek(),
            }
        }
    }

    fn settle_seek(&self) {
        if self.shared.seeking.swap(false, Ordering::Relaxed) {
            self.shared.send(BackendEvent::SeekCompleted);
        }
    }

    /// Replaces the media with `source` and starts playing it (or holds it paused) from where
    /// `start` says, as open `generation`.
    pub(super) fn open(&mut self, source: Source, start: Start, generation: Generation) {
        self.log_counters();
        // First: a slow sound output then wakes while the media before stops
        // (`keep_awake.rs`).
        if self.media_options.audio {
            self.keep_awake.wake();
        }
        // The media before reports its stop under its own generation.
        self.stop_and_wait();
        *self.shared.generation.lock().unwrap_or_else(PoisonError::into_inner) = generation;
        self.shared.forget_media();
        self.had_tracks = false;
        let media = self.new_media(&source);
        self.source = Some(source);
        if !media.is_null() {
            self.add_start_options(media, start);
            self.add_media_options(media);
        }
        self.replace_media(media);
        if media.is_null() {
            tracing::warn!("libvlc4: couldn't create the media: {}", self.vlc.last_error());
            self.shared.send(BackendEvent::State(PlaybackState::Error(ErrorKind::OpenFailed)));
            return;
        }
        self.keep_awake.wait();
        self.start_playing();
        self.start_from(start.at);
        if start.paused {
            // Media that opens paused lets the sound output rest as a pause does.
            self.keep_awake.rest();
        }
    }

    /// Asks libVLC to stop and waits until it has, [`STOP_LIMIT`] at most.
    pub(super) fn stop_and_wait(&mut self) {
        // SAFETY: the player is live for the worker's whole life.
        unsafe { (self.vlc.api.libvlc_media_player_stop_async)(self.handles.player) };
        if !self.shared.wait_stopped(STOP_LIMIT) {
            tracing::warn!("libvlc4: the media before is still stopping");
        }
        self.shared.fine_timers.release();
        self.output.blank();
    }

    /// Takes the last picture off the screen once the player has stopped; libVLC 4 keeps its
    /// video output open. Not when another media started meanwhile: the report is old.
    fn blank_unless_playing(&self) {
        if !self.shared.is_live() {
            self.output.blank();
        }
    }

    /// Gives the player `media` (NULL or live) in place of the current one, which is released.
    fn replace_media(&mut self, media: *mut Media) {
        // SAFETY: the player is live; `media` is NULL or live, and the player takes its own
        // reference.
        unsafe { (self.vlc.api.libvlc_media_player_set_media)(self.handles.player, media) };
        self.release_media();
        self.media = media;
    }

    /// Starts or resumes the player's media.
    pub(super) fn start_playing(&mut self) {
        // Fine timers from before the first picture is due; libVLC's reports keep them in step
        // with the media from here (`fine_timer.rs`).
        self.shared.fine_timers.hold();
        if !self.shared.is_live() {
            self.output.media_starts();
        }
        // Before the call: libVLC may report the start before `play` returns.
        self.shared.starting();
        // SAFETY: the player is live.
        if unsafe { (self.vlc.api.libvlc_media_player_play)(self.handles.player) } != 0 {
            self.shared.nothing_started();
            self.shared.fine_timers.release();
            tracing::warn!("libvlc4: play failed: {}", self.vlc.last_error());
            self.shared.send(BackendEvent::State(PlaybackState::Error(ErrorKind::OpenFailed)));
        }
    }

    fn new_media(&self, source: &Source) -> *mut Media {
        let (text, from_path) = match source {
            Source::File(path) => (path.to_string_lossy().into_owned(), true),
            Source::Url(url) => (url.clone(), false),
            Source::Device(device) => (device.mrl().to_owned(), false),
        };
        let Ok(text) = CString::new(text) else { return std::ptr::null_mut() };
        let api = &self.vlc.api;
        let create =
            if from_path { api.libvlc_media_new_path } else { api.libvlc_media_new_location };
        // SAFETY: `text` is NUL-terminated.
        unsafe { create(text.as_ptr()) }
    }

    fn ended(&self, generation: Generation) {
        self.keep_awake.rest();
        self.blank_unless_playing();
        self.write_counters();
        let state = if self.had_tracks {
            PlaybackState::Ended
        } else {
            PlaybackState::Error(ErrorKind::NoPlayableStreams)
        };
        self.shared.events.send(generation, BackendEvent::State(state));
    }

    fn failed(&self, generation: Generation) {
        self.keep_awake.rest();
        self.blank_unless_playing();
        let started = self.shared.started.load(Ordering::Relaxed);
        let kind = failure::classify(self.source.as_ref(), started);
        tracing::warn!("libvlc4: playback failed ({kind:?}): {}", self.vlc.last_error());
        self.shared.events.send(generation, BackendEvent::State(PlaybackState::Error(kind)));
    }

    /// Logs the counters of media that is still playing, before it is stopped. Media that
    /// ended logged them then.
    pub(super) fn log_counters(&self) {
        if self.shared.is_live() && self.shared.started.load(Ordering::Relaxed) {
            self.write_counters();
        }
    }

    /// Logs libVLC's counters for the open media and how its pictures were paced; the format
    /// corpus check reads this line.
    fn write_counters(&self) {
        if self.media.is_null() {
            return;
        }
        let mut stats = MediaStats::default();
        // SAFETY: the media is live and `stats` is writable. On failure it stays zeroed.
        unsafe { (self.vlc.api.libvlc_media_get_stats)(self.media, &raw mut stats) };
        let pacing = self.output.pacing();
        tracing::info!(
            "libvlc4: shown={} late={} lost={} audio_played={} audio_lost={} presented={} \
             gpu_wait_mean_us={} gpu_wait_max_us={}",
            stats.displayed_pictures,
            stats.late_pictures,
            stats.lost_pictures,
            stats.played_abuffers,
            stats.lost_abuffers,
            pacing.presented,
            pacing.mean_wait_micros,
            pacing.longest_wait_micros
        );
    }

    fn release_media(&mut self) {
        if !self.media.is_null() {
            // SAFETY: we hold one reference to the media, released once here.
            unsafe { (self.vlc.api.libvlc_media_release)(self.media) };
            self.media = std::ptr::null_mut();
        }
    }

    fn release(mut self) {
        self.log_counters();
        let api = &self.vlc.api;
        // SAFETY: the handles are live and released once. Releasing the player waits for its
        // threads, so no callback can run afterwards and `shared` and `output` may be dropped.
        unsafe {
            (api.libvlc_media_player_stop_async)(self.handles.player);
            (api.libvlc_media_player_release)(self.handles.player);
        }
        self.release_media();
        // SAFETY: nothing uses the instance any more.
        unsafe { (self.vlc.api.libvlc_release)(self.handles.instance) };
    }
}
