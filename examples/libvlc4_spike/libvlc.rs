//! Loads a libVLC 4 nightly at run time and exposes the few C entry points the spike calls.
//!
//! The signatures are those of VLC commit `a75e766d` (nightly of 2026-11-29). libVLC 4 has no
//! stable release, so another nightly may differ: check `include/vlc/libvlc_media_player.h`
//! of its commit before pointing the spike at it.

use std::ffi::{CStr, c_char, c_int, c_uint, c_void};
use std::path::Path;

use anyhow::{Context as _, Result};
use libloading::Library;

/// An opaque `libvlc_instance_t`.
#[repr(C)]
pub struct Instance {
    _private: [u8; 0],
}

/// An opaque `libvlc_media_t`.
#[repr(C)]
pub struct Media {
    _private: [u8; 0],
}

/// An opaque `libvlc_media_player_t`.
#[repr(C)]
pub struct MediaPlayer {
    _private: [u8; 0],
}

/// An opaque `libvlc_media_tracklist_t`.
#[repr(C)]
pub struct TrackList {
    _private: [u8; 0],
}

/// A `libvlc_media_track_t`, only ever passed back to libVLC.
#[repr(C)]
pub struct Track {
    _private: [u8; 0],
}

/// `libvlc_track_text`: subtitle tracks.
pub const TRACK_TEXT: c_int = 2;

/// `libvlc_media_stats_t` from libVLC 4, field for field.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct MediaStats {
    pub read_bytes: u64,
    pub input_bitrate: f32,
    pub demux_read_bytes: u64,
    pub demux_bitrate: f32,
    pub demux_corrupted: u64,
    pub demux_discontinuity: u64,
    pub decoded_video: u64,
    pub decoded_audio: u64,
    /// Pictures the video output showed.
    pub displayed_pictures: u64,
    /// Pictures shown later than they were due.
    pub late_pictures: u64,
    /// Pictures dropped because they were too late to show.
    pub lost_pictures: u64,
    pub played_abuffers: u64,
    pub lost_abuffers: u64,
}

/// `libvlc_video_engine_d3d11`.
pub const ENGINE_D3D11: c_int = 3;
/// `libvlc_video_colorspace_BT709`.
pub const COLORSPACE_BT709: c_int = 2;
/// `libvlc_video_primaries_BT709`.
pub const PRIMARIES_BT709: c_int = 3;
/// `libvlc_video_transfer_func_SRGB`.
pub const TRANSFER_SRGB: c_int = 2;
/// `libvlc_video_orient_top_left`: the first row is the top one.
pub const ORIENT_TOP_LEFT: c_int = 0;
/// `libvlc_video_metadata_frame_hdr10`.
pub const METADATA_FRAME_HDR10: c_int = 0;

/// `libvlc_video_setup_device_cfg_t`.
#[repr(C)]
pub struct SetupDeviceConfig {
    /// Whether the device must be created with `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`.
    pub hardware_decoding: bool,
}

/// `libvlc_video_setup_device_info_t`, as its Direct3D 11 member (the union's largest).
#[repr(C)]
pub struct SetupDeviceInfo {
    /// The `ID3D11DeviceContext*` libVLC decodes and renders with.
    pub device_context: *mut c_void,
    /// A Windows mutex `HANDLE` guarding the context, or NULL when only callbacks use it.
    pub context_mutex: *mut c_void,
}

/// `libvlc_video_render_cfg_t`: the video libVLC is about to render.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RenderConfig {
    pub width: c_uint,
    pub height: c_uint,
    /// Bits per channel of the source.
    pub bitdepth: c_uint,
    pub full_range: bool,
    pub colorspace: c_int,
    pub primaries: c_int,
    /// `libvlc_video_transfer_func_t`: 6 is PQ (HDR10), 8 is HLG.
    pub transfer: c_int,
    pub device: *mut c_void,
}

/// `libvlc_video_output_cfg_t`: how the host wants the picture. libVLC converts range and
/// colours, and tone-maps HDR, to match it.
#[repr(C)]
pub struct OutputConfig {
    /// The union: its first four bytes are the `DXGI_FORMAT` for Direct3D 11.
    pub format: OutputFormat,
    pub full_range: bool,
    pub colorspace: c_int,
    pub primaries: c_int,
    pub transfer: c_int,
    pub orientation: c_int,
}

/// `union libvlc_video_output_format`: two pointers wide (its Android member).
#[repr(C)]
pub union OutputFormat {
    /// The rendering `DXGI_FORMAT`.
    pub dxgi_format: c_int,
    _widest: [*mut c_void; 2],
}

/// `libvlc_video_output_resize_cb`: tells libVLC the size to render at.
pub type ReportSize = unsafe extern "C" fn(*mut c_void, c_uint, c_uint);
/// `libvlc_video_output_setup_cb`.
pub type SetupCb =
    unsafe extern "C" fn(*mut *mut c_void, *const SetupDeviceConfig, *mut SetupDeviceInfo) -> bool;
/// `libvlc_video_output_cleanup_cb`.
pub type CleanupCb = unsafe extern "C" fn(*mut c_void);
/// `libvlc_video_output_set_window_cb`; the three mouse reporters are unused here.
pub type SetWindowCb = unsafe extern "C" fn(
    *mut c_void,
    Option<ReportSize>,
    *const c_void,
    *const c_void,
    *const c_void,
    *mut c_void,
);
/// `libvlc_video_update_output_cb`.
pub type UpdateOutputCb =
    unsafe extern "C" fn(*mut c_void, *const RenderConfig, *mut OutputConfig) -> bool;
/// `libvlc_video_swap_cb`: a picture is complete.
pub type SwapCb = unsafe extern "C" fn(*mut c_void);
/// `libvlc_video_makeCurrent_cb`: rendering starts (`true`) or ends.
pub type MakeCurrentCb = unsafe extern "C" fn(*mut c_void, bool) -> bool;
/// `libvlc_video_frameMetadata_cb`.
pub type MetadataCb = unsafe extern "C" fn(*mut c_void, c_int, *const c_void);
/// `libvlc_video_output_select_plane_cb`: writes the `ID3D11RenderTargetView*` of a plane.
pub type SelectPlaneCb = unsafe extern "C" fn(*mut c_void, usize, *mut c_void) -> bool;

/// The callbacks of `libvlc_video_set_output_callbacks`, in its argument order.
pub struct OutputCallbacks {
    pub setup: SetupCb,
    pub cleanup: CleanupCb,
    pub set_window: SetWindowCb,
    pub update_output: UpdateOutputCb,
    pub swap: SwapCb,
    pub make_current: MakeCurrentCb,
    pub metadata: MetadataCb,
    pub select_plane: SelectPlaneCb,
}

/// Declares [`Api`] with one function pointer per libVLC symbol, named exactly as in C.
macro_rules! libvlc_api {
    ($($name:ident: fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        /// The libVLC entry points, resolved from the loaded library.
        #[allow(non_snake_case, reason = "fields are named after the C symbols they hold")]
        pub struct Api {
            $(pub $name: unsafe extern "C" fn($($arg),*) $(-> $ret)?,)*
        }

        impl Api {
            fn resolve(library: &Library) -> Result<Self> {
                // SAFETY: each symbol is declared above with its libVLC 4 C signature.
                unsafe {
                    Ok(Self {
                        $($name: *library
                            .get(concat!(stringify!($name), "\0").as_bytes())
                            .context(stringify!($name))?,)*
                    })
                }
            }
        }
    };
}

libvlc_api! {
    libvlc_new: fn(c_int, *const *const c_char) -> *mut Instance;
    libvlc_release: fn(*mut Instance);
    libvlc_errmsg: fn() -> *const c_char;
    libvlc_get_version: fn() -> *const c_char;
    libvlc_media_new_path: fn(*const c_char) -> *mut Media;
    libvlc_media_release: fn(*mut Media);
    libvlc_media_add_option: fn(*mut Media, *const c_char);
    libvlc_media_get_stats: fn(*mut Media, *mut MediaStats) -> bool;
    libvlc_media_player_new_from_media:
        fn(*mut Instance, *mut Media, *const c_void, *mut c_void) -> *mut MediaPlayer;
    libvlc_media_player_release: fn(*mut MediaPlayer);
    libvlc_media_player_play: fn(*mut MediaPlayer) -> c_int;
    libvlc_media_player_stop_async: fn(*mut MediaPlayer) -> c_int;
    libvlc_media_player_get_time: fn(*mut MediaPlayer) -> i64;
    libvlc_media_player_get_tracklist: fn(*mut MediaPlayer, c_int, bool) -> *mut TrackList;
    libvlc_media_player_select_track: fn(*mut MediaPlayer, *const Track);
    libvlc_media_tracklist_count: fn(*const TrackList) -> usize;
    libvlc_media_tracklist_at: fn(*mut TrackList, usize) -> *mut Track;
    libvlc_media_tracklist_delete: fn(*mut TrackList);
    libvlc_video_set_output_callbacks: fn(
        *mut MediaPlayer,
        c_int,
        Option<SetupCb>,
        Option<CleanupCb>,
        Option<SetWindowCb>,
        Option<UpdateOutputCb>,
        Option<SwapCb>,
        Option<MakeCurrentCb>,
        *const c_void,
        Option<MetadataCb>,
        Option<SelectPlaneCb>,
        *mut c_void
    ) -> bool;
}

/// The libVLC libraries, core first.
const LIBRARIES: [&str; 2] = ["libvlccore.dll", "libvlc.dll"];

/// A loaded libVLC: its entry points, valid for as long as this value lives.
pub struct LibVlc {
    /// The resolved entry points.
    pub api: Api,
    _libraries: Vec<Library>,
}

impl LibVlc {
    /// Loads `libvlccore` then `libvlc` from the unpacked VLC 4 folder `root`.
    pub fn load(root: &Path) -> Result<Self> {
        let libraries = LIBRARIES
            .iter()
            .map(|name| {
                let path = root.join(name);
                // SAFETY: libVLC's initializers only set up its own globals.
                unsafe { Library::new(&path) }
                    .with_context(|| format!("loading {}", path.display()))
            })
            .collect::<Result<Vec<_>>>()?;
        let api = Api::resolve(&libraries[1])?;
        Ok(Self { api, _libraries: libraries })
    }

    /// The libVLC version string, such as `4.0.0-dev Otto Chriek`.
    pub fn version(&self) -> String {
        // SAFETY: libVLC returns a static NUL-terminated string.
        unsafe { c_string((self.api.libvlc_get_version)()) }
    }

    /// libVLC's last error message on this thread, for error reports.
    pub fn last_error(&self) -> String {
        // SAFETY: libVLC returns NULL or a NUL-terminated string owned by the thread.
        unsafe { c_string((self.api.libvlc_errmsg)()) }
    }
}

/// Copies a C string, treating NULL as empty.
///
/// # Safety
///
/// `text` is NULL or points to a NUL-terminated string.
unsafe fn c_string(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: the caller promises a NUL-terminated string.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::{MediaStats, OutputConfig, RenderConfig};

    /// The layouts the C compiler gives these structs on 64-bit Windows.
    #[test]
    fn the_structs_are_laid_out_as_in_c() {
        assert_eq!(size_of::<RenderConfig>(), 40);
        assert_eq!(offset_of!(RenderConfig, full_range), 12);
        assert_eq!(offset_of!(RenderConfig, colorspace), 16);
        assert_eq!(offset_of!(RenderConfig, device), 32);
        assert_eq!(size_of::<OutputConfig>(), 40);
        assert_eq!(offset_of!(OutputConfig, full_range), 16);
        assert_eq!(offset_of!(OutputConfig, orientation), 32);
        assert_eq!(offset_of!(MediaStats, displayed_pictures), 64);
        assert_eq!(size_of::<MediaStats>(), 104);
    }
}
