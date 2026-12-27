//! What the backend learns about the open media besides its tracks ([`super::tracks`]): its
//! chapters, metadata and video size.

use std::time::Duration;

/// The displayed size of the video, after pixel aspect ratio and rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VideoSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// Pixel aspect ratios this close to 1:1 count as square: rescaling a picture by a pixel or two
/// costs a scaler pass and shows no difference (`odd-1919x1079.mkv` is 17264:17271).
const SQUARE_TOLERANCE: f64 = 0.01;

impl VideoSize {
    /// The size a picture coded `coded` (width, height) large shows at: with square pixels,
    /// when its own are `pixel_aspect` (width to height; 0 for unknown), and turned a quarter
    /// when it is stored `transposed`. `None` while the coded size is unknown (MPEG-TS reports
    /// 0×0 until decoding starts).
    pub fn displayed(
        coded: (u32, u32),
        pixel_aspect: (u32, u32),
        transposed: bool,
    ) -> Option<Self> {
        let (width, height) = coded;
        if width == 0 || height == 0 {
            return None;
        }
        let (num, den) = (u64::from(pixel_aspect.0), u64::from(pixel_aspect.1));
        let square =
            num == 0 || den == 0 || (num as f64 / den as f64 - 1.0).abs() < SQUARE_TOLERANCE;
        let width = if square { width } else { ((u64::from(width) * num + den / 2) / den) as u32 };
        let (width, height) = if transposed { (height, width) } else { (width, height) };
        Some(Self { width, height })
    }
}

/// A chapter of the media.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chapter {
    /// Its title, if the container names it.
    pub title: Option<String>,
    /// Where it starts.
    pub start: Duration,
}

/// Descriptive tags read from the media.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Metadata {
    /// The title tag.
    pub title: Option<String>,
    /// The artist tag.
    pub artist: Option<String>,
    /// The album tag.
    pub album: Option<String>,
}
