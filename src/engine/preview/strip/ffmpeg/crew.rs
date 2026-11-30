//! The FFmpeg helpers at work on one strip: started together, each with its share of the
//! points and a folder for its pictures, which are picked up as they appear.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::probe::Probe;
use super::workers::Worker;
use super::{program, script};
use crate::engine::preview::strip::Tile;

/// How a finished JPEG file starts and ends: a helper's newest file may still be half written.
const JPEG_START: [u8; 2] = [0xFF, 0xD8];
const JPEG_END: [u8; 2] = [0xFF, 0xD9];
/// Numbers the folders of the strips made at once in one process.
static NEXT_FOLDER: AtomicU64 = AtomicU64::new(0);

/// What the helpers are making pictures of, and how.
pub struct Order<'a> {
    /// The FFmpeg program.
    pub program: &'a Path,
    /// The video file.
    pub path: &'a Path,
    /// What FFmpeg said of the file.
    pub probe: Probe,
    /// The largest picture, width and height.
    pub bounds: (u32, u32),
}

/// One helper: its process, the points it visits, and the pictures taken from it so far.
struct Helper {
    process: Child,
    pictures: PathBuf,
    times: Vec<Duration>,
    taken: HashSet<PathBuf>,
}

/// The helpers making one strip. Dropping the crew stops them and removes their folder.
pub struct Crew {
    folder: PathBuf,
    helpers: Vec<Helper>,
}

impl Crew {
    /// Starts one helper per `team` member on `order`, sharing `times` out in turn, so each
    /// keeps the order they come in. Helpers that can't start are left out; their points
    /// are simply never made.
    pub fn start(order: &Order<'_>, team: &[Worker], times: &[Duration]) -> io::Result<Self> {
        let number = NEXT_FOLDER.fetch_add(1, Ordering::Relaxed);
        let name = format!("rvlc-strip-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        fs::create_dir_all(&folder)?;
        let mut crew = Self { folder, helpers: Vec::new() };
        for (index, &worker) in team.iter().enumerate() {
            let share: Vec<Duration> =
                times.iter().copied().skip(index).step_by(team.len()).collect();
            match crew.hire(order, worker, index, share) {
                Ok(helper) => crew.helpers.push(helper),
                Err(error) => {
                    tracing::warn!("preview strip: an FFmpeg helper did not start: {error}");
                }
            }
        }
        Ok(crew)
    }

    fn hire(
        &self,
        order: &Order<'_>,
        worker: Worker,
        index: usize,
        times: Vec<Duration>,
    ) -> io::Result<Helper> {
        let pictures = self.folder.join(index.to_string());
        fs::create_dir_all(&pictures)?;
        let list = pictures.join("points.ffconcat");
        fs::write(&list, script::list(order.path, &times, order.probe.start))?;
        let complaints = File::create(pictures.join("errors.log"))?;
        let process = program::command(order.program)
            .args(script::arguments(worker, order.probe.hdr, order.bounds, &list, &pictures))
            .stderr(complaints)
            .spawn()?;
        Ok(Helper { process, pictures, times, taken: HashSet::new() })
    }

    /// Whether any helper is still running.
    pub fn is_working(&mut self) -> bool {
        self.helpers.iter_mut().any(|helper| matches!(helper.process.try_wait(), Ok(None)))
    }

    /// The pictures finished since the last call, each as a tile at the time it shows, with
    /// the point it was made for.
    pub fn gather(&mut self) -> Vec<(Duration, Tile)> {
        self.helpers.iter_mut().flat_map(Helper::gather).collect()
    }

    /// What the helpers complained of, for the log; empty when all went well.
    pub fn complaints(&self) -> String {
        let logs = self.helpers.iter().map(|helper| helper.pictures.join("errors.log"));
        let text: Vec<String> = logs.filter_map(|log| fs::read_to_string(log).ok()).collect();
        text.join("").lines().take(3).collect::<Vec<_>>().join("; ")
    }
}

impl Drop for Crew {
    fn drop(&mut self) {
        for helper in &mut self.helpers {
            // Errors mean the helper already ended.
            let _ = helper.process.kill();
            let _ = helper.process.wait();
        }
        // A folder that stays behind is in the system's temporary folder.
        let _ = fs::remove_dir_all(&self.folder);
    }
}

impl Helper {
    fn gather(&mut self) -> Vec<(Duration, Tile)> {
        let Ok(entries) = fs::read_dir(&self.pictures) else { return Vec::new() };
        let mut found = Vec::new();
        for file in entries.flatten().map(|entry| entry.path()) {
            let named = file.file_stem().and_then(|stem| stem.to_str()?.parse::<i64>().ok());
            let is_picture = file.extension().is_some_and(|extension| extension == "jpg");
            let Some(millis) = named.filter(|_| is_picture && !self.taken.contains(&file)) else {
                continue;
            };
            let Some(jpeg) = fs::read(&file).ok().filter(|bytes| is_whole(bytes)) else { continue };
            self.taken.insert(file);
            if let Some((index, time)) = script::landed(millis, &self.times) {
                found.push((self.times[index], Tile { time, jpeg: jpeg.into() }));
            }
        }
        found
    }
}

/// Whether `bytes` are a whole JPEG file.
fn is_whole(bytes: &[u8]) -> bool {
    bytes.starts_with(&JPEG_START) && bytes.ends_with(&JPEG_END)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_half_written_picture_is_not_whole() {
        assert!(is_whole(&[0xFF, 0xD8, 1, 2, 3, 0xFF, 0xD9]));
        assert!(!is_whole(&[0xFF, 0xD8, 1, 2, 3]));
        assert!(!is_whole(&[1, 2, 0xFF, 0xD9]));
        assert!(!is_whole(&[]));
    }
}
