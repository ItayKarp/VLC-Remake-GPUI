//! What one FFmpeg helper is told: the points of the file to visit, how to decode and shrink
//! the keyframe at each, and how its pictures' names say which point they belong to.
//!
//! The points go in a concat script: the same file once per point, entered at the point
//! (FFmpeg seeks to the keyframe before it) and left a millisecond later, with only keyframes
//! decoded. Each entry is declared [`SLOT`] long, and FFmpeg keeps its timestamps (`-copyts`),
//! so a picture's timestamp is its point's slot plus how far before the point its keyframe
//! lies. The pictures are JPEG files named by that timestamp in milliseconds ([`landed`] reads
//! it back): which point, and the exact time the picture shows.

use std::ffi::OsString;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use super::workers::Worker;

/// The length each point's entry is declared to have. Keyframes are never this far apart, so
/// a timestamp names its entry without doubt.
const SLOT: Duration = Duration::from_secs(1000);
/// How long after a point its entry is left: long enough to hold the keyframe at the point.
const WINDOW: Duration = Duration::from_millis(1);
/// The JPEG quality FFmpeg writes at (2 best to 31 worst).
const QUALITY: &str = "4";
/// HDR to SDR after shrinking: to linear light, tone-mapped, then BT.709 colours as JPEG keeps
/// them (BT.601 matrix, full range).
const TONE_MAP: &str = "zscale=t=linear:npl=100,format=gbrpf32le,tonemap=hable,\
                        zscale=p=bt709:t=bt709:m=470bg:r=pc";

/// The concat script visiting `times` of the file at `path`, whose timestamps start at `start`.
pub fn list(path: &Path, times: &[Duration], start: Duration) -> String {
    // Inside single quotes only the quote itself needs escaping.
    let file = path.to_string_lossy().replace('\'', "'\\''");
    let mut script = String::from("ffconcat version 1.0\n");
    for &time in times {
        let enter = time + start;
        // Writing to a string can't fail.
        let _ = writeln!(script, "file '{file}'");
        let _ = writeln!(script, "duration {}", SLOT.as_secs());
        let _ = writeln!(script, "inpoint {:.3}", enter.as_secs_f64());
        let _ = writeln!(script, "outpoint {:.3}", (enter + WINDOW).as_secs_f64());
    }
    script
}

/// FFmpeg's arguments for `worker` to make the pictures of the script at `list`, at most
/// `bounds` large, into the folder `pictures`; `hdr` tone-maps them.
pub fn arguments(
    worker: Worker,
    hdr: bool,
    bounds: (u32, u32),
    list: &Path,
    pictures: &Path,
) -> Vec<OsString> {
    let decode: &[&str] = match worker {
        Worker::Cpu => &["-threads", "2"],
        Worker::Gpu => &["-hwaccel", "d3d11va"],
    };
    let filter = filter(hdr, bounds);
    let head = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y", "-copyts"];
    let input = ["-skip_frame", "nokey", "-f", "concat", "-safe", "0", "-i"];
    let output = [
        "-an",
        "-sn",
        "-dn",
        "-vf",
        &filter,
        "-fps_mode",
        "passthrough",
        "-enc_time_base",
        "filter",
        "-frame_pts",
        "1",
        "-q:v",
        QUALITY,
    ];
    let text = |words: &[&str]| words.iter().map(OsString::from).collect::<Vec<_>>();
    let mut arguments = text(&head);
    arguments.extend(text(decode));
    arguments.extend(text(&input));
    arguments.push(list.into());
    arguments.extend(text(&output));
    arguments.push(pictures.join("%d.jpg").into());
    arguments
}

/// The filters: shrink to fit `bounds` keeping the shape, to the colours a JPEG holds, with
/// timestamps in milliseconds.
fn filter(hdr: bool, (width, height): (u32, u32)) -> String {
    let fit = format!(
        "scale=w={width}:h={height}:force_original_aspect_ratio=decrease:force_divisible_by=2"
    );
    let colors = if hdr {
        format!("{fit},{TONE_MAP}")
    } else {
        format!("{fit}:out_color_matrix=bt601:out_range=pc")
    };
    format!("{colors},format=yuvj420p,settb=1/1000")
}

/// What a picture named by the timestamp `millis` shows: which of `times` it was made for,
/// and the time of the keyframe it is. `None` for a name that fits no point.
pub fn landed(millis: i64, times: &[Duration]) -> Option<(usize, Duration)> {
    let slot = i64::try_from(SLOT.as_millis()).ok()?;
    // The keyframe lies before its point, so the timestamp is at or a little before the slot.
    let index = (millis + slot / 2).div_euclid(slot);
    let asked = *times.get(usize::try_from(index).ok()?)?;
    let early = index * slot - millis;
    let time = match u64::try_from(early) {
        Ok(early) => asked.saturating_sub(Duration::from_millis(early)),
        Err(_) => asked + Duration::from_millis(early.unsigned_abs()),
    };
    Some((index as usize, time))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    #[test]
    fn the_script_enters_the_file_at_every_point_a_slot_apart() {
        let script = list(Path::new("D:/it's a film.mkv"), &[secs(5), secs(45)], Duration::ZERO);
        let expected = "ffconcat version 1.0\n\
                        file 'D:/it'\\''s a film.mkv'\nduration 1000\ninpoint 5.000\noutpoint 5.001\n\
                        file 'D:/it'\\''s a film.mkv'\nduration 1000\ninpoint 45.000\noutpoint 45.001\n";
        assert_eq!(script, expected);
        let shifted = list(Path::new("a.ts"), &[secs(5)], Duration::from_millis(1400));
        assert!(shifted.contains("inpoint 6.400\noutpoint 6.401\n"), "{shifted}");
    }

    #[test]
    fn a_picture_s_name_says_its_point_and_where_its_keyframe_is() {
        let times = [secs(5), secs(45), secs(25)];
        // Keyframes 4.1667 s apart: before 5 s at 4.167, before 45 s at 41.667, at 25 s.
        assert_eq!(landed(-833, &times), Some((0, Duration::from_millis(4167))));
        assert_eq!(landed(996_667, &times), Some((1, Duration::from_millis(41_667))));
        assert_eq!(landed(2_000_000, &times), Some((2, secs(25))));
        assert_eq!(landed(2_000_001, &times), Some((2, Duration::from_millis(25_001))));
        assert_eq!(landed(3_000_000, &times), None, "a fourth point was never asked");
        assert_eq!(landed(-600_000, &times), None);
        assert_eq!(landed(-9000, &[secs(5)]), Some((0, Duration::ZERO)), "never before the start");
    }

    #[test]
    fn the_arguments_decode_keyframes_only_and_tone_map_hdr() {
        let words = |worker, hdr| {
            arguments(worker, hdr, (480, 270), Path::new("list.txt"), Path::new("out"))
                .into_iter()
                .map(|word| word.to_string_lossy().into_owned())
                .collect::<Vec<_>>()
        };
        let cpu = words(Worker::Cpu, false);
        assert!(cpu.windows(2).any(|pair| pair == ["-threads", "2"]), "{cpu:?}");
        assert!(cpu.windows(2).any(|pair| pair == ["-skip_frame", "nokey"]));
        assert!(cpu.contains(&"-copyts".to_owned()) && cpu.contains(&"list.txt".to_owned()));
        assert!(cpu.last().is_some_and(|last| last.ends_with("%d.jpg")));
        let sdr = &cpu[cpu.iter().position(|word| word == "-vf").expect("a filter") + 1];
        assert!(sdr.starts_with("scale=w=480:h=270:") && !sdr.contains("tonemap"), "{sdr}");
        let gpu = words(Worker::Gpu, true);
        assert!(gpu.windows(2).any(|pair| pair == ["-hwaccel", "d3d11va"]));
        assert!(gpu.iter().any(|word| word.contains("tonemap=hable")));
    }
}
