//! Measurements: pictures rendered, late and lost, CPU and memory.

use std::fmt;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use crate::libvlc::MediaStats;
use crate::output::{GpuWait, Source};
use crate::usage::{peak_rss_mb, process_cpu_time};

const BYTES_PER_MB: f64 = 1024.0 * 1024.0;

/// The process's memory right now, in MB.
#[derive(Clone, Copy, Debug, Default)]
pub struct Memory {
    /// Private bytes: what the process has committed for itself.
    pub private_mb: f64,
    /// The working set: what is in RAM.
    pub working_set_mb: f64,
}

impl Memory {
    /// Reads the counters from the OS; zeros if it refuses.
    pub fn now() -> Self {
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>();
        let mut counters = std::mem::MaybeUninit::<PROCESS_MEMORY_COUNTERS_EX>::zeroed();
        let pointer = counters.as_mut_ptr().cast::<PROCESS_MEMORY_COUNTERS>();
        // SAFETY: the pseudo-handle is valid, and `counters` is writable for `size` bytes; the
        // extended struct starts with the basic one.
        let ok = unsafe { GetProcessMemoryInfo(GetCurrentProcess(), pointer, size as u32) };
        if ok == 0 {
            return Self::default();
        }
        // SAFETY: the call succeeded, so the struct is initialized (it was zeroed anyway).
        let counters = unsafe { counters.assume_init() };
        Self {
            private_mb: counters.PrivateUsage as f64 / BYTES_PER_MB,
            working_set_mb: counters.WorkingSetSize as f64 / BYTES_PER_MB,
        }
    }
}

/// The clocks and counters of one measurement.
pub struct Meter {
    started: Instant,
    cpu_at_start: Option<Duration>,
    /// When the last progress line was taken, and the CPU time and pictures then.
    last: (Instant, Option<Duration>, u64),
    most_private_mb: f64,
}

/// One progress line's numbers.
pub struct Progress {
    /// Pictures libVLC finished per second since the last line.
    pub fps: f64,
    /// CPU cores kept busy since the last line.
    pub cores: f64,
    /// Memory now.
    pub memory: Memory,
}

impl Meter {
    /// Starts the clocks.
    pub fn start() -> Self {
        let now = Instant::now();
        let cpu = process_cpu_time();
        Self { started: now, cpu_at_start: cpu, last: (now, cpu, 0), most_private_mb: 0.0 }
    }

    /// The numbers since the last call, given the pictures libVLC has finished so far.
    pub fn progress(&mut self, frames: u64) -> Progress {
        let now = Instant::now();
        let cpu = process_cpu_time();
        let (then, cpu_then, frames_then) = self.last;
        let seconds = (now - then).as_secs_f64().max(f64::EPSILON);
        let memory = Memory::now();
        self.most_private_mb = self.most_private_mb.max(memory.private_mb);
        self.last = (now, cpu, frames);
        Progress {
            fps: frames.saturating_sub(frames_then) as f64 / seconds,
            cores: cores(cpu, cpu_then, seconds),
            memory,
        }
    }

    /// The whole run's numbers.
    pub fn summary(&self, frames: u64, vlc: &MediaStats, output: (Source, GpuWait)) -> Summary {
        let (source, gpu_wait) = output;
        let seconds = self.started.elapsed().as_secs_f64().max(f64::EPSILON);
        Summary {
            seconds,
            fps: frames as f64 / seconds,
            frames,
            vlc: *vlc,
            cores: cores(process_cpu_time(), self.cpu_at_start, seconds),
            most_private_mb: self.most_private_mb,
            peak_working_set_mb: peak_rss_mb().unwrap_or(0.0),
            source,
            gpu_wait,
        }
    }
}

/// CPU cores kept busy between two readings `seconds` apart.
fn cores(now: Option<Duration>, then: Option<Duration>, seconds: f64) -> f64 {
    now.zip(then).map_or(0.0, |(now, then)| now.saturating_sub(then).as_secs_f64() / seconds)
}

/// What a run measured.
pub struct Summary {
    seconds: f64,
    fps: f64,
    /// Pictures libVLC finished in our textures.
    frames: u64,
    vlc: MediaStats,
    cores: f64,
    most_private_mb: f64,
    peak_working_set_mb: f64,
    source: Source,
    gpu_wait: GpuWait,
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { seconds, fps, frames, vlc, cores, source, .. } = self;
        write!(
            f,
            "seconds={seconds:.1} rendered_fps={fps:.1} frames={frames} vlc_displayed={} \
             vlc_late={} vlc_lost={} audio_played={} cpu_cores={cores:.2} private_mb={:.0} \
             peak_working_set_mb={:.0} gpu_wait_ms={:.2} longest_gpu_wait_ms={:.1} source_bits={} \
             source_transfer={} source_primaries={} hdr10_metadata={}",
            vlc.displayed_pictures,
            vlc.late_pictures,
            vlc.lost_pictures,
            vlc.played_abuffers,
            self.most_private_mb,
            self.peak_working_set_mb,
            self.gpu_wait.mean_micros as f64 / 1000.0,
            self.gpu_wait.longest_micros as f64 / 1000.0,
            source.bitdepth,
            source.transfer,
            source.primaries,
            source.hdr10_metadata,
        )
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{Memory, cores};

    #[test]
    fn cores_are_cpu_seconds_per_second() {
        let busy = cores(Some(Duration::from_secs(7)), Some(Duration::from_secs(1)), 2.0);
        assert!((busy - 3.0).abs() < 1e-9);
        assert!(cores(None, Some(Duration::ZERO), 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_process_has_memory() {
        let memory = Memory::now();
        assert!(memory.private_mb > 0.0 && memory.working_set_mb > 0.0);
    }
}
