//! Carries out the player's commands with libVLC calls, on the worker thread.

use std::ffi::{CString, c_int};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::api::Media;
use super::worker::{Refresh, Worker};
use crate::engine::backend::Command;
use crate::engine::tracks::{TrackId, TrackKind};
use crate::engine::values::{BackendSeek, Start, StepDirection};

/// libVLC's volume for 100%.
const FULL_VOLUME: f32 = 100.0;

impl Worker {
    /// Runs one command. Commands whose stage of the migration has not landed (delays, added
    /// files, audio devices and effects, filters: `docs/libvlc4-migration.md`) are accepted and
    /// not carried out.
    pub(super) fn execute(&mut self, command: Command) {
        let vlc = Arc::clone(&self.vlc);
        let api = &vlc.api;
        let player = self.handles.player;
        // SAFETY (every call below): the player is live for the worker's whole life, and each
        // call matches its libVLC 4 signature.
        unsafe {
            match command {
                Command::Open { media, start, generation } => self.open(media, start, generation),
                Command::Play => self.play(),
                Command::Pause => (api.libvlc_media_player_set_pause)(player, 1),
                Command::Stop => self.stop(),
                Command::Seek(to) => self.seek(to),
                Command::FrameStep(StepDirection::Forward) => {
                    (api.libvlc_media_player_next_frame)(player);
                }
                Command::FrameStep(StepDirection::Backward) => {
                    (api.libvlc_media_player_previous_frame)(player);
                }
                Command::SetRate(rate) => self.settings.rate = Some(rate.get()),
                Command::SetVolume(volume) => {
                    self.settings.volume = Some((volume.get() * FULL_VOLUME).round() as c_int);
                }
                Command::SetMute(muted) => self.settings.muted = Some(muted),
                Command::SelectTrack(kind, track) => self.select_track(kind, track),
                Command::SetMediaOptions(options) => self.media_options = options,
                _ => {}
            }
        }
        // The speed, volume and mute are kept, for a media player made later (`recover.rs`).
        self.apply_settings();
    }

    /// Resumes paused media, or starts stopped or ended media again; ignored with nothing open.
    fn play(&mut self) {
        if !self.media.is_null() {
            self.start_playing();
        }
    }

    /// Asks libVLC to stop; it reports when it has.
    fn stop(&mut self) {
        self.shared.fine_timers.release();
        // SAFETY: the player is live.
        unsafe { (self.vlc.api.libvlc_media_player_stop_async)(self.handles.player) };
    }

    fn seek(&self, to: BackendSeek) {
        self.shared.seeking.store(true, Ordering::Relaxed);
        let api = &self.vlc.api;
        let fast = !self.media_options.precise_seeks;
        // SAFETY: the player is live.
        unsafe {
            match to {
                BackendSeek::Time(time) => {
                    (api.libvlc_media_player_set_time)(self.handles.player, micros(time), fast);
                }
                BackendSeek::Fraction(fraction) => {
                    let position = f64::from(fraction);
                    (api.libvlc_media_player_set_position)(self.handles.player, position, fast);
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

    /// Starts new media where and how `start` says, with libVLC's own `start-time` and
    /// `start-paused`.
    pub(super) fn add_start_options(&self, media: *mut Media, start: Start) {
        if !start.at.is_zero() {
            self.add_option(media, &format!(":start-time={:.3}", start.at.as_secs_f64()));
        }
        if start.paused {
            self.add_option(media, ":start-paused");
        }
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
