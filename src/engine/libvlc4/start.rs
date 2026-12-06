//! Starts what a backend plays with, on its worker thread: the video output, a libVLC instance
//! and a media player on it.
//!
//! The first libVLC instance of a process finds out what every plugin holds. From its plugin
//! cache that takes 20 ms. Without one, libVLC loads all 410 plugin libraries: 0.1 s with the
//! files in memory, 8 s after a restart (measured 2026-12-06). So the thread that makes a
//! backend never waits for libVLC: its commands queue until the worker runs. And as the
//! nightly's ZIP ships no cache, the first instance in a runtime without one has libVLC write
//! it, so only that start is slow.

use std::ffi::{CString, c_char, c_int};
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use anyhow::{Context as _, Result, bail};

use super::api::{Instance, LibVlc, MediaPlayer};
use super::events::{CALLBACKS, Shared};
use super::keep_awake::KeepAwake;
use super::output::Output;
use super::runtime;
use super::worker::{Handles, Message, Worker};
use crate::engine::backend::{BackendEvent, Command, EventSender};
use crate::engine::state::{ErrorKind, PlaybackState};
use crate::engine::video::TextureSink;

/// The arguments every libVLC instance starts with: the file name would otherwise be drawn into
/// the video when it starts, and the app finds subtitle files beside the video itself.
const ARGUMENTS: [&str; 2] = ["--no-video-title-show", "--no-sub-autodetect-file"];
/// Extra libVLC arguments for the instance, separated by spaces: for measuring and debugging
/// this backend (`--verbose=2`) until the settings' options reach it.
const ARGUMENTS_ENV: &str = "RVLC_LIBVLC4_ARGS";
/// Makes libVLC load every plugin and write its plugin cache. It reads no cache then, so it is
/// passed only while the runtime has none.
const WRITE_PLUGIN_CACHE: &str = "--reset-plugins-cache";

/// What a backend's worker thread does: starts libVLC rendering into `video`, then carries out
/// what `inbox` brings until it is shut down. When libVLC or the Direct3D 11 device can't
/// start, every open fails with [`ErrorKind::BackendUnavailable`] instead.
pub fn run(
    vlc: Arc<LibVlc>,
    shared: Arc<Shared>,
    video: Arc<dyn TextureSink>,
    inbox: &Receiver<Message>,
) {
    // Before libVLC starts: the sound output is timed meanwhile, and the first open then
    // knows whether to wait for it (`keep_awake.rs`).
    let keep_awake = KeepAwake::new();
    match start(&vlc, &shared, video) {
        Ok((handles, output)) => {
            Worker::new(vlc, handles, shared, output, keep_awake).run(inbox);
        }
        Err(error) => {
            tracing::error!("libvlc4: the backend can't start: {error:#}");
            refuse_opens(&shared.events, inbox);
        }
    }
}

/// The video output showing through `video`, and a libVLC instance with a media player that
/// renders through it and reports to `shared`.
fn start(
    vlc: &LibVlc,
    shared: &Arc<Shared>,
    video: Arc<dyn TextureSink>,
) -> Result<(Handles, Arc<Output>)> {
    let began = Instant::now();
    let output = Output::new(video, shared.repeats.clone(), {
        let worker = shared.worker.clone();
        // An error means the worker exited during shutdown; nothing is left to do.
        move |notice| _ = worker.send(Message::Output(notice))
    })?;
    let handles = new_handles(vlc, shared, &output)?;
    // The time a slow first open went to: seconds here mean libVLC loaded every plugin.
    tracing::info!("libvlc4: libVLC started in {} ms", began.elapsed().as_millis());
    Ok((handles, output))
}

/// Fails every open `inbox` brings with [`ErrorKind::BackendUnavailable`], so the window can
/// say why nothing plays, until the backend is shut down.
fn refuse_opens(events: &EventSender, inbox: &Receiver<Message>) {
    for message in inbox {
        match message {
            Message::Command(Command::Open { generation, .. }) => {
                let error = PlaybackState::Error(ErrorKind::BackendUnavailable);
                events.send(generation, BackendEvent::State(error));
            }
            Message::Shutdown => return,
            _ => {}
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
pub(super) fn new_player(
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

/// A new libVLC instance started with [`ARGUMENTS`] and those of [`ARGUMENTS_ENV`]. In a
/// runtime without a plugin cache, libVLC is also told to write one.
pub(super) fn new_instance(vlc: &LibVlc) -> Result<*mut Instance> {
    let extra = std::env::var(ARGUMENTS_ENV).unwrap_or_default();
    let cache = runtime::lacks_plugin_cache().then_some(WRITE_PLUGIN_CACHE);
    if cache.is_some() {
        tracing::info!("libvlc4: the runtime has no plugin cache; libVLC writes one");
    }
    let arguments = ARGUMENTS
        .into_iter()
        .chain(cache)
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

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::app::media::Media;
    use crate::engine::backend::{self, Tagged};
    use crate::engine::values::{Generation, Start};

    #[test]
    fn a_backend_that_cannot_start_fails_every_open_until_it_is_shut_down() {
        let (events, mut heard) = backend::channel();
        let (worker, inbox) = mpsc::channel();
        let generation = Generation::default().next();
        let media = Media::Url("https://example.org/film.mkv".to_owned());
        let open = Command::Open { media, start: Start::default(), generation };
        for message in [Command::Play, open, Command::Pause].map(Message::Command) {
            worker.send(message).unwrap();
        }
        worker.send(Message::Shutdown).unwrap();
        // Never read: the shutdown ends the loop first.
        worker.send(Message::Stopped).unwrap();

        refuse_opens(&events, &inbox);

        let event = BackendEvent::State(PlaybackState::Error(ErrorKind::BackendUnavailable));
        assert_eq!(heard.try_recv().ok(), Some(Tagged { generation, event }));
        assert!(heard.try_recv().is_err(), "only the open is answered");
        assert!(matches!(inbox.try_recv(), Ok(Message::Stopped)));
    }
}
