//! The Direct3D 11 device libVLC decodes and renders with, and the textures it renders into.
//!
//! GPUI draws with its own device, so each texture is created shareable and GPUI opens it by
//! its NT handle. Shared textures need both devices on one adapter: this one takes the first
//! adapter a device can be created on, the rule GPUI follows. Nothing orders the two devices'
//! work, so a texture must be finished (a [`Mark`] passed) before the other device is told to
//! draw it, and not drawn into again while that device may read it.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_QUERY_DESC,
    D3D11_QUERY_EVENT, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Query, ID3D11RenderTargetView, ID3D11Texture2D,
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
/// `GetData` flags that leave it free to send the device's queued commands to the GPU.
const GET_DATA_FLUSHING: u32 = 0;

/// The id the next [`Target`] gets; ids are never reused, as GPUI keeps textures by id.
static NEXT_TARGET_ID: AtomicU64 = AtomicU64::new(1);

/// libVLC's device and its immediate context.
pub struct Device {
    pub(super) device: ID3D11Device,
    pub(super) context: ID3D11DeviceContext,
}

impl Device {
    /// A device on the first adapter one can be created on, able to decode video where the
    /// adapter can, with its context protected for use from several threads.
    pub fn new() -> Result<Self> {
        // SAFETY: plain factory and adapter enumeration; `EnumAdapters1` fails past the last.
        let mut adapters = unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().context("creating a DXGI factory")?;
            (0..).map_while(move |index| factory.EnumAdapters1(index).ok())
        };
        let video = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        let (device, context) = adapters
            .find_map(|adapter| {
                create(&adapter, video)
                    .or_else(|| create(&adapter, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
            })
            .context("no graphics adapter can create a Direct3D 11 device")?;
        // SAFETY: the context is live; the cast only asks for another interface of it.
        unsafe {
            let multithread: ID3D10Multithread = context.cast()?;
            let _was_protected = multithread.SetMultithreadProtected(true);
        }
        Ok(Self { device, context })
    }

    /// The `ID3D11DeviceContext*` to hand libVLC; it stays valid while `self` lives.
    pub fn context_pointer(&self) -> *mut c_void {
        self.context.as_raw()
    }

    /// Whether the device was removed or reset: nothing it draws shows any more.
    pub fn is_lost(&self) -> bool {
        // SAFETY: the device is live.
        unsafe { self.device.GetDeviceRemovedReason() }.is_err()
    }

    /// Sends the queued drawing to the GPU and marks that point, to ask later whether the GPU
    /// got there.
    pub fn mark(&self) -> Result<Mark> {
        let description = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        let mut query = None;
        // SAFETY: the description is valid and `query` is a live local; the query belongs to
        // this device's context.
        unsafe {
            self.device
                .CreateQuery(&raw const description, Some(&raw mut query))
                .context("creating an event query")?;
            let query = query.context("no event query")?;
            self.context.End(&query);
            self.context.Flush();
            Ok(Mark { query })
        }
    }

    /// Whether the GPU has run everything drawn before `mark`, so another device that samples
    /// the target afterwards sees the finished picture. A lost device answers `true`: nothing
    /// will ever finish.
    ///
    /// Asking sends what is queued to the GPU, as [`Self::mark`] did. Asked without that
    /// (`D3D11_ASYNC_GETDATA_DONOTFLUSH`), a picture nothing is drawn after, such as a paused
    /// one, got no answer within 50 ms; asked this way it gets one within 5 ms (measured
    /// 2026-12-06).
    pub fn has_passed(&self, mark: &Mark) -> bool {
        let mut done = BOOL(0);
        let size = size_of::<BOOL>() as u32;
        // SAFETY: the query belongs to this device; `done` is writable for a `BOOL`, which is
        // what an event query answers with.
        let asked = unsafe {
            self.context.GetData(&mark.query, Some((&raw mut done).cast()), size, GET_DATA_FLUSHING)
        };
        asked.is_err() || done.as_bool()
    }

    /// Clears `target` to black.
    pub fn clear(&self, target: &Target) {
        // SAFETY: the view belongs to this device and is live.
        unsafe { self.context.ClearRenderTargetView(&target.view, &BLACK) };
    }

    /// A black `width` × `height` texture libVLC can render into and another device can read.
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
        let target = unsafe {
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
            let id = NEXT_TARGET_ID.fetch_add(1, Ordering::Relaxed);
            Target { _texture: texture, view, handle, id, width, height }
        };
        self.clear(&target);
        Ok(target)
    }
}

/// A device and context on `adapter` with `flags`, if it can make one of feature level 11.
fn create(
    adapter: &IDXGIAdapter1,
    flags: D3D11_CREATE_DEVICE_FLAG,
) -> Option<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: every out-pointer is a live local.
    unsafe {
        D3D11CreateDevice(
            adapter,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            flags,
            Some(&[D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&raw mut device),
            None,
            Some(&raw mut context),
        )
    }
    .ok()?;
    device.zip(context)
}

/// A point in a device's drawing, to ask [`Device::has_passed`] about.
pub struct Mark {
    query: ID3D11Query,
}

/// A texture libVLC renders into, shared by an NT handle.
pub struct Target {
    _texture: ID3D11Texture2D,
    view: ID3D11RenderTargetView,
    handle: HANDLE,
    /// Unique among every target the process ever made.
    pub id: u64,
    /// The texture's width in pixels.
    pub width: u32,
    /// The texture's height in pixels.
    pub height: u32,
}

impl Target {
    /// The `ID3D11RenderTargetView*` libVLC draws through; valid while `self` lives.
    pub fn view_pointer(&self) -> *mut c_void {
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
            tracing::warn!("libvlc4: closing a shared texture handle: {error}");
        }
    }
}

// SAFETY: Direct3D 11 devices are free-threaded, and the context is multithread-protected.
unsafe impl Send for Device {}
// SAFETY: as above.
unsafe impl Sync for Device {}
// SAFETY: a query is only used through its device's protected context.
unsafe impl Send for Mark {}
// SAFETY: the texture, view and handle are only reference-counted or closed here.
unsafe impl Send for Target {}
// SAFETY: nothing of a target changes after it is made; its pointers are only handed out.
unsafe impl Sync for Target {}
