//! Playing on after the Direct3D device is lost (a driver update or crash, the GPU unplugged).
//!
//! libVLC takes the device when a video output opens, and it keeps its video output open for
//! as long as its media player lives, whatever stops or starts. So a new device needs a new
//! media player: the worker makes one, tells it what the old one was told, and reopens the
//! media where it was, without the player seeing a stop.

use std::ffi::c_int;
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::Result;

use super::worker::Worker;
use crate::engine::backend::BackendEvent;
use crate::engine::state::{ErrorKind, PlaybackState};
use crate::engine::values::Start;

/// What the media player was told that a new one must be told again; `None` leaves libVLC's
/// own default.
#[derive(Clone, Copy, Debug, Default)]
pub struct PlayerSettings {
    /// The playback speed.
    pub rate: Option<f32>,
    /// The volume, in libVLC's percent.
    pub volume: Option<c_int>,
    /// Whether the output is muted.
    pub muted: Option<bool>,
}

impl Worker {
    /// Tells the media player the speed, volume and mute the worker remembers.
    pub(super) fn apply_settings(&self) {
        let api = &self.vlc.api;
        let player = self.handles.player;
        let PlayerSettings { rate, volume, muted } = self.settings;
        // SAFETY (the three calls): the player is live for as long as the worker holds it.
        unsafe {
            if let Some(rate) = rate {
                _ = (api.libvlc_media_player_set_rate)(player, rate);
            }
            if let Some(volume) = volume {
                _ = (api.libvlc_audio_set_volume)(player, volume);
            }
            if let Some(muted) = muted {
                (api.libvlc_audio_set_mute)(player, c_int::from(muted));
            }
        }
    }

    /// The Direct3D device was lost: stops, replaces the media player and the device, and
    /// plays on from where the media was.
    pub(super) fn recover_device(&mut self) {
        tracing::warn!("libvlc4: the Direct3D device was lost; making a new one");
        let at = Duration::from_micros(self.shared.position.load(Ordering::Relaxed).max(0) as u64);
        let resume = self.shared.is_live().then(|| self.source.clone()).flatten();
        let paused = self.shared.paused.load(Ordering::Relaxed);
        self.shared.reopening.store(resume.is_some(), Ordering::Relaxed);
        self.stop_and_wait();
        match (self.replace_player(), resume) {
            (Ok(()), Some(source)) => {
                self.open(source, Start { at, paused, stream: None }, self.shared.generation());
            }
            (Ok(()), None) => {}
            (Err(error), _) => self.give_up_on_device(&error),
        }
    }

    /// Swaps the stopped media player for a new one on a new device. On failure the old player
    /// stays, on the lost device.
    fn replace_player(&mut self) -> Result<()> {
        let player =
            super::start::new_player(&self.vlc, self.handles.instance, &self.shared, &self.output)?;
        let old = std::mem::replace(&mut self.handles.player, player);
        // SAFETY: the old player is live and released once. Releasing it closes its video
        // output, so libVLC lets go of the lost device; the new player has opened none yet.
        unsafe { (self.vlc.api.libvlc_media_player_release)(old) };
        self.output.renew_device()?;
        self.apply_settings();
        Ok(())
    }

    fn give_up_on_device(&self, error: &anyhow::Error) {
        tracing::error!("libvlc4: no new Direct3D device: {error:#}");
        self.shared.reopening.store(false, Ordering::Relaxed);
        self.shared.send(BackendEvent::State(PlaybackState::Error(ErrorKind::OpenFailed)));
    }
}
