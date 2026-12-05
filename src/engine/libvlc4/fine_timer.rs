//! Windows' timer resolution while video plays.
//!
//! libVLC's video thread sleeps until each picture is due, less the time it expects rendering
//! to take and 4 ms of margin. libVLC asks Windows for 5 ms timers, so the thread can wake up
//! to 5 ms late and finish a picture just after it was due: 2 to 7% of the pictures of a 60 fps
//! video were counted late that way (ADR 0001). With 1 ms timers it wakes in time. Finer timers
//! cost power, so they are asked for only while media plays, as browsers do.
//!
//! The worker takes them just before it starts or resumes the media, and lets them go when it
//! stops it. In between they follow what libVLC reports ([`super::events`]): gone when it says
//! the media paused or stopped, back when it says it plays. A pause the media doesn't take (a
//! live stream that can't pause) reports nothing, so its pictures keep their timers.

use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod};

/// The timer resolution asked for, in milliseconds.
const PERIOD_MS: u32 = 1;

/// One player's fine timers, held or not, for its worker and libVLC's callbacks to share.
#[derive(Default)]
pub struct FineTimers(Mutex<Option<FineTimer>>);

impl FineTimers {
    /// Asks Windows for fine timers, unless they are held already.
    pub fn hold(&self) {
        let mut held = self.lock();
        if held.is_none() {
            *held = FineTimer::start();
        }
    }

    /// Lets the fine timers go, if they are held.
    pub fn release(&self) {
        *self.lock() = None;
    }

    /// Whether the fine timers are held.
    #[cfg(test)]
    pub fn are_held(&self) -> bool {
        self.lock().is_some()
    }

    fn lock(&self) -> MutexGuard<'_, Option<FineTimer>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Keeps Windows' timers at [`PERIOD_MS`] for as long as it lives.
struct FineTimer(());

impl FineTimer {
    /// Asks for fine timers; `None` (logged) when Windows refuses.
    fn start() -> Option<Self> {
        // SAFETY: a plain system call; it is matched by `timeEndPeriod` on drop.
        if unsafe { timeBeginPeriod(PERIOD_MS) } != TIMERR_NOERROR {
            tracing::warn!("libvlc4: Windows refused {PERIOD_MS} ms timers");
            return None;
        }
        Some(Self(()))
    }
}

impl Drop for FineTimer {
    fn drop(&mut self) {
        // SAFETY: ends the period `start` began, with the same value.
        unsafe { timeEndPeriod(PERIOD_MS) };
    }
}
