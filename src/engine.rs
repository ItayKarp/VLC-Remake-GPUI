//! The playback engine (S1.2): a [`Player`](player::Player) GPUI entity that owns a playback
//! [`Backend`](backend::Backend) and runs the playback state machine.
//!
//! - [`state`]: the states and the transitions allowed between them.
//! - [`backend`]: the interface a backend implements, and the channel its events reach the
//!   foreground thread through.
//! - [`player`]: commands in, [`PlayerEvent`](player::PlayerEvent)s out; stale events from a
//!   cancelled open are dropped, seeks and frame steps are coalesced, and positions are
//!   throttled for the UI.
//! - [`libvlc`]: the real backend; [`default_backend`] falls back to one that reports
//!   [`ErrorKind::BackendUnavailable`](state::ErrorKind::BackendUnavailable) when libVLC is
//!   missing.
//! - `libvlc4`: the libVLC 4 backend on Windows, used instead when its runtime is found at
//!   startup ([`prepare_environment`]); it draws video on the GPU.
//! - [`mock`]: a backend without media, for tests and for building UI without libVLC.
//! - [`tracks`]: the audio, video and subtitle tracks, their names, cycling them and picking
//!   them by the preferred [`language`]s (S1.6).
//! - [`audio`]: output devices, speaker setup and hot-plug routing (S1.5).
//! - [`video`]: the sink interface decoded pictures are delivered through (S1.4).
//! - [`preview`]: seek-bar preview pictures, made ahead of time into a cached strip (S2.3.3).
//! - [`lengths`]: how long queued media is, read without playing it (S3.2.2).
//! - [`media_options`]: how new media opens: stream quality, disc menu language and seek
//!   precision (S5.7).
//! - [`tags`]: a file's tags, tracks and cover, read without playing it (S4.3.1).
//! - [`subtitle_sync`]: a subtitle track's delay, speed and duration factor (S6.3).
//! - [`transform`]: flipping and rotating the picture (S7.2).
//! - [`colors`]: the color filters (S7.4).
//! - [`thumbnail`]: one picture of a video at a chosen time, for library thumbnails (S4.4.1).
//! - [`waveform`]: a file's loudness along its length, for the waveform seek bar (S7.8.2).
//! - [`recording`]: what becomes of recording the media playing (S8.6).
//! - [`navigation`]: a stream's programs, a disc's titles and its menus (S8.9).
//! - [`discs`]: an audio CD's tracks, read without playing it (S8.9.1).
//! - [`convert`]: converting media to another format, on threads of their own (S8.10).
//! - [`cast`]: the cast devices found on the network, and casting to one (S8.11).
//! - [`stream_out`]: streaming the media playing to the network (S8.12).
//! - [`statistics`]: what the backend counted about the media playing, and [`ab_loop`] the
//!   A-B loop (S8.13).

pub mod ab_loop;
pub mod audio;
pub mod backend;
pub mod cast;
mod coalesce;
pub mod colors;
pub mod convert;
pub mod cues;
pub mod discs;
pub mod display_text;
pub mod hdr;
pub mod language;
pub mod lengths;
pub mod libvlc;
#[cfg(target_os = "windows")]
pub mod libvlc4;
pub mod media_info;
pub mod media_options;
pub mod mock;
pub mod navigation;
pub mod player;
mod position;
mod preflight;
pub mod preview;
pub mod recording;
mod repeats;
pub mod shutdown;
pub mod sidecar;
pub mod state;
pub mod statistics;
pub mod stream_out;
pub mod subtitle_style;
pub mod subtitle_sync;
pub mod subtitle_text;
pub mod system_options;
pub mod tags;
#[cfg(test)]
mod tests;
pub mod thumbnail;
pub mod tracks;
pub mod transform;
mod unavailable;
pub mod values;
pub mod video;
pub mod waveform;

use audio::AudioConfig;
use backend::{Backend, EventSender};
use subtitle_style::SubtitleStyle;
use video::Sinks;

/// Decides which libVLC this process plays through and points it at its plugins: libVLC 4
/// where its runtime is found and loads (Windows), else libVLC 3.
///
/// # Safety
///
/// No other thread may read or write the environment during the call: call it at the start of
/// `main`, before any thread starts.
pub unsafe fn prepare_environment() {
    // SAFETY: the caller's promise, passed on.
    #[cfg(target_os = "windows")]
    if unsafe { libvlc4::runtime::prepare_environment() } {
        return;
    }
    // SAFETY: as above.
    unsafe { libvlc::runtime::prepare_environment() };
}

/// The version string of the libVLC this process plays through (`3.0.23 Vetinari`), loading
/// libVLC 3 if nothing has yet, or `None` when none can be loaded.
pub fn libvlc_version() -> Option<String> {
    #[cfg(target_os = "windows")]
    if let Some(version) = libvlc4::version() {
        return Some(version);
    }
    libvlc::version()
}

/// The libVLC version string if a libVLC is already loaded; never loads one (crash reports).
pub fn loaded_libvlc_version() -> Option<String> {
    #[cfg(target_os = "windows")]
    if let Some(version) = libvlc4::version() {
        return Some(version);
    }
    libvlc::loaded_version()
}

/// The backend to play with, sending video to `video` and set up with `audio` and the
/// `subtitles` style: libVLC, or, when it can't be loaded, one that fails every open with a clear
/// error. Pass it to [`Player::new`](player::Player::new).
pub fn default_backend(
    video: Sinks,
    audio: AudioConfig,
    subtitles: SubtitleStyle,
) -> impl FnOnce(EventSender) -> Box<dyn Backend> {
    move |events| new_backend(events, video, audio, &subtitles)
}

fn new_backend(
    events: EventSender,
    video: Sinks,
    audio: AudioConfig,
    subtitles: &SubtitleStyle,
) -> Box<dyn Backend> {
    // Window tests run on GPUI's test scheduler, which aborts the test process when another
    // thread, such as a libVLC worker, wakes one of its tasks. Tests that play install the
    // mock backend, and libVLC's own tests make their backends themselves.
    if cfg!(test) {
        return Box::new(unavailable::UnavailableBackend::new(events));
    }
    #[cfg(target_os = "windows")]
    {
        libvlc4::runtime::log_choice();
        if libvlc4::is_chosen() {
            let backend = libvlc4::LibVlc4Backend::new(events.clone(), video.textures);
            return unless_unavailable(backend, events);
        }
    }
    let backend =
        libvlc::LibVlcBackend::new(events.clone(), Some(video.pictures), audio, subtitles);
    unless_unavailable(backend, events)
}

/// `backend`, or, when it couldn't be made, one that fails every open with a clear error.
fn unless_unavailable<B: Backend + 'static>(
    backend: anyhow::Result<B>,
    events: EventSender,
) -> Box<dyn Backend> {
    match backend {
        Ok(backend) => Box::new(backend),
        Err(error) => {
            tracing::error!("engine: libVLC is unavailable: {error:#}");
            Box::new(unavailable::UnavailableBackend::new(events))
        }
    }
}
