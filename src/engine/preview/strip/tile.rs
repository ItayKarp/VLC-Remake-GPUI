//! One picture of a preview strip: kept as JPEG, a few kilobytes, and decoded when it is shown.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::{ExtendedColorType, ImageFormat};

use crate::engine::preview::PreviewImage;

/// The quality tiles are saved at: they are drawn small.
const JPEG_QUALITY: u8 = 80;
/// Bytes per pixel of a grabbed picture.
const BGRA: usize = 4;

/// One picture of a strip.
#[derive(Clone, PartialEq, Eq)]
pub struct Tile {
    /// The time it was asked for.
    pub time: Duration,
    /// The picture, as JPEG.
    pub jpeg: Arc<[u8]>,
}

impl fmt::Debug for Tile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Tile({:?}, {} bytes)", self.time, self.jpeg.len())
    }
}

impl Tile {
    /// `picture` as the tile for `time`; `None` when it can't be encoded (its size and bytes
    /// disagree).
    pub fn new(time: Duration, picture: &PreviewImage) -> Option<Self> {
        let count = picture.width as usize * picture.height as usize;
        if count == 0 || picture.bgra.len() != count * BGRA {
            return None;
        }
        let (pixels, _) = picture.bgra.as_chunks::<BGRA>();
        let rgb: Vec<u8> =
            pixels.iter().flat_map(|&[blue, green, red, _]| [red, green, blue]).collect();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY)
            .encode(&rgb, picture.width, picture.height, ExtendedColorType::Rgb8)
            .ok()?;
        Some(Self { time, jpeg: jpeg.into() })
    }

    /// The picture, decoded; `None` when the bytes aren't a JPEG (a damaged cache file).
    pub fn picture(&self) -> Option<PreviewImage> {
        let decoded = image::load_from_memory_with_format(&self.jpeg, ImageFormat::Jpeg).ok()?;
        let mut pixels = decoded.into_rgba8();
        for pixel in pixels.as_chunks_mut::<BGRA>().0 {
            pixel.swap(0, 2);
        }
        let (width, height) = pixels.dimensions();
        Some(PreviewImage { width, height, bgra: pixels.into_raw() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_survives_the_tile_within_jpeg_error() {
        // A flat blue-ish picture: BGRA with blue 200, green 100, red 50.
        let bgra = [200, 100, 50, 255].repeat(16 * 8);
        let picture = PreviewImage { width: 16, height: 8, bgra };
        let tile = Tile::new(Duration::from_secs(3), &picture).expect("encodes");
        let back = tile.picture().expect("decodes");
        assert_eq!((back.width, back.height), (16, 8));
        for (index, (byte, original)) in back.bgra.iter().zip(&picture.bgra).enumerate() {
            assert!(byte.abs_diff(*original) <= 6, "byte {index}: {byte} against {original}");
        }
    }

    #[test]
    fn a_picture_whose_bytes_fall_short_and_bytes_that_are_no_jpeg_are_refused() {
        let short = PreviewImage { width: 16, height: 8, bgra: vec![0; 16] };
        assert_eq!(Tile::new(Duration::ZERO, &short), None);
        let junk = Tile { time: Duration::ZERO, jpeg: Arc::from(*b"not a jpeg") };
        assert_eq!(junk.picture(), None);
    }
}
