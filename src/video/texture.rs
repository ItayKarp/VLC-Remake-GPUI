//! Presentation on Windows with libVLC 4: pictures the backend rendered on the GPU into
//! textures shared with GPUI's renderer. Nothing is copied: the mailbox gets a handle, and
//! [`paint`] has GPUI sample the texture.

use std::sync::Arc;

use gpui::{Bounds, DevicePixels, Pixels, SharedTexture, Window, size};

use super::frame::Frame;
use super::frame_slot::FrameSlot;
use crate::engine::video::{SharedPicture, TextureSink};

/// Puts the backend's finished pictures into the view's mailbox.
pub struct TextureMailbox {
    slot: Arc<FrameSlot<Frame>>,
}

impl TextureMailbox {
    /// A sink publishing into `slot`.
    pub fn new(slot: Arc<FrameSlot<Frame>>) -> Self {
        Self { slot }
    }
}

impl TextureSink for TextureMailbox {
    fn present(&self, picture: SharedPicture) {
        self.slot.publish(Frame::Texture(picture));
    }

    fn cleanup(&self) {
        self.slot.clear();
    }

    fn is_wanted(&self) -> bool {
        self.slot.is_accepting()
    }
}

/// Paints `picture` stretched over `bounds`, and tells its source how large that is in device
/// pixels, so later pictures can be rendered at the size they show at.
pub fn paint(picture: &SharedPicture, bounds: Bounds<Pixels>, window: &mut Window) {
    let scale = window.scale_factor();
    let pixels = |side: Pixels| (f32::from(side) * scale).round().max(1.0) as u32;
    picture.source.shown_at(pixels(bounds.size.width), pixels(bounds.size.height));
    let texture = SharedTexture {
        id: picture.id,
        handle: picture.handle,
        size: size(DevicePixels(picture.width as i32), DevicePixels(picture.height as i32)),
    };
    window.paint_shared_texture(bounds, texture);
}
