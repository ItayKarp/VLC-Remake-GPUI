//! Carries out the player's commands with libVLC calls, on the worker thread.

use std::ffi::{CString, c_int};
use std::sync::atomic::Ordering;
use std::thread;
use std::time::{Duration, Instant};

use super::api::Media;
use super::audio_session;
use super::pause::Place;
use super::worker::{Refresh, Worker};
use crate::engine::backend::{BackendEvent, Command};
use crate::engine::tracks::{TrackId, TrackKind};
use crate::engine::values::{BackendSeek, Start, StepDirection};

/// libVLC's volume for 100%.
const FULL_VOLUME: f32 = 100.0;
/// The speed of media no speed was set for.
const NORMAL_SPEED: f32 = 1.0;
/// The longest `play`, a seek and a frame step wait for a seek that has the paused player play
/// (`pause.rs`). libVLC pauses again within 0.3 s; a source that takes longer is told anyway.
const SEEK_WAIT: Duration = Duration::from_secs(1);

impl Worker {
    /// Runs one command. Commands whose stage of the migration has not landed (delays, added
    /// files, audio devices and effects, filters: `docs/libvlc4-migration.md`) are accepted and
    /// not carried out.
    pub(super) fn execute(&mut self, command: Command) {
        match command {
            Command::Open { media, start, generation } => self.open(media, start, generation),
            Command::Play => self.play(),
            Command::Pause => self.pause(),
            Command::Stop => self.stop(),
            Command::Seek(to) => self.seek(to),
            Command::FrameStep(direction) => self.step(direction),
            Command::SetRate(rate) => self.settings.rate = Some(rate.get()),
            Command::SetVolume(volume) => {
                self.settings.volume = Some((volume.get() * FULL_VOLUME).round() as c_int);
            }
            Command::SetMute(muted) => self.settings.muted = Some(muted),
            Command::SelectTrack(kind, track) => self.select_track(kind, track),
            Command::SetMediaOptions(options) => self.media_options = options,
            _ => {}
        }
        // The speed, volume and mute are kept, for a media player made later (`recover.rs`).
        self.apply_settings();
    }

    /// Resumes paused media, or starts stopped or ended media again; ignored with nothing open.
    /// Media that still stands where its open or a seek put it is sought there again first,
    /// when its sound may play by itself (`pause.rs`).
    fn play(&mut self) {
        if self.media.is_null() {
            return;
        }
        // A slow sound output that went to rest is awake again before the sound starts
        // (`keep_awake.rs`).
        if self.media_options.audio {
            self.keep_awake.wake();
            self.keep_awake.wait();
        }
        // A resume that reaches libVLC before the pause of a seek has landed leaves the media
        // paused.
        self.shared.pause.wait_for_seek(SEEK_WAIT);
        if let Some(place) = self.shared.pause.stands_at()
            && self.sound_may_play()
        {
            tracing::info!(
                "libvlc4: the sound may play under the pause: seeking before the resume"
            );
            self.seek_to(place);
        }
        self.shared.playing_on();
        self.start_playing();
        // libVLC's `play` resumes only a player that says it is paused. One whose pause is
        // still on its way would stay paused: so it is told outright.
        // SAFETY: the player is live.
        unsafe { (self.vlc.api.libvlc_media_player_set_pause)(self.handles.player, 0) };
    }

    /// Whether the audio output may play by itself under the pause (`pause.rs`): libVLC has
    /// not reported the pause, Windows says a stream runs, or Windows could not be asked.
    fn sound_may_play(&self) -> bool {
        let Some(wait) = self.shared.pause.settles_in(Instant::now()) else {
            return true;
        };
        // A play this soon after the pause waits for the answer to mean something.
        thread::sleep(wait);
        audio_session::runs() != Some(false)
    }

    fn pause(&self) {
        self.keep_awake.rest();
        self.shared.pause.pausing();
        // SAFETY: the player is live.
        unsafe { (self.vlc.api.libvlc_media_player_set_pause)(self.handles.player, 1) };
    }

    /// Asks libVLC to stop; it reports when it has.
    fn stop(&mut self) {
        self.keep_awake.rest();
        self.shared.fine_timers.release();
        // SAFETY: the player is live.
        unsafe { (self.vlc.api.libvlc_media_player_stop_async)(self.handles.player) };
    }

    /// Seeks. Paused media then plays and pauses again, on the first picture of the place
    /// sought: `pause.rs` says why.
    fn seek(&self, to: BackendSeek) {
        // One seek that has the paused player play ends before the next begins.
        self.shared.pause.wait_for_seek(SEEK_WAIT);
        self.shared.seeking.store(true, Ordering::Relaxed);
        let place = Place { at: to, exact: self.media_options.precise_seeks };
        let paused = self.shared.pause.plays_to_seek(place);
        self.seek_to(place);
        if paused {
            self.play_and_pause();
        }
    }

    /// Has the paused player play and pause again. libVLC makes one order of two such orders
    /// in a row, the pause, so an order of another kind goes between them: the speed the
    /// player already has.
    fn play_and_pause(&self) {
        let api = &self.vlc.api;
        let player = self.handles.player;
        let speed = self.settings.rate.unwrap_or(NORMAL_SPEED);
        // SAFETY: the player is live.
        unsafe {
            (api.libvlc_media_player_set_pause)(player, 0);
            _ = (api.libvlc_media_player_set_rate)(player, speed);
            (api.libvlc_media_player_set_pause)(player, 1);
        }
    }

    fn seek_to(&self, place: Place) {
        let api = &self.vlc.api;
        let player = self.handles.player;
        let fast = !place.exact;
        // SAFETY: the player is live.
        unsafe {
            match place.at {
                BackendSeek::Time(time) => {
                    (api.libvlc_media_player_set_time)(player, micros(time), fast);
                }
                BackendSeek::Fraction(fraction) => {
                    (api.libvlc_media_player_set_position)(player, f64::from(fraction), fast);
                }
            }
        }
    }

    /// Shows the next or the previous frame, once a seek no longer has the player play.
    fn step(&self, direction: StepDirection) {
        self.shared.pause.wait_for_seek(SEEK_WAIT);
        let frame = self.shared.pause.stands_at().and_then(|_| self.frame_time());
        self.shared.pause.stepped(direction, frame);
        let api = &self.vlc.api;
        // SAFETY: the player is live.
        unsafe {
            match direction {
                StepDirection::Forward => (api.libvlc_media_player_next_frame)(self.handles.player),
                StepDirection::Backward => {
                    (api.libvlc_media_player_previous_frame)(self.handles.player);
                }
            }
        }
    }

    fn select_track(&mut self, kind: TrackKind, track: Option<TrackId>) {
        let api = &self.vlc.api;
        let player = self.handles.player;
        match track {
            // SAFETY: the player is live.
            None => unsafe {
                (api.libvlc_media_player_unselect_track_type)(
                    player,
                    super::query::track_type(kind),
                );
            },
            Some(id) => self.for_each_track(kind, |listed| {
                if listed.id == id.0 {
                    // SAFETY: the player and the listed track are live; libVLC takes its own
                    // reference to the track.
                    unsafe { (api.libvlc_media_player_select_track)(player, listed) };
                }
            }),
        }
        self.refresh(Refresh::Tracks);
    }

    /// Has new media start paused when `start` says so, with libVLC's own `start-paused`.
    /// Where it starts is [`Self::start_from`]'s to say.
    pub(super) fn add_start_options(&self, media: *mut Media, start: Start) {
        if start.paused {
            self.add_option(media, ":start-paused");
        }
    }

    /// Has the media that just started play from `at`: a seek ordered at once, which libVLC
    /// carries out before it has read enough of the file to show or sound any of it. libVLC's
    /// own `start-time` is not used: this nightly counts every later seek from that time
    /// (`ControlSetTime` in its `src/input/input.c`; in media started at 20 s a seek to 10 s
    /// lands at 30 s) and reports the media as that much shorter, while its positions still
    /// count from the beginning. The seek lands exactly there, as libVLC's own start does.
    pub(super) fn start_from(&self, at: Duration) {
        let place = Place { at: BackendSeek::Time(at), exact: true };
        // Media that is paused as it opens stands there (`pause.rs`).
        self.shared.pause.opened(place);
        if at.is_zero() {
            return;
        }
        self.seek_to(place);
        // libVLC reports a position only once the media plays. Media held paused would count
        // as standing at its beginning: a seek by ten seconds would go to 0:10.
        self.shared.position.store(micros(at), Ordering::Relaxed);
        self.shared.send(BackendEvent::Position(at));
    }

    /// Adds the media options the UI set that this stage carries out: video or audio off.
    pub(super) fn add_media_options(&self, media: *mut Media) {
        if !self.media_options.video {
            self.add_option(media, ":no-video");
        }
        if !self.media_options.audio {
            self.add_option(media, ":no-audio");
        }
    }

    fn add_option(&self, media: *mut Media, option: &str) {
        let Ok(option) = CString::new(option) else { return };
        // SAFETY: the media is live and the option is NUL-terminated.
        unsafe { (self.vlc.api.libvlc_media_add_option)(media, option.as_ptr()) };
    }
}

/// `time` in whole microseconds, as libVLC 4 takes it.
fn micros(time: Duration) -> i64 {
    i64::try_from(time.as_micros()).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_given_in_microseconds() {
        assert_eq!(micros(Duration::from_millis(1500)), 1_500_000);
        assert_eq!(micros(Duration::MAX), i64::MAX);
    }
}
