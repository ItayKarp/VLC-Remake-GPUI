//! The Direct3D 11 device libVLC decodes and renders with, and the texture it renders into.
//!
//! GPUI draws with its own device, so the texture is created shareable and GPUI opens it by
//! its NT handle. Both devices are on the first adapter, as shared textures need. Nothing
//! orders the two devices' work, so a texture must be finished ([`Device::finish`]) before the
//! other device is told to draw it, and not drawn into again while that device may read it.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_QUERY_DESC, D3D11_QUERY_EVENT,
    D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, IDXGIAdapter1, IDXGIFactory1, IDXGIResource1,
};
use windows::core::{BOOL, Interface as _};

/// The format GPUI's swap chain uses, so the picture is drawn without conversion.
pub const TARGET_FORMAT: i32 = DXGI_FORMAT_B8G8R8A8_UNORM.0;
/// What a cleared target shows: opaque black.
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// The longest [`Device::finish`] waits for the GPU.
const FINISH_TIMEOUT: Duration = Duration::from_millis(50);

/// libVLC's device and its immediate context.
pub struct Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

impl Device {
    /// A device on the first adapter (the one GPUI picks), able to decode video, with its
    /// context protected for use from libVLC's threads.
    pub fn new() -> Result<Self> {
        // SAFETY: plain factory and device creation; every out-pointer is a live local.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().context("creating a DXGI factory")?;
            let adapter: IDXGIAdapter1 = factory.EnumAdapters1(0).context("no graphics adapter")?;
            let mut device = None;
            let mut context = None;
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&raw mut device),
                None,
                Some(&raw mut context),
            )
            .context("creating the Direct3D 11 device")?;
            let device = device.context("no device")?;
            let context = context.context("no device context")?;
            let multithread: ID3D10Multithread = context.cast()?;
            let _was_protected = multithread.SetMultithreadProtected(true);
            Ok(Self { device, context })
        }
    }

    /// The `ID3D11DeviceContext*` to hand libVLC; it stays valid while `self` lives.
    pub fn context_pointer(&self) -> *mut std::ffi::c_void {
        self.context.as_raw()
    }

    /// Sends the queued drawing to the GPU and waits until it has run, so another device
    /// that samples the target afterwards sees the finished picture. Gives up after
    /// [`FINISH_TIMEOUT`]: a late picture beats a stalled video thread. Answers how long it
    /// waited.
    pub fn finish(&self) -> Result<Duration> {
        let description = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        let mut query = None;
        // SAFETY: the description is valid and `query` is a live local.
        unsafe { self.device.CreateQuery(&raw const description, Some(&raw mut query)) }
            .context("creating an event query")?;
        let query = query.context("no event query")?;
        let started = Instant::now();
        let mut done = BOOL(0);
        // SAFETY: the query belongs to this device; `done` is writable for a `BOOL`, which is
        // what an event query answers with once the GPU has caught up.
        unsafe {
            self.context.End(&query);
            self.context.Flush();
            while !done.as_bool() && started.elapsed() < FINISH_TIMEOUT {
                let size = size_of::<BOOL>() as u32;
                self.context.GetData(&query, Some((&raw mut done).cast()), size, 0)?;
                std::thread::yield_now();
            }
        }
        Ok(started.elapsed())
    }

    /// Clears `target` to black.
    pub fn clear(&self, target: &Target) {
        // SAFETY: the view belongs to this device and is live.
        unsafe { self.context.ClearRenderTargetView(&target.view, &BLACK) };
    }

    /// A `width` × `height` texture libVLC can render into and another device can read.
    pub fn create_target(&self, width: u32, height: u32) -> Result<Target> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED.0 | D3D11_RESOURCE_MISC_SHARED_NTHANDLE.0)
                as u32,
        };
        // SAFETY: the description is valid and every out-pointer is a live local.
        unsafe {
            let mut texture: Option<ID3D11Texture2D> = None;
            self.device
                .CreateTexture2D(&raw const description, None, Some(&raw mut texture))
                .context("creating the shared texture")?;
            let texture = texture.context("no texture")?;
            let mut view = None;
            self.device
                .CreateRenderTargetView(&texture, None, Some(&raw mut view))
                .context("creating the render target view")?;
            let view = view.context("no render target view")?;
            let handle = texture
                .cast::<IDXGIResource1>()?
                .CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, None)
                .context("sharing the texture")?;
            Ok(Target { _texture: texture, view, handle, width, height })
        }
    }
}

/// A texture libVLC renders into, shared by an NT handle.
pub struct Target {
    _texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    handle: HANDLE,
    /// The texture's width in pixels.
    pub width: u32,
    /// The texture's height in pixels.
    pub height: u32,
}

impl Target {
    /// The `ID3D11RenderTargetView*` libVLC draws through; valid while `self` lives.
    pub fn view_pointer(&self) -> *mut std::ffi::c_void {
        self.view.as_raw()
    }

    /// The NT handle another device opens the texture by; valid while `self` lives.
    pub fn handle(&self) -> isize {
        self.handle.0 as isize
    }
}

impl Drop for Target {
    fn drop(&mut self) {
        // SAFETY: the handle came from `CreateSharedHandle` and is closed once. A device that
        // opened the texture keeps its own reference to it.
        if let Err(error) = unsafe { CloseHandle(self.handle) } {
            eprintln!("closing a shared texture handle: {error}");
        }
    }
}

// SAFETY: Direct3D 11 devices are free-threaded, and the context is multithread-protected.
unsafe impl Send for Device {}
// SAFETY: as above.
unsafe impl Sync for Device {}
// SAFETY: the texture, view and handle are only reference-counted or closed here.
unsafe impl Send for Target {}
