//! Tests of the libVLC 4 frame grabber. Those against a real runtime are ignored by default,
//! like the backend's (`libvlc4/tests.rs` says how to run them).

use std::path::PathBuf;

use super::*;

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
    for keyframes in [true, false] {
        let mut grabber = LibVlc4Thumbnails::new(GrabSettings { bounds: BOUNDS, keyframes });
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

#[test]
#[ignore = "needs the libVLC 4 runtime, a graphics adapter and the S1.1 test media"]
fn many_pictures_come_from_a_player_and_show_the_times_asked() {
    // SAFETY: the ignored libVLC tests run on one thread (`--test-threads 1`).
    assert!(unsafe { crate::engine::libvlc4::runtime::prepare_environment() });
    // Keyframe pictures, as a long video's strip asks for: those come from the player.
    let settings = GrabSettings { bounds: BOUNDS, keyframes: true };
    let mut grabber = LibVlc4Thumbnails::new(settings);
    // Out of order, as a strip is made, and far enough apart to tell the pictures apart.
    let times: Vec<Duration> =
        [5, 45, 25, 65, 15, 55, 35, 10, 50, 30].map(Duration::from_secs).into();
    let mut played = Vec::new();
    let started = Instant::now();
    grabber.grab_each(&test_video(), &times, &mut |at, grab| {
        let Grab::Frame(frame) = grab else { panic!("no picture at {at:?}") };
        assert_eq!((frame.width, frame.height), BOUNDS);
        played.push((at, frame.bgra));
        true
    });
    eprintln!("{} pictures from the player took {:?}", played.len(), started.elapsed());
    assert_eq!(played.len(), times.len());
    // Each picture is nearer the parser's picture of its own time than of the time asked
    // before it: a picture from before the jump would be the other way round.
    for pair in played.windows(2) {
        let ((before, _), (at, picture)) = (&pair[0], &pair[1]);
        let Grab::Frame(own) = grabber.grab(&test_video(), *at) else { panic!("no picture") };
        let Grab::Frame(other) = grabber.grab(&test_video(), *before) else { panic!("no picture") };
        let (near, far) = (difference(picture, &own.bgra), difference(picture, &other.bgra));
        assert!(near < far, "the picture for {at:?} looks like {before:?}: {near} against {far}");
    }
}
