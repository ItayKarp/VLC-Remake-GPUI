//! The loaded video's preview strip for the hover card (S2.3.3): its job starts as soon as a
//! local video's size and length are known, loads the strip from the cache or makes it in the
//! background ([`StripJob`]), and the card's pictures take it as it grows.
//!
//! The job runs until the next media opens, so a strip is finished, and cached, even when its
//! video stops first.

use std::path::PathBuf;
use std::time::Duration;

use futures::StreamExt as _;
use gpui::{App, AsyncApp, Context, Task, WeakEntity};

use crate::engine::preview::strip::{StripEvent, StripJob, StripOptions, StripReceiver};
use crate::main_window::MainWindow;
use crate::settings;

/// The work getting the loaded video's strip.
#[derive(Default)]
pub(super) struct StripState {
    /// The file it is for.
    media: Option<PathBuf>,
    /// Stops the work when dropped.
    _job: Option<StripJob>,
    _follow: Option<Task<()>>,
}

impl MainWindow {
    /// Starts getting the strip of the loaded video, unless that is already under way or done.
    /// Called as the player says more about the video: its size and its length arrive after it
    /// opens.
    pub(in crate::main_window) fn sync_strip(&mut self, cx: &mut Context<Self>) {
        let Some((path, length)) = self.strip_source(cx) else { return };
        let state = &mut self.seek_bar.strip;
        if state.media.as_ref() == Some(&path) {
            return;
        }
        let previews = settings::get(cx).prefs.performance.previews;
        let options = StripOptions { ffmpeg: previews.ffmpeg, workers: previews.workers as usize };
        let (job, receiver) = StripJob::start(path.clone(), length, options);
        let follow = cx.spawn(async move |this, cx| follow(receiver, this, cx).await);
        *state = StripState { media: Some(path), _job: Some(job), _follow: Some(follow) };
    }

    /// The loaded file and its length, when it is a local video whose length is known and
    /// previews are on (Settings → Performance): audio has no pictures, and a network stream
    /// isn't opened a second time for them.
    fn strip_source(&self, cx: &App) -> Option<(PathBuf, Duration)> {
        if !settings::get(cx).prefs.performance.previews.enabled {
            return None;
        }
        let player = self.loaded_player(cx)?.read(cx);
        player.video_size()?;
        let length = player.duration().filter(|length| !length.is_zero())?;
        Some((player.media()?.as_path()?.to_path_buf(), length))
    }
}

/// Hands the job's reports to the card's pictures until it ends or the window is gone, showing
/// the picture pointed at again: the strip may have a nearer one now.
async fn follow(mut receiver: StripReceiver, this: WeakEntity<MainWindow>, cx: &mut AsyncApp) {
    while let Some(event) = receiver.next().await {
        let strip = match event {
            StripEvent::Progress(strip) | StripEvent::Done(strip) => Some(strip),
            StripEvent::Unavailable => None,
        };
        let taken = this.update(cx, |this, cx| {
            this.seek_bar.previews.set_strip(strip);
            this.show_preview(cx);
            cx.notify();
        });
        if taken.is_err() {
            break;
        }
    }
}
