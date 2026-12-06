//! One file opened in place of the queue brings the rest of its folder along (S3.1.3), once
//! it plays: the folder is read in the background and its other files are queued around the
//! opened one, so a large or sleeping folder never holds playback back.
//!
//! A file handed over by a launch may be one of several: five videos selected in the file
//! manager arrive as five launches (S0.6.1, `app/instance/batch.rs`). Its folder waits until
//! the launches settle ([`MainWindow::launches_settled`]). A launch that joins it meanwhile
//! means the file wasn't opened alone, and its folder stays out.

use std::path::PathBuf;

use gpui::{AppContext as _, Context, Task};

use crate::app::media::Media;
use crate::main_window::MainWindow;
use crate::opening::scan::Subfolders;
use crate::opening::{Cancel, siblings};
use crate::queue::EntryId;
use crate::settings;

/// A file that was opened alone, and the queue entry that plays it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Lone {
    entry: EntryId,
    file: PathBuf,
}

/// Where the file opened last in place of the queue stands with its folder.
#[derive(Default)]
pub(super) enum Folder {
    /// No file waits for its folder.
    #[default]
    None,
    /// The open is still resolving; `gathering` while launches may still join it.
    Opening { gathering: bool },
    /// The file plays, and launches may still join it.
    Held(Lone),
    /// The file's folder is being read.
    Reading { cancel: Cancel, _task: Task<()> },
}

impl Folder {
    /// A launch joined the one before it: that one's file wasn't opened alone.
    pub(super) fn joined(&mut self) {
        if matches!(self, Folder::Opening { gathering: true } | Folder::Held(_)) {
            *self = Folder::None;
        }
    }

    /// The open is in the queue; `alone` is the file it opened by itself, if it did. Returns
    /// the file whose folder is due now.
    fn opened(&mut self, alone: Option<Lone>) -> Option<Lone> {
        match (std::mem::take(self), alone) {
            (Folder::Opening { gathering: true }, Some(lone)) => {
                *self = Folder::Held(lone);
                None
            }
            (Folder::Opening { gathering: false }, alone) => alone,
            _ => None,
        }
    }

    /// The launches that arrived together are all in. Returns the file whose folder is due
    /// now.
    fn settled(&mut self) -> Option<Lone> {
        match std::mem::take(self) {
            Folder::Opening { .. } => {
                *self = Folder::Opening { gathering: false };
                None
            }
            Folder::Held(lone) => Some(lone),
            other => {
                *self = other;
                None
            }
        }
    }

    /// Forgets the file, and stops reading its folder.
    pub(super) fn cancel(&mut self) {
        if let Folder::Reading { cancel, .. } = std::mem::take(self) {
            cancel.cancel();
        }
    }
}

impl MainWindow {
    /// The launches that arrived together are all in (S0.6.1): a file that turned out to be
    /// opened alone brings its folder now.
    pub fn launches_settled(&mut self, cx: &mut Context<Self>) {
        if let Some(lone) = self.jobs.folder.settled() {
            self.bring_folder(lone, cx);
        }
    }

    /// An open replaced the queue; `alone` is the media file it opened, when that is all it
    /// opened: the queue's only entry.
    pub(super) fn replaced_with(&mut self, alone: Option<PathBuf>, cx: &mut Context<Self>) {
        let entry = self.queue.entries().first().map(|entry| entry.id);
        let lone = alone.zip(entry).map(|(file, entry)| Lone { entry, file });
        if let Some(lone) = self.jobs.folder.opened(lone) {
            self.bring_folder(lone, cx);
        }
    }

    /// Reads the folder of `lone` in the background, as the settings say, and queues what it
    /// holds around the file.
    fn bring_folder(&mut self, lone: Lone, cx: &mut Context<Self>) {
        let prefs = &settings::get(cx).prefs;
        let policy = prefs.player.queue_siblings;
        let subfolders = Subfolders::from_setting(prefs.library.include_subfolders);
        let cancel = Cancel::default();
        let reading = cancel.clone();
        let Lone { entry, file } = lone;
        let task = cx.spawn(async move |this, cx| {
            let read = async move { siblings::queue(&file, policy, subfolders, &reading) };
            let found = cx.background_spawn(read).await;
            this.update(cx, |this, cx| this.queue_folder(entry, found, cx)).ok();
        });
        self.jobs.folder = Folder::Reading { cancel, _task: task };
    }

    /// Queues what was `found` in a file's folder (its files, and the index of the opened one
    /// among them) around `entry`, which plays that file.
    fn queue_folder(
        &mut self,
        entry: EntryId,
        found: Option<(Vec<PathBuf>, usize)>,
        cx: &mut Context<Self>,
    ) {
        self.jobs.folder = Folder::None;
        let Some((files, opened)) = found else { return };
        let (before, after) = around(files, opened);
        self.queue.surround(entry, before, after);
        cx.notify();
    }
}

/// Splits a folder's `files` around the one at `opened`: what is queued before it, and after.
fn around(mut files: Vec<PathBuf>, opened: usize) -> (Vec<Media>, Vec<Media>) {
    let after = files.split_off((opened + 1).min(files.len()));
    files.truncate(opened);
    let media = |files: Vec<PathBuf>| files.into_iter().map(Media::File).collect();
    (media(files), media(after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Queue;

    fn lone() -> Lone {
        let file = PathBuf::from("Show S01E02.mkv");
        let mut queue = Queue::default();
        queue.replace(vec![Media::File(file.clone())]);
        Lone { entry: queue.entries()[0].id, file }
    }

    fn opening(gathering: bool) -> Folder {
        Folder::Opening { gathering }
    }

    #[test]
    fn a_file_opened_in_the_window_brings_its_folder_once_it_plays() {
        let mut folder = opening(false);
        assert_eq!(folder.opened(Some(lone())), Some(lone()));
        assert_eq!(folder.settled(), None, "nothing is left waiting");
        assert_eq!(opening(false).opened(None), None, "several files, a folder or a playlist");
    }

    #[test]
    fn a_launched_file_waits_until_the_launches_settle() {
        let mut folder = opening(true);
        assert_eq!(folder.opened(Some(lone())), None);
        assert_eq!(folder.settled(), Some(lone()));
        // On a slow drive the launches settle before the file is in the queue.
        let mut slow = opening(true);
        assert_eq!(slow.settled(), None);
        assert_eq!(slow.opened(Some(lone())), Some(lone()));
    }

    #[test]
    fn a_launch_that_joins_leaves_the_folder_out() {
        let mut playing = opening(true);
        playing.opened(Some(lone()));
        playing.joined();
        assert_eq!(playing.settled(), None);
        let mut resolving = opening(true);
        resolving.joined();
        assert_eq!(resolving.opened(Some(lone())), None);
    }

    #[test]
    fn adding_to_a_file_that_was_opened_alone_keeps_its_folder() {
        let mut folder = opening(false);
        folder.joined();
        assert_eq!(folder.opened(Some(lone())), Some(lone()));
    }

    #[test]
    fn the_folder_is_split_around_the_opened_file() {
        let files = ["e1", "e2", "e3", "e4"].map(PathBuf::from).to_vec();
        let media = |names: &[&str]| -> Vec<Media> {
            names.iter().map(|name| Media::File(PathBuf::from(name))).collect()
        };
        assert_eq!(around(files.clone(), 1), (media(&["e1"]), media(&["e3", "e4"])));
        assert_eq!(around(files.clone(), 0), (media(&[]), media(&["e2", "e3", "e4"])));
        assert_eq!(around(files, 3), (media(&["e1", "e2", "e3"]), media(&[])));
    }
}
