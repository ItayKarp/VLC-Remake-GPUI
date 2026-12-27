//! Seek previews (S2.3.3): pictures of the media at a time the user points at on the seek bar,
//! never made by seeking the main player.
//!
//! [`strip`] holds a video's pictures made ahead of time: a few hundred along its length,
//! grabbed in the background by a muted decoder of their own when the video loads, and cached.
//! The seek bar shows the one nearest the pointer, so no video is decoded while it moves.

pub mod strip;

/// The largest picture a preview asks for: the hover card's frame at 2× scale.
pub const MAX_WIDTH: u32 = 480;
/// The largest preview height.
pub const MAX_HEIGHT: u32 = 270;

/// One preview picture: BGRA pixels, `width × height`, rows packed.
#[derive(Clone, PartialEq, Eq)]
pub struct PreviewImage {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, blue first.
    pub bgra: Vec<u8>,
}

impl std::fmt::Debug for PreviewImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PreviewImage({}x{})", self.width, self.height)
    }
}

/// `width × height` shrunk to fit [`MAX_WIDTH`] × [`MAX_HEIGHT`], keeping the aspect ratio and
/// even sides (the scaler's chroma needs them). Never zero.
pub fn fit(width: u32, height: u32) -> (u32, u32) {
    fit_within(width, height, (MAX_WIDTH, MAX_HEIGHT))
}

/// `width × height` shrunk to fit `bounds` (width, height), as [`fit`] does for the preview's.
pub fn fit_within(width: u32, height: u32, bounds: (u32, u32)) -> (u32, u32) {
    let (width, height) = (u64::from(width.max(1)), u64::from(height.max(1)));
    let (max_width, max_height) = (u64::from(bounds.0), u64::from(bounds.1));
    // Scale by whichever side is tighter: width / max_width against height / max_height.
    let (scaled_width, scaled_height) = if width * max_height >= height * max_width {
        (max_width, height * max_width / width)
    } else {
        (width * max_height / height, max_height)
    };
    let even = |side: u64| ((side as u32) & !1).max(2);
    (even(scaled_width.min(width)), even(scaled_height.min(height)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_video_fits_the_width() {
        assert_eq!(fit(1920, 1080), (480, 270));
        assert_eq!(fit(1920, 800), (480, 200));
    }

    #[test]
    fn tall_video_fits_the_height() {
        assert_eq!(fit(1080, 1920), (150, 270));
    }

    #[test]
    fn small_video_is_not_enlarged_and_sizes_stay_even() {
        assert_eq!(fit(321, 181), (320, 180));
        assert_eq!(fit(0, 0), (2, 2));
    }
}
