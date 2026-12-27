//! Smoke tests against a real libVLC 4 runtime, a graphics adapter and the S1.1 test media.
//! They are ignored by default (CI has none of the three); run them with
//!
//! ```text
//! examples/video_spike/make_test_media.sh
//! cargo test engine::libvlc4 -- --ignored --test-threads 1
//! ```
//!
//! with the runtime in `vendor/libvlc4/windows-x64` or `RVLC_LIBVLC4_DIR` pointing at it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::LibVlc4Backend;
use crate::app::media::Media;
use crate::engine::backend::{self, Backend, BackendEvent, EventReceiver};
use crate::engine::media_info::VideoSize;
use crate::engine::shutdown::{SHUTDOWN_TIMEOUT, Shutdown, shut_down};
use crate::engine::state::{ErrorKind, PlaybackState};
use crate::engine::tracks::TrackKind;
use crate::engine::values::{BackendSeek, Generation, Start};
use crate::engine::video::{SharedPicture, TextureSink};

/// How long any one expected event may take.
const PATIENCE: Duration = Duration::from_secs(10);
const VIDEO: &str = "1080p60-h264.mp4";
/// 1920×1080 as [`Counting::last_size`] packs it.
const FULL_HD: u64 = 1920 << 32 | 0x438;

/// Counts what the backend's output does instead of drawing it.
#[derive(Default)]
struct Counting {
    presented: AtomicU64,
    cleanups: AtomicU64,
    last_size: AtomicU64,
}

impl TextureSink for Counting {
    fn present(&self, picture: SharedPicture) {
        self.presented.fetch_add(1, Ordering::Relaxed);
        let size = u64::from(picture.width) << 32 | u64::from(picture.height);
        self.last_size.store(size, Ordering::Relaxed);
    }

    fn cleanup(&self) {
        self.cleanups.fetch_add(1, Ordering::Relaxed);
    }

    fn is_wanted(&self) -> bool {
        true
    }
}

/// A libVLC 4 backend, the pictures it presented and the events it sent, for one test.
struct Session {
    backend: Box<LibVlc4Backend>,
    receiver: EventReceiver,
    generation: Generation,
    seen: Vec<BackendEvent>,
    sink: Arc<Counting>,
}

impl Session {
    fn open(file: PathBuf) -> Self {
        // SAFETY: these tests are run one at a time (`--test-threads 1`, as the module comment
        // says), so no other thread reads the environment meanwhile.
        assert!(unsafe { super::runtime::prepare_environment() }, "no libVLC 4 runtime");
        let (events, receiver) = backend::channel();
        let sink = Arc::new(Counting::default());
        let backend = Box::new(LibVlc4Backend::new(events, sink.clone()).expect("libVLC 4 starts"));
        let generation = Generation::default();
        let mut session = Self { backend, receiver, generation, seen: Vec::new(), sink };
        session.open_again(file);
        session
    }

    fn open_again(&mut self, file: PathBuf) {
        self.generation = self.generation.next();
        self.seen.clear();
        self.backend.open(&Media::File(file), Start::default(), self.generation);
    }

    /// Waits for the first event of this open matching `wanted`; panics after [`PATIENCE`].
    fn wait_for(&mut self, wanted: impl Fn(&BackendEvent) -> bool) -> BackendEvent {
        let deadline = Instant::now() + PATIENCE;
        while Instant::now() < deadline {
            let Ok(tagged) = self.receiver.try_recv() else {
                thread::sleep(Duration::from_millis(5));
                continue;
            };
            if tagged.generation != self.generation {
                continue;
            }
            self.seen.push(tagged.event.clone());
            if wanted(&tagged.event) {
                return tagged.event;
            }
        }
        panic!("timed out; saw {:#?}", self.seen);
    }

    /// Like [`Self::wait_for`], but an event seen earlier counts too (for media facts, whose
    /// order libVLC doesn't fix).
    fn has_seen(&mut self, wanted: impl Fn(&BackendEvent) -> bool) -> BackendEvent {
        match self.seen.iter().find(|event| wanted(event)) {
            Some(event) => event.clone(),
            None => self.wait_for(wanted),
        }
    }

    fn wait_for_state(&mut self, state: PlaybackState) {
        self.wait_for(|event| *event == BackendEvent::State(state));
    }

    fn finish(self) {
        assert_eq!(shut_down(self.backend, SHUTDOWN_TIMEOUT), Shutdown::Clean);
    }
}

fn media(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/spike-media").join(name)
}

#[test]
#[ignore = "needs a libVLC 4 runtime, a graphics adapter and the S1.1 test media"]
fn a_video_file_plays_into_textures_seeks_pauses_and_stops() {
    let mut session = Session::open(media(VIDEO));
    session.wait_for_state(PlaybackState::Playing);
    let duration = session.has_seen(|event| matches!(event, BackendEvent::Duration(Some(_))));
    assert_eq!(duration, BackendEvent::Duration(Some(Duration::from_secs(70))));
    let size = VideoSize { width: 1920, height: 1080 };
    session.has_seen(|event| *event == BackendEvent::VideoSize(Some(size)));
    let tracks = session
        .has_seen(|event| matches!(event, BackendEvent::Tracks(tracks) if tracks.audio.is_some()));
    let BackendEvent::Tracks(tracks) = tracks else { unreachable!() };
    assert!(tracks.video.is_some(), "{tracks:?}");
    assert_eq!(tracks.all.iter().filter(|track| track.kind == TrackKind::Audio).count(), 1);

    session.backend.seek(BackendSeek::Time(Duration::from_secs(30)));
    session.wait_for(|event| *event == BackendEvent::SeekCompleted);
    let position = session.wait_for(
        |event| matches!(event, BackendEvent::Position(at) if *at >= Duration::from_secs(29)),
    );
    assert!(matches!(position, BackendEvent::Position(at) if at < Duration::from_secs(35)));
    assert!(session.sink.presented.load(Ordering::Relaxed) > 0, "no picture was presented");
    assert_eq!(session.sink.last_size.load(Ordering::Relaxed), FULL_HD);

    session.backend.pause();
    session.wait_for_state(PlaybackState::Paused);
    session.backend.play();
    session.wait_for_state(PlaybackState::Playing);
    session.backend.stop();
    session.wait_for_state(PlaybackState::Stopped);
    // libVLC 4 keeps its output open after a stop; the backend takes the picture away.
    let started = Instant::now();
    while session.sink.cleanups.load(Ordering::Relaxed) == 0 && started.elapsed() < PATIENCE {
        thread::sleep(Duration::from_millis(5));
    }
    assert!(session.sink.cleanups.load(Ordering::Relaxed) > 0, "the last picture stayed up");
    session.finish();
}

#[test]
#[ignore = "needs a libVLC 4 runtime, a graphics adapter and the S1.1 test media"]
fn a_new_open_never_sees_the_stop_of_the_media_before() {
    let mut session = Session::open(media(VIDEO));
    session.wait_for_state(PlaybackState::Playing);
    session.open_again(media(VIDEO));
    session.wait_for_state(PlaybackState::Playing);
    let stopped = BackendEvent::State(PlaybackState::Stopped);
    assert!(!session.seen.contains(&stopped), "{:#?}", session.seen);
    session.finish();
}

#[test]
#[ignore = "needs a libVLC 4 runtime, a graphics adapter and the S1.1 test media"]
fn a_file_plays_to_its_end_and_plays_again() {
    let mut session = Session::open(media(VIDEO));
    session.wait_for_state(PlaybackState::Playing);
    session.backend.seek(BackendSeek::Time(Duration::from_secs(68)));
    session.wait_for_state(PlaybackState::Ended);
    session.backend.play();
    session.wait_for_state(PlaybackState::Playing);
    session.finish();
}

#[test]
#[ignore = "needs a libVLC 4 runtime and a graphics adapter"]
fn a_file_that_is_no_media_fails_to_open() {
    let junk = std::env::temp_dir().join(format!("rvlc-libvlc4-junk-{}.mp4", std::process::id()));
    std::fs::write(&junk, vec![0x5a; 200_000]).unwrap();
    let mut session = Session::open(junk.clone());
    session.wait_for(|event| {
        *event == BackendEvent::State(PlaybackState::Error(ErrorKind::OpenFailed))
    });
    session.finish();
    std::fs::remove_file(junk).unwrap();
}
