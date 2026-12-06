//! Where the engine delivers decoded pictures (S1.4.1): the [`VideoSink`] interface a
//! presentation path implements, and the picture format the backend and the sink agree on.
//!
//! The engine only knows this interface. The GPUI side (`crate::video`) implements it with the
//! presentation paths ADR 0001 chose: IOSurface-backed pixel buffers on macOS, BGRA images
//! elsewhere.

use std::ffi::c_void;
use std::sync::Arc;

use super::media_info::VideoSize;

/// The most planes a picture has: libVLC's `PICTURE_PLANE_MAX`.
pub const MAX_PLANES: usize = 5;

/// The largest texture side a sink asks for. GPUI's atlas and Metal both accept 8192 px;
/// bigger video (16K) is shrunk by the backend's scaler.
pub const MAX_TEXTURE_SIDE: u32 = 8192;

/// The picture format the backend proposes, and the sink's answer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Format {
    /// A VLC fourcc such as `BGRA` or `NV12`.
    pub chroma: [u8; 4],
    /// Picture width in pixels; the backend scales to whatever the sink answers.
    pub width: u32,
    /// Picture height in pixels.
    pub height: u32,
    /// Bytes per row of each plane.
    pub pitches: [u32; MAX_PLANES],
    /// Rows of each plane.
    pub lines: [u32; MAX_PLANES],
    /// The track's display size (square pixels, after rotation) when the backend read it
    /// before playback; the proposed size is then the decoder's coded size, padding included.
    pub display: Option<VideoSize>,
}

impl Format {
    /// The size a sink should ask for: the display size when known (the backend then crops
    /// coded padding and squares anamorphic pixels for free), else the proposal, shrunk to fit
    /// [`MAX_TEXTURE_SIDE`].
    pub fn chosen_size(&self) -> (u32, u32) {
        let (width, height) =
            self.display.map_or((self.width, self.height), |size| (size.width, size.height));
        fit_texture(width, height, MAX_TEXTURE_SIDE)
    }
}

/// Receives decoded pictures. Every method runs on the backend's video thread, one picture at a
/// time: `lock`, the backend writes the picture, `unlock`, then `display` when it is due.
pub trait VideoSink: Send + Sync {
    /// Agrees on the format, editing `format` in place; `false` refuses the video.
    fn setup(&self, format: &mut Format) -> bool;
    /// Fills `planes` with buffers for the next picture.
    fn lock(&self, planes: &mut [*mut c_void; MAX_PLANES]);
    /// The backend finished writing the locked picture.
    fn unlock(&self);
    /// The last unlocked picture is due on screen.
    fn display(&self);
    /// The video output closed (stop, end, a new media, or a track change): nothing shows now.
    fn cleanup(&self);
    /// Whether displayed pictures are shown; the backend may skip `display` for ones that
    /// aren't.
    fn is_wanted(&self) -> bool {
        true
    }
}

/// Where a backend delivers video: decoded pictures in CPU memory, or, on Windows with libVLC
/// 4, pictures the GPU drew into textures. A backend uses the one its output makes.
pub struct Sinks {
    /// Takes decoded pictures.
    pub pictures: Arc<dyn VideoSink>,
    /// Takes pictures in shared textures.
    #[cfg(target_os = "windows")]
    pub textures: Arc<dyn TextureSink>,
}

/// A picture in a Direct3D 11 texture another device rendered, shared by an NT handle: what
/// `gpui::Window::paint_shared_texture` draws. The pixels are BGRA, upright, in SDR sRGB.
#[cfg(target_os = "windows")]
#[derive(Clone)]
pub struct SharedPicture {
    /// Unique per texture, for as long as the process runs.
    pub id: u64,
    /// The NT `HANDLE` the texture is opened by; valid while `source` lives.
    pub handle: isize,
    /// The texture's width in pixels.
    pub width: u32,
    /// The texture's height in pixels.
    pub height: u32,
    /// Keeps the texture alive and unchanged while the picture may be drawn, and takes the
    /// size the picture is shown at.
    pub source: Arc<dyn PictureSource>,
}

/// What made a [`SharedPicture`]. Holding it keeps the picture's texture from being drawn
/// into again.
#[cfg(target_os = "windows")]
pub trait PictureSource: Send + Sync {
    /// The picture is shown `width` × `height` device pixels large: later pictures may be
    /// rendered at that size, when it is smaller than the video.
    fn shown_at(&self, width: u32, height: u32);
}

/// Receives pictures the backend rendered into shared textures. Every method may run on any
/// of the backend's threads.
#[cfg(target_os = "windows")]
pub trait TextureSink: Send + Sync {
    /// `picture` is finished and due on screen.
    fn present(&self, picture: SharedPicture);
    /// The video output closed (stop, end, a new media, or a track change): nothing shows now.
    fn cleanup(&self);
    /// Whether presented pictures are shown; the backend may skip work for ones that aren't.
    fn is_wanted(&self) -> bool;
}

/// Shrinks `width`×`height` to fit `max` on both sides, keeping the aspect ratio and even
/// sizes (4:2:0 chroma needs them). Sizes that already fit come back unchanged.
pub fn fit_texture(width: u32, height: u32, max: u32) -> (u32, u32) {
    if width <= max && height <= max {
        return (width, height);
    }
    let longest = u64::from(width.max(height));
    let even = |side: u32| ((u64::from(side) * u64::from(max) / longest) as u32 & !1).max(2);
    (even(width), even(height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_that_fit_are_unchanged() {
        assert_eq!(fit_texture(1919, 1079, 8192), (1919, 1079));
        assert_eq!(fit_texture(8192, 4320, 8192), (8192, 4320));
    }

    #[test]
    fn oversized_video_shrinks_to_the_limit_keeping_aspect() {
        assert_eq!(fit_texture(15360, 8640, 8192), (8192, 4608));
        assert_eq!(fit_texture(4320, 7680, 4096), (2304, 4096));
    }

    #[test]
    fn shrunk_sizes_are_even() {
        let (width, height) = fit_texture(16385, 9999, 8191);
        assert_eq!((width % 2, height % 2), (0, 0));
    }

    #[test]
    fn the_display_size_wins_over_the_coded_size() {
        let coded = Format { width: 1920, height: 1088, ..Format::default() };
        assert_eq!(coded.chosen_size(), (1920, 1088));
        let display = Some(VideoSize { width: 1920, height: 1080 });
        assert_eq!(Format { display, ..coded }.chosen_size(), (1920, 1080));
    }
}
