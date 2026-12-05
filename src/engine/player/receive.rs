//! How the [`Player`] handles backend events: dropping stale ones, moving the state machine and
//! sending the next coalesced command.

use std::time::{Duration, Instant};

use gpui::Context;

use super::{Intent, Player, PlayerEvent};
use crate::engine::backend::{BackendEvent, Tagged};
use crate::engine::hdr::HdrStatus;
use crate::engine::media_info::{Chapter, VideoSize};
use crate::engine::state::PlaybackState;

impl Player {
    /// Handles one event from the backend. Events about an earlier open's media are dropped.
    ///
    /// What observes the player (every window that draws it) is told, unless the event was a
    /// report that changed nothing to show: a backend repeats what is known, and reports
    /// positions more often than they are shown (S1.2.3).
    pub(super) fn receive(&mut self, tagged: Tagged, cx: &mut Context<Self>) {
        if tagged.generation != self.generation && tagged.event.is_about_media() {
            tracing::trace!("engine: dropped a stale {:?}", tagged.event);
            return;
        }
        let mut changed = true;
        match tagged.event {
            BackendEvent::State(next) => self.transition(next, cx),
            BackendEvent::Buffering(percent) => {
                self.info.buffer_fill = percent;
                cx.emit(PlayerEvent::Buffering(percent));
            }
            BackendEvent::Position(time) => changed = self.position_reported(time, cx),
            BackendEvent::Duration(duration) => changed = self.duration_reported(duration, cx),
            BackendEvent::Seekable(seekable) => changed = self.seekable_reported(seekable, cx),
            BackendEvent::Pausable(pausable) => changed = self.pausable_reported(pausable, cx),
            BackendEvent::Tracks(tracks) => self.tracks_reported(tracks, cx),
            BackendEvent::VideoSize(size) => changed = self.video_size_reported(size, cx),
            BackendEvent::Hdr(status) => changed = self.hdr_reported(status, cx),
            BackendEvent::Chapters(chapters) => self.chapters_reported(chapters, cx),
            BackendEvent::Metadata(metadata) => {
                self.info.metadata = metadata;
                cx.emit(PlayerEvent::MetadataChanged);
            }
            BackendEvent::SeekCompleted => self.send_next_seek(),
            BackendEvent::FrameStepped => self.step_done(cx),
            BackendEvent::AudioDevices(devices) => self.devices_reported(devices, cx),
            BackendEvent::Corked(corked) => self.corked(corked, cx),
            BackendEvent::Recording(recording) => self.recording_reported(recording, cx),
            BackendEvent::Programs(programs) => self.programs_reported(programs, cx),
            BackendEvent::Titles(titles) => self.titles_reported(titles, cx),
            BackendEvent::CastDevices(devices) => self.cast_devices_reported(devices, cx),
            BackendEvent::CastLost(device) => self.cast_lost(device, cx),
            BackendEvent::StreamFailed => self.stream_failed(cx),
            BackendEvent::Statistics(statistics) => self.info.statistics = Some(statistics),
        }
        if changed {
            cx.notify();
        }
    }

    /// Keeps whether the media can pause, and says when that changed. Returns whether it did.
    fn pausable_reported(&mut self, pausable: bool, cx: &mut Context<Self>) -> bool {
        let changed = self.info.pausable.replace(pausable) != Some(pausable);
        if changed {
            cx.emit(PlayerEvent::PausableChanged(pausable));
        }
        changed
    }

    /// Keeps the video's size, and says when it changed. Returns whether it did.
    fn video_size_reported(&mut self, size: Option<VideoSize>, cx: &mut Context<Self>) -> bool {
        let changed = std::mem::replace(&mut self.info.video_size, size) != size;
        if changed {
            cx.emit(PlayerEvent::VideoSizeChanged(size));
        }
        changed
    }

    /// Keeps the chapters the backend reported, and says so.
    fn chapters_reported(&mut self, chapters: Vec<Chapter>, cx: &mut Context<Self>) {
        self.info.chapters = chapters;
        cx.emit(PlayerEvent::ChaptersChanged);
    }

    /// Keeps what the backend found about the video's colors, and says when it changed. Returns
    /// whether it did.
    fn hdr_reported(&mut self, status: HdrStatus, cx: &mut Context<Self>) -> bool {
        let changed = std::mem::replace(&mut self.info.hdr, status) != status;
        if changed {
            cx.emit(PlayerEvent::HdrChanged(status));
        }
        changed
    }

    /// Moves the state machine to `next`, if the graph allows it; repeats and disallowed
    /// transitions are ignored.
    pub(super) fn transition(&mut self, next: PlaybackState, cx: &mut Context<Self>) {
        if next == self.state || !self.state.can_become(next) {
            tracing::debug!("engine: ignored {:?} -> {next:?}", self.state);
            return;
        }
        self.state = next;
        crate::perf::phase(match next {
            PlaybackState::Playing => crate::perf::Phase::Playing,
            PlaybackState::Paused => crate::perf::Phase::Paused,
            _ => crate::perf::Phase::Other,
        });
        if next == PlaybackState::Playing {
            self.audio.sounding_since = Some(Instant::now());
        }
        if let Some(clock) = &mut self.recording {
            clock.follow(next == PlaybackState::Playing, Instant::now());
        }
        cx.emit(PlayerEvent::StateChanged(next));
        match next {
            PlaybackState::Playing if self.intent == Intent::Pause => {
                self.with_backend(|backend| backend.pause());
            }
            PlaybackState::Paused if self.intent == Intent::Play => {
                self.with_backend(|backend| backend.play());
            }
            PlaybackState::Ended => {
                self.cancel_queues();
                cx.emit(PlayerEvent::EndReached);
            }
            PlaybackState::Stopped => self.cancel_queues(),
            PlaybackState::Error(kind) => {
                self.cancel_queues();
                cx.emit(PlayerEvent::Error(kind));
            }
            _ => {}
        }
        cx.notify();
    }

    /// Takes a reported position. Returns whether one is due to show: not while a seek is on
    /// its way, and not sooner than the UI is updated.
    fn position_reported(&mut self, time: Duration, cx: &mut Context<Self>) -> bool {
        // Until a seek lands, the backend still reports the old position.
        if self.seeks.is_busy() {
            return false;
        }
        let shown = self.position.report(time, Instant::now());
        if let Some(shown) = shown {
            cx.emit(PlayerEvent::PositionChanged(shown));
        }
        self.wrap_ab_loop(time, cx);
        shown.is_some()
    }

    /// Takes the media's reported length. Returns whether it changed.
    fn duration_reported(&mut self, duration: Option<Duration>, cx: &mut Context<Self>) -> bool {
        let before = self.position.duration();
        self.position.set_duration(duration);
        let after = self.position.duration();
        if after != before {
            cx.emit(PlayerEvent::DurationChanged(after));
        }
        after != before
    }

    /// Takes whether the media can seek, and sends the seek that waited for it. Returns whether
    /// it changed.
    fn seekable_reported(&mut self, seekable: bool, cx: &mut Context<Self>) -> bool {
        let changed = self.seeks.is_seekable() != Some(seekable);
        if changed {
            cx.emit(PlayerEvent::SeekableChanged(seekable));
        }
        if let Some(seek) = self.seeks.set_seekable(seekable) {
            self.with_backend(|backend| backend.seek(seek));
        }
        changed
    }

    fn send_next_seek(&mut self) {
        if let Some(seek) = self.seeks.completed() {
            self.with_backend(|backend| backend.seek(seek));
        }
    }

    /// A frame step finished: sends the next one, if any.
    fn step_done(&mut self, cx: &mut Context<Self>) {
        if let Some(direction) = self.steps.completed() {
            self.with_backend(|backend| backend.frame_step(direction));
        }
        cx.emit(PlayerEvent::FrameStepped);
    }

    fn cancel_queues(&mut self) {
        self.seeks.cancel();
        self.steps.reset();
    }
}
