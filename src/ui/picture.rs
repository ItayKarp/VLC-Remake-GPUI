//! Pictures drawn from files: thumbnails, covers, a picked image.
//!
//! GPUI keeps every picture an `img` loads from a file decoded for as long as the app runs, and
//! a texture of it in the window's atlas: 2.8 MB for a grid thumbnail at 2×, 3 GB after
//! scrolling past 1,000 videos (measured 2026-12-06). A [`Picture`] is loaded through its
//! window's own cache ([`Pictures`]) instead. That keeps what the latest frame drew and, of
//! the rest, the most recently drawn while they fit [`BUDGET`]; the others are released with
//! their textures, and decoded again when they are next drawn.
//!
//! Each window has its own cache, so a picture is only ever released from the window whose
//! frame stopped drawing it: another window may still show a frame with it.

use std::collections::HashMap;
use std::mem;
use std::path::Path;
use std::sync::Arc;

use gpui::{
    App, AppContext as _, Entity, Global, ImageCache, ImageCacheError, ImageCacheItem, ImageStyle,
    RenderImage, Resource, StyleRefinement, WeakEntity, Window, WindowId, hash, img, prelude::*,
};

mod retained;
#[cfg(test)]
mod tests;

use retained::Retained;

/// The decoded bytes of pictures a window keeps: 69 grid thumbnails at 2× (640 × 360), where
/// a maximized 4K window at 150% shows about 40. A frame that draws more keeps only its own.
/// The atlas holds about twice as much again (two such pictures to a 1024 × 1024 texture), so
/// a window's pictures stay near 200 MB of the 400 MB a large library may take (S9.3).
const BUDGET: usize = 64 * 1024 * 1024;

/// The picture in a file, styled as an `img` is.
#[derive(IntoElement)]
pub struct Picture {
    path: Arc<Path>,
    style: StyleRefinement,
    image_style: ImageStyle,
}

impl Picture {
    /// The picture in the file at `path`.
    pub fn new(path: impl Into<Arc<Path>>) -> Self {
        Self {
            path: path.into(),
            style: StyleRefinement::default(),
            image_style: ImageStyle::default(),
        }
    }
}

impl Styled for Picture {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl StyledImage for Picture {
    fn image_style(&mut self) -> &mut ImageStyle {
        &mut self.image_style
    }
}

impl RenderOnce for Picture {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut image = img(self.path).image_cache(&pictures(window, cx));
        image.style().refine(&self.style);
        *image.image_style() = self.image_style;
        image
    }
}

/// One window's pictures from files: those its latest frame drew, and of the others the most
/// recently drawn within a budget.
struct Pictures {
    retained: Retained<ImageCacheItem>,
    /// Whether the end of the frame being drawn is already waited for.
    frame_open: bool,
    this: WeakEntity<Self>,
}

impl Pictures {
    /// A cache that keeps `budget` decoded bytes, to be reached later through `this`.
    fn new(budget: usize, this: WeakEntity<Self>) -> Self {
        Self { retained: Retained::new(budget), frame_open: false, this }
    }

    /// Ends the frame once `window` has drawn it: only then is it known what the frame drew.
    fn end_frame_later(&mut self, window: &Window, cx: &mut App) {
        if mem::replace(&mut self.frame_open, true) {
            return;
        }
        let this = self.this.clone();
        window.defer(cx, move |window, cx| {
            // A cache that is gone has released its pictures already.
            _ = this.update(cx, |pictures, _| pictures.end_frame(window));
        });
    }

    /// Releases the pictures that no longer fit, and their textures in `window`'s atlas.
    fn end_frame(&mut self, window: &mut Window) {
        self.frame_open = false;
        for item in self.retained.end_frame() {
            if let Some(Ok(image)) = item.get() {
                // Dropping an image always succeeds: the atlas forgets what it holds of it.
                _ = window.drop_image(image);
            }
        }
    }
}

impl ImageCache for Pictures {
    fn load(
        &mut self,
        resource: &Resource,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Result<Arc<RenderImage>, ImageCacheError>> {
        self.end_frame_later(window, cx);
        let key = hash(resource);
        let loaded =
            self.retained.draw(key, || ImageCacheItem::new(resource, cx)).use_image(window);
        if let Some(Ok(image)) = &loaded {
            self.retained.weigh(key, decoded_bytes(image));
        }
        loaded
    }
}

/// How much memory `image`'s decoded frames take.
fn decoded_bytes(image: &RenderImage) -> usize {
    (0..image.frame_count()).filter_map(|frame| image.as_bytes(frame)).map(<[u8]>::len).sum()
}

/// Every open window's pictures.
#[derive(Default)]
struct Windows(HashMap<WindowId, Entity<Pictures>>);

impl Global for Windows {}

/// `window`'s pictures, made when it draws its first.
fn pictures(window: &Window, cx: &mut App) -> Entity<Pictures> {
    let id = window.window_handle().window_id();
    if let Some(pictures) = cx.try_global::<Windows>().and_then(|windows| windows.0.get(&id)) {
        return pictures.clone();
    }
    if !cx.has_global::<Windows>() {
        // A closed window's pictures go with it; its atlas is gone already.
        cx.on_window_closed(|cx, id| _ = cx.global_mut::<Windows>().0.remove(&id)).detach();
    }
    let pictures = cx.new(|cx| Pictures::new(BUDGET, cx.weak_entity()));
    cx.default_global::<Windows>().0.insert(id, pictures.clone());
    pictures
}
