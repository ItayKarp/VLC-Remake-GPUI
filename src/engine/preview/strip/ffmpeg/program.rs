//! Finds the FFmpeg program and starts it as a quiet helper.
//!
//! FFmpeg is looked for once per process: where [`PROGRAM_ENV`] says, else shipped with the
//! app (an `ffmpeg` folder beside the executable, or the executable's own folder), else on the
//! `PATH`. Without it the strip is made the other way.

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Names the FFmpeg program to use; set to a file that isn't there, FFmpeg counts as absent.
pub const PROGRAM_ENV: &str = "RVLC_FFMPEG";
/// The folder beside the executable a packaged app keeps FFmpeg in.
const BUNDLED_FOLDER: &str = "ffmpeg";
const NAME: &str = "ffmpeg";

static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();

/// The FFmpeg program, if there is one.
pub fn located() -> Option<&'static Path> {
    PROGRAM.get_or_init(locate).as_deref()
}

fn locate() -> Option<PathBuf> {
    if let Some(named) = env::var_os(PROGRAM_ENV).filter(|named| !named.is_empty()) {
        return Some(PathBuf::from(named)).filter(|program| program.is_file());
    }
    let name = format!("{NAME}{}", env::consts::EXE_SUFFIX);
    let beside = env::current_exe().ok().and_then(|exe| Some(exe.parent()?.to_path_buf()));
    let shipped = beside.iter().flat_map(|folder| [folder.join(BUNDLED_FOLDER), folder.clone()]);
    let on_path = env::var_os("PATH").map(|path| env::split_paths(&path).collect::<Vec<_>>());
    shipped
        .chain(on_path.into_iter().flatten())
        .map(|folder| folder.join(&name))
        .find(|program| program.is_file())
}

/// A command running `program` with no input, no console window of its own, and below the
/// app's priority, so the film that plays meanwhile comes first.
pub fn command(program: &Path) -> Command {
    let mut command = Command::new(program);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    quiet(&mut command);
    command
}

#[cfg(windows)]
fn quiet(command: &mut Command) {
    use std::os::windows::process::CommandExt as _;
    /// `CREATE_NO_WINDOW`: a console program started by a windowed app opens no console.
    const NO_WINDOW: u32 = 0x0800_0000;
    /// `BELOW_NORMAL_PRIORITY_CLASS`.
    const BELOW_NORMAL: u32 = 0x0000_4000;
    command.creation_flags(NO_WINDOW | BELOW_NORMAL);
}

#[cfg(not(windows))]
fn quiet(_: &mut Command) {}
