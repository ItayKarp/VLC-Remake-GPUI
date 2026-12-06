//! The libVLC 3 backend (S1.2, ADR 0001).
//!
//! - [`api`] loads libVLC at run time and declares the C API; [`runtime`] finds the libraries;
//!   [`instance`] starts an instance with the app's options.
//! - [`LibVlcBackend`] queues commands for a worker thread ([`worker`], [`control`],
//!   [`query`]) that owns every libVLC handle, so the UI never waits on a libVLC call.
//! - [`events`] is the libVLC event callback: it translates and forwards, and never calls libVLC.
//! - [`failure`] names the cause of an error libVLC reports without one.
//! - [`casting`] finds cast devices and plays to one (S8.11).
//! - [`streaming`] streams the media playing to the network (S8.12).
//! - [`statistics`] reads what libVLC counted about the media playing (S8.13.2).
//!
//! - [`audio`] lists output devices and picks one (S1.5).
//! - [`vmem`] hands decoded pictures to a [`VideoSink`] (S1.4.1), and [`prepare`] reads a file's
//!   video geometry before it plays. Without a sink, libVLC's dummy output decodes and discards
//!   pictures, so libVLC never opens a window of its own.

mod advisories;
mod api;
mod audio;
mod audio_effects;
mod casting;
#[cfg(test)]
mod casting_tests;
mod certificates;
mod color_filters;
#[cfg(test)]
mod color_tests;
mod control;
mod core_vars;
#[cfg(test)]
mod corpus_tests;
mod cpu_filters;
mod decoding;
pub mod disc_tracks;
mod enhance;
#[cfg(test)]
mod enhance_tests;
mod equalizer;
mod events;
pub(super) mod failure;
mod frame_sink;
pub mod hardware;
mod hdr;
#[cfg(test)]
mod hdr_tests;
mod hold;
mod instance;
pub mod lengths;
mod media_options;
mod navigation;
#[cfg(test)]
mod navigation_tests;
pub mod options;
mod picture;
mod prepare;
mod query;
mod recording;
#[cfg(test)]
mod recording_tests;
mod reopen;
#[cfg(test)]
mod reopen_tests;
mod repeats;
pub mod runtime;
mod size_watch;
mod statistics;
#[cfg(test)]
mod statistics_tests;
mod stream_colour;
mod streaming;
#[cfg(test)]
mod streaming_tests;
mod subtitle_style;
pub mod system_options;
pub mod tags;
mod test_tone;
#[cfg(test)]
mod tests;
pub mod thumbnail;
mod track_list;
pub mod transcode;
#[cfg(test)]
mod transcode_tests;
mod video_filters;
#[cfg(test)]
mod video_tests;
mod visualizer;
mod vmem;
pub mod waveform;
mod worker;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread::{self, JoinHandle};

use anyhow::{Context as _, Result, anyhow};

use self::api::LibVlc;
// Only the libVLC 4 backend, which exists on Windows only, uses it outside this module.
#[cfg(target_os = "windows")]
pub(super) use self::api::borrowed_string;
use self::events::Shared;
use self::instance::{ARGUMENTS, new_handles, new_instance};
use self::runtime::{PLUGIN_PATH_ENV, Runtime};
use self::vmem::Vmem;
use self::worker::{Message, Worker};
use super::audio::AudioConfig;
use super::backend::{Command, CommandQueue, EventSender};
use super::repeats::Repeats;
use super::subtitle_style::SubtitleStyle;
use super::values::Generation;
use super::video::VideoSink;

/// The libVLC library once something asked for it, or why it couldn't be loaded.
static LIBRARY: OnceLock<Result<Arc<LibVlc>, String>> = OnceLock::new();

/// The libVLC library, loaded once per process. A failure is kept as text so every caller
/// gets the same answer without retrying.
fn library() -> Result<Arc<LibVlc>> {
    LIBRARY.get_or_init(load).clone().map_err(|error| anyhow!(error))
}

/// Loads the libVLC this build runs with, or says why it couldn't.
fn load() -> std::result::Result<Arc<LibVlc>, String> {
    // A process holds one libVLC: the two versions' libraries carry the same names.
    #[cfg(target_os = "windows")]
    if super::libvlc4::is_chosen() {
        return Err("this process plays through libVLC 4".to_owned());
    }
    let runtime = Runtime::located();
    warn_without_plugin_path(runtime);
    let vlc = LibVlc::load(runtime).map_err(|error| format!("{error:#}"))?;
    tracing::info!("libvlc: loaded {} from {:?}", vlc.version(), runtime.lib_dir);
    advisories::warn_if_outdated(&vlc.version());
    Ok(Arc::new(vlc))
}

/// Warns when `runtime` has its own plugins but libVLC hasn't been told where they are.
fn warn_without_plugin_path(runtime: &Runtime) {
    if runtime.plugin_dir.is_some() && std::env::var_os(PLUGIN_PATH_ENV).is_none() {
        tracing::warn!("libvlc: {PLUGIN_PATH_ENV} isn't set; libVLC may find no plugins");
    }
}

/// The libVLC version string (`3.0.23 Vetinari`), loading the library if nothing has yet, or
/// `None` when it can't be loaded.
pub fn version() -> Option<String> {
    library().ok().map(|vlc| vlc.version())
}

/// The libVLC version string if the library is already loaded; never loads it (crash reports).
pub fn loaded_version() -> Option<String> {
    LIBRARY.get()?.as_ref().ok().map(|vlc| vlc.version())
}

/// A [`Backend`] playing through libVLC 3.
pub struct LibVlcBackend {
    worker: mpsc::Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl LibVlcBackend {
    /// Loads libVLC (once per process), creates an instance set up with `audio` and the
    /// `subtitles` style and a media player, and starts the worker thread that will report through `events` and send
    /// pictures to `video` (or discard them, with `None`).
    pub fn new(
        events: EventSender,
        video: Option<Arc<dyn VideoSink>>,
        audio: AudioConfig,
        subtitles: &SubtitleStyle,
    ) -> Result<Self> {
        let vlc = library()?;
        let mut setup = audio::arguments(audio);
        setup.extend(subtitle_style::arguments(subtitles));
        let handles = new_handles(&vlc, video.is_some(), &setup)?;
        let repeats = Arc::<Repeats>::default();
        let video = video.map(|sink| Arc::new(Vmem::new(sink, repeats.clone())));
        if let Some(vmem) = &video {
            vmem::install(&vlc, handles.player, vmem);
        }
        let (sender, inbox) = mpsc::channel();
        let shared = Arc::new(Shared {
            events,
            worker: sender.clone(),
            generation: Mutex::new(Generation::default()),
            started: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            seeking: AtomicBool::new(false),
            switching: AtomicBool::new(false),
            holding: AtomicBool::new(false),
            audible: AtomicBool::new(false),
            repeats,
        });
        let thread = thread::Builder::new()
            .name("libvlc-worker".into())
            .spawn(move || Worker::new(vlc, handles, shared, video).run(&inbox))
            .context("starting the libVLC worker thread")?;
        Ok(Self { worker: sender, thread: Some(thread) })
    }
}

impl CommandQueue for LibVlcBackend {
    fn send(&self, command: Command) {
        // An error means the worker is gone (shut down); commands are then ignored.
        let _ = self.worker.send(Message::Command(command));
    }

    fn finish(mut self: Box<Self>) {
        let _ = self.worker.send(Message::Shutdown);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("libvlc: the worker thread panicked");
        }
    }
}

impl Drop for LibVlcBackend {
    /// Without [`Backend::shut_down`], the worker still releases libVLC, just unwaited for.
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.worker.send(Message::Shutdown);
        }
    }
}
