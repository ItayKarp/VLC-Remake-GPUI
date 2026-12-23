//! The [`Backend`] of anything that carries its commands out on a worker thread: every call
//! becomes a [`Command`] for the queue. Both libVLC backends are such queues.

use std::path::Path;

use super::{Backend, Command};
use crate::app::media::Media;
use crate::engine::audio::effects::AudioEffects;
use crate::engine::audio::equalizer::Equalization;
use crate::engine::audio::visualizer::VisualEffect;
use crate::engine::audio::{OutputDevice, SpeakerSetup, StereoMode};
use crate::engine::cast::{CastDeviceId, CastSetup};
use crate::engine::colors::Colors;
use crate::engine::hdr::HdrMode;
use crate::engine::media_options::{MediaOptions, Picture, VideoFilters};
use crate::engine::navigation::Navigation;
use crate::engine::stream_out::StreamTarget;
use crate::engine::tracks::{TrackId, TrackKind};
use crate::engine::values::{BackendSeek, Generation, Offset, Rate, Start, StepDirection, Volume};

/// A backend that queues its commands for a worker thread.
pub trait CommandQueue: Send {
    /// Queues `command`; ignored once the worker is gone.
    fn send(&self, command: Command);
    /// Stops the worker and waits until it has released everything. May block.
    fn finish(self: Box<Self>);
}

impl<Q: CommandQueue> Backend for Q {
    fn open(&mut self, media: &Media, start: Start, generation: Generation) {
        self.send(Command::Open { media: media.clone(), start, generation });
    }

    fn play(&mut self) {
        self.send(Command::Play);
    }

    fn pause(&mut self) {
        self.send(Command::Pause);
    }

    fn stop(&mut self) {
        self.send(Command::Stop);
    }

    fn seek(&mut self, to: BackendSeek) {
        self.send(Command::Seek(to));
    }

    fn frame_step(&mut self, direction: StepDirection) {
        self.send(Command::FrameStep(direction));
    }

    fn set_rate(&mut self, rate: Rate) {
        self.send(Command::SetRate(rate));
    }

    fn set_volume(&mut self, volume: Volume) {
        self.send(Command::SetVolume(volume));
    }

    fn set_mute(&mut self, muted: bool) {
        self.send(Command::SetMute(muted));
    }

    fn select_track(&mut self, kind: TrackKind, track: Option<TrackId>) {
        self.send(Command::SelectTrack(kind, track));
    }

    fn set_audio_delay(&mut self, delay: Offset) {
        self.send(Command::SetAudioDelay(delay));
    }

    fn set_subtitle_delay(&mut self, delay: Offset) {
        self.send(Command::SetSubtitleDelay(delay));
    }

    fn add_subtitle(&mut self, path: &Path) {
        self.send(Command::AddSubtitle(path.to_path_buf()));
    }

    fn load_subtitle(&mut self, path: &Path) {
        self.send(Command::LoadSubtitle(path.to_path_buf()));
    }

    fn add_audio(&mut self, path: &Path) {
        self.send(Command::AddAudio(path.to_path_buf()));
    }

    fn set_audio_device(&mut self, device: &OutputDevice) {
        self.send(Command::SetAudioDevice(device.clone()));
    }

    fn refresh_audio_devices(&mut self) {
        self.send(Command::RefreshAudioDevices);
    }

    fn set_speaker_setup(&mut self, setup: SpeakerSetup) {
        self.send(Command::SetSpeakerSetup(setup));
    }

    fn set_stereo_mode(&mut self, mode: StereoMode) {
        self.send(Command::SetStereoMode(mode));
    }

    fn play_test_tone(&mut self) {
        self.send(Command::PlayTestTone);
    }

    fn set_visualizer(&mut self, effect: Option<VisualEffect>) {
        self.send(Command::SetVisualizer(effect));
    }

    fn set_media_options(&mut self, options: &MediaOptions) {
        self.send(Command::SetMediaOptions(options.clone()));
    }

    fn set_equalizer(&mut self, equalizer: Option<Equalization>) {
        self.send(Command::SetEqualizer(equalizer));
    }

    fn set_audio_effects(&mut self, effects: AudioEffects) {
        self.send(Command::SetAudioEffects(effects));
    }

    fn set_picture(&mut self, picture: Option<Picture>) {
        self.send(Command::SetPicture(picture));
    }

    fn set_video_filters(&mut self, filters: VideoFilters) {
        self.send(Command::SetVideoFilters(filters));
    }

    fn set_colors(&mut self, colors: Colors) {
        self.send(Command::SetColors(colors));
    }

    fn set_hdr_mode(&mut self, mode: HdrMode) {
        self.send(Command::SetHdrMode(mode));
    }

    fn record(&mut self, folder: Option<&Path>) {
        self.send(Command::Record(folder.map(Path::to_path_buf)));
    }

    fn navigate(&mut self, to: Navigation) {
        self.send(Command::Navigate(to));
    }

    fn set_cast_setup(&mut self, setup: CastSetup) {
        self.send(Command::SetCastSetup(setup));
    }

    fn cast(&mut self, device: Option<CastDeviceId>) {
        self.send(Command::Cast(device));
    }

    fn stream(&mut self, target: Option<StreamTarget>) {
        self.send(Command::Stream(target));
    }

    fn read_statistics(&mut self) {
        self.send(Command::ReadStatistics);
    }

    fn shut_down(self: Box<Self>) {
        self.finish();
    }
}
