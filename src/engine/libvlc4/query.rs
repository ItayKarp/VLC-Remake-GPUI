//! Reads what libVLC knows about the open media (tracks, video size, chapters, metadata) and
//! sends it to the player, on the worker thread.

use std::ffi::{c_int, c_uint};
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::types::{
    FIRST_TRANSPOSED_ORIENTATION, META_ALBUM, META_ARTIST, META_TITLE, MediaTrack, TRACK_AUDIO,
    TRACK_TEXT, TRACK_VIDEO,
};
use super::worker::{Refresh, Worker};
use crate::engine::backend::BackendEvent;
use crate::engine::language::Language;
use crate::engine::libvlc::borrowed_string;
use crate::engine::media_info::{Chapter, Metadata, VideoSize};
use crate::engine::tracks::{Track, TrackId, TrackKind, Tracks, codec};

/// The chapters of the current title, for `libvlc_media_player_get_full_chapter_descriptions`.
const CURRENT_TITLE: c_int = -1;
/// The word a forced track's title carries.
const FORCED: &str = "forced";

/// The `libvlc_track_type_t` of `kind`.
pub(super) fn track_type(kind: TrackKind) -> c_int {
    match kind {
        TrackKind::Audio => TRACK_AUDIO,
        TrackKind::Video => TRACK_VIDEO,
        TrackKind::Subtitle => TRACK_TEXT,
    }
}

impl Worker {
    /// Reads `what` again and sends it to the player.
    pub(super) fn refresh(&mut self, what: Refresh) {
        match what {
            Refresh::Tracks => self.send_tracks(),
            Refresh::Chapters => self.send_chapters(),
            Refresh::Metadata => self.send_metadata(),
            Refresh::Everything => {
                self.send_tracks();
                self.send_chapters();
                self.send_metadata();
            }
        }
    }

    /// Calls `read` with each track of `kind` the player lists.
    pub(super) fn for_each_track(&self, kind: TrackKind, mut read: impl FnMut(&MediaTrack)) {
        let api = &self.vlc.api;
        // SAFETY: the player is live; the list is checked for NULL, read within its length
        // and deleted once. Its tracks live as long as it does.
        unsafe {
            let list = (api.libvlc_media_player_get_tracklist)(
                self.handles.player,
                track_type(kind),
                false,
            );
            if list.is_null() {
                return;
            }
            for index in 0..(api.libvlc_media_tracklist_count)(list) {
                if let Some(track) = (api.libvlc_media_tracklist_at)(list, index).as_ref() {
                    read(track);
                }
            }
            (api.libvlc_media_tracklist_delete)(list);
        }
    }

    /// How long one frame of the video that plays lasts, when its track says.
    pub(super) fn frame_time(&self) -> Option<Duration> {
        let mut frame = None;
        self.for_each_track(TrackKind::Video, |listed| {
            // SAFETY: a listed video track's detail is NULL or its video details.
            let video = unsafe { listed.detail.video.as_ref() };
            if let (true, Some(video)) = (listed.selected, video) {
                frame = frame_time(video.frame_rate_num, video.frame_rate_den);
            }
        });
        frame
    }

    /// Sends the tracks, the selection and the video's size. Not while the media stops: libVLC
    /// then takes its tracks away one by one, and the player keeps the last full list.
    fn send_tracks(&mut self) {
        self.shared.tracks_asked.store(false, Ordering::Relaxed);
        if !self.shared.is_live() {
            return;
        }
        let mut tracks = Tracks::default();
        let mut size = None;
        for kind in [TrackKind::Audio, TrackKind::Video, TrackKind::Subtitle] {
            self.for_each_track(kind, |listed| {
                // SAFETY: the list holds live tracks whose details match their kind.
                let (track, shown_at) = unsafe { describe(kind, listed) };
                let selected = listed.selected.then_some(track.id);
                tracks.select(kind, selected.or(tracks.selected(kind)));
                size = size.or(shown_at.filter(|_| listed.selected));
                tracks.all.push(track);
            });
        }
        self.had_tracks |= !tracks.all.is_empty();
        self.shared.send(BackendEvent::Tracks(tracks));
        if let Some(size) = size {
            self.output.set_video(size);
        }
        self.shared.send(BackendEvent::VideoSize(size));
    }

    fn send_chapters(&self) {
        let api = &self.vlc.api;
        let mut list = std::ptr::null_mut();
        // SAFETY: the player is live; libVLC fills `list` with `count` entries we release.
        let count = unsafe {
            (api.libvlc_media_player_get_full_chapter_descriptions)(
                self.handles.player,
                CURRENT_TITLE,
                &raw mut list,
            )
        };
        let mut chapters = Vec::new();
        if count > 0 && !list.is_null() {
            // SAFETY: libVLC returned `count` live entries, released right after reading.
            unsafe {
                for &chapter in std::slice::from_raw_parts(list, count as usize) {
                    chapters.push(Chapter {
                        title: borrowed_string((*chapter).name),
                        start: Duration::from_micros((*chapter).time_offset.max(0) as u64),
                    });
                }
                (api.libvlc_chapter_descriptions_release)(list, count as u32);
            }
        }
        self.shared.send(BackendEvent::Chapters(chapters));
    }

    fn send_metadata(&self) {
        if self.media.is_null() {
            return;
        }
        // SAFETY: the media is live; `get_meta` returns a string we own, or NULL.
        let tag = |kind| unsafe {
            self.vlc.take_string((self.vlc.api.libvlc_media_get_meta)(self.media, kind))
        };
        let metadata =
            Metadata { title: tag(META_TITLE), artist: tag(META_ARTIST), album: tag(META_ALBUM) };
        self.shared.send(BackendEvent::Metadata(metadata));
    }
}

/// The engine's track for `listed`, and the size it shows at when it is video.
///
/// # Safety
///
/// `listed` is a live track of `kind`: its strings are NULL or NUL-terminated, and its detail
/// is NULL or the details of that kind.
unsafe fn describe(kind: TrackKind, listed: &MediaTrack) -> (Track, Option<VideoSize>) {
    // SAFETY: the caller's promise.
    let (title, language, audio, video) = unsafe {
        let audio = if kind == TrackKind::Audio { listed.detail.audio.as_ref() } else { None };
        let video = if kind == TrackKind::Video { listed.detail.video.as_ref() } else { None };
        (borrowed_string(listed.description), borrowed_string(listed.language), audio, video)
    };
    let track = Track {
        forced: title.as_deref().is_some_and(says_forced),
        title,
        language: language.as_deref().and_then(Language::parse),
        codec: codec::name(listed.codec),
        channels: audio.map(|audio| audio.channels).filter(|channels| *channels > 0),
        ..Track::new(TrackId(listed.id), kind)
    };
    let size = video.and_then(|video| {
        let turned = video.orientation >= FIRST_TRANSPOSED_ORIENTATION;
        VideoSize::displayed((video.width, video.height), (video.sar_num, video.sar_den), turned)
    });
    (track, size)
}

/// The length of one frame at `frames` in `seconds`; `None` for a rate libVLC doesn't know.
fn frame_time(frames: c_uint, seconds: c_uint) -> Option<Duration> {
    (frames > 0 && seconds > 0).then(|| Duration::from_secs(seconds.into()) / frames)
}

fn says_forced(title: &str) -> bool {
    title.split(|c: char| !c.is_alphanumeric()).any(|word| word.eq_ignore_ascii_case(FORCED))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_naming_forced_marks_the_track() {
        assert!(says_forced("English (Forced)"));
        assert!(!says_forced("Reinforced concrete"));
    }

    #[test]
    fn a_frame_lasts_the_inverse_of_the_frame_rate() {
        assert_eq!(frame_time(25, 1), Some(Duration::from_millis(40)));
        assert_eq!(frame_time(30_000, 1001), Some(Duration::from_nanos(33_366_666)));
        assert_eq!(frame_time(0, 1), None);
        assert_eq!(frame_time(25, 0), None);
    }

    #[test]
    fn track_kinds_map_to_libvlc_types() {
        assert_eq!(track_type(TrackKind::Audio), 0);
        assert_eq!(track_type(TrackKind::Video), 1);
        assert_eq!(track_type(TrackKind::Subtitle), 2);
    }
}
