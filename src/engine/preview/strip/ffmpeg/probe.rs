//! Asks FFmpeg what a file holds before pictures are made of it: whether it has video FFmpeg
//! can read, when its timestamps start, and whether the video is HDR (which is tone-mapped).

use std::path::Path;
use std::time::Duration;

use super::program;

/// What FFmpeg said of a file's video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Probe {
    /// The file's first timestamp: its times count from there.
    pub start: Duration,
    /// Whether the video is HDR (PQ or HLG).
    pub hdr: bool,
}

/// Probes the file at `path` with the FFmpeg at `program`; `None` when FFmpeg can't run, can't
/// read the file, or finds no video in it.
pub fn probe(program: &Path, path: &Path) -> Option<Probe> {
    // With no output named FFmpeg describes the input on its error stream and gives up.
    let described =
        program::command(program).arg("-hide_banner").arg("-i").arg(path).output().ok()?;
    parse(&String::from_utf8_lossy(&described.stderr))
}

/// Reads FFmpeg's description of an input: its `Duration: …, start: 0.000000` line and its
/// first `Video:` stream that is not a cover picture.
fn parse(described: &str) -> Option<Probe> {
    let video = described
        .lines()
        .find(|line| line.contains(": Video:") && !line.contains("(attached pic)"))?;
    let hdr = ["smpte2084", "arib-std-b67"].iter().any(|transfer| video.contains(transfer));
    let start = described
        .lines()
        .find_map(|line| line.split_once("start: "))
        .and_then(|(_, rest)| rest.split(',').next()?.trim().parse::<f64>().ok())
        .filter(|start| start.is_finite() && *start > 0.)
        .map_or(Duration::ZERO, Duration::from_secs_f64);
    Some(Probe { start, hdr })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILM: &str = "Input #0, matroska,webm, from 'film.mkv':
  Duration: 02:35:26.62, start: 0.000000, bitrate: 65167 kb/s
  Stream #0:0(eng): Video: hevc (Main 10), yuv420p10le(tv, bt2020nc/bt2020/smpte2084), 3840x2160
  Stream #0:1(eng): Audio: truehd, 48000 Hz, 7.1, s32 (24 bit) (default)
At least one output file must be specified";

    #[test]
    fn a_film_is_video_from_zero_and_hdr_by_its_transfer() {
        assert_eq!(parse(FILM), Some(Probe { start: Duration::ZERO, hdr: true }));
        let hlg = FILM.replace("smpte2084", "arib-std-b67");
        assert_eq!(parse(&hlg).map(|probe| probe.hdr), Some(true));
        let sdr = FILM.replace("bt2020nc/bt2020/smpte2084", "bt709");
        assert_eq!(parse(&sdr).map(|probe| probe.hdr), Some(false));
    }

    #[test]
    fn a_recording_starts_where_its_timestamps_do() {
        let recording = "  Duration: 00:30:00.00, start: 1.400000, bitrate: 8000 kb/s
  Stream #0:0[0x100]: Video: h264 (High), yuv420p(tv, bt709), 1920x1080, 25 fps";
        let probe = parse(recording).expect("video");
        assert_eq!(probe.start, Duration::from_millis(1400));
    }

    #[test]
    fn audio_a_cover_picture_and_an_unreadable_file_have_no_video() {
        let song = "  Duration: 00:03:10.00, start: 0.000000, bitrate: 900 kb/s
  Stream #0:0: Audio: flac, 44100 Hz, stereo, s16
  Stream #0:1: Video: mjpeg (Baseline), yuvj420p, 600x600, 90k tbr (attached pic)";
        assert_eq!(parse(song), None);
        assert_eq!(parse("film.mkv: Invalid data found when processing input"), None);
        assert_eq!(parse(""), None);
    }
}
