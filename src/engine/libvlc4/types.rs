//! The libVLC 4 structs, callback types and constants the backend reads and writes, each
//! mirroring its declaration in the headers of VLC commit `a75e766d` field for field.

use std::ffi::{c_char, c_double, c_float, c_int, c_uint, c_void};

use super::api::Media;

/// `libvlc_track_type_t`.
pub const TRACK_AUDIO: c_int = 0;
pub const TRACK_VIDEO: c_int = 1;
pub const TRACK_TEXT: c_int = 2;

/// `libvlc_state_t`.
pub const STATE_OPENING: c_int = 1;
pub const STATE_PLAYING: c_int = 2;
pub const STATE_PAUSED: c_int = 3;
pub const STATE_STOPPED: c_int = 4;
pub const STATE_ERROR: c_int = 6;

/// `libvlc_stopping_reason_t`.
pub const STOPPING_ERROR: c_int = 0;
pub const STOPPING_EOS: c_int = 1;

/// `libvlc_capability_t` bits.
pub const CAPABILITY_SEEK: c_int = 0x01;
pub const CAPABILITY_PAUSE: c_int = 0x02;

/// `libvlc_meta_Title`, `libvlc_meta_Artist` and `libvlc_meta_Album`.
pub const META_TITLE: c_int = 0;
pub const META_ARTIST: c_int = 1;
pub const META_ALBUM: c_int = 4;

/// `libvlc_video_orient_left_top`: it and the three after it swap width and height.
pub const FIRST_TRANSPOSED_ORIENTATION: c_int = 4;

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

/// A callback slot the backend leaves empty.
type Unused = Option<unsafe extern "C" fn()>;
/// A callback that gets only the opaque pointer.
type Plain = Option<unsafe extern "C" fn(*mut c_void)>;
/// A callback about a media.
type AboutMedia = Option<unsafe extern "C" fn(*mut c_void, *mut Media)>;

/// `struct libvlc_media_player_cbs`, version 0: what the player reports. libVLC keeps the
/// pointer, so the table must outlive the player.
#[repr(C)]
pub struct PlayerCallbacks {
    pub version: u32,
    pub on_media_changed: AboutMedia,
    /// The media stops: a `libvlc_stopping_reason_t`.
    pub on_media_stopping: Option<unsafe extern "C" fn(*mut c_void, *mut Media, c_int)>,
    /// A `libvlc_state_t`.
    pub on_state_changed: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
    /// The buffer's fill, 0.0 to 1.0.
    pub on_buffering_changed: Option<unsafe extern "C" fn(*mut c_void, c_float)>,
    pub on_rate_changed: Unused,
    /// The old and new `libvlc_capability_t` bits.
    pub on_capabilities_changed: Option<unsafe extern "C" fn(*mut c_void, c_int, c_int)>,
    /// The time in microseconds and the position, 0.0 to 1.0.
    pub on_position_changed: Option<unsafe extern "C" fn(*mut c_void, i64, c_double)>,
    /// The length in microseconds, or 0.
    pub on_length_changed: Option<unsafe extern "C" fn(*mut c_void, i64)>,
    /// A list action, a track type and the track's id.
    pub on_track_list_changed:
        Option<unsafe extern "C" fn(*mut c_void, c_int, c_int, *const c_char)>,
    /// A track type, the unselected id and the selected id.
    pub on_track_selection_changed:
        Option<unsafe extern "C" fn(*mut c_void, c_int, *const c_char, *const c_char)>,
    pub on_program_list_changed: Unused,
    pub on_program_selection_changed: Unused,
    pub on_titles_changed: Plain,
    pub on_title_selection_changed: Unused,
    pub on_chapter_selection_changed: Unused,
    pub on_recording_changed: Unused,
    pub on_screenshot_taken: Unused,
    pub on_media_parsed: AboutMedia,
    pub on_media_meta_changed: AboutMedia,
    pub on_media_subitems_changed: Unused,
    pub on_media_attachments_added: Unused,
    /// 0 when the frame shows, a negative `errno` otherwise.
    pub on_next_frame_status: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
    pub on_prev_frame_status: Option<unsafe extern "C" fn(*mut c_void, c_int)>,
    /// How many video outputs are open.
    pub on_vout_changed: Option<unsafe extern "C" fn(*mut c_void, c_uint)>,
    pub on_cork_changed: Option<unsafe extern "C" fn(*mut c_void, bool)>,
    pub on_audio_volume_changed: Unused,
    pub on_audio_mute_changed: Unused,
    pub on_audio_device_changed: Option<unsafe extern "C" fn(*mut c_void, *const c_char)>,
}

/// `libvlc_media_track_t`.
#[repr(C)]
pub struct MediaTrack {
    pub codec: u32,
    pub original_fourcc: u32,
    pub id: c_int,
    /// A `libvlc_track_type_t`.
    pub kind: c_int,
    pub profile: c_int,
    pub level: c_int,
    /// The kind's details; which member is valid depends on `kind`.
    pub detail: TrackDetail,
    pub bitrate: c_uint,
    pub language: *mut c_char,
    pub description: *mut c_char,
    pub string_id: *const c_char,
    pub id_stable: bool,
    pub name: *mut c_char,
    /// Whether the player plays it; only set in a player's track list.
    pub selected: bool,
}

/// The union in `libvlc_media_track_t`: one pointer, to the details of the track's kind. Each
/// may be NULL.
#[repr(C)]
#[derive(Clone, Copy)]
pub union TrackDetail {
    pub audio: *mut AudioTrack,
    pub video: *mut VideoTrack,
    /// `libvlc_subtitle_track_t`; unread.
    pub subtitle: *mut c_void,
}

/// `libvlc_audio_track_t`.
#[repr(C)]
pub struct AudioTrack {
    pub channels: c_uint,
    pub rate: c_uint,
}

/// `libvlc_video_track_t`.
#[repr(C)]
pub struct VideoTrack {
    pub height: c_uint,
    pub width: c_uint,
    pub sar_num: c_uint,
    pub sar_den: c_uint,
    pub frame_rate_num: c_uint,
    pub frame_rate_den: c_uint,
    /// A `libvlc_video_orient_t`.
    pub orientation: c_int,
    pub projection: c_int,
    /// `libvlc_video_viewpoint_t`: yaw, pitch, roll and field of view.
    pub pose: [c_float; 4],
    pub multiview: c_int,
}

/// `libvlc_chapter_description_t`.
#[repr(C)]
pub struct ChapterDescription {
    /// Start, in microseconds.
    pub time_offset: i64,
    /// Length, in microseconds.
    pub duration: i64,
    pub name: *mut c_char,
}

/// `libvlc_media_stats_t`.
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
    /// The rendering `DXGI_FORMAT`, for Direct3D 11.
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
/// `libvlc_video_output_set_window_cb`; the three mouse reporters are unused.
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

#[cfg(test)]
mod tests {
    use std::mem::{offset_of, size_of};

    use super::*;

    /// The layouts the C compiler gives the player's structs on 64-bit Windows.
    #[test]
    fn the_player_structs_are_laid_out_as_in_c() {
        assert_eq!(size_of::<PlayerCallbacks>(), 8 + 28 * 8);
        assert_eq!(offset_of!(PlayerCallbacks, on_media_changed), 8);
        assert_eq!(offset_of!(PlayerCallbacks, on_audio_device_changed), 8 + 27 * 8);
        assert_eq!(size_of::<MediaTrack>(), 88);
        assert_eq!(offset_of!(MediaTrack, detail), 24);
        assert_eq!(offset_of!(MediaTrack, language), 40);
        assert_eq!(offset_of!(MediaTrack, selected), 80);
        assert_eq!(size_of::<VideoTrack>(), 52);
        assert_eq!(offset_of!(VideoTrack, orientation), 24);
        assert_eq!(size_of::<ChapterDescription>(), 24);
    }

    /// The same for the video output's structs and the counters.
    #[test]
    fn the_output_structs_are_laid_out_as_in_c() {
        assert_eq!(size_of::<RenderConfig>(), 40);
        assert_eq!(offset_of!(RenderConfig, device), 32);
        assert_eq!(size_of::<OutputConfig>(), 40);
        assert_eq!(offset_of!(OutputConfig, orientation), 32);
        assert_eq!(offset_of!(MediaStats, displayed_pictures), 64);
        assert_eq!(size_of::<MediaStats>(), 104);
    }
}
