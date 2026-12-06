//! Window tests of a window's pictures on GPUI's test platform: a picture no frame draws any
//! more leaves memory and the window's atlas once the kept ones are over the budget, and is
//! loaded again when it is next drawn.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    AppContext as _, Context, Entity, Render, RenderImage, Resource, TestAppContext,
    VisualTestContext, Window, div, hash, img, prelude::*, px,
};
use image::{Rgb, RgbImage};

use super::{Picture, Pictures, Windows};
use crate::opening::scratch::scratch_dir;

/// The test pictures' side in pixels, and what one weighs decoded (four bytes a pixel).
const SIDE: u32 = 8;
const DECODED: usize = (SIDE * SIDE * 4) as usize;

/// Draws the pictures at `paths`: through `pictures`, or as the app does when there is none.
struct Shown {
    pictures: Option<Entity<Pictures>>,
    paths: Vec<PathBuf>,
}

impl Render for Shown {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let side = px(SIDE as f32);
        let pictures = self.paths.iter().map(|path| match &self.pictures {
            Some(pictures) => img(path.clone()).image_cache(pictures).size(side).into_any_element(),
            None => Picture::new(path.clone()).size(side).into_any_element(),
        });
        div().size_full().children(pictures)
    }
}

/// A picture file in `dir`, different for every `number`.
fn picture_file(dir: &Path, number: u8) -> PathBuf {
    let path = dir.join(format!("{number}.png"));
    RgbImage::from_pixel(SIDE, SIDE, Rgb([number, 0, 0])).save(&path).expect("a picture file");
    path
}

/// Draws a frame, lets the pictures it asked for load, and draws them.
fn draw(cx: &mut VisualTestContext) {
    for _ in 0..2 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
    }
}

/// Has the view draw the pictures at `paths` and nothing else.
fn show(view: &Entity<Shown>, paths: &[&PathBuf], cx: &mut VisualTestContext) {
    view.update(cx, |shown, cx| {
        shown.paths = paths.iter().map(|path| (*path).clone()).collect();
        cx.notify();
    });
    draw(cx);
}

/// The decoded picture `pictures` keeps of the file at `path`, if it keeps one.
fn kept(
    pictures: &Entity<Pictures>,
    path: &Path,
    cx: &mut VisualTestContext,
) -> Option<Arc<RenderImage>> {
    let key = hash(&Resource::from(path.to_path_buf()));
    cx.update(|_, cx| pictures.read(cx).retained.get(key)?.get()?.ok())
}

/// Whether the window's atlas holds a texture of `image`.
fn in_atlas(image: &RenderImage, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, _| window.has_image_atlas_entry(image))
}

#[gpui::test]
fn a_picture_no_longer_drawn_is_released_over_the_budget(cx: &mut TestAppContext) {
    let dir = scratch_dir();
    let [a, b, c] = [1, 2, 3].map(|number| picture_file(&dir, number));
    let (view, cx) = cx.add_window_view(|_, cx| {
        let pictures = cx.new(|cx| Pictures::new(2 * DECODED, cx.weak_entity()));
        Shown { pictures: Some(pictures), paths: Vec::new() }
    });
    let pictures = view.read_with(cx, |shown, _| shown.pictures.clone()).expect("a cache");

    show(&view, &[&a, &b], cx);
    let first = kept(&pictures, &a, cx).expect("the first picture loaded");
    assert!(in_atlas(&first, cx));
    // Within the budget, a picture that is no longer drawn stays.
    show(&view, &[&b], cx);
    assert!(kept(&pictures, &a, cx).is_some());

    // A third doesn't fit: the one drawn longest ago leaves memory and the atlas.
    show(&view, &[&c], cx);
    assert!(kept(&pictures, &a, cx).is_none());
    assert!(!in_atlas(&first, cx));
    assert_eq!(Arc::strong_count(&first), 1, "nothing else holds the decoded picture");
    let second = kept(&pictures, &b, cx).expect("the second picture stayed");
    assert!(in_atlas(&second, cx));

    // Drawn again, it is loaded again, and the next longest undrawn leaves for it.
    show(&view, &[&a], cx);
    let again = kept(&pictures, &a, cx).expect("the first picture loaded again");
    assert!(!Arc::ptr_eq(&first, &again));
    assert!(kept(&pictures, &b, cx).is_none());
    assert!(!in_atlas(&second, cx));
    assert!(kept(&pictures, &c, cx).is_some());
}

#[gpui::test]
fn a_picture_loads_through_its_windows_cache_which_goes_with_the_window(cx: &mut TestAppContext) {
    let path = picture_file(&scratch_dir(), 1);
    let (view, cx) = cx.add_window_view(|_, _| Shown { pictures: None, paths: vec![path.clone()] });
    draw(cx);
    let window = cx.update(|window, _| window.window_handle().window_id());
    let pictures = cx
        .update(|_, cx| cx.global::<Windows>().0.get(&window).cloned())
        .expect("the window has a cache");
    assert!(kept(&pictures, &path, cx).is_some());

    let weak = pictures.downgrade();
    drop((pictures, view));
    cx.update(|window, _| window.remove_window());
    cx.run_until_parked();
    assert!(!cx.cx.update(|cx| cx.global::<Windows>().0.contains_key(&window)));
    assert!(!weak.is_upgradable());
}
