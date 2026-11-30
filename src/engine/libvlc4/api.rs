//! The libVLC 4 C API the backend calls, loaded at run time with `libloading`.
//!
//! libVLC 4 has no stable release: the signatures are those of VLC commit `a75e766d` (nightly of
//! 2026-11-29). [`LibVlc::load`] resolves every symbol, so a build that lacks one is refused
//! whole; a build that changed a signature is not noticed, so check `include/vlc/` of a new
//! nightly's commit before moving to it (`docs/libvlc4-migration.md`).

use std::ffi::{c_char, c_double, c_float, c_int, c_uint, c_void};
use std::path::Path;

use anyhow::{Context as _, Result};
use libloading::Library;

use super::parser_types::{ParserConfig, ThumbnailCallbacks, ThumbnailRequest};
use super::types::{
    ChapterDescription, CleanupCb, MakeCurrentCb, MediaStats, MediaTrack, MetadataCb,
    PlayerCallbacks, SelectPlaneCb, SetWindowCb, SetupCb, SwapCb, UpdateOutputCb,
};
use crate::engine::libvlc::borrowed_string;

/// Declares an opaque libVLC handle type.
macro_rules! opaque {
    ($($(#[$doc:meta])* $name:ident;)*) => {
        $($(#[$doc])* #[repr(C)] pub struct $name { _private: [u8; 0] })*
    };
}

opaque! {
    /// `libvlc_instance_t`.
    Instance;
    /// `libvlc_media_t`.
    Media;
    /// `libvlc_media_player_t`.
    MediaPlayer;
    /// `libvlc_media_tracklist_t`.
    TrackList;
    /// `libvlc_parser_t`.
    Parser;
    /// `libvlc_parser_task`.
    ParserTask;
    /// `libvlc_picture_t`.
    Picture;
}

type Player = *mut MediaPlayer;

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
    libvlc_free: fn(*mut c_void);
    libvlc_media_new_path: fn(*const c_char) -> *mut Media;
    libvlc_media_new_location: fn(*const c_char) -> *mut Media;
    libvlc_media_release: fn(*mut Media);
    libvlc_media_add_option: fn(*mut Media, *const c_char);
    libvlc_media_get_meta: fn(*mut Media, c_int) -> *mut c_char;
    libvlc_media_get_stats: fn(*mut Media, *mut MediaStats) -> bool;
    libvlc_media_player_new: fn(*mut Instance, *const PlayerCallbacks, *mut c_void) -> Player;
    libvlc_media_player_release: fn(Player);
    libvlc_media_player_set_media: fn(Player, *mut Media);
    libvlc_media_player_play: fn(Player) -> c_int;
    libvlc_media_player_set_pause: fn(Player, c_int);
    libvlc_media_player_stop_async: fn(Player) -> c_int;
    libvlc_media_player_set_time: fn(Player, i64, bool) -> c_int;
    libvlc_media_player_set_position: fn(Player, c_double, bool) -> c_int;
    libvlc_media_player_set_rate: fn(Player, c_float) -> c_int;
    libvlc_media_player_next_frame: fn(Player);
    libvlc_media_player_previous_frame: fn(Player);
    libvlc_media_player_get_tracklist: fn(Player, c_int, bool) -> *mut TrackList;
    libvlc_media_player_select_track: fn(Player, *const MediaTrack);
    libvlc_media_player_unselect_track_type: fn(Player, c_int);
    libvlc_media_player_get_full_chapter_descriptions:
        fn(Player, c_int, *mut *mut *mut ChapterDescription) -> c_int;
    libvlc_chapter_descriptions_release: fn(*mut *mut ChapterDescription, c_uint);
    libvlc_media_tracklist_count: fn(*const TrackList) -> usize;
    libvlc_media_tracklist_at: fn(*mut TrackList, usize) -> *mut MediaTrack;
    libvlc_media_tracklist_delete: fn(*mut TrackList);
    libvlc_audio_set_volume: fn(Player, c_int) -> c_int;
    libvlc_audio_set_mute: fn(Player, c_int);
    libvlc_video_set_output_callbacks: fn(
        Player,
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
    libvlc_parser_new: fn(*mut Instance, *const ParserConfig) -> *mut Parser;
    libvlc_parser_destroy: fn(*mut Parser);
    libvlc_parser_task_new_thumbnail: fn(
        *mut Parser,
        *const ThumbnailRequest,
        *const ThumbnailCallbacks,
        *mut c_void
    ) -> *mut ParserTask;
    libvlc_parser_submit: fn(*mut Parser, *mut ParserTask) -> c_int;
    libvlc_parser_cancel_request: fn(*mut Parser, *mut ParserTask) -> usize;
    libvlc_parser_task_release: fn(*mut ParserTask);
    libvlc_picture_get_buffer: fn(*const Picture, *mut usize) -> *const u8;
    libvlc_picture_get_stride: fn(*const Picture) -> c_uint;
    libvlc_picture_get_width: fn(*const Picture) -> c_uint;
    libvlc_picture_get_height: fn(*const Picture) -> c_uint;
}

/// The libVLC libraries, core first, so `libvlc.dll` binds to the core loaded beside it.
pub const LIBRARIES: [&str; 2] = ["libvlccore.dll", "libvlc.dll"];

/// A loaded libVLC 4: its entry points, valid for as long as this value lives.
pub struct LibVlc {
    /// The resolved entry points.
    pub api: Api,
    _libraries: Vec<Library>,
}

impl LibVlc {
    /// Loads `libvlccore` then `libvlc` from the unpacked VLC 4 folder `root` and resolves
    /// every symbol. On failure nothing stays loaded.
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
        unsafe { borrowed_string((self.api.libvlc_get_version)()) }.unwrap_or_default()
    }

    /// libVLC's last error message on this thread, for logs.
    pub fn last_error(&self) -> String {
        // SAFETY: libVLC returns NULL or a NUL-terminated string owned by the thread.
        unsafe { borrowed_string((self.api.libvlc_errmsg)()) }.unwrap_or_default()
    }

    /// Copies a string libVLC allocated for the caller, then frees it.
    ///
    /// # Safety
    ///
    /// `text` is NULL or a NUL-terminated string the caller owns and must `libvlc_free`.
    pub unsafe fn take_string(&self, text: *mut c_char) -> Option<String> {
        // SAFETY: the caller promises a NUL-terminated string or NULL.
        let copy = unsafe { borrowed_string(text) };
        if !text.is_null() {
            // SAFETY: the caller owns `text`, and it is freed exactly once.
            unsafe { (self.api.libvlc_free)(text.cast()) };
        }
        copy
    }
}
