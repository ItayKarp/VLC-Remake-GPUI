//! Shows the pictures libVLC finished, once the GPU has drawn them.
//!
//! The window's renderer is another Direct3D device, and nothing orders the two devices' work:
//! a texture handed over as soon as libVLC is done with it can be sampled before the GPU has
//! drawn it. So each picture waits for an event query first. The spike waited on libVLC's
//! video thread, which made pictures late; here a thread of its own waits, and libVLC goes on
//! to the next texture at once.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};

use super::d3d::{Device, Mark};
use crate::engine::video::{SharedPicture, TextureSink};

/// The longest a picture waits for the GPU: a late picture beats none.
const FINISH_LIMIT: Duration = Duration::from_millis(50);
/// How long the thread sleeps between two looks at the GPU.
const POLL: Duration = Duration::from_micros(200);

/// Where finished pictures go, and which video output they must come from to be shown.
pub struct Screen {
    sink: Arc<dyn TextureSink>,
    /// Counts the video outputs closed so far; a picture of a closed output is never shown.
    epoch: Mutex<u64>,
}

impl Screen {
    /// A screen showing through `sink`.
    pub fn new(sink: Arc<dyn TextureSink>) -> Self {
        Self { sink, epoch: Mutex::new(0) }
    }

    /// The open video output's number, to present its pictures with.
    pub fn epoch(&self) -> u64 {
        *self.epoch.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether pictures are shown now (the window is visible).
    pub fn is_wanted(&self) -> bool {
        self.sink.is_wanted()
    }

    /// The video output closed: shows nothing, and drops its pictures still on their way.
    pub fn close(&self) {
        let mut epoch = self.epoch.lock().unwrap_or_else(PoisonError::into_inner);
        *epoch += 1;
        self.sink.cleanup();
    }

    /// Shows `picture`, unless the output numbered `epoch` closed meanwhile.
    fn present(&self, epoch: u64, picture: SharedPicture) {
        let current = self.epoch.lock().unwrap_or_else(PoisonError::into_inner);
        if *current == epoch {
            self.sink.present(picture);
        }
    }
}

/// A picture libVLC finished drawing, which the GPU may not have drawn yet.
pub struct Finished {
    /// The picture to show.
    pub picture: SharedPicture,
    /// The device that drew it.
    pub device: Arc<Device>,
    /// The end of its drawing.
    pub mark: Mark,
    /// The video output it came from; see [`Screen::epoch`].
    pub epoch: u64,
}

/// How the pictures shown so far waited for the GPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pacing {
    /// Pictures handed to the window.
    pub presented: u64,
    /// The mean wait for the GPU, in microseconds.
    pub mean_wait_micros: u64,
    /// The longest wait, in microseconds.
    pub longest_wait_micros: u64,
}

#[derive(Default)]
struct Queue {
    waiting: Mutex<VecDeque<Finished>>,
    wake: Condvar,
    closed: AtomicBool,
    presented: AtomicU64,
    waited_micros: AtomicU64,
    longest_micros: AtomicU64,
}

/// The thread that waits for the GPU and hands pictures to the [`Screen`], in order.
pub struct Presenter {
    queue: Arc<Queue>,
    thread: Option<JoinHandle<()>>,
}

impl Presenter {
    /// Starts the thread, showing on `screen`.
    pub fn start(screen: Arc<Screen>) -> Result<Self> {
        let queue = Arc::new(Queue::default());
        let thread = thread::Builder::new()
            .name("libvlc4-presenter".into())
            .spawn({
                let queue = queue.clone();
                move || queue.run(&screen)
            })
            .context("starting the presenter thread")?;
        Ok(Self { queue, thread: Some(thread) })
    }

    /// Queues `finished` to be shown once the GPU has drawn it.
    pub fn submit(&self, finished: Finished) {
        self.queue.waiting.lock().unwrap_or_else(PoisonError::into_inner).push_back(finished);
        self.queue.wake.notify_one();
    }

    /// How the pictures shown so far waited.
    pub fn pacing(&self) -> Pacing {
        let presented = self.queue.presented.load(Ordering::Relaxed);
        Pacing {
            presented,
            mean_wait_micros: self.queue.waited_micros.load(Ordering::Relaxed) / presented.max(1),
            longest_wait_micros: self.queue.longest_micros.load(Ordering::Relaxed),
        }
    }
}

impl Drop for Presenter {
    fn drop(&mut self) {
        self.queue.closed.store(true, Ordering::Relaxed);
        // Under the lock, so the thread is either before its check or already waiting.
        drop(self.queue.waiting.lock().unwrap_or_else(PoisonError::into_inner));
        self.queue.wake.notify_one();
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            tracing::error!("libvlc4: the presenter thread panicked");
        }
    }
}

impl Queue {
    fn run(&self, screen: &Screen) {
        while let Some(finished) = self.next() {
            let waited = wait_for_gpu(&finished);
            let micros = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
            self.presented.fetch_add(1, Ordering::Relaxed);
            self.waited_micros.fetch_add(micros, Ordering::Relaxed);
            self.longest_micros.fetch_max(micros, Ordering::Relaxed);
            screen.present(finished.epoch, finished.picture);
        }
    }

    /// The next picture, waiting for one; `None` once the presenter is dropped.
    fn next(&self) -> Option<Finished> {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if self.closed.load(Ordering::Relaxed) {
                return None;
            }
            if let Some(finished) = waiting.pop_front() {
                return Some(finished);
            }
            waiting = self.wake.wait(waiting).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Waits until the GPU has drawn `finished`, [`FINISH_LIMIT`] at most. Answers how long.
fn wait_for_gpu(finished: &Finished) -> Duration {
    let started = Instant::now();
    while !finished.device.has_passed(&finished.mark) && started.elapsed() < FINISH_LIMIT {
        thread::sleep(POLL);
    }
    started.elapsed()
}
