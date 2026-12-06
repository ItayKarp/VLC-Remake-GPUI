//! Keeps a sound output that is slow to start awake while media is loaded.
//!
//! One second after its sound starts, libVLC holds the picture for as long as the output took
//! to start playing (`docs/libvlc4-migration.md`): 0.27 s for a headset on Bluetooth, at every
//! open. An output that already plays another stream starts a new one at once. So a silent
//! stream of the backend's own ([`super::silent_stream`]) plays on the output libVLC plays to,
//! from before libVLC's sound starts.
//!
//! Only a slow output needs that, and a running stream keeps an output from standby and the
//! computer from going to sleep by itself. So the start of every silent stream is timed, and
//! the stream stays only on an output that took [`SLOW`] or longer to play one, now or
//! earlier: a slow output that played a moment ago starts as fast as any other, so one fast
//! start says nothing. The stream ends [`REST`] after the media paused, stopped or ended.
//!
//! An open or a play waits until an output known to be slow is awake ([`KeepAwake::wait`]; a
//! headset on Bluetooth that had rested for minutes took 0.62 s): a later start, where the
//! picture would have stood still a second into playing. Nothing waits for an output not
//! known to be slow. It is timed all the same, and if it turns out slow the picture stands
//! still that once. The backend times the output when it starts, so that an output that rests
//! then is known before the first open.
//!
//! Timing a stream takes as long as the output takes to start, so a thread of its own does
//! it, and the worker leaves it orders.

use std::collections::HashSet;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

use super::silent_stream::{Output, Outputs, SilentStream};

/// An output that takes this long to play a new stream is slow: libVLC would hold the picture
/// as long, four pictures of 60 a second.
const SLOW: Duration = Duration::from_millis(60);
/// The longest a stream's start is timed, and so the longest an open or a play waits for the
/// output. An output that has played nothing by then is slow.
const PATIENCE: Duration = Duration::from_secs(1);
/// How long the silent stream runs on after the media paused, stopped or ended.
const REST: Duration = Duration::from_secs(30);

/// What the worker asks of the thread.
#[derive(Debug, PartialEq, Eq)]
enum Order {
    /// Sound is about to start: time the output, and have it awake if it is slow.
    Wake,
    /// The output may rest once [`REST`] has passed.
    Rest,
}

/// The silent stream that keeps a slow output awake, by way of the thread that plays it.
pub struct KeepAwake {
    /// `None` when the thread could not start: the output is then left alone.
    orders: Option<Sender<Order>>,
    waking: Arc<Waking>,
}

impl KeepAwake {
    /// Starts the thread, which times the default output at once. A slow output stays awake
    /// for [`REST`] in case an open follows.
    pub fn new() -> Self {
        let (orders, inbox) = mpsc::channel();
        let waking = Arc::new(Waking::default());
        let theirs = Arc::clone(&waking);
        let thread = thread::Builder::new()
            .name("libvlc4-keep-awake".into())
            .spawn(move || run(&inbox, &theirs));
        if let Err(error) = &thread {
            tracing::warn!("libvlc4: no thread to keep the sound output awake: {error}");
        }
        // The thread ends by itself when the orders can no longer come.
        let keeper = Self { orders: thread.ok().map(|_| orders), waking };
        keeper.wake();
        keeper.rest();
        keeper
    }

    /// Sound is about to start: the output is timed, and woken if it is slow.
    /// [`Self::wait`] waits for it.
    pub fn wake(&self) {
        let Some(orders) = &self.orders else { return };
        self.waking.begin();
        if orders.send(Order::Wake).is_err() {
            self.waking.end();
        }
    }

    /// Waits until an output known to be slow is awake, if it was asked to be: [`PATIENCE`]
    /// at most.
    pub fn wait(&self) {
        self.waking.wait(PATIENCE);
    }

    /// The media paused, stopped or ended.
    pub fn rest(&self) {
        if let Some(orders) = &self.orders {
            // An order the thread no longer takes is one nobody needs.
            _ = orders.send(Order::Rest);
        }
    }
}

/// The wake orders the worker still waits for.
#[derive(Default)]
struct Waking {
    left: Mutex<usize>,
    done: Condvar,
}

impl Waking {
    fn begin(&self) {
        *self.lock() += 1;
    }

    fn end(&self) {
        let mut left = self.lock();
        *left = left.saturating_sub(1);
        self.done.notify_all();
    }

    /// Waits until no wake order is left, `limit` at most.
    fn wait(&self, limit: Duration) {
        // Whether it ended in time changes nothing for the caller, who goes on either way.
        drop(self.done.wait_timeout_while(self.lock(), limit, |left| *left > 0));
    }

    fn lock(&self) -> MutexGuard<'_, usize> {
        self.left.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The thread: carries out orders until the backend that gives them is gone.
fn run(orders: &Receiver<Order>, waking: &Waking) {
    // SAFETY: COM is told this thread uses it, and told that it no longer does only when the
    // first call took, after every COM object made in between is gone.
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut keeper = Keeper::new();
    let mut rest = None;
    loop {
        match next(orders, rest) {
            Ok(Order::Wake) => {
                rest = None;
                keeper.wake(waking);
            }
            Ok(Order::Rest) => rest = keeper.held.is_some().then(|| Instant::now() + REST),
            Err(RecvTimeoutError::Timeout) => {
                rest = None;
                keeper.held = None;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    drop(keeper);
    if com {
        // SAFETY: as above.
        unsafe { CoUninitialize() };
    }
}

/// The next order. A timeout when the rest ended before one came; disconnected when none can
/// come any more.
fn next(orders: &Receiver<Order>, rest: Option<Instant>) -> Result<Order, RecvTimeoutError> {
    match rest {
        Some(ends) => orders.recv_timeout(ends.saturating_duration_since(Instant::now())),
        None => orders.recv().map_err(|_| RecvTimeoutError::Disconnected),
    }
}

/// Whether an output whose stream took `took` to play (`None`: it never did) is slow.
fn is_slow(took: Option<Duration>) -> bool {
    took.is_none_or(|took| took >= SLOW)
}

/// What the thread holds.
struct Keeper {
    /// `None` on a machine without an audio service.
    outputs: Option<Outputs>,
    /// The running stream, and the id of its output.
    held: Option<(String, SilentStream)>,
    /// The ids of the outputs found slow since the backend started.
    slow: HashSet<String>,
}

impl Keeper {
    fn new() -> Self {
        let outputs = Outputs::new()
            .inspect_err(|error| tracing::debug!("libvlc4: no sound outputs: {error}"))
            .ok();
        Self { outputs, held: None, slow: HashSet::new() }
    }

    /// Carries out a wake order: times the default output unless the silent stream already
    /// runs on it. The worker is let go before the timing unless the output is known to be
    /// slow.
    fn wake(&mut self, waking: &Waking) {
        let Some(output) = self.at_rest() else {
            waking.end();
            return;
        };
        if self.slow.contains(&output.id) {
            self.time(output);
            waking.end();
        } else {
            waking.end();
            self.time(output);
        }
    }

    /// The default output, unless there is none or the silent stream already runs on it.
    fn at_rest(&mut self) -> Option<Output> {
        let output = self.outputs.as_ref().and_then(|outputs| outputs.default_output().ok());
        let awake = match (&output, &self.held) {
            (Some(output), Some((id, stream))) => *id == output.id && stream.runs(),
            _ => false,
        };
        if awake {
            return None;
        }
        // The stream of an output that is gone, or no longer the default one.
        self.held = None;
        output
    }

    /// Plays a silent stream on `output`, and keeps it if the output is slow to play one,
    /// this time or an earlier one.
    fn time(&mut self, output: Output) {
        let Some((took, stream)) = timed(&output) else { return };
        if is_slow(took) {
            self.found_slow(&output.id, took);
        }
        if self.slow.contains(&output.id) {
            self.held = Some((output.id, stream));
        }
    }

    fn found_slow(&mut self, id: &str, took: Option<Duration>) {
        if self.slow.insert(id.to_owned()) {
            tracing::info!("libvlc4: the sound output took {took:?} to start: kept awake");
        }
    }
}

/// A silent stream started on `output`, and how long the output took to play it (`None`:
/// longer than [`PATIENCE`]). `None` when the output takes no stream.
fn timed(output: &Output) -> Option<(Option<Duration>, SilentStream)> {
    output
        .open()
        .and_then(|stream| Ok((stream.start(PATIENCE)?, stream)))
        .inspect_err(|error| tracing::debug!("libvlc4: couldn't play a silent stream: {error}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_output_is_slow_when_its_stream_takes_long_to_play_or_never_plays() {
        assert!(!is_slow(Some(Duration::from_millis(15))));
        assert!(is_slow(Some(SLOW)));
        assert!(is_slow(Some(Duration::from_millis(270))));
        assert!(is_slow(None));
    }

    #[test]
    fn an_order_comes_before_the_rest_ends_and_the_rest_ends_without_one() {
        let (orders, inbox) = mpsc::channel();
        orders.send(Order::Rest).unwrap();
        let soon = Some(Instant::now() + Duration::from_millis(20));

        assert_eq!(next(&inbox, soon), Ok(Order::Rest));
        assert_eq!(next(&inbox, soon), Err(RecvTimeoutError::Timeout));
    }

    #[test]
    fn no_order_comes_once_the_backend_is_gone() {
        let (orders, inbox) = mpsc::channel::<Order>();
        drop(orders);

        assert_eq!(next(&inbox, None), Err(RecvTimeoutError::Disconnected));
        assert_eq!(next(&inbox, Some(Instant::now())), Err(RecvTimeoutError::Disconnected));
    }

    #[test]
    fn a_wait_ends_when_the_wake_orders_are_carried_out_or_its_limit_is_up() {
        let waking = Arc::new(Waking::default());
        let patient = Duration::from_secs(30);
        // Nothing was asked: nothing to wait for.
        let from = Instant::now();
        waking.wait(patient);
        assert!(from.elapsed() < patient);

        waking.begin();
        let theirs = Arc::clone(&waking);
        let thread = thread::spawn(move || theirs.end());
        waking.wait(patient);
        assert!(from.elapsed() < patient);
        thread.join().unwrap();

        waking.begin();
        waking.wait(Duration::from_millis(10));
        assert_eq!(*waking.lock(), 1);
    }

    #[test]
    fn a_keeper_without_sound_outputs_lets_the_worker_go() {
        let mut keeper = Keeper { outputs: None, held: None, slow: HashSet::new() };
        let waking = Waking::default();
        waking.begin();

        keeper.wake(&waking);

        assert_eq!(*waking.lock(), 0);
    }
}
