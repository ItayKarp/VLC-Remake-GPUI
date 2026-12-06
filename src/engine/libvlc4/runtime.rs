//! Finds the libVLC 4 runtime and decides, once per process, whether to play through it.
//!
//! A process can hold only one libVLC: both versions ship `libvlc.dll` and `libvlccore.dll`
//! (Windows binds imports to a loaded module of the same name) and both read
//! `VLC_PLUGIN_PATH`. So the choice is made at the start of `main`, by loading the libraries
//! and resolving every symbol the backend calls. A runtime that is missing or refused leaves
//! the process to libVLC 3.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use super::api::{LIBRARIES, LibVlc};
use crate::engine::libvlc::runtime::PLUGIN_PATH_ENV;

/// Points at an unpacked VLC 4 folder (`libvlc.dll`, `libvlccore.dll` and `plugins/`).
pub const RUNTIME_ENV: &str = "RVLC_LIBVLC4_DIR";
/// Set to [`LIBVLC_3`] to play through libVLC 3 even where a libVLC 4 runtime is found.
pub const VERSION_ENV: &str = "RVLC_LIBVLC";
const LIBVLC_3: &str = "3";
/// The folder beside the executable a packaged app keeps the runtime in.
const BUNDLED_FOLDER: &str = "libvlc4";
/// The runtime's folder of plugins.
const PLUGINS_FOLDER: &str = "plugins";
/// libVLC's plugin cache, in the plugin folder: what each plugin holds, so that libVLC needn't
/// load a plugin to know.
const PLUGIN_CACHE: &str = "plugins.dat";

/// What the process plays through, decided by [`prepare_environment`].
enum Choice {
    /// libVLC 4, loaded from this folder.
    Chosen(Arc<LibVlc>, PathBuf),
    /// A runtime was found in this folder but can't be used, for this reason.
    Refused(PathBuf, String),
    /// No runtime was found, or libVLC 3 was asked for.
    Absent,
}

static CHOICE: OnceLock<Choice> = OnceLock::new();

/// Loads the libVLC 4 runtime if there is one and points libVLC at its plugins. `true` when
/// the process plays through libVLC 4 from now on.
///
/// # Safety
///
/// No other thread may read or write the environment during the call: call it at the start of
/// `main`, before any thread starts.
pub unsafe fn prepare_environment() -> bool {
    let choice = CHOICE.get_or_init(|| locate().map_or(Choice::Absent, |root| load(&root)));
    let Choice::Chosen(_, root) = choice else { return false };
    // SAFETY: the caller promises no other thread touches the environment now.
    unsafe { env::set_var(PLUGIN_PATH_ENV, root.join(PLUGINS_FOLDER)) };
    true
}

/// Whether the runtime the process plays through has no plugin cache, as the nightly's ZIP
/// comes. libVLC then loads every plugin when its first instance starts, and writes a cache
/// only when asked to.
pub fn lacks_plugin_cache() -> bool {
    match CHOICE.get() {
        Some(Choice::Chosen(_, root)) => !holds_plugin_cache(root),
        Some(Choice::Refused(..) | Choice::Absent) | None => false,
    }
}

fn holds_plugin_cache(root: &Path) -> bool {
    root.join(PLUGINS_FOLDER).join(PLUGIN_CACHE).is_file()
}

/// The loaded libVLC 4, when the process plays through it.
pub fn chosen() -> Option<Arc<LibVlc>> {
    match CHOICE.get()? {
        Choice::Chosen(vlc, _) => Some(vlc.clone()),
        Choice::Refused(..) | Choice::Absent => None,
    }
}

/// Logs what was decided; call it once logging is set up.
pub fn log_choice() {
    match CHOICE.get() {
        Some(Choice::Chosen(vlc, root)) => {
            tracing::info!("libvlc4: playing through {} from {}", vlc.version(), root.display());
        }
        Some(Choice::Refused(root, error)) => log_refusal(root, error),
        Some(Choice::Absent) | None => {}
    }
}

fn log_refusal(root: &Path, error: &str) {
    let root = root.display();
    tracing::warn!(
        "libvlc4: the runtime in {root} can't be used ({error}); playing through libVLC 3"
    );
}

fn load(root: &Path) -> Choice {
    match LibVlc::load(root) {
        Ok(vlc) => Choice::Chosen(Arc::new(vlc), root.to_owned()),
        Err(error) => Choice::Refused(root.to_owned(), format!("{error:#}")),
    }
}

/// The runtime to use: [`RUNTIME_ENV`], else the one shipped beside the executable, else (in
/// debug builds) the repository's `vendor/libvlc4`. `None` when [`VERSION_ENV`] asks for
/// libVLC 3 or no folder holds the libraries.
fn locate() -> Option<PathBuf> {
    if env::var_os(VERSION_ENV).is_some_and(|version| version == LIBVLC_3) {
        return None;
    }
    let named = env::var_os(RUNTIME_ENV).map(PathBuf::from);
    let bundled = env::current_exe().ok().and_then(|exe| Some(exe.parent()?.join(BUNDLED_FOLDER)));
    let vendored = cfg!(debug_assertions).then(vendored_root);
    named.into_iter().chain(bundled).chain(vendored).find(|root| holds_runtime(root))
}

fn holds_runtime(root: &Path) -> bool {
    LIBRARIES.iter().all(|name| root.join(name).is_file())
}

/// The runtime unpacked into the repository for development: `vendor/libvlc4/windows-x64`.
fn vendored_root() -> PathBuf {
    let arch = match env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("vendor/libvlc4")
        .join(format!("{}-{arch}", env::consts::OS))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_folder_holds_a_runtime_only_with_both_libraries() {
        let dir = env::temp_dir().join(format!("rvlc-libvlc4-runtime-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(!holds_runtime(&dir));
        fs::write(dir.join(LIBRARIES[0]), b"").unwrap();
        assert!(!holds_runtime(&dir), "the core alone is not a runtime");
        fs::write(dir.join(LIBRARIES[1]), b"").unwrap();
        assert!(holds_runtime(&dir));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_runtime_holds_a_plugin_cache_once_the_file_is_in_its_plugin_folder() {
        let dir = env::temp_dir().join(format!("rvlc-libvlc4-cache-{}", std::process::id()));
        let plugins = dir.join(PLUGINS_FOLDER);
        fs::create_dir_all(&plugins).unwrap();
        fs::write(dir.join(PLUGIN_CACHE), b"").unwrap();
        assert!(!holds_plugin_cache(&dir), "libVLC reads the cache in the plugin folder");
        fs::write(plugins.join(PLUGIN_CACHE), b"").unwrap();
        assert!(holds_plugin_cache(&dir));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_folder_without_usable_libraries_is_refused() {
        let dir = env::temp_dir().join(format!("rvlc-libvlc4-refused-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        for name in LIBRARIES {
            fs::write(dir.join(name), b"not a library").unwrap();
        }
        assert!(matches!(load(&dir), Choice::Refused(..)));
        fs::remove_dir_all(&dir).unwrap();
    }
}
