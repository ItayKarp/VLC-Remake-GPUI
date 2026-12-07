//! What libVLC 4's Direct3D 11 output callbacks talk to: the device it renders with, the
//! shared texture it renders into, and what the window needs to draw that texture.
//!
//! libVLC calls the callbacks on its own threads and renders at its own pace. They only touch
//! this state and never call libVLC, except for the size report libVLC hands out itself.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use anyhow::Result;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::{DevicePixels, SharedTexture, size};

use crate::d3d::{Device, TARGET_FORMAT, Target};
use crate::libvlc::{
    COLORSPACE_BT709, METADATA_FRAME_HDR10, ORIENT_TOP_LEFT, OutputCallbacks, OutputConfig,
    OutputFormat, PRIMARIES_BT709, RenderConfig, ReportSize, SetupDeviceConfig, SetupDeviceInfo,
    TRANSFER_SRGB,
};

/// The size rendered at until the window reports its own.
const FIRST_SIZE: (u32, u32) = (1280, 720);
/// How many textures libVLC renders into in turn. The window reads the newest finished one,
/// libVLC draws the next, and the third keeps the one the window may still be drawing from
/// untouched for a whole picture longer.
const RING: usize = 3;

/// The video libVLC said it renders, for the report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// Bits per channel.
    pub bitdepth: u32,
    /// `libvlc_video_transfer_func_t`: 6 is PQ, 8 is HLG.
    pub transfer: i32,
    /// `libvlc_video_color_primaries_t`: 4 is BT.2020.
    pub primaries: i32,
    /// Whether libVLC passed HDR10 mastering metadata with a frame.
    pub hdr10_metadata: bool,
}

/// How long libVLC's video thread waited for the GPU to finish pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GpuWait {
    /// The mean wait per picture, in microseconds.
    pub mean_micros: u64,
    /// The longest wait, in microseconds.
    pub longest_micros: u64,
}

/// The state shared between libVLC's video thread and the window.
pub struct Output {
    device: Device,
    state: Mutex<State>,
    /// Serializes size reports, as libVLC asks; never held together with `state`.
    report: Mutex<Report>,
    frames: AtomicU64,
    /// The waits for the GPU, in microseconds: all of them added up, and the longest.
    waited: (AtomicU64, AtomicU64),
    wake: UnboundedSender<()>,
    wake_pending: AtomicBool,
}

#[derive(Default)]
struct State {
    /// The textures libVLC renders into in turn, with the ids the window knows them by; empty
    /// while the output is closed.
    ring: Vec<(u64, Target)>,
    /// Which of `ring` libVLC renders into now.
    back: usize,
    /// The ring before a resize: the window still shows one of its textures until the first
    /// picture at the new size is finished, and may yet have to open it.
    retired: Vec<(u64, Target)>,
    next_id: u64,
    shown: Option<SharedTexture>,
    source: Source,
}

impl State {
    /// The target libVLC renders into now.
    fn back(&self) -> Option<&Target> {
        self.ring.get(self.back).map(|(_, target)| target)
    }

    /// Shows the picture just finished and moves libVLC on to the next target.
    fn present(&mut self) {
        let Some((id, target)) = self.ring.get(self.back) else { return };
        self.shown = Some(SharedTexture {
            id: *id,
            handle: target.handle(),
            size: size(DevicePixels(target.width as i32), DevicePixels(target.height as i32)),
        });
        self.back = (self.back + 1) % self.ring.len();
    }
}

/// libVLC's size reporter and the size last asked for.
struct Report {
    wanted: (u32, u32),
    /// The callback and its opaque pointer, kept as an address so the state stays `Send`.
    to: Option<(ReportSize, usize)>,
}

impl Output {
    /// The output and the receiver that ticks once per batch of finished pictures.
    pub fn new() -> Result<(Arc<Self>, UnboundedReceiver<()>)> {
        let (wake, woken) = unbounded();
        let output = Self {
            device: Device::new()?,
            state: Mutex::default(),
            report: Mutex::new(Report { wanted: FIRST_SIZE, to: None }),
            frames: AtomicU64::new(0),
            waited: (AtomicU64::new(0), AtomicU64::new(0)),
            wake,
            wake_pending: AtomicBool::new(false),
        };
        Ok((Arc::new(output), woken))
    }

    /// The texture holding the newest picture, if the video output is open.
    pub fn texture(&self) -> Option<SharedTexture> {
        self.wake_pending.store(false, Ordering::Release);
        self.state().shown
    }

    /// How many pictures libVLC has finished.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Relaxed)
    }

    /// How long the video thread has waited for the GPU.
    pub fn gpu_wait(&self) -> GpuWait {
        GpuWait {
            mean_micros: self.waited.0.load(Ordering::Relaxed) / self.frames().max(1),
            longest_micros: self.waited.1.load(Ordering::Relaxed),
        }
    }

    /// What libVLC said about the video.
    pub fn source(&self) -> Source {
        self.state().source
    }

    /// Asks libVLC to render at `width` × `height` pixels from now on.
    pub fn set_size(&self, width: u32, height: u32) {
        let mut report = self.report.lock().unwrap_or_else(PoisonError::into_inner);
        if report.wanted == (width, height) || width == 0 || height == 0 {
            return;
        }
        report.wanted = (width, height);
        report.send();
    }

    /// The callbacks to register, with `self` as their opaque pointer.
    pub fn callbacks() -> OutputCallbacks {
        OutputCallbacks {
            setup: on_setup,
            cleanup: on_cleanup,
            set_window: on_set_window,
            update_output: on_update_output,
            swap: on_swap,
            make_current: on_make_current,
            metadata: on_metadata,
            select_plane: on_select_plane,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wake(&self) {
        if !self.wake_pending.swap(true, Ordering::AcqRel) {
            // The window may already be gone during shutdown; then nobody needs waking.
            self.wake.unbounded_send(()).ok();
        }
    }

    /// Replaces the ring with one of the size libVLC renders at next. The window keeps showing
    /// the old picture until the first new one is finished.
    fn resize(&self, width: u32, height: u32) -> Result<()> {
        let targets = (0..RING)
            .map(|_| self.device.create_target(width.max(1), height.max(1)))
            .collect::<Result<Vec<_>>>()?;
        let mut state = self.state();
        let first_id = state.next_id + 1;
        state.next_id += RING as u64;
        let ring = (first_id..).zip(targets).collect();
        state.retired = std::mem::replace(&mut state.ring, ring);
        state.back = 0;
        Ok(())
    }
}

impl Report {
    fn send(&self) {
        if let Some((report, opaque)) = self.to {
            // SAFETY: libVLC gave this callback and pointer for exactly this call, valid until
            // it sets another; calls are serialized by the lock around `self`.
            unsafe { report(opaque as *mut c_void, self.wanted.0, self.wanted.1) };
        }
    }
}

/// # Safety
///
/// `opaque` is the pointer registered with the callbacks: a live [`Output`].
unsafe fn output<'a>(opaque: *mut c_void) -> &'a Output {
    // SAFETY: the caller's promise; the player keeps the output alive while callbacks run.
    unsafe { &*opaque.cast::<Output>() }
}

unsafe extern "C" fn on_setup(
    opaque: *mut *mut c_void,
    _config: *const SetupDeviceConfig,
    out: *mut SetupDeviceInfo,
) -> bool {
    // SAFETY: libVLC passes our opaque pointer and a writable info struct.
    unsafe {
        let output = output(*opaque);
        (*out).device_context = output.device.context_pointer();
        // The context is only used inside these callbacks, so it needs no mutex.
        (*out).context_mutex = std::ptr::null_mut();
    }
    true
}

unsafe extern "C" fn on_cleanup(opaque: *mut c_void) {
    // SAFETY: `opaque` is ours.
    let output = unsafe { output(opaque) };
    let mut state = output.state();
    state.shown = None;
    state.ring.clear();
    state.retired.clear();
    drop(state);
    output.wake();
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
    let output = unsafe { output(opaque) };
    let mut report = output.report.lock().unwrap_or_else(PoisonError::into_inner);
    report.to = report_size.map(|callback| (callback, report_opaque as usize));
    report.send();
}

unsafe extern "C" fn on_update_output(
    opaque: *mut c_void,
    config: *const RenderConfig,
    out: *mut OutputConfig,
) -> bool {
    // SAFETY: `opaque` is ours, `config` is readable and `out` writable for the call.
    let (output, config) = unsafe { (output(opaque), *config) };
    if let Err(error) = output.resize(config.width, config.height) {
        eprintln!("the video output can't be resized: {error:#}");
        return false;
    }
    let mut state = output.state();
    state.source.bitdepth = config.bitdepth;
    state.source.transfer = config.transfer;
    state.source.primaries = config.primaries;
    drop(state);
    println!("libVLC renders {config:?}");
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
    let output = unsafe { output(opaque) };
    match output.device.finish() {
        Ok(waited) => {
            let micros = u64::try_from(waited.as_micros()).unwrap_or(u64::MAX);
            output.waited.0.fetch_add(micros, Ordering::Relaxed);
            output.waited.1.fetch_max(micros, Ordering::Relaxed);
        }
        Err(error) => eprintln!("waiting for the GPU: {error:#}"),
    }
    output.state().present();
    output.frames.fetch_add(1, Ordering::Relaxed);
    output.wake();
}

unsafe extern "C" fn on_make_current(opaque: *mut c_void, enter: bool) -> bool {
    // SAFETY: `opaque` is ours.
    let output = unsafe { output(opaque) };
    if enter && let Some(target) = output.state().back() {
        output.device.clear(target);
    }
    true
}

unsafe extern "C" fn on_metadata(opaque: *mut c_void, kind: i32, _metadata: *const c_void) {
    if kind == METADATA_FRAME_HDR10 {
        // SAFETY: `opaque` is ours.
        unsafe { output(opaque) }.state().source.hdr10_metadata = true;
    }
}

unsafe extern "C" fn on_select_plane(opaque: *mut c_void, plane: usize, out: *mut c_void) -> bool {
    // SAFETY: `opaque` is ours.
    let output = unsafe { output(opaque) };
    let state = output.state();
    let Some(target) = state.back().filter(|_| plane == 0) else { return false };
    // SAFETY: for Direct3D 11, `out` receives the plane's `ID3D11RenderTargetView*`.
    unsafe { out.cast::<*mut c_void>().write(target.view_pointer()) };
    true
}
