//! How many FFmpeg helpers make a strip at once, and what each decodes with.
//!
//! The pictures are independent, so several helpers share them out. They use what the film
//! playing meanwhile leaves free: its decoding takes the GPU when the app plays through
//! libVLC 4 and the processor when it plays through libVLC 3.

/// What one helper decodes with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Worker {
    /// The processor, on two threads.
    Cpu,
    /// The graphics card (Direct3D 11): about 900 MB of video memory for 4K.
    Gpu,
}

/// The most helpers chosen without being asked for.
const AUTOMATIC_MAX: usize = 4;
/// One automatic helper per this many processor threads.
const THREADS_PER_WORKER: usize = 5;

/// The helpers for one strip. `asked` is how many the settings ask for, 0 for automatic;
/// `threads` how many the processor has; `gpu_idle` whether the film leaves the GPU free.
///
/// Left to itself, a processor gets a helper per [`THREADS_PER_WORKER`] threads, at most
/// [`AUTOMATIC_MAX`]; half as many when the film decodes on the processor too. An idle GPU
/// gets one helper, never more: each holds a decoder's video memory.
pub fn team(asked: usize, threads: usize, gpu_idle: bool) -> Vec<Worker> {
    let automatic = (threads / THREADS_PER_WORKER).clamp(1, AUTOMATIC_MAX);
    let (gpu, cpu) = match (asked, gpu_idle) {
        (0, true) => (1, automatic / 2),
        (0, false) => (0, automatic),
        (asked, true) => (1, asked - 1),
        (asked, false) => (0, asked),
    };
    [Worker::Gpu].into_iter().take(gpu).chain([Worker::Cpu].into_iter().cycle().take(cpu)).collect()
}

#[cfg(test)]
mod tests {
    use super::Worker::{Cpu, Gpu};
    use super::*;

    #[test]
    fn a_film_on_the_gpu_leaves_the_processor_to_the_helpers() {
        assert_eq!(team(0, 20, false), [Cpu, Cpu, Cpu, Cpu]);
        assert_eq!(team(0, 12, false), [Cpu, Cpu]);
        assert_eq!(team(0, 4, false), [Cpu]);
        assert_eq!(team(0, 64, false), [Cpu, Cpu, Cpu, Cpu]);
    }

    #[test]
    fn a_film_on_the_processor_leaves_the_gpu_one_helper_and_fewer_threads() {
        assert_eq!(team(0, 20, true), [Gpu, Cpu, Cpu]);
        assert_eq!(team(0, 8, true), [Gpu]);
    }

    #[test]
    fn a_count_asked_for_is_kept() {
        assert_eq!(team(1, 20, false), [Cpu]);
        assert_eq!(team(6, 4, false), [Cpu; 6]);
        assert_eq!(team(1, 20, true), [Gpu]);
        assert_eq!(team(3, 20, true), [Gpu, Cpu, Cpu]);
    }
}
