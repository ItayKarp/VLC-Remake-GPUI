//! The hover card's pictures (S2.3.3): the picture of the video's preview strip nearest the
//! time under the pointer, kept as an image GPUI can draw.
//!
//! The strip is made ahead of time ([`super::strip`]), so pointing decodes one small JPEG and
//! no video. While the strip is still being made, the nearest picture it has stands in: it
//! fills coarse first, so that picture gets closer to the pointer's time as the strip grows.

use std::sync::Arc;
use std::time::Duration;

use gpui::{RenderImage, Window};
use image::{Frame, RgbaImage};

use crate::engine::preview::PreviewImage;
use crate::engine::preview::strip::Strip;

/// The loaded video's strip and the picture of it on show, for the window's seek bar.
#[derive(Default)]
pub struct Previews {
    /// The strip so far; `None` until its job reports, and when there can be none.
    strip: Option<Arc<Strip>>,
    /// The picture on show, and its tile's time: pointing within the tile decodes nothing.
    shown: Option<(Duration, Arc<RenderImage>)>,
    /// Replaced pictures, to free from GPUI's atlas when the window next draws.
    retired: Vec<Arc<RenderImage>>,
}

impl Previews {
    /// Takes the video's strip so far, or `None` when it can have none.
    pub fn set_strip(&mut self, strip: Option<Arc<Strip>>) {
        self.strip = strip;
    }

    /// Shows the strip's picture nearest `time`, unless it is the one on show. Without a
    /// strip, what shows stays.
    pub fn want(&mut self, time: Duration) {
        let Some(nearest) = self.strip.as_ref().and_then(|strip| strip.nearest(time)) else {
            return;
        };
        if self.shown.as_ref().is_some_and(|(shown, _)| *shown == nearest.time) {
            return;
        }
        // A tile that isn't a picture (a damaged cache file) shows the placeholder.
        let picture = nearest.picture().and_then(render_image).map(|image| (nearest.time, image));
        self.retire_shown();
        self.shown = picture;
    }

    /// The picture on show, if any.
    pub fn picture(&self) -> Option<&Arc<RenderImage>> {
        self.shown.as_ref().map(|(_, image)| image)
    }

    /// Forgets the strip and its picture: a new open is coming, or nothing plays.
    pub fn forget(&mut self) {
        self.strip = None;
        self.retire_shown();
    }

    /// Frees the replaced pictures from GPUI's atlas.
    pub fn release_retired(&mut self, window: &mut Window) {
        for image in self.retired.drain(..) {
            window.drop_image(image).ok();
        }
    }

    fn retire_shown(&mut self) {
        if let Some((_, image)) = self.shown.take() {
            self.retired.push(image);
        }
    }
}

/// `image` as a GPUI image; its `RgbaImage` container holds BGRA bytes, as GPUI expects.
fn render_image(image: PreviewImage) -> Option<Arc<RenderImage>> {
    let pixels = RgbaImage::from_raw(image.width, image.height, image.bgra)?;
    Some(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::preview::strip::Tile;

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    /// A strip with a picture at each of `times`, in seconds.
    fn strip(times: &[u64]) -> Arc<Strip> {
        let image = PreviewImage { width: 2, height: 2, bgra: vec![0; 16] };
        let mut strip = Strip::default();
        for &at in times {
            strip.insert(Tile::new(secs(at), &image).expect("encodes"));
        }
        Arc::new(strip)
    }

    #[test]
    fn nothing_shows_until_there_is_a_strip_with_a_picture() {
        let mut previews = Previews::default();
        previews.want(secs(90));
        assert!(previews.picture().is_none());
        previews.set_strip(Some(strip(&[])));
        previews.want(secs(90));
        assert!(previews.picture().is_none(), "the strip is being made and has nothing yet");
        previews.set_strip(Some(strip(&[0])));
        previews.want(secs(90));
        assert!(previews.picture().is_some(), "the only picture stands in");
    }

    #[test]
    fn pointing_within_a_tile_decodes_nothing_and_another_tile_replaces_it() {
        let mut previews = Previews::default();
        previews.set_strip(Some(strip(&[0, 30, 60])));
        previews.want(secs(28));
        let first = previews.picture().cloned().expect("a picture");
        previews.want(secs(40));
        assert!(Arc::ptr_eq(&first, previews.picture().expect("a picture")), "still the 30 s tile");
        assert_eq!(previews.retired.len(), 0);
        previews.want(secs(50));
        assert!(!Arc::ptr_eq(&first, previews.picture().expect("a picture")));
        assert_eq!(previews.retired.len(), 1, "the replaced picture is freed later");
    }

    #[test]
    fn a_growing_strip_brings_a_nearer_picture() {
        let mut previews = Previews::default();
        previews.set_strip(Some(strip(&[0, 600])));
        previews.want(secs(250));
        assert_eq!(previews.shown.as_ref().map(|(time, _)| *time), Some(secs(0)));
        previews.set_strip(Some(strip(&[0, 300, 600])));
        previews.want(secs(250));
        assert_eq!(previews.shown.as_ref().map(|(time, _)| *time), Some(secs(300)));
    }

    #[test]
    fn forgetting_drops_the_strip_and_the_picture() {
        let mut previews = Previews::default();
        previews.set_strip(Some(strip(&[0])));
        previews.want(secs(5));
        previews.forget();
        assert!(previews.picture().is_none());
        previews.want(secs(5));
        assert!(previews.picture().is_none(), "the strip is gone too");
        assert_eq!(previews.retired.len(), 1);
    }
}
