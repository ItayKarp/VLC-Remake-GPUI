//! Handling launches (S0.6.1, S0.6.3): the one this process was started with, files
//! from a second launch, and macOS "open these files" events.
//!
//! A launch goes to the main window as soon as it arrives. Launches that arrive
//! together are told apart from separate ones ([`batch`](super::instance::batch)):
//! the first opens, the ones that follow are added to it, and once none came for
//! [`BATCH_WINDOW`] the main window hears that they settled. While onboarding is
//! showing they wait in [`PendingOpen`] and open when it hands off.

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use futures::future::{self, Either};
use gpui::{App, AsyncApp, Global};

use super::instance::batch::{BATCH_WINDOW, Batcher};
use super::instance::{InboxReceiver, Incoming};
use super::request::{Launch, OpenRequest, Placement, StartScreen};
use crate::main_window::MainWindow;
use crate::onboarding::Onboarding;
use crate::settings;

/// Files asked for while onboarding was showing, opened when it finishes.
#[derive(Default)]
struct PendingOpen(Option<OpenRequest>);

impl Global for PendingOpen {}

/// What the inbox brings next.
enum Arrival {
    /// A launch to open.
    Launch(Incoming),
    /// None came for [`BATCH_WINDOW`] after the last one.
    Quiet,
    /// Nothing can post launches any more.
    Closed,
}

/// Opens the first window for `launch`, which this process was started with, and
/// from then on takes the launches that arrive in the inbox.
pub fn start(launch: &Launch, inbox: InboxReceiver, cx: &mut App) {
    let mut batcher = Batcher::default();
    // Launches forwarded while this one starts up belong with it.
    let launch = batcher.place(launch.clone());
    super::open_initial_window(&launch, cx);
    receive(inbox, batcher, cx);
}

/// Drains the inbox on the UI thread for as long as the app runs.
fn receive(inbox: InboxReceiver, mut batcher: Batcher, cx: &mut App) {
    inbox.mark_running();
    let mut receiver = inbox.receiver;
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            match next_arrival(&mut receiver, batcher.is_gathering(), cx).await {
                Arrival::Launch(incoming) => {
                    let launch = batcher.place(take(incoming));
                    cx.update(|cx| deliver(launch, cx));
                }
                Arrival::Quiet => {
                    batcher.settle();
                    cx.update(settled);
                }
                Arrival::Closed => break,
            }
        }
    })
    .detach();
}

/// Waits for the next launch. While the one before is `gathering`, the wait ends
/// after [`BATCH_WINDOW`] without one.
async fn next_arrival(
    receiver: &mut UnboundedReceiver<Incoming>,
    gathering: bool,
    cx: &AsyncApp,
) -> Arrival {
    let launch = |incoming: Option<Incoming>| incoming.map_or(Arrival::Closed, Arrival::Launch);
    if !gathering {
        return launch(receiver.next().await);
    }
    let quiet = cx.background_executor().timer(BATCH_WINDOW);
    match future::select(receiver.next(), quiet).await {
        Either::Left((incoming, _)) => launch(incoming),
        Either::Right(_) => Arrival::Quiet,
    }
}

/// Acknowledges a launch (the sender may exit now) and keeps what it asked for.
fn take(mut incoming: Incoming) -> Launch {
    incoming.acknowledge();
    incoming.launch
}

/// Does what a launch asked for in this running app.
fn deliver(launch: Launch, cx: &mut App) {
    tracing::debug!("opening a forwarded launch: {}", launch.summary());
    match launch.start {
        StartScreen::Onboarding => super::run_setup_again(super::preferred_display(cx), cx),
        StartScreen::Gallery => super::open_initial_window(&launch, cx),
        StartScreen::Auto => open(launch.open, cx),
    }
}

/// Tells the main window that the launches which arrived together are all in.
fn settled(cx: &mut App) {
    let main = cx.windows().iter().find_map(gpui::AnyWindowHandle::downcast::<MainWindow>);
    if let Some(main) = main {
        main.update(cx, |main, _, cx| main.launches_settled(cx)).ok();
    }
}

/// Opens `request` in the main window, or queues it behind onboarding. With no
/// window at all (macOS keeps running without one), opens the first window.
fn open(request: OpenRequest, cx: &mut App) {
    let windows = cx.windows();
    if let Some(main) = windows.iter().find_map(gpui::AnyWindowHandle::downcast::<MainWindow>) {
        let request =
            handed_over(request, settings::get(cx).prefs.library.add_instead_of_replacing);
        main.update(cx, |main, window, cx| {
            main.open(request, window, cx);
            window.activate_window();
        })
        .ok();
    } else if let Some(onboarding) =
        windows.iter().find_map(gpui::AnyWindowHandle::downcast::<Onboarding>)
    {
        queue(request, cx);
        onboarding.update(cx, |_, window, _| window.activate_window()).ok();
    } else {
        super::open_initial_window(&Launch { open: request, ..Launch::default() }, cx);
    }
    cx.activate(true);
}

/// What files handed to the open window do: with "Add to the playlist instead of replacing it"
/// (S5.9.1), go to the end of the queue rather than replace it.
fn handed_over(mut request: OpenRequest, add: bool) -> OpenRequest {
    if add && request.placement == Placement::Replace {
        request.placement = Placement::Enqueue;
    }
    request
}

/// Keeps `request` until onboarding hands off to the main window: launches and files
/// dropped onto onboarding (S1.3.2) wait there. By then the launches have settled.
pub fn queue(mut request: OpenRequest, cx: &mut App) {
    if request.is_empty() {
        return;
    }
    request.gathering = false;
    let pending = cx.default_global::<PendingOpen>();
    pending.0 = Some(match pending.0.take() {
        Some(earlier) => earlier.then(request),
        None => request,
    });
}

/// What was asked for while onboarding was showing, if anything. Empties the queue.
pub fn take_pending(cx: &mut App) -> OpenRequest {
    cx.default_global::<PendingOpen>().0.take().unwrap_or_default()
}
