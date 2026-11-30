//! The libVLC 4 backend, on Windows (ADR 0001, `docs/libvlc4-migration.md`).
//!
//! libVLC 4 decodes on the GPU and renders with Direct3D 11 into textures the window draws,
//! so no picture reaches CPU memory. It is a second backend beside [`super::libvlc`]: a process
//! plays through one or the other, chosen at the start of `main` ([`runtime`]).
//!
//! - [`api`] and [`types`] declare the C API of the pinned nightly; [`runtime`] finds and
//!   loads it.
//! - [`LibVlc4Backend`] queues commands for a worker thread ([`worker`], [`control`],
//!   [`query`]) that owns every libVLC handle.
//! - [`events`] is the table of player callbacks: they translate and forward, and never call
//!   libVLC.
//! - [`output`] is the Direct3D 11 output: its device and textures ([`d3d`], [`ring`]), the
//!   size it renders at ([`render_size`]) and the thread that shows finished pictures
//!   ([`presenter`]).
//! - [`fine_timer`] keeps Windows' timers fine while media plays, so pictures aren't late.
//! - [`thumbnail`] grabs pictures for the library's thumbnails and the seek bar's preview
//!   strip: single ones through libVLC 4's parser ([`parser_types`]), many of one file with a
//!   player of their own ([`scrub`]) whose pictures are read back from the GPU ([`readback`]).

mod api;
mod control;
mod d3d;
mod events;
#[cfg(test)]
mod events_tests;
mod fine_timer;
mod output;
mod parser_types;
mod presenter;
mod query;
mod readback;
mod recover;
mod render_size;
mod ring;
pub mod runtime;
mod scrub;
#[cfg(test)]
mod tests;
pub mod thumbnail;
mod types;
mod worker;

use std::ffi::{CString, c_char, c_int};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use anyhow::{Context as _, Result, bail};

use self::api::{Instance, LibVlc, MediaPlayer};
use self::events::{CALLBACKS, Shared};
use self::output::Output;
use self::worker::{Handles, Message, Worker};
use super::backend::{Command, CommandQueue, EventSender};
use super::video::TextureSink;

/// The arguments every libVLC instance starts with: the file name would otherwise be drawn into
/// the video when it starts, and the app finds subtitle files beside the video itself.
const ARGUMENTS: [&str; 2] = ["--no-video-title-show", "--no-sub-autodetect-file"];
/// Extra libVLC arguments for the instance, separated by spaces: for measuring and debugging
/// this backend (`--verbose=2`) until the settings' options reach it.
const ARGUMENTS_ENV: &str = "RVLC_LIBVLC4_ARGS";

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
    /// Creates a libVLC instance, a media player rendering into textures it hands `video`, and
    /// the worker thread that will report through `events`. Fails when the process doesn't
    /// play through libVLC 4, or without a usable Direct3D 11 device.
    pub fn new(events: EventSender, video: Arc<dyn TextureSink>) -> Result<Self> {
        let vlc = runtime::chosen().context("no libVLC 4 runtime is loaded")?;
        let (sender, inbox) = mpsc::channel();
        let shared = Arc::new(Shared::new(events, sender.clone()));
        let output = Output::new(video, {
            let worker = sender.clone();
            // An error means the worker exited during shutdown; nothing is left to do.
            move |notice| _ = worker.send(Message::Output(notice))
        })?;
        let handles = new_handles(&vlc, &shared, &output)?;
        let thread = thread::Builder::new()
            .name("libvlc4-worker".into())
            .spawn(move || Worker::new(vlc, handles, shared, output).run(&inbox))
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

/// A new libVLC instance and, on it, a media player that reports to `shared` and renders
/// through `output`. Both must outlive the player: the worker keeps them.
fn new_handles(vlc: &LibVlc, shared: &Arc<Shared>, output: &Arc<Output>) -> Result<Handles> {
    let instance = new_instance(vlc)?;
    match new_player(vlc, instance, shared, output) {
        Ok(player) => Ok(Handles { instance, player }),
        Err(error) => {
            // SAFETY: the instance is live and released once.
            unsafe { (vlc.api.libvlc_release)(instance) };
            Err(error)
        }
    }
}

/// A new media player on `instance` that reports to `shared` and renders through `output`.
/// Both must outlive the player.
fn new_player(
    vlc: &LibVlc,
    instance: *mut Instance,
    shared: &Arc<Shared>,
    output: &Arc<Output>,
) -> Result<*mut MediaPlayer> {
    let opaque = Arc::as_ptr(shared).cast_mut().cast();
    // SAFETY: the instance is live; the callback table is static, and `shared` outlives the
    // player.
    let player =
        unsafe { (vlc.api.libvlc_media_player_new)(instance, &raw const CALLBACKS, opaque) };
    if player.is_null() {
        bail!("libvlc_media_player_new: {}", vlc.last_error());
    }
    if let Err(error) = output.attach(vlc, player) {
        // SAFETY: the player is live and released once; nothing plays yet.
        unsafe { (vlc.api.libvlc_media_player_release)(player) };
        return Err(error);
    }
    Ok(player)
}

/// A new libVLC instance started with [`ARGUMENTS`] and those of [`ARGUMENTS_ENV`].
fn new_instance(vlc: &LibVlc) -> Result<*mut Instance> {
    let extra = std::env::var(ARGUMENTS_ENV).unwrap_or_default();
    let arguments = ARGUMENTS
        .into_iter()
        .chain(extra.split_whitespace())
        .map(CString::new)
        .collect::<Result<Vec<_>, _>>()
        .context("an option holds a NUL character")?;
    let pointers: Vec<*const c_char> = arguments.iter().map(|argument| argument.as_ptr()).collect();
    let count = c_int::try_from(pointers.len()).context("too many libVLC arguments")?;
    // SAFETY: `pointers` holds `count` NUL-terminated strings that outlive the call.
    let instance = unsafe { (vlc.api.libvlc_new)(count, pointers.as_ptr()) };
    if instance.is_null() {
        bail!("libvlc_new: {}", vlc.last_error());
    }
    Ok(instance)
}
