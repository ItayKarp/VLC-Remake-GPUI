//! Which of a window's pictures stay in memory: every one the latest frame drew, and of the
//! others the most recently drawn, as many as fit a budget.
//!
//! What a frame drew is never released, however much it weighs: the window still shows it,
//! and a picture released and loaded again within one frame would flicker.

use std::collections::HashMap;

/// Values kept under hashed keys, each with its weight and the frame that drew it last.
pub(super) struct Retained<T> {
    entries: HashMap<u64, Entry<T>>,
    /// The frame being drawn.
    frame: u64,
    /// What the entries weigh together.
    bytes: usize,
    /// The most the entries may weigh after a frame, those it drew aside.
    budget: usize,
}

struct Entry<T> {
    value: T,
    /// The last frame that drew it.
    drawn: u64,
    /// Zero until weighed.
    bytes: usize,
}

impl<T> Retained<T> {
    /// Nothing kept yet, and at most `budget` bytes kept of what a frame didn't draw.
    pub(super) fn new(budget: usize) -> Self {
        Self { entries: HashMap::new(), frame: 0, bytes: 0, budget }
    }

    /// The value under `key`, made by `make` when there is none, noted as drawn by this frame.
    pub(super) fn draw(&mut self, key: u64, make: impl FnOnce() -> T) -> &T {
        let frame = self.frame;
        let entry =
            self.entries.entry(key).or_insert_with(|| Entry { value: make(), drawn: 0, bytes: 0 });
        entry.drawn = frame;
        &entry.value
    }

    /// The value under `key`, if one is kept, without it counting as drawn.
    #[cfg(test)]
    pub(super) fn get(&self, key: u64) -> Option<&T> {
        self.entries.get(&key).map(|entry| &entry.value)
    }

    /// Notes that the value under `key` takes `bytes` of memory.
    pub(super) fn weigh(&mut self, key: u64, bytes: usize) {
        if let Some(entry) = self.entries.get_mut(&key) {
            self.bytes = self.bytes - entry.bytes + bytes;
            entry.bytes = bytes;
        }
    }

    /// Ends the frame. Over the budget, the values drawn longest ago leave until the rest fit,
    /// but none this frame drew. Answers those that left.
    pub(super) fn end_frame(&mut self) -> Vec<T> {
        let frame = self.frame;
        self.frame += 1;
        if self.bytes <= self.budget {
            return Vec::new();
        }
        let mut undrawn: Vec<(u64, u64)> = self
            .entries
            .iter()
            .filter(|(_, entry)| entry.drawn < frame)
            .map(|(key, entry)| (entry.drawn, *key))
            .collect();
        undrawn.sort_unstable();
        let mut released = Vec::new();
        for (_, key) in undrawn {
            if self.bytes <= self.budget {
                break;
            }
            if let Some(entry) = self.entries.remove(&key) {
                self.bytes -= entry.bytes;
                released.push(entry.value);
            }
        }
        released
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Draws `keys` in one frame, each weighing `bytes`; answers what the frame's end released.
    fn frame(retained: &mut Retained<u64>, keys: &[u64], bytes: usize) -> Vec<u64> {
        for &key in keys {
            retained.draw(key, || key);
            retained.weigh(key, bytes);
        }
        retained.end_frame()
    }

    #[test]
    fn nothing_leaves_under_the_budget() {
        let mut retained = Retained::new(30);
        assert_eq!(frame(&mut retained, &[1, 2], 10), Vec::<u64>::new());
        assert_eq!(frame(&mut retained, &[3], 10), Vec::<u64>::new());
        assert_eq!(retained.bytes, 30);
    }

    #[test]
    fn over_the_budget_the_longest_undrawn_leave_first() {
        let mut retained = Retained::new(30);
        frame(&mut retained, &[1], 10);
        frame(&mut retained, &[2], 10);
        // Drawn again, 1 is now more recent than 2.
        frame(&mut retained, &[1], 10);
        assert_eq!(frame(&mut retained, &[3], 10), Vec::<u64>::new());
        assert_eq!(frame(&mut retained, &[4], 10), [2]);
        assert_eq!(frame(&mut retained, &[5, 6], 10), [1, 3]);
        assert_eq!(retained.bytes, 30);
    }

    #[test]
    fn what_the_frame_drew_stays_even_over_the_budget() {
        let mut retained = Retained::new(5);
        assert_eq!(frame(&mut retained, &[1, 2, 3], 10), Vec::<u64>::new());
        // The next frame draws only 3: the other two leave, and 3 alone is over the budget.
        assert_eq!(frame(&mut retained, &[3], 10), [1, 2]);
        assert_eq!(frame(&mut retained, &[3], 10), Vec::<u64>::new());
        assert_eq!(retained.bytes, 10);
    }

    #[test]
    fn a_value_is_made_once_and_weighs_nothing_until_weighed() {
        let mut retained = Retained::new(10);
        assert_eq!(*retained.draw(7, || 1), 1);
        assert_eq!(*retained.draw(7, || 2), 1);
        assert_eq!(retained.bytes, 0);
        retained.weigh(7, 4);
        retained.weigh(7, 4);
        retained.weigh(8, 100);
        assert_eq!(retained.bytes, 4);
    }
}
