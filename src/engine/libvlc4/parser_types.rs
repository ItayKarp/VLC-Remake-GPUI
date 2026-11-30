//! The C structs of libVLC 4's parser (`include/vlc/libvlc_parser.h` and `libvlc_picture.h` at
//! the pinned commit), for the thumbnail requests the frame grabber makes.

use std::ffi::{c_int, c_uint, c_void};

use super::api::{Media, ParserTask, Picture};

/// The version of every parser struct the pinned nightly declares.
pub const STRUCT_VERSION: u32 = 0;
/// `libvlc_picture_Rgba`: the picture's bytes are red, green, blue, alpha.
pub const PICTURE_RGBA: c_int = 4;
/// `libvlc_thumbnailer_seek_time`: seek to [`ThumbnailSeek::time`].
pub const SEEK_BY_TIME: c_int = 1;
/// `libvlc_media_thumbnail_seek_precise`: the frame at the time, however long that takes.
pub const SEEK_PRECISE: c_int = 0;
/// `libvlc_media_thumbnail_seek_fast`: the keyframe before the time.
pub const SEEK_FAST: c_int = 1;

/// `struct libvlc_parser_cfg`.
#[repr(C)]
pub struct ParserConfig {
    /// [`STRUCT_VERSION`].
    pub version: u32,
    /// Threads for parsing; 0 for libVLC's choice (one).
    pub parser_threads: u32,
    /// Threads for thumbnails; 0 for libVLC's choice (one).
    pub thumbnailer_threads: u32,
    /// How long one request may take, in microseconds; 0 for no limit.
    pub timeout: i64,
}

/// `libvlc_thumbnailer_cbs.on_ended`: a request finished, with its picture or NULL (an error, a
/// timeout, cancelled). The picture is valid only during the call.
pub type ThumbnailEndedCb = unsafe extern "C" fn(*mut c_void, *mut ParserTask, *mut Picture);

/// `struct libvlc_thumbnailer_cbs`.
#[repr(C)]
pub struct ThumbnailCallbacks {
    /// [`STRUCT_VERSION`].
    pub version: u32,
    /// Called once for every submitted request.
    pub on_ended: Option<ThumbnailEndedCb>,
}

/// The `seek` member of `libvlc_thumbnailer_request_t`. Its value is a union of a time and a
/// position in C; only the time is used here.
#[repr(C)]
pub struct ThumbnailSeek {
    /// [`SEEK_BY_TIME`].
    pub kind: c_int,
    /// Where to seek, in microseconds.
    pub time: i64,
    /// [`SEEK_PRECISE`] or [`SEEK_FAST`].
    pub speed: c_int,
}

/// `libvlc_thumbnailer_request_t`.
#[repr(C)]
pub struct ThumbnailRequest {
    /// [`STRUCT_VERSION`].
    pub version: u32,
    /// The media to take the picture of.
    pub media: *mut Media,
    /// The picture's width; with a height of 0 the height follows the video's shape.
    pub width: c_uint,
    /// The picture's height, or 0.
    pub height: c_uint,
    /// Whether to crop to `width` × `height` when both are given.
    pub crop: bool,
    /// The picture's format: [`PICTURE_RGBA`].
    pub picture: c_int,
    /// Where in the media.
    pub seek: ThumbnailSeek,
    /// Whether to decode on the GPU.
    pub hardware: bool,
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::*;

    /// The layouts the C compiler gives the parser's structs on 64-bit Windows.
    #[test]
    fn the_parser_structs_are_laid_out_as_in_c() {
        assert_eq!(size_of::<ParserConfig>(), 24);
        assert_eq!(offset_of!(ParserConfig, timeout), 16);
        assert_eq!(size_of::<ThumbnailCallbacks>(), 16);
        assert_eq!(offset_of!(ThumbnailCallbacks, on_ended), 8);
        assert_eq!(size_of::<ThumbnailSeek>(), 24);
        assert_eq!(offset_of!(ThumbnailSeek, time), 8);
        assert_eq!(size_of::<ThumbnailRequest>(), 64);
        assert_eq!(offset_of!(ThumbnailRequest, media), 8);
        assert_eq!(offset_of!(ThumbnailRequest, crop), 24);
        assert_eq!(offset_of!(ThumbnailRequest, picture), 28);
        assert_eq!(offset_of!(ThumbnailRequest, seek), 32);
        assert_eq!(offset_of!(ThumbnailRequest, hardware), 56);
    }
}
