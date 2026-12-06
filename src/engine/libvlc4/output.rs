//! What libVLC 4's Direct3D 11 output callbacks talk to: the device it renders with, the ring
//! of shared textures it renders into, and the way finished pictures reach the window.
//!
//! libVLC calls the callbacks on its own threads and renders at its own pace. They only touch
//! this state and never call libVLC, except for the size report libVLC hands out itself.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};

use super::api::{LibVlc, MediaPlayer};
use super::d3d::{Device, TARGET_FORMAT, Target};
use super::presenter::{Finished, Pacing, Presenter, Screen};
use super::render_size::RenderSize;
use super::ring::{RING, Ring};
use super::types::{
    COLORSPACE_BT709, ENGINE_D3D11, ORIENT_TOP_LEFT, OutputConfig, OutputFormat, PRIMARIES_BT709,
    RenderConfig, ReportSize, SetupDeviceConfig, SetupDeviceInfo, TRANSFER_SRGB,
};
use crate::engine::media_info::VideoSize;
use crate::engine::repeats::Repeats;
use crate::engine::video::{PictureSource, SharedPicture, TextureSink};

/// The longest libVLC's video thread waits for a texture nobody reads before drawing into one
/// that may still be read.
const FREE_TARGET_LIMIT: Duration = Duration::from_millis(20);
/// How long it sleeps between two looks for a free texture.
const FREE_TARGET_POLL: Duration = Duration::from_micros(500);

/// The video output of one media player.
pub struct Output {
    /// The device libVLC renders with; replaced after it is lost.
    device: Mutex<Arc<Device>>,
    ring: Mutex<Ring<Target>>,
    size: Arc<RenderSize>,
    screen: Arc<Screen>,
    presenter: Presenter,
    /// Which of the pictures libVLC finishes while paused are worth showing.
    repeats: Arc<Repeats>,
    /// Tells the worker what it must act on.
    notify: Arc<dyn Fn(Notice) + Send + Sync>,
    /// Whether the worker was told of the device's loss; once per device.
    loss_told: AtomicBool,
}

/// What the output asks the worker thread to act on. It is sent from libVLC's threads and from
/// the window's, which must not call libVLC themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// The Direct3D device was lost: [`Output::renew_device`] and reopen the media.
    DeviceLost,
    /// A render size is due: [`Output::report_size`].
    SizeDue,
}

/// What a picture's holders keep: the texture, so the ring won't draw into it, and the way to
/// say how large it is shown.
struct Held {
    _target: Arc<Target>,
    size: Arc<RenderSize>,
}

impl PictureSource for Held {
    fn shown_at(&self, width: u32, height: u32) {
        self.size.shown_at(width, height, Instant::now());
    }
}

impl Output {
    /// An output with a device of its own, showing through `sink` the pictures `repeats`
    /// admits, and telling the worker what to act on through `notify`.
    pub fn new(
        sink: Arc<dyn TextureSink>,
        repeats: Arc<Repeats>,
        notify: impl Fn(Notice) + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        let screen = Arc::new(Screen::new(sink));
        let notify: Arc<dyn Fn(Notice) + Send + Sync> = Arc::new(notify);
        let size_due = notify.clone();
        Ok(Arc::new(Self {
            device: Mutex::new(Arc::new(Device::new()?)),
            ring: Mutex::default(),
            size: Arc::new(RenderSize::new(move || size_due(Notice::SizeDue))),
            presenter: Presenter::start(screen.clone())?,
            screen,
            repeats,
            notify,
            loss_told: AtomicBool::new(false),
        }))
    }

    /// Makes `player` render through this output. The output must outlive the player.
    pub fn attach(self: &Arc<Self>, vlc: &LibVlc, player: *mut MediaPlayer) -> Result<()> {
        // SAFETY: the player is live, the callbacks match their libVLC 4 signatures, and the
        // opaque pointer stays valid: the worker keeps the output until the player is released.
        let set = unsafe {
            (vlc.api.libvlc_video_set_output_callbacks)(
                player,
                ENGINE_D3D11,
                Some(on_setup),
                Some(on_cleanup),
                Some(on_set_window),
                Some(on_update_output),
                Some(on_swap),
                Some(on_make_current),
                std::ptr::null(),
                None,
                Some(on_select_plane),
                Arc::as_ptr(self).cast_mut().cast(),
            )
        };
        if !set {
            bail!("libVLC refused the Direct3D 11 output callbacks");
        }
        Ok(())
    }

    /// The video playing is `video` large.
    pub fn set_video(&self, video: VideoSize) {
        self.size.set_video(video);
        self.report_size();
    }

    /// Tells libVLC the size to render at, if one is due. May wait for libVLC's video thread:
    /// the worker thread calls it, nobody else.
    pub fn report_size(&self) {
        self.size.report(Instant::now());
    }

    /// Another media starts: its video's size is not known yet.
    pub fn media_starts(&self) {
        self.size.forget_video(Instant::now());
    }

    /// Shows nothing until the next picture. libVLC keeps its video output open when the
    /// player stops, so nothing else takes the last picture off the screen.
    pub fn blank(&self) {
        self.screen.close();
    }

    /// How the pictures shown so far waited for the GPU.
    pub fn pacing(&self) -> Pacing {
        self.presenter.pacing()
    }

    /// Replaces a lost device. Call it while nothing plays: libVLC takes the device when a
    /// video output opens.
    pub fn renew_device(&self) -> Result<()> {
        let device = Arc::new(Device::new()?);
        *self.device.lock().unwrap_or_else(PoisonError::into_inner) = device;
        self.loss_told.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn device(&self) -> Arc<Device> {
        self.device.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn ring(&self) -> MutexGuard<'_, Ring<Target>> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Replaces the ring with one of the size libVLC renders at next. Pictures of the old size
    /// stay valid for as long as someone holds them.
    fn resize(&self, width: u32, height: u32) -> Result<()> {
        let device = self.device();
        let targets = (0..RING)
            .map(|_| device.create_target(width.max(1), height.max(1)))
            .collect::<Result<Vec<_>>>()?;
        *self.ring() = Ring::new(targets);
        // The next picture has another size, whatever it shows.
        self.repeats.changed(Instant::now());
        Ok(())
    }

    /// Makes the ring for the video `config` describes. `false` (logged) when it can't be made.
    /// The format corpus check reads the line this logs.
    fn render_as(&self, config: &RenderConfig) -> bool {
        let resized = self.resize(config.width, config.height);
        match &resized {
            Ok(()) => log_rendering(config),
            Err(error) => tracing::warn!("libvlc4: the video output can't be resized: {error:#}"),
        }
        resized.is_ok()
    }

    /// libVLC finished drawing a picture: has it shown, unless it repeats a paused picture
    /// the window has, and moves libVLC on.
    fn picture_finished(&self) {
        let device = self.device();
        if device.is_lost() {
            if !self.loss_told.swap(true, Ordering::Relaxed) {
                (self.notify)(Notice::DeviceLost);
            }
            return;
        }
        let Some(target) = self.ring().drawing().cloned() else { return };
        let now = Instant::now();
        // Nobody looks at a hidden window, and a picture still shaped like the video before
        // would show stretched: such pictures are drawn over, unseen.
        let fits = self.size.fits(target.width, target.height, now);
        if !fits || !self.screen.is_wanted() {
            // The window hasn't had this picture: the next one is new to it.
            self.repeats.changed(now);
        } else if self.repeats.admits(now) {
            self.show(device, target);
        }
        self.move_on();
    }

    /// Queues `target`, which `device` just drew, to be shown once the GPU has drawn it.
    fn show(&self, device: Arc<Device>, target: Arc<Target>) {
        match device.mark() {
            Ok(mark) => self.presenter.submit(Finished {
                picture: self.picture(target),
                device,
                mark,
                epoch: self.screen.epoch(),
            }),
            Err(error) => tracing::warn!("libvlc4: a picture can't be shown: {error:#}"),
        }
    }

    fn picture(&self, target: Arc<Target>) -> SharedPicture {
        SharedPicture {
            id: target.id,
            handle: target.handle(),
            width: target.width,
            height: target.height,
            source: Arc::new(Held { _target: target, size: self.size.clone() }),
        }
    }

    /// Moves libVLC on to a texture nobody reads, waiting a little for one.
    fn move_on(&self) {
        let started = Instant::now();
        while !self.ring().advance() {
            if started.elapsed() >= FREE_TARGET_LIMIT {
                self.ring().force_advance();
                return;
            }
            thread::sleep(FREE_TARGET_POLL);
        }
    }
}

fn log_rendering(config: &RenderConfig) {
    let RenderConfig { width, height, bitdepth, transfer, primaries, .. } = *config;
    tracing::info!(
        "libvlc4: rendering {width}x{height} from {bitdepth}-bit video (transfer {transfer}, \
         primaries {primaries})"
    );
}

/// # Safety
///
/// `opaque` is the pointer registered with the callbacks: a live [`Output`].
unsafe fn output<'a>(opaque: *mut c_void) -> &'a Output {
    // SAFETY: the caller's promise; the worker keeps the output alive while callbacks run.
    unsafe { &*opaque.cast::<Output>() }
}

unsafe extern "C" fn on_setup(
    opaque: *mut *mut c_void,
    _config: *const SetupDeviceConfig,
    out: *mut SetupDeviceInfo,
) -> bool {
    // SAFETY: libVLC passes our opaque pointer and a writable info struct. The device outlives
    // the video output: it is only replaced while nothing plays.
    unsafe {
        let output = output(*opaque);
        (*out).device_context = output.device().context_pointer();
        // The context protects itself (`SetMultithreadProtected`), so it needs no mutex.
        (*out).context_mutex = std::ptr::null_mut();
    }
    true
}

unsafe extern "C" fn on_cleanup(opaque: *mut c_void) {
    // SAFETY: `opaque` is ours.
    let output = unsafe { output(opaque) };
    *output.ring() = Ring::default();
    output.size.forget_video(Instant::now());
    output.screen.close();
}

unsafe extern "C" fn on_set_window(
    opaque: *mut c_void,
    report_size: Option<ReportSize>,
    _mouse_move: *const c_void,
    _mouse_press: *const c_void,
    _mouse_release: *const c_void,
    report_opaque: *mut c_void,
) {
    // SAFETY: `opaque` is ours.
    unsafe { output(opaque) }.size.set_reporter(report_size, report_opaque);
}

unsafe extern "C" fn on_update_output(
    opaque: *mut c_void,
    config: *const RenderConfig,
    out: *mut OutputConfig,
) -> bool {
    // SAFETY: `opaque` is ours, `config` is readable and `out` writable for the call.
    let (output, config) = unsafe { (output(opaque), *config) };
    if !output.render_as(&config) {
        return false;
    }
    // SDR sRGB: libVLC converts range and colours and tone-maps HDR to match.
    let wanted = OutputConfig {
        format: OutputFormat { dxgi_format: TARGET_FORMAT },
        full_range: true,
        colorspace: COLORSPACE_BT709,
        primaries: PRIMARIES_BT709,
        transfer: TRANSFER_SRGB,
        orientation: ORIENT_TOP_LEFT,
    };
    // SAFETY: `out` is writable for the call.
    unsafe { out.write(wanted) };
    true
}

unsafe extern "C" fn on_swap(opaque: *mut c_void) {
    // SAFETY: `opaque` is ours.
    unsafe { output(opaque) }.picture_finished();
}

unsafe extern "C" fn on_make_current(opaque: *mut c_void, enter: bool) -> bool {
    // SAFETY: `opaque` is ours.
    let output = unsafe { output(opaque) };
    if enter && let Some(target) = output.ring().drawing() {
        output.device().clear(target);
    }
    true
}

unsafe extern "C" fn on_select_plane(opaque: *mut c_void, plane: usize, out: *mut c_void) -> bool {
    // SAFETY: `opaque` is ours.
    let output = unsafe { output(opaque) };
    let ring = output.ring();
    let Some(target) = ring.drawing().filter(|_| plane == 0) else { return false };
    // SAFETY: for Direct3D 11, `out` receives the plane's `ID3D11RenderTargetView*`.
    unsafe { out.cast::<*mut c_void>().write(target.view_pointer()) };
    true
}
