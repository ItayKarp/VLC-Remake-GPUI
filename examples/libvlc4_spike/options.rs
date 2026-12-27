//! Command-line options of the spike.

use std::path::PathBuf;

use anyhow::{Context as _, Result, bail};

const USAGE: &str = "usage: libvlc4_spike [--seconds N] [--start SECONDS] [--window WxH] \
                     [--subtitle INDEX] [--libvlc DIR] [--vlc-arg ARG]... FILE";

/// The libVLC 4 runtime the spike uses unless `--libvlc` says otherwise: an unpacked nightly.
const DEFAULT_LIBVLC: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/vendor/libvlc4/windows-x64");
/// How long a measurement runs.
const DEFAULT_SECONDS: u64 = 60;
/// The window's size in logical pixels.
const DEFAULT_WINDOW: (u32, u32) = (1280, 720);

/// Everything the command line can set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    /// The file to play.
    pub file: PathBuf,
    /// Seconds to play before printing the summary and quitting.
    pub seconds: u64,
    /// Where in the file playback starts, in seconds.
    pub start_seconds: u64,
    /// The window's width and height in logical pixels.
    pub window: (u32, u32),
    /// The subtitle track to turn on, counting from 0.
    pub subtitle: Option<usize>,
    /// The unpacked VLC 4 folder holding `libvlc.dll` and `plugins/`.
    pub libvlc: PathBuf,
    /// Extra libVLC arguments, such as `--avcodec-hw=none`.
    pub vlc_arguments: Vec<String>,
}

impl Options {
    /// Parses `arguments` (without the program name).
    pub fn parse(arguments: impl IntoIterator<Item = String>) -> Result<Self> {
        let mut options = Self {
            file: PathBuf::new(),
            seconds: DEFAULT_SECONDS,
            start_seconds: 0,
            window: DEFAULT_WINDOW,
            subtitle: None,
            libvlc: DEFAULT_LIBVLC.into(),
            vlc_arguments: Vec::new(),
        };
        let mut arguments = arguments.into_iter();
        while let Some(argument) = arguments.next() {
            let mut value =
                || arguments.next().with_context(|| format!("{argument} needs a value"));
            match argument.as_str() {
                "--seconds" => options.seconds = value()?.parse().context("--seconds")?,
                "--start" => options.start_seconds = value()?.parse().context("--start")?,
                "--window" => options.window = parse_window(&value()?)?,
                "--subtitle" => options.subtitle = Some(value()?.parse().context("--subtitle")?),
                "--libvlc" => options.libvlc = value()?.into(),
                "--vlc-arg" => options.vlc_arguments.push(value()?),
                flag if flag.starts_with("--") => bail!("unknown option {flag}\n{USAGE}"),
                _ => options.file = argument.into(),
            }
        }
        if options.file.as_os_str().is_empty() {
            bail!("no file given\n{USAGE}");
        }
        Ok(options)
    }
}

/// Reads `WIDTHxHEIGHT`, such as `1920x1080`.
fn parse_window(text: &str) -> Result<(u32, u32)> {
    let (width, height) = text.split_once('x').context("--window wants WIDTHxHEIGHT")?;
    Ok((width.parse().context("--window width")?, height.parse().context("--window height")?))
}

#[cfg(test)]
mod tests {
    use super::Options;

    fn parse(line: &str) -> anyhow::Result<Options> {
        Options::parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn a_file_alone_uses_the_defaults() {
        let options = parse("movie.mkv").unwrap();
        assert_eq!(options.file.to_str(), Some("movie.mkv"));
        assert_eq!((options.seconds, options.start_seconds), (60, 0));
        assert_eq!(options.window, (1280, 720));
        assert_eq!(options.subtitle, None);
        assert!(options.libvlc.ends_with("vendor/libvlc4/windows-x64"));
    }

    #[test]
    fn flags_are_read_and_libvlc_arguments_collected() {
        let options = parse(
            "--seconds 5 --start 600 --window 1920x1080 --subtitle 2 --vlc-arg --avcodec-hw=none \
             --vlc-arg -q a.mp4",
        )
        .unwrap();
        assert_eq!((options.seconds, options.start_seconds), (5, 600));
        assert_eq!(options.window, (1920, 1080));
        assert_eq!(options.subtitle, Some(2));
        assert_eq!(options.vlc_arguments, ["--avcodec-hw=none", "-q"]);
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(parse("").is_err());
        assert!(parse("--seconds").is_err());
        assert!(parse("--window 1920 a.mp4").is_err());
        assert!(parse("--frobnicate a.mp4").is_err());
    }
}
