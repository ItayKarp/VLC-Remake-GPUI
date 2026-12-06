//! The libVLC 4 backend, on Windows (ADR 0001, `docs/libvlc4-migration.md`).
//!
//! libVLC 4 decodes on the GPU and renders with Direct3D 11 into textures the window draws,
//! so no picture reaches CPU memory. It is a second backend beside [`super::libvlc`]: a process
//! plays through one or the other, chosen at the start of `main` ([`runtime`]).
//!
//! - [`api`] and [`types`] declare the C API of the pinned nightly; [`runtime`] finds and
//!   loads it.
//! - [`LibVlc4Backend`] queues commands for a worker thread ([`worker`], [`control`],
//!   [`query`]) that owns every libVLC handle, and starts libVLC itself ([`start`]).
//! - [`events`] is the table of player callbacks: they translate and forward, and never call
//!   libVLC.
//! - [`output`] is the Direct3D 11 output: its device and textures ([`d3d`], [`ring`]), the
//!   size it renders at ([`render_size`]) and the thread that shows finished pictures
//!   ([`presenter`]).
//! - [`fine_timer`] keeps Windows' timers fine while media plays, so pictures aren't late.
//! - [`keep_awake`] keeps a sound output that is slow to start awake while media is loaded,
//!   with a silent stream of its own ([`silent_stream`]); [`audio_session`] asks Windows
//!   whether libVLC's sound runs.
//! - [`thumbnail`] grabs pictures for the library's thumbnails and the seek bar's preview
//!   strip: single ones through libVLC 4's parser ([`parser_types`]), many of one file with a
//!   player of their own ([`scrub`]) whose pictures are read back from the GPU ([`readback`]).

mod api;
mod audio_session;
mod control;
mod d3d;
mod events;
#[cfg(test)]
mod events_tests;
mod fine_timer;
mod keep_awake;
mod output;
mod parser_types;
mod pause;
mod presenter;
mod query;
mod readback;
mod recover;
mod render_size;
mod ring;
pub mod runtime;
mod scrub;
mod silent_stream;
mod start;
#[cfg(test)]
mod tests;
pub mod thumbnail;
mod types;
mod worker;

use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use anyhow::{Context as _, Result};

use self::events::Shared;
use self::worker::Message;
use super::backend::{Command, CommandQueue, EventSender};
use super::video::TextureSink;

/// The libVLC 4 version string (`4.0.0-dev Otto Chriek`) when the process plays through it.
pub fn version() -> Option<String> {
    runtime::chosen().map(|vlc| vlc.version())
}

/// Whether the process plays through libVLC 4.
pub fn is_chosen() -> bool {
    runtime::chosen().is_some()
}

/// A [`Backend`](super::backend::Backend) playing through libVLC 4.
pub struct LibVlc4Backend {
    worker: mpsc::Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

impl LibVlc4Backend {
    /// A backend that reports through `events` and renders into textures it hands `video`.
    ///
    /// Its worker thread starts libVLC ([`start`]), so the caller never waits for that;
    /// commands queue meanwhile. When libVLC or the Direct3D 11 device can't start, every open
    /// fails with [`ErrorKind::BackendUnavailable`](super::state::ErrorKind::BackendUnavailable).
    /// Fails at once only when the process doesn't play through libVLC 4.
    pub fn new(events: EventSender, video: Arc<dyn TextureSink>) -> Result<Self> {
        let vlc = runtime::chosen().context("no libVLC 4 runtime is loaded")?;
        let (sender, inbox) = mpsc::channel();
        let shared = Arc::new(Shared::new(events, sender.clone()));
        let thread = thread::Builder::new()
            .name("libvlc4-worker".into())
            .spawn(move || start::run(vlc, shared, video, &inbox))
            .context("starting the libVLC 4 worker thread")?;
        Ok(Self { worker: sender, thread: Some(thread) })
    }
}

impl CommandQueue for LibVlc4Backend {
    fn send(&self, command: Command) {
        // An error means the worker is gone (shut down); commands are then ignored.
        let _ = self.worker.send(Message::Command(command));
    }

    fn finish(mut self: Box<Self>) {
        let _ = self.worker.send(Message::Shutdown);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("libvlc4: the worker thread panicked");
        }
    }
}

impl Drop for LibVlc4Backend {
    /// Without `shut_down`, the worker still releases libVLC, just unwaited for.
    fn drop(&mut self) {
        if self.thread.is_some() {
            let _ = self.worker.send(Message::Shutdown);
        }
    }
}
