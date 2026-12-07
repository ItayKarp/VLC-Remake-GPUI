//! Performance → Advanced Options → Seek Previews (S2.3.3): whether the seek bar's hover card
//! shows pictures, and how they are made. The defaults suit nearly everyone, so the rows are
//! all advanced; they follow the Developer rows, below what the page's design shows. They
//! take effect with the next video opened: a video already open keeps the pictures it has.

use super::super::def::{ApplyMode, Condition, Control, SettingDef};
use super::super::value::{number, toggle};
use crate::settings::registry::Category;

const PREVIEWS: (Category, &str) = (Category::Performance, tr_noop!("Seek Previews"));

/// The keys the rows below depend on.
const PREVIEWS_KEY: &str = "performance.seek_previews";
const FAST_KEY: &str = "performance.fast_previews";
/// The most FFmpeg helpers that may be asked for.
const MAX_WORKERS: f64 = 8.;

/// The Seek Previews rows of the Performance page.
pub(in crate::settings::registry) static ENTRIES: &[SettingDef] = &[
    SettingDef::new(
        PREVIEWS_KEY,
        PREVIEWS,
        tr_noop!("Seek bar previews"),
        Control::Toggle,
        toggle!(prefs.performance.previews.enabled),
    )
    .info(tr_noop!(
        "Shows a picture of the video above the seek bar where you point. The pictures are made \
             in the background the first time a video plays and kept, a few megabytes a film. Off \
             shows the time alone and makes none."
    ))
    .applies(ApplyMode::NextMedia)
    .advanced()
    .keywords(&["thumbnail", "hover", "scrub", "storyboard", "trickplay", "preview strip"]),
    SettingDef::new(
        FAST_KEY,
        PREVIEWS,
        tr_noop!("Make previews with FFmpeg"),
        Control::Toggle,
        toggle!(prefs.performance.previews.ffmpeg),
    )
    .info(tr_noop!(
        "Makes a film's preview pictures with FFmpeg when it is installed with VLC or on this \
             computer, in a few seconds. Without it, or for files it can't read, VLC's own decoder \
             makes them, which takes longer. Turn it off if the previews look wrong."
    ))
    .depends_on(PREVIEWS_KEY, Condition::IsOn)
    .applies(ApplyMode::NextMedia)
    .advanced()
    .keywords(&["ffmpeg", "thumbnail", "fast", "preview strip"]),
    SettingDef::new(
        "performance.preview_workers",
        PREVIEWS,
        tr_noop!("Preview workers"),
        Control::Number { unit: "" },
        number!(u32: prefs.performance.previews.workers),
    )
    .info(tr_noop!(
        "How many copies of FFmpeg make preview pictures at once. 0 chooses for this computer, \
             up to 4. More finish sooner and use more memory and CPU while they run; fewer if the \
             video stutters when it starts."
    ))
    .range(0., MAX_WORKERS, 1.)
    .depends_on(FAST_KEY, Condition::IsOn)
    .applies(ApplyMode::NextMedia)
    .advanced()
    .keywords(&["ffmpeg", "parallel", "threads", "helpers"]),
];
