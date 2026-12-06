//! Many pictures of one video, fast: a muted libVLC 4 player of its own that stays open on the
//! file and jumps from time to time, for the seek bar's preview strip (S2.3.3).
//!
//! libVLC 4's thumbnail request opens the file again for every picture and decodes on the
//! CPU: half a second and two to three processor cores a picture for a 4K film, and requests
//! run one after another however many are made at once. A player opens the file once, decodes
//! on the GPU and renders small, so a jump costs 0.1 to 0.3 s and hardly any CPU; the decoded
//! frames live in video memory, as the main player's do.
//!
//! The player plays (silently, with no audio decoded) and is jumped with a seek. A picture
//! from before the jump may still arrive just after the seek completes, so the one taken is
//! the second after it. It is read back from its texture ([`Reader`]).
//!
//! - A jump is a precise seek: the frame asked for, after the decoding from the keyframe
//!   before it, on the GPU.
//! - Pictures with [`LATE_SLACK`] to spare (a film's) are jumped to with a fast seek, in half
//!   the time. In the pinned nightly a fast seek lands on a keyframe after the time asked, up
//!   to more than a keyframe distance late (5 s in a file with keyframes 4 s apart), and the
//!   player doesn't say where it landed in time to label the picture; that only does for
//!   pictures far apart.
//!
//! A player can miss a picture: when decoding up to it takes longer than it plays (4K at 60
//! frames a second beside the main player), libVLC drops the frames as late. The caller then
//! gets no picture and makes it another way. A paused player would not drop frames, but in
//! the pinned nightly one with no audio often shows nothing at all after a seek.

use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use anyhow::Result;

use super::LibVlc4Backend;
use super::readback::Reader;
use crate::app::media::Media;
use crate::engine::backend::{self, Backend, BackendEvent, EventReceiver};
use crate::engine::media_options::MediaOptions;
use crate::engine::shutdown::{SHUTDOWN_TIMEOUT, shut_down};
use crate::engine::state::PlaybackState;
use crate::engine::subtitle_style::SubtitleLoading;
use crate::engine::thumbnail::{Frame, GrabSettings};
use crate::engine::values::{BackendSeek, Generation, Start};
use crate::engine::video::{SharedPicture, TextureSink};

/// How long a seek may take to complete before the pictures after it are taken anyway.
const SEEK_TIMEOUT: Duration = Duration::from_secs(2);
/// How long the pictures after opening the file may take.
const OPEN_TIMEOUT: Duration = Duration::from_secs(4);
/// How long the pictures after a completed jump may take.
const JUMP_TIMEOUT: Duration = Duration::from_secs(2);
/// Which picture after a completed jump is taken: the first may be one from before it.
const TAKEN: u64 = 2;
/// From this much slack, jumps are fast seeks: they land up to a keyframe distance and a
/// second late, and keyframes are seldom more than ten seconds apart.
const LATE_SLACK: Duration = Duration::from_secs(10);
/// How often the player's events are looked at while waiting for a seek.
const POLL: Duration = Duration::from_millis(1);
/// How long a wait for pictures goes on before the player's events are looked at again.
const WAIT: Duration = Duration::from_millis(10);

/// A player open on one video, giving pictures of it at any time.
pub struct Scrubber {
    /// `None` only while being dropped.
    backend: Option<Box<LibVlc4Backend>>,
    events: EventReceiver,
    caught: Arc<Caught>,
    reader: Reader,
    media: Media,
    generation: Generation,
    /// Whether nothing plays: before the first picture, and after the end or an error.
    over: bool,
}

impl Scrubber {
    /// A player for the video at `path`, grabbing as `settings` say. The file is opened by
    /// the first picture asked for. The player's libVLC starts on its own thread: one that
    /// can't start gives no pictures.
    pub fn open(path: &Path, settings: GrabSettings) -> Result<Self> {
        let reader = Reader::new()?;
        let (sender, events) = backend::channel();
        let caught = Arc::new(Caught::new(settings.bounds));
        let mut backend = Box::new(LibVlc4Backend::new(sender, caught.clone())?);
        backend.set_mute(true);
        backend.set_media_options(&MediaOptions {
            precise_seeks: settings.slack < LATE_SLACK,
            audio: false,
            subtitles: SubtitleLoading::default(),
            ..MediaOptions::default()
        });
        let media = Media::File(path.to_path_buf());
        let generation = Generation::default();
        let backend = Some(backend);
        Ok(Self { backend, events, caught, reader, media, generation, over: true })
    }

    /// The picture at `at`, if the player shows one in time.
    pub fn picture_at(&mut self, at: Duration) -> Option<Frame> {
        self.note_events();
        let jumped = !self.over;
        let mut picture = if jumped { self.jump(at) } else { self.start(at) };
        if picture.is_none() && jumped && self.over {
            // The player ended under the jump: one that has read to the file's end answers a
            // seek that way. Opened again at the time, it plays from there.
            picture = self.start(at);
        }
        self.reader
            .read(&picture?)
            .inspect_err(|error| tracing::warn!("libvlc4: couldn't read a picture back: {error:#}"))
            .ok()
    }

    /// The newest picture once `count` were caught. `None` when the player ends or fails
    /// first (a file that can't be played says so at once), or after `timeout`.
    fn wait_for(&mut self, count: u64, timeout: Duration) -> Option<SharedPicture> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(picture) = self.caught.after(count, WAIT) {
                return Some(picture);
            }
            self.note_events();
            if self.over || Instant::now() >= deadline {
                return None;
            }
        }
    }

    /// Opens the media playing from `at` and takes the picture there.
    fn start(&mut self, at: Duration) -> Option<SharedPicture> {
        self.generation = self.generation.next();
        self.over = false;
        let (media, generation) = (self.media.clone(), self.generation);
        let before = self.caught.count();
        if let Some(backend) = &mut self.backend {
            backend.open(&media, Start { at, paused: false, stream: None }, generation);
        }
        self.wait_for(before + TAKEN, OPEN_TIMEOUT)
    }

    /// Seeks to `at`, waits for the seek to complete, and takes the picture after it.
    fn jump(&mut self, at: Duration) -> Option<SharedPicture> {
        if let Some(backend) = &mut self.backend {
            backend.seek(BackendSeek::Time(at));
        }
        let deadline = Instant::now() + SEEK_TIMEOUT;
        while Instant::now() < deadline && !self.note_events() && !self.over {
            std::thread::sleep(POLL);
        }
        self.wait_for(self.caught.count() + TAKEN, JUMP_TIMEOUT)
    }

    /// Takes the player's events so far: whether a seek completed among them. An end or an
    /// error marks the player as over, to be started again.
    fn note_events(&mut self) -> bool {
        let mut completed = false;
        while let Ok(tagged) = self.events.try_recv() {
            if tagged.generation != self.generation {
                continue;
            }
            match tagged.event {
                BackendEvent::SeekCompleted => completed = true,
                BackendEvent::State(
                    PlaybackState::Ended | PlaybackState::Stopped | PlaybackState::Error(_),
                ) => self.over = true,
                _ => {}
            }
        }
        completed
    }
}

impl Drop for Scrubber {
    fn drop(&mut self) {
        if let Some(backend) = self.backend.take() {
            shut_down(backend, SHUTDOWN_TIMEOUT);
        }
    }
}

/// The pictures the player presented: how many, and the newest.
struct Caught {
    bounds: (u32, u32),
    state: Mutex<(u64, Option<SharedPicture>)>,
    arrived: Condvar,
}

impl Caught {
    fn new(bounds: (u32, u32)) -> Self {
        Self { bounds, state: Mutex::new((0, None)), arrived: Condvar::new() }
    }

    fn state(&self) -> MutexGuard<'_, (u64, Option<SharedPicture>)> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How many pictures were presented so far.
    fn count(&self) -> u64 {
        self.state().0
    }

    /// The newest picture once at least `count` were presented; `None` after `timeout`.
    fn after(&self, count: u64, timeout: Duration) -> Option<SharedPicture> {
        let (state, _) = self
            .arrived
            .wait_timeout_while(self.state(), timeout, |(presented, _)| *presented < count)
            .unwrap_or_else(PoisonError::into_inner);
        if state.0 < count { None } else { state.1.clone() }
    }
}

impl TextureSink for Caught {
    fn present(&self, picture: SharedPicture) {
        // The pictures are wanted small: later ones are rendered at that size.
        picture.source.shown_at(self.bounds.0, self.bounds.1);
        let mut state = self.state();
        *state = (state.0 + 1, Some(picture));
        self.arrived.notify_all();
    }

    fn cleanup(&self) {
        self.state().1 = None;
    }

    fn is_wanted(&self) -> bool {
        true
    }
}
