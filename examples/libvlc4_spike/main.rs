//! libVLC 4 spike (Windows): plays a file with a libVLC 4 nightly whose Direct3D 11 output
//! renders into a texture that GPUI draws, with GPUI controls on top. Nothing is copied to CPU
//! memory, and libVLC tone-maps HDR itself. Prints measurements once per second and a `RESULT`
//! line at the end. Findings are in `docs/adr/0001-playback-backend.md`.
//!
//! ```text
//! cargo run --release --example libvlc4_spike -- --seconds 30 movie.mkv
//! ```
//!
//! The runtime defaults to `vendor/libvlc4/windows-x64`: an unpacked `vlc-4.0.0-dev-win64`
//! nightly from <https://artifacts.videolan.org/vlc/nightly-win64-llvm/> (`libvlc.dll`,
//! `libvlccore.dll` and `plugins/`); `--libvlc DIR` points elsewhere. It needs GPUI's
//! `Window::paint_shared_texture`.

#[cfg(windows)]
mod d3d;
#[cfg(windows)]
mod libvlc;
#[cfg(windows)]
mod options;
#[cfg(windows)]
mod output;
#[cfg(windows)]
mod player;
#[cfg(windows)]
mod stats;
#[cfg(windows)]
#[path = "../video_spike/usage.rs"]
mod usage;
#[cfg(windows)]
mod view;

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    use std::sync::Arc;

    let options = options::Options::parse(std::env::args().skip(1))?;
    // SAFETY: no other thread exists yet, so nothing reads the environment concurrently.
    unsafe { std::env::set_var("VLC_PLUGIN_PATH", options.libvlc.join("plugins")) };
    let vlc = Arc::new(libvlc::LibVlc::load(&options.libvlc)?);
    println!("libVLC {}", vlc.version());
    gpui_platform::application().run(move |cx| {
        if let Err(error) = view::open(&options, vlc, cx) {
            eprintln!("{error:#}");
            cx.quit();
        }
    });
    Ok(())
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The libVLC 4 spike renders through Direct3D 11 and runs on Windows only.");
}
