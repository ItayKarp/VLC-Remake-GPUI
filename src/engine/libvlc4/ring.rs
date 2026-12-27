//! The textures libVLC renders into in turn.
//!
//! A texture another device may still read must not be drawn into: the window's renderer reads
//! the one it shows, and one or two more wait their turn to be shown. Everyone who may read a
//! texture holds a reference to it, so a texture is free when the ring holds the only one.

use std::sync::Arc;

/// How many textures a ring holds: the one libVLC draws, the one the window shows, one waiting
/// for the GPU to finish it and one waiting for the window to take it.
pub const RING: usize = 4;

/// Render targets of one size, and which of them libVLC draws into now.
pub struct Ring<T> {
    targets: Vec<Arc<T>>,
    drawing: usize,
}

impl<T> Default for Ring<T> {
    /// The ring of a closed output: no targets.
    fn default() -> Self {
        Self { targets: Vec::new(), drawing: 0 }
    }
}

impl<T> Ring<T> {
    /// A ring of `targets`, drawing into the first.
    pub fn new(targets: Vec<T>) -> Self {
        Self { targets: targets.into_iter().map(Arc::new).collect(), drawing: 0 }
    }

    /// The target libVLC draws into now; `None` while the output is closed.
    pub fn drawing(&self) -> Option<&Arc<T>> {
        self.targets.get(self.drawing)
    }

    /// Moves libVLC on to the next target nobody else holds. `false`, staying put, when every
    /// other target is held.
    pub fn advance(&mut self) -> bool {
        let count = self.targets.len();
        let free = (1..count)
            .map(|step| (self.drawing + step) % count)
            .find(|&index| Arc::strong_count(&self.targets[index]) == 1);
        if let Some(index) = free {
            self.drawing = index;
        }
        free.is_some()
    }

    /// Moves libVLC on to the next target whoever holds it: a reader may then see a picture
    /// half drawn, which beats stalling the video.
    pub fn force_advance(&mut self) {
        if !self.targets.is_empty() {
            self.drawing = (self.drawing + 1) % self.targets.len();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing(ring: &Ring<u32>) -> u32 {
        **ring.drawing().unwrap()
    }

    #[test]
    fn a_closed_ring_draws_nothing_and_never_moves() {
        let mut ring = Ring::<u32>::default();
        assert!(ring.drawing().is_none());
        assert!(!ring.advance());
        ring.force_advance();
        assert!(ring.drawing().is_none());
    }

    #[test]
    fn free_targets_are_drawn_in_turn() {
        let mut ring = Ring::new(vec![0, 1, 2]);
        let order: Vec<u32> = (0..4)
            .map(|_| {
                let now = drawing(&ring);
                assert!(ring.advance());
                now
            })
            .collect();
        assert_eq!(order, [0, 1, 2, 0]);
    }

    #[test]
    fn held_targets_are_skipped_until_let_go() {
        let mut ring = Ring::new(vec![0, 1, 2]);
        let shown = ring.targets[1].clone();
        assert!(ring.advance());
        assert_eq!(drawing(&ring), 2, "the shown target is skipped");
        assert!(ring.advance());
        assert_eq!(drawing(&ring), 0);
        drop(shown);
        assert!(ring.advance());
        assert_eq!(drawing(&ring), 1);
    }

    #[test]
    fn a_ring_with_every_other_target_held_stays_until_forced() {
        let mut ring = Ring::new(vec![0, 1]);
        let _shown = ring.targets[1].clone();
        assert!(!ring.advance());
        assert_eq!(drawing(&ring), 0);
        ring.force_advance();
        assert_eq!(drawing(&ring), 1);
    }
}
