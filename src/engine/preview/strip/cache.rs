//! The preview strip cache (S2.3.3): a finished [`Strip`] saved per media in the cache dir's
//! `preview-strips` folder, named by the file's content identity (S1.7.2), so a moved or copied
//! file keeps it and a changed file gets a new one.
//!
//! A strip is a few megabytes, so the folder is kept under [`MAX_BYTES`]: saving one deletes
//! the strips loaded longest ago (loading marks a file as just used). Deleting the folder only
//! costs the strips being made again.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::{Strip, Tile};
use crate::history::identity;

/// The cache's folder under the cache dir, and its files' extension.
const DIR_NAME: &str = "preview-strips";
const EXTENSION: &str = "strip";
/// What a cached strip starts with: a tag, then its format's version.
const HEADER: &[u8] = b"RVPS\x02";
/// The most the folder may hold before the strips used longest ago are deleted.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Eviction deletes down to this share of the limit, so it doesn't run after every strip.
const EVICT_TO_PERCENT: u64 = 90;

/// Where `media`'s strip is cached; `None` without a cache dir or when the file can't be read.
pub fn file_for(media: &Path) -> Option<PathBuf> {
    let size = fs::metadata(media).ok()?.len();
    let key = identity::file_key(media, size).ok()?;
    // The key names its hash before a colon, which some file systems don't allow in names.
    let name = key.rsplit(':').next().unwrap_or(&key);
    let dir = crate::settings::cache_dir()?.join(DIR_NAME);
    Some(dir.join(name).with_extension(EXTENSION))
}

/// The strip cached at `file`, marked as just used; `None` when there is none or it isn't one.
pub fn load(file: &Path) -> Option<Strip> {
    let strip = decode(&fs::read(file).ok()?)?;
    // A failure only makes this strip look older to eviction than it is.
    let _ = File::options()
        .write(true)
        .open(file)
        .and_then(|file| file.set_modified(SystemTime::now()));
    Some(strip)
}

/// Saves the finished `strip` at `file`, through a temporary file so a reader never sees half
/// of it, then keeps its folder under [`MAX_BYTES`].
pub fn save(file: &Path, strip: &Strip) -> io::Result<()> {
    let Some(dir) = file.parent() else { return Ok(()) };
    fs::create_dir_all(dir)?;
    let partial = file.with_extension("part");
    fs::write(&partial, encode(strip))?;
    fs::rename(&partial, file)?;
    evict(dir, MAX_BYTES)
}

/// Deletes the strips in `dir` used longest ago until it holds at most [`EVICT_TO_PERCENT`] of
/// `max_bytes`; does nothing while it holds no more than `max_bytes`.
pub fn evict(dir: &Path, max_bytes: u64) -> io::Result<()> {
    let mut strips = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == EXTENSION) {
            let metadata = fs::metadata(&path)?;
            strips.push((metadata.modified()?, metadata.len(), path));
        }
    }
    let mut total: u64 = strips.iter().map(|(_, bytes, _)| bytes).sum();
    if total <= max_bytes {
        return Ok(());
    }
    strips.sort();
    let target = max_bytes.saturating_mul(EVICT_TO_PERCENT) / 100;
    for (_, bytes, path) in strips {
        if total <= target {
            break;
        }
        fs::remove_file(path)?;
        total -= bytes;
    }
    Ok(())
}

/// `strip` as a cache file's bytes: the header, the tile count, then each tile's time in
/// milliseconds, its JPEG's length and the JPEG. Numbers are little-endian: times 64 bits, the
/// count and lengths 32.
fn encode(strip: &Strip) -> Vec<u8> {
    let mut bytes = HEADER.to_vec();
    bytes.extend(length(strip.tiles().len()).to_le_bytes());
    for tile in strip.tiles() {
        bytes.extend(millis(tile.time).to_le_bytes());
        bytes.extend(length(tile.jpeg.len()).to_le_bytes());
        bytes.extend(tile.jpeg.iter());
    }
    bytes
}

fn millis(time: Duration) -> u64 {
    u64::try_from(time.as_millis()).unwrap_or(u64::MAX)
}

fn length(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// The strip in a cache file's `bytes`; `None` when they aren't one, whole.
fn decode(bytes: &[u8]) -> Option<Strip> {
    let mut rest = bytes.strip_prefix(HEADER)?;
    let count = take_u32(&mut rest)?;
    let mut tiles = Vec::new();
    for _ in 0..count {
        let time = Duration::from_millis(take_u64(&mut rest)?);
        let size = take_u32(&mut rest)? as usize;
        let jpeg = take(&mut rest, size)?;
        tiles.push(Tile { time, jpeg: jpeg.into() });
    }
    rest.is_empty().then(|| Strip::from_tiles(tiles)).flatten()
}

/// Splits `count` bytes off the front of `rest`.
fn take<'a>(rest: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (front, back) = rest.split_at_checked(count)?;
    *rest = back;
    Some(front)
}

fn take_u64(rest: &mut &[u8]) -> Option<u64> {
    Some(u64::from_le_bytes(take(rest, 8)?.try_into().ok()?))
}

fn take_u32(rest: &mut &[u8]) -> Option<u32> {
    Some(u32::from_le_bytes(take(rest, 4)?.try_into().ok()?))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn strip(tiles: &[(u64, &[u8])]) -> Strip {
        let tiles = tiles
            .iter()
            .map(|&(secs, jpeg)| Tile { time: Duration::from_secs(secs), jpeg: Arc::from(jpeg) })
            .collect();
        Strip::from_tiles(tiles).expect("a strip")
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rvlc-strips-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_saved_strip_loads_back_and_anything_else_is_refused() {
        let dir = scratch("roundtrip");
        let file = dir.join("media").with_extension(EXTENSION);
        let saved = strip(&[(0, b"first"), (10, b""), (20, b"third picture")]);
        save(&file, &saved).expect("saved");
        assert_eq!(load(&file), Some(saved));
        let whole = fs::read(&file).expect("read");
        for cut in [whole.len() - 1, HEADER.len() + 3, 2] {
            assert_eq!(decode(&whole[..cut]), None, "cut to {cut} bytes");
        }
        assert_eq!(decode(&[&whole[..], b"more"].concat()), None);
        assert_eq!(load(&dir.join("missing")), None);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn eviction_deletes_the_strips_used_longest_ago() {
        let dir = scratch("evict");
        fs::create_dir_all(&dir).expect("created");
        let file = |name: &str| dir.join(name).with_extension(EXTENSION);
        let long_ago = SystemTime::now() - Duration::from_secs(3600);
        for (name, age) in [("old", 0), ("older", 60), ("oldest", 120)] {
            fs::write(file(name), [0; 100]).expect("written");
            let touched = File::options().write(true).open(file(name)).expect("opened");
            touched.set_modified(long_ago - Duration::from_secs(age)).expect("dated");
        }
        fs::write(dir.join("notes.txt"), [0; 500]).expect("written");
        evict(&dir, 300).expect("within the limit: nothing to do");
        assert!(file("oldest").exists());
        // Loading "oldest" makes it the newest, so "older" and "old" go first.
        fs::write(file("oldest"), encode(&strip(&[(0, &[0; 80])]))).expect("written");
        assert!(load(&file("oldest")).is_some());
        evict(&dir, 250).expect("evicted");
        let left = [file("old").exists(), file("older").exists(), file("oldest").exists()];
        assert_eq!(left, [true, false, true], "down to 225 bytes: one strip had to go");
        assert!(dir.join("notes.txt").exists(), "other files are left alone");
        let _ = fs::remove_dir_all(dir);
    }
}
