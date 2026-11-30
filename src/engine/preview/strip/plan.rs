//! Which pictures a preview strip holds: how far apart, how exact each must be, and the order
//! to make them in.
//!
//! - A long video gets [`TILES`] pictures, evenly spaced. A short one gets one every
//!   [`MIN_SPACING`], which is as fine as a hand on the seek bar can point.
//! - A picture may be half a spacing from its time ([`Plan::slack`]): that far, it is still
//!   the picture nearest the times it stands for. A grabber takes keyframes where that is
//!   enough, which is much less work. Closer pictures are decoded up to their time, or
//!   neighbours would show the same keyframe.
//! - They are made coarse first: the start, the middle, the quarters, and so on. A strip that
//!   is half made then covers the whole video at twice the spacing, not its first half.

use std::time::Duration;

/// How many pictures a long video's strip holds.
pub const TILES: u32 = 240;
/// The closest two pictures are.
pub const MIN_SPACING: Duration = Duration::from_millis(500);
/// The pictures to make for one video.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// How far from its time a picture may be: half the time from one picture to the next.
    pub slack: Duration,
    /// The pictures' times, in the order to make them.
    pub times: Vec<Duration>,
}

impl Plan {
    /// The plan for a video `length` long. A video without a length gets no pictures.
    pub fn new(length: Duration) -> Self {
        let spacing = (length / TILES).max(MIN_SPACING);
        let count = length.as_nanos().div_ceil(spacing.as_nanos());
        // Rounding the spacing down can leave room for one picture more: keep to the count.
        let count = u32::try_from(count).unwrap_or(TILES).min(TILES);
        let times = order(count).into_iter().map(|index| spacing * index).collect();
        Self { slack: spacing / 2, times }
    }
}

/// `0..count`, coarse first: 0, then the middle, then the quarters, down to every index.
fn order(count: u32) -> Vec<u32> {
    let mut order = Vec::with_capacity(count as usize);
    order.extend((count > 0).then_some(0));
    let mut stride = count.next_power_of_two() / 2;
    while stride > 0 {
        order.extend((stride..count).step_by(stride as usize * 2));
        stride /= 2;
    }
    order
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_come_coarse_first_and_each_once() {
        assert_eq!(order(0), [] as [u32; 0]);
        assert_eq!(order(1), [0]);
        assert_eq!(order(5), [0, 4, 2, 1, 3]);
        assert_eq!(order(8), [0, 4, 2, 6, 1, 3, 5, 7]);
        let mut all = order(240);
        all.sort_unstable();
        assert_eq!(all, (0..240).collect::<Vec<_>>());
    }

    #[test]
    fn a_long_video_gets_evenly_spaced_pictures_with_slack() {
        let plan = Plan::new(Duration::from_hours(2));
        assert_eq!(plan.slack, Duration::from_secs(15));
        assert_eq!(plan.times.len(), TILES as usize);
        assert_eq!(plan.times[..3], [0, 3840, 1920].map(Duration::from_secs));
        assert_eq!(plan.times.iter().max(), Some(&Duration::from_secs(7170)));
    }

    #[test]
    fn a_short_video_gets_exact_pictures_no_closer_than_the_least_spacing() {
        let plan = Plan::new(Duration::from_secs(10));
        assert_eq!(plan.slack, MIN_SPACING / 2);
        assert_eq!(plan.times.len(), 20);
        assert_eq!(plan.times.iter().filter(|time| !time.is_zero()).min(), Some(&MIN_SPACING));
        let minutes = Plan::new(Duration::from_secs(600));
        assert_eq!(minutes.slack, Duration::from_millis(1250));
        assert_eq!(minutes.times[1], Duration::from_secs(320));
    }

    #[test]
    fn a_video_without_a_length_gets_no_pictures() {
        assert_eq!(Plan::new(Duration::ZERO).times, []);
        assert_eq!(Plan::new(Duration::from_millis(200)).times, [Duration::ZERO]);
    }
}
