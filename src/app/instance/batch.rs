//! Telling launches that belong together from separate ones (S0.6.1 edge cases).
//!
//! Selecting five videos in Explorer and pressing Enter starts five processes at
//! once. The first becomes the instance and the other four forward one file each.
//! Taken one by one, each "replace the queue" would throw away the previous file. So
//! a launch opens at once, and a launch that follows within [`BATCH_WINDOW`] of the
//! one before is added to it instead of replacing it.
//!
//! The first file plays without waiting to see whether more follow. What only a
//! file opened alone does (bringing its folder along, S3.1.3) waits for the launches
//! to stop instead: [`OpenRequest::gathering`](crate::app::request::OpenRequest).

use std::time::Duration;

use crate::app::request::{Launch, Placement};

/// Launches closer together than this belong to the same user action.
pub const BATCH_WINDOW: Duration = Duration::from_millis(300);

/// Remembers whether the launch before can still be joined.
#[derive(Clone, Copy, Debug, Default)]
pub struct Batcher {
    gathering: bool,
}

impl Batcher {
    /// What `launch` asks for, arriving now: while the launch before is gathering, its
    /// files are added to that one's. Its own files gather from here on, until
    /// [`Self::settle`]. A launch without files opens nothing to join.
    pub fn place(&mut self, mut launch: Launch) -> Launch {
        if launch.open.items.is_empty() {
            return launch;
        }
        if self.gathering {
            launch.open.placement = Placement::Enqueue;
        }
        self.gathering = true;
        launch.open.gathering = true;
        launch
    }

    /// Whether a launch arriving now joins the one before.
    pub fn is_gathering(self) -> bool {
        self.gathering
    }

    /// No launch arrived for [`BATCH_WINDOW`]: the next one stands on its own.
    pub fn settle(&mut self) {
        self.gathering = false;
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::app::media::Media;
    use crate::app::request::{OpenRequest, StartScreen};

    fn opening(name: &str, placement: Placement) -> Launch {
        let items = vec![Media::File(PathBuf::from(name))];
        Launch {
            open: OpenRequest { items, placement, ..OpenRequest::default() },
            ..Launch::default()
        }
    }

    #[test]
    fn a_multi_file_selection_replaces_once_and_then_adds() {
        let mut batcher = Batcher::default();
        let placements = ["a", "b", "c"].map(|name| {
            let placed = batcher.place(opening(name, Placement::Replace));
            assert!(placed.open.gathering, "more may follow {name}");
            placed.open.placement
        });
        assert_eq!(placements, [Placement::Replace, Placement::Enqueue, Placement::Enqueue]);
    }

    #[test]
    fn a_launch_after_the_others_settled_stands_alone() {
        let mut batcher = Batcher::default();
        batcher.place(opening("a", Placement::Replace));
        assert!(batcher.is_gathering());
        batcher.settle();
        assert!(!batcher.is_gathering());
        let placed = batcher.place(opening("b", Placement::Replace));
        assert_eq!(placed.open.placement, Placement::Replace);
    }

    #[test]
    fn keeps_enqueue_reset_and_fullscreen() {
        let mut batcher = Batcher::default();
        let mut reset = opening("a", Placement::Enqueue);
        reset.start = StartScreen::Onboarding;
        reset.open.fullscreen = true;
        let placed = batcher.place(reset);
        assert_eq!(placed.open.placement, Placement::Enqueue);
        assert_eq!(placed.start, StartScreen::Onboarding);
        assert!(placed.open.fullscreen);
    }

    #[test]
    fn a_launch_without_files_neither_joins_nor_gathers() {
        let mut batcher = Batcher::default();
        let fullscreen = OpenRequest { fullscreen: true, ..OpenRequest::default() };
        let placed = batcher.place(Launch { open: fullscreen.clone(), ..Launch::default() });
        assert_eq!(placed.open, fullscreen);
        assert!(!batcher.is_gathering());
        batcher.place(opening("a", Placement::Replace));
        let placed = batcher.place(Launch { open: fullscreen.clone(), ..Launch::default() });
        assert_eq!(placed.open, fullscreen, "it leaves the queue alone");
        assert!(batcher.is_gathering(), "and the files before keep gathering");
    }
}
