//! The spike window: libVLC's texture, a GPUI overlay drawn on top, and the measurement clock.

use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use futures::StreamExt as _;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    App, AppContext as _, Bounds, Context, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    WindowBounds, WindowOptions, black, canvas, div, px, rgba, size, white,
};

use crate::libvlc::LibVlc;
use crate::options::Options;
use crate::output::Output;
use crate::player::Player;
use crate::stats::Meter;

/// Opens `options.file` and a window playing it.
pub fn open(options: &Options, vlc: Arc<LibVlc>, cx: &mut App) -> Result<()> {
    let (output, woken) = Output::new()?;
    let player = Player::open(vlc, options, &output)?;
    player.play()?;
    let name = options.file.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let seconds = options.seconds;
    let subtitle = options.subtitle;
    let (width, height) = options.window;
    let bounds = Bounds::centered(None, size(px(width as f32), px(height as f32)), cx);
    let window_options =
        WindowOptions { window_bounds: Some(WindowBounds::Windowed(bounds)), ..Default::default() };
    cx.open_window(window_options, move |_, cx| {
        cx.new(|cx| {
            follow_frames(woken, cx);
            report_every_second(seconds, cx);
            SpikeView {
                player: Some(player),
                output,
                meter: Meter::start(),
                name,
                status: SharedString::default(),
                subtitle,
                clicks: 0,
            }
        })
    })?;
    cx.activate(true);
    Ok(())
}

/// Plays one file and measures it.
pub struct SpikeView {
    player: Option<Player>,
    output: Arc<Output>,
    meter: Meter,
    /// The file's name, for the summary.
    name: String,
    /// The last progress line, shown in the overlay.
    status: SharedString,
    /// The subtitle track still to turn on, once libVLC knows the tracks.
    subtitle: Option<usize>,
    /// How often the overlay's button was clicked: proof that GPUI gets input over the video.
    clicks: u32,
}

impl SpikeView {
    fn report(&mut self, second: u64, cx: &mut Context<Self>) {
        let Some(player) = &self.player else { return };
        if self.subtitle.is_some_and(|index| player.select_subtitle(index)) {
            println!("subtitle track {:?} is on", self.subtitle.take());
        }
        let vlc = player.stats();
        let progress = self.meter.progress(self.output.frames());
        let line = format!(
            "{:.1} fps · {:.2} cores · {:.0} MB private · {:.0} MB in RAM",
            progress.fps,
            progress.cores,
            progress.memory.private_mb,
            progress.memory.working_set_mb,
        );
        println!(
            "t={second}s pos={:.1}s {line} vlc_displayed={} vlc_late={} vlc_lost={}",
            player.position_seconds(),
            vlc.displayed_pictures,
            vlc.late_pictures,
            vlc.lost_pictures,
        );
        self.status = line.into();
        cx.notify();
    }

    fn finish(&mut self) {
        let Some(player) = self.player.take() else { return };
        let output = (self.output.source(), self.output.gpu_wait());
        let summary = self.meter.summary(self.output.frames(), &player.stats(), output);
        println!("RESULT {} {summary}", self.name);
        drop(player);
    }
}

/// Re-renders whenever libVLC finishes a picture.
fn follow_frames(mut woken: UnboundedReceiver<()>, cx: &mut Context<SpikeView>) {
    cx.spawn(async move |this, cx| {
        while woken.next().await.is_some() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
    .detach();
}

/// Prints a progress line each second, then the summary, then quits.
fn report_every_second(seconds: u64, cx: &mut Context<SpikeView>) {
    cx.spawn(async move |this, cx| {
        for second in 1..=seconds {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            if this.update(cx, |this, cx| this.report(second, cx)).is_err() {
                return;
            }
        }
        this.update(cx, |this, cx| {
            this.finish();
            cx.quit();
        })
        .ok();
    })
    .detach();
}

impl Render for SpikeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .relative()
            .bg(black())
            .child(video(self.output.clone()))
            .child(self.overlay(cx))
    }
}

/// The video: libVLC's texture over the whole window. libVLC renders at the element's size in
/// device pixels and letterboxes the picture itself.
fn video(output: Arc<Output>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let scale = window.scale_factor();
            let width = (f32::from(bounds.size.width) * scale).round() as u32;
            let height = (f32::from(bounds.size.height) * scale).round() as u32;
            output.set_size(width, height);
            if let Some(texture) = output.texture() {
                window.paint_shared_texture(bounds, texture);
            }
        },
    )
    .absolute()
    .size_full()
}

impl SpikeView {
    /// A translucent control bar with a clickable button: the GPUI UI that must stay on top of
    /// the video and responsive while it plays.
    fn overlay(&self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .bottom(px(16.0))
            .left(px(16.0))
            .right(px(16.0))
            .p(px(12.0))
            .rounded(px(10.0))
            .bg(rgba(0x0000_00aa))
            .text_color(white())
            .flex()
            .justify_between()
            .items_center()
            .child(format!("libVLC 4 · Direct3D 11 · {}", self.status))
            .child(
                div()
                    .id("overlay-button")
                    .px(px(12.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(rgba(0xffff_ff22))
                    .hover(|style| style.bg(rgba(0xffff_ff66)))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clicks += 1;
                        cx.notify();
                    }))
                    .child(format!("Clicked {}", self.clicks)),
            )
    }
}
