//! Windows' timer resolution while video plays.
//!
//! libVLC's video thread sleeps until each picture is due, less the time it expects rendering
//! to take and 4 ms of margin. libVLC asks Windows for 5 ms timers, so the thread can wake up
//! to 5 ms late and finish a picture just after it was due: 2 to 7% of the pictures of a 60 fps
//! video were counted late that way (ADR 0001). With 1 ms timers it wakes in time. Finer timers
//! cost power, so they are asked for only while media plays, as browsers do.

use windows::Win32::Media::{TIMERR_NOERROR, timeBeginPeriod, timeEndPeriod};

/// The timer resolution asked for, in milliseconds.
const PERIOD_MS: u32 = 1;

/// Keeps Windows' timers at [`PERIOD_MS`] for as long as it lives.
pub struct FineTimer(());

impl FineTimer {
    /// Asks for fine timers; `None` (logged) when Windows refuses.
    pub fn start() -> Option<Self> {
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
