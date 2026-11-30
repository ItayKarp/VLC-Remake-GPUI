//! Tests of the libVLC 4 frame grabber. Those against a real runtime are ignored by default,
//! like the backend's (`libvlc4/tests.rs` says how to run them).

use std::path::PathBuf;

use super::*;
use crate::engine::thumbnail::KEYFRAME_SLACK;

const BOUNDS: (u32, u32) = (480, 270);

fn test_video() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/spike-media/1080p60-h264.mp4")
}

/// How many bytes of `a` and `b` differ by more than a little.
fn difference(a: &[u8], b: &[u8]) -> usize {
    a.iter().zip(b).filter(|(a, b)| a.abs_diff(**b) > 24).count()
}

#[test]
fn a_picture_that_fits_is_kept_and_a_larger_one_is_shrunk() {
    let frame = |width: u32, height: u32| Frame {
        width,
        height,
        bgra: vec![7; (width * height) as usize * PIXEL],
    };
    let wide = fit(frame(480, 200), BOUNDS).expect("a frame");
    assert_eq!((wide.width, wide.height), (480, 200));
    let tall = fit(frame(480, 852), BOUNDS).expect("a frame");
    assert_eq!((tall.width, tall.height), (152, 270));
    assert_eq!(tall.bgra.len(), 152 * 270 * PIXEL);
    assert!(tall.bgra.iter().all(|&byte| byte == 7));
    let full = fit(frame(1920, 1080), BOUNDS).expect("a frame");
    assert_eq!((full.width, full.height), BOUNDS);
}

#[test]
#[ignore = "needs the libVLC 4 runtime and the S1.1 test media"]
fn the_parser_grabs_pictures_at_two_times_and_nothing_from_a_missing_file() {
    // SAFETY: the ignored libVLC tests run on one thread (`--test-threads 1`).
    assert!(unsafe { crate::engine::libvlc4::runtime::prepare_environment() });
    for slack in [KEYFRAME_SLACK, Duration::ZERO] {
        let mut grabber = LibVlc4Thumbnails::new(GrabSettings { bounds: BOUNDS, slack });
        let mut pictures = Vec::new();
        for secs in [10, 40] {
            let Grab::Frame(frame) = grabber.grab(&test_video(), Duration::from_secs(secs)) else {
                panic!("the test video has a picture at {secs} s");
            };
            assert_eq!((frame.width, frame.height), BOUNDS);
            pictures.push(frame.bgra);
        }
        assert_ne!(pictures[0], pictures[1], "a different time shows a different picture");
        let missing = test_video().with_extension("none");
        assert_eq!(grabber.grab(&missing, Duration::ZERO), Grab::Nothing);
    }
}

/// The pictures a player makes of the test video at `times`, in that order.
fn played(grabber: &mut LibVlc4Thumbnails, times: &[u64]) -> Vec<Vec<u8>> {
    let times: Vec<Duration> = times.iter().copied().map(Duration::from_secs).collect();
    let mut pictures = Vec::new();
    let started = Instant::now();
    grabber.grab_each(&test_video(), &times, &mut |at, grab| {
        let Grab::Frame(frame) = grab else { panic!("no picture at {at:?}") };
        assert_eq!((frame.width, frame.height), BOUNDS);
        pictures.push(frame.bgra);
        true
    });
    eprintln!("{} pictures from the player took {:?}", pictures.len(), started.elapsed());
    pictures
}

#[test]
#[ignore = "needs the libVLC 4 runtime, a graphics adapter and the S1.1 test media"]
fn many_pictures_come_from_a_player_and_show_the_times_asked() {
    // SAFETY: the ignored libVLC tests run on one thread (`--test-threads 1`).
    assert!(unsafe { crate::engine::libvlc4::runtime::prepare_environment() });
    // Slack for keyframes, but not for the player's late ones: the pictures come from the
    // player from the start, at the exact times.
    let settings = GrabSettings { bounds: BOUNDS, slack: KEYFRAME_SLACK };
    let mut grabber = LibVlc4Thumbnails::new(settings);
    // The same times twice, out of order as a strip is made and reached from different times.
    // 65 s is near the 70 s file's end: the player ends under the jump after it.
    let (first, second) = ([5, 45, 25, 65, 15, 55, 35, 10], [35, 10, 65, 5, 55, 25, 45, 15]);
    let (once, again) = (played(&mut grabber, &first), played(&mut grabber, &second));
    // A time's two pictures are within a few frames of each other, so more alike than it and
    // the picture shown before it: one from before the jump, or of a keyframe seconds away,
    // would be as unlike as those. The test card changes much from frame to frame (the two
    // come out at 0.5 to 0.7 of the others), so the totals are compared, not each time.
    let (mut near, mut far) = (0, 0);
    for (index, (at, picture)) in first.iter().zip(&once).enumerate().skip(1) {
        let same_time = &again[second.iter().position(|time| time == at).expect("asked twice")];
        near += difference(picture, same_time);
        far += difference(picture, &once[index - 1]);
    }
    eprintln!("{near} bytes differ between a time's two pictures, {far} from the ones before");
    assert!(near * 5 < far * 4, "the pictures are off: {near} against {far}");
}
