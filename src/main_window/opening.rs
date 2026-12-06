//! Opening media in the main window (S1.3): the Open File(s) and Open Folder dialogs, drops,
//! paste and launches all end in [`MainWindow::open`], which resolves the items off the UI
//! thread ([`opening::resolve`]) and then plays them.
//!
//! Opened items replace the queue; Add to Queue (`--enqueue`, Shift+drop) appends them, and Play
//! Next puts them after the current item (S3.1.2). One file opened in place of the queue brings
//! its folder along when Settings say so (S3.1.3), once it plays ([`folder`]).
//!
//! While items resolve (a large folder, a sleeping network drive), the window shows
//! "Opening…" with a Cancel button. Opening something new in place of the queue cancels what
//! is still resolving; adding to the queue doesn't. What was opened first is queued first,
//! however long each open takes to resolve.

mod folder;

use gpui::{
    ClipboardEntry, Context, Div, ExternalPaths, PathPromptOptions, SharedString, Task, Window,
    prelude::*,
};

use super::MainWindow;
use crate::app::media::Media;
use crate::app::request::{OpenRequest, Placement};
use crate::keymap::actions::{OpenFile, OpenFolder, OpenFromClipboard};
use crate::opening::scan::Subfolders;
use crate::opening::{self, Cancel, Resolved, paste, recent};
use crate::queue::EntryId;
use crate::settings;
use crate::ui::toast::{Level, Toast};

/// Where resolved items go in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Target {
    /// Where an open request says (replace, append, play next).
    Placed(Placement),
    /// Before this entry, or at the end when it's `None` or gone: files dropped between the
    /// queue panel's rows (S3.2.4).
    Before(Option<EntryId>),
}

/// Items being resolved before they play.
pub(super) struct Job {
    id: u64,
    target: Target,
    cancel: Cancel,
    /// What is being opened, for "Opening …".
    pub(super) label: SharedString,
    /// What it resolved to, while an open from before it is still resolving.
    resolved: Option<Resolved>,
    _task: Task<()>,
}

/// The opens still resolving, and the id the next one gets.
#[derive(Default)]
pub(super) struct Jobs {
    /// The opens still resolving, oldest first.
    pub(super) running: Vec<Job>,
    /// The file opened alone, until its folder is queued around it (S3.1.3).
    folder: folder::Folder,
    last_id: u64,
}

impl Jobs {
    /// A new job's id, unlike any before it.
    fn next_id(&mut self) -> u64 {
        self.last_id += 1;
        self.last_id
    }

    /// Takes in what job `id` resolved to (`None` when it was cancelled) and returns what goes
    /// in the queue now, oldest open first. An open waits for the ones before it: the files of
    /// one selection arrive as opens of their own (S0.6.1), and each resolves in its own time.
    fn finished(&mut self, id: u64, resolved: Option<Resolved>) -> Vec<(Target, Resolved)> {
        let Some(index) = self.running.iter().position(|job| job.id == id) else {
            return Vec::new();
        };
        match resolved {
            Some(resolved) => self.running[index].resolved = Some(resolved),
            None => {
                self.running.remove(index);
            }
        }
        let ready = self.running.iter().take_while(|job| job.resolved.is_some()).count();
        self.running.drain(..ready).filter_map(|job| Some((job.target, job.resolved?))).collect()
    }
}

impl MainWindow {
    /// Adds the handlers for Open File(s), Open Folder and Open from Clipboard.
    pub(super) fn open_actions(root: Div, cx: &mut Context<Self>) -> Div {
        root.on_action(cx.listener(|_, _: &OpenFile, window, cx| {
            Self::prompt_for_files(window, cx);
        }))
        .on_action(cx.listener(|_, _: &OpenFolder, window, cx| {
            Self::prompt_for_folder(window, cx);
        }))
        .on_action(cx.listener(|this, _: &OpenFromClipboard, window, cx| {
            this.paste(window, cx);
        }))
    }
}

/// Which dialog to show.
#[derive(Clone, Copy)]
enum Pick {
    Files,
    Folder,
}

impl MainWindow {
    /// Opens what was asked for (S0.6.2, S1.3): switches to fullscreen if asked, then resolves
    /// the items in the background and plays them, replacing the list or adding to it.
    pub fn open(&mut self, request: OpenRequest, window: &mut Window, cx: &mut Context<Self>) {
        if request.fullscreen && !self.video_is_fullscreen(window) {
            self.toggle_fullscreen(window, cx);
        }
        if request.items.is_empty() {
            return;
        }
        if request.placement == Placement::Replace {
            self.cancel_opening(cx);
            self.jobs.folder = folder::Folder::Opening { gathering: request.gathering };
        } else if request.gathering {
            self.jobs.folder.joined();
        }
        self.resolve_into(request.items, Target::Placed(request.placement), window, cx);
    }

    /// Resolves `items` in the background, then puts them in the queue at `target`.
    pub(super) fn resolve_into(
        &mut self,
        items: Vec<Media>,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cancel = Cancel::default();
        let id = self.jobs.next_id();
        let label = job_label(&items);
        let include = settings::get(cx).prefs.library.include_subfolders;
        let subfolders = Subfolders::from_setting(include);
        let job_cancel = cancel.clone();
        let task = cx.spawn_in(window, async move |this, cx| {
            let resolved = cx.background_spawn(async move {
                opening::resolve::resolve(items, subfolders, &job_cancel)
            });
            let resolved = resolved.await;
            this.update_in(cx, |this, window, cx| this.finish_job(id, resolved, window, cx)).ok();
        });
        self.jobs.running.push(Job { id, target, cancel, label, resolved: None, _task: task });
        cx.notify();
    }

    /// Stops resolving every pending open, and reading a folder for the last one.
    pub(super) fn cancel_opening(&mut self, cx: &mut Context<Self>) {
        for job in self.jobs.running.drain(..) {
            job.cancel.cancel();
        }
        self.jobs.folder.cancel();
        cx.notify();
    }

    /// Takes in what job `id` resolved to, unless it was cancelled meanwhile, and plays what
    /// is due.
    fn finish_job(
        &mut self,
        id: u64,
        resolved: Option<Resolved>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for (target, resolved) in self.jobs.finished(id, resolved) {
            self.opened(target, resolved, window, cx);
        }
        cx.notify();
    }

    /// Plays what an open resolved to at `target`, and says what it left out.
    fn opened(
        &mut self,
        target: Target,
        mut resolved: Resolved,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.report(&resolved, cx);
        recent::record(&resolved.opened, cx);
        if !resolved.media.is_empty() {
            self.play_resolved(&mut resolved, target, window, cx);
        }
        self.attach_subtitles(&resolved.subtitles, cx);
        if target == Target::Placed(Placement::Replace) {
            self.replaced_with(resolved.alone, cx);
        }
    }

    /// Tells the user what was left out and what couldn't be read.
    fn report(&mut self, resolved: &Resolved, cx: &mut Context<Self>) {
        for (item, problem) in &resolved.problems {
            self.show_toast(Toast::new(Level::Error, problem.message(item)), cx);
        }
        if resolved.skipped > 0 {
            let message = match resolved.skipped {
                1 => "1 file skipped: it isn't media.".to_owned(),
                n => format!("{n} files skipped: they aren't media."),
            };
            self.show_toast(Toast::new(Level::Info, message), cx);
        }
    }

    /// Asks for files or a folder to open, and opens what the user picks as `placement` says.
    fn prompt(pick: Pick, placement: Placement, window: &mut Window, cx: &mut Context<Self>) {
        let folder = matches!(pick, Pick::Folder);
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: true,
            prompt: Some("Open".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                let items = paths.into_iter().map(Media::from).collect();
                this.open(OpenRequest::placed(items, placement), window, cx);
            })
            .ok();
        })
        .detach();
    }

    /// Open File(s) (S1.3.1).
    pub(super) fn prompt_for_files(window: &mut Window, cx: &mut Context<Self>) {
        Self::prompt(Pick::Files, Placement::Replace, window, cx);
    }

    /// Add to Queue (S3.1.2): files to play after the rest of the queue.
    pub(super) fn prompt_to_enqueue(window: &mut Window, cx: &mut Context<Self>) {
        Self::prompt(Pick::Files, Placement::Enqueue, window, cx);
    }

    /// Play Next (S3.1.2): files to play after the current item.
    pub(super) fn prompt_to_play_next(window: &mut Window, cx: &mut Context<Self>) {
        Self::prompt(Pick::Files, Placement::PlayNext, window, cx);
    }

    /// Open Folder (S1.3.1).
    pub(super) fn prompt_for_folder(window: &mut Window, cx: &mut Context<Self>) {
        Self::prompt(Pick::Folder, Placement::Replace, window, cx);
    }

    /// Files dropped anywhere on the window (S1.3.2); with Shift held, added to the queue.
    pub(super) fn on_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = paths.paths().iter().cloned().map(Media::from).collect();
        let placement =
            if window.modifiers().shift { Placement::Enqueue } else { Placement::Replace };
        self.open(OpenRequest::placed(items, placement), window, cx);
    }

    /// Opens the paths or URLs on the clipboard (S1.3.3): files copied in a file manager, or
    /// text with one path or URL per line.
    pub(super) fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let items = cx.read_from_clipboard().map(|item| clipboard_items(item.entries()));
        match items {
            Some(items) if !items.is_empty() => {
                self.open(OpenRequest::replace(items), window, cx);
            }
            _ => self.show_toast(
                Toast::new(Level::Info, "Copy a file path or a URL first, then paste it here."),
                cx,
            ),
        }
    }
}

/// The items on the clipboard: copied files, and paths or URLs in copied text.
fn clipboard_items(entries: &[ClipboardEntry]) -> Vec<Media> {
    let home = dirs::home_dir();
    entries
        .iter()
        .flat_map(|entry| match entry {
            ClipboardEntry::ExternalPaths(paths) => {
                paths.paths().iter().cloned().map(Media::from).collect()
            }
            ClipboardEntry::String(text) => paste::items(text.text(), home.as_deref()),
            ClipboardEntry::Image(_) => Vec::new(),
        })
        .collect()
}

/// "Opening …" names the item, or counts several.
fn job_label(items: &[Media]) -> SharedString {
    match items {
        [item] => item.display_name().into(),
        items => format!("{} items", items.len()).into(),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn job(id: u64) -> Job {
        Job {
            id,
            target: Target::Placed(Placement::Enqueue),
            cancel: Cancel::default(),
            label: SharedString::default(),
            resolved: None,
            _task: Task::ready(()),
        }
    }

    fn resolved(name: &str) -> Resolved {
        Resolved { media: vec![Media::File(PathBuf::from(name))], ..Resolved::default() }
    }

    /// The names of what `jobs` queues when job `id` resolves to `outcome`.
    fn queued(jobs: &mut Jobs, id: u64, outcome: Option<Resolved>) -> Vec<String> {
        let ready = jobs.finished(id, outcome);
        ready.iter().flat_map(|(_, resolved)| &resolved.media).map(Media::display_name).collect()
    }

    #[test]
    fn opens_are_queued_in_the_order_they_were_made() {
        let mut jobs = Jobs { running: vec![job(1), job(2), job(3)], ..Jobs::default() };
        assert_eq!(queued(&mut jobs, 2, Some(resolved("b"))), Vec::<String>::new());
        assert_eq!(queued(&mut jobs, 3, Some(resolved("c"))), Vec::<String>::new());
        assert_eq!(jobs.running.len(), 3, "the later ones wait for the first");
        assert_eq!(queued(&mut jobs, 1, Some(resolved("a"))), ["a", "b", "c"]);
        assert!(jobs.running.is_empty());
    }

    #[test]
    fn a_cancelled_open_holds_nothing_back() {
        let mut jobs = Jobs { running: vec![job(1), job(2)], ..Jobs::default() };
        assert_eq!(queued(&mut jobs, 2, Some(resolved("b"))), Vec::<String>::new());
        assert_eq!(queued(&mut jobs, 1, None), ["b"]);
        assert_eq!(queued(&mut jobs, 7, Some(resolved("gone"))), Vec::<String>::new());
    }
}
