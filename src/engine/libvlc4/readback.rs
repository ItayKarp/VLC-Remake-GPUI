//! Reads a picture libVLC 4 rendered into a shared texture back into CPU memory, for the
//! pictures that are kept as files (the seek bar's preview strip).
//!
//! The reader has a Direct3D 11 device of its own, as GPUI does: it opens the texture by its
//! handle, copies it into a staging texture the CPU can read, and maps that. The texture must
//! be finished and held (a [`SharedPicture`] is both) for as long as the read takes.

use std::ffi::c_void;

use anyhow::{Context as _, Result, ensure};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Device1, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::core::Interface as _;

use super::d3d::Device;
use crate::engine::thumbnail::Frame;
use crate::engine::video::SharedPicture;

/// Bytes per pixel of a shared texture and of a [`Frame`].
const PIXEL: usize = 4;
/// How many opened textures are kept: the output renders into a ring of four.
const KEPT: usize = 8;

/// Copies shared textures into CPU memory.
pub struct Reader {
    device: Device,
    /// The shared textures opened so far, by picture id, newest last.
    opened: Vec<(u64, ID3D11Texture2D)>,
    /// The texture the CPU reads from, and its size.
    staging: Option<(u32, u32, ID3D11Texture2D)>,
}

impl Reader {
    /// A reader with a device on the adapter the output's device is on.
    pub fn new() -> Result<Self> {
        Ok(Self { device: Device::new()?, opened: Vec::new(), staging: None })
    }

    /// `picture`'s pixels: blue, green, red, alpha, rows packed.
    pub fn read(&mut self, picture: &SharedPicture) -> Result<Frame> {
        let (width, height) = (picture.width, picture.height);
        ensure!(width > 0 && height > 0, "an empty picture");
        let source = self.open(picture)?;
        let staging = self.staging(width, height)?;
        let row = width as usize * PIXEL;
        let mut bgra = Vec::with_capacity(row * height as usize);
        let context = &self.device.context;
        // SAFETY: both textures belong to this device and have one size and format. Mapping
        // waits for the copy; the mapped rows are `RowPitch` apart and at least `row` long,
        // and stay valid until `Unmap`.
        unsafe {
            context.CopyResource(&staging, &source);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&raw mut mapped))
                .context("mapping the staging texture")?;
            let (first, pitch) = (mapped.pData.cast::<u8>(), mapped.RowPitch as usize);
            for line in 0..height as usize {
                bgra.extend_from_slice(std::slice::from_raw_parts(first.add(line * pitch), row));
            }
            context.Unmap(&staging, 0);
        }
        Ok(Frame { width, height, bgra })
    }

    /// `picture`'s texture, opened on this device; opened textures are kept by picture id.
    fn open(&mut self, picture: &SharedPicture) -> Result<ID3D11Texture2D> {
        if let Some((_, texture)) = self.opened.iter().find(|(id, _)| *id == picture.id) {
            return Ok(texture.clone());
        }
        let handle = HANDLE(picture.handle as *mut c_void);
        // SAFETY: the handle names a shared texture that lives while `picture` does.
        let texture: ID3D11Texture2D = unsafe {
            let device: ID3D11Device1 = self.device.device.cast()?;
            device.OpenSharedResource1(handle).context("opening the shared texture")?
        };
        if self.opened.len() == KEPT {
            self.opened.remove(0);
        }
        self.opened.push((picture.id, texture.clone()));
        Ok(texture)
    }

    /// A `width` × `height` texture the CPU can read, made again when the size changes.
    fn staging(&mut self, width: u32, height: u32) -> Result<ID3D11Texture2D> {
        if let Some((_, _, texture)) =
            self.staging.as_ref().filter(|kept| (kept.0, kept.1) == (width, height))
        {
            return Ok(texture.clone());
        }
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut texture: Option<ID3D11Texture2D> = None;
        // SAFETY: the description is valid and the out-pointer is a live local.
        unsafe {
            self.device
                .device
                .CreateTexture2D(&raw const description, None, Some(&raw mut texture))
                .context("creating the staging texture")?;
        }
        let texture = texture.context("no staging texture")?;
        self.staging = Some((width, height, texture.clone()));
        Ok(texture)
    }
}

// SAFETY: the reader's device and textures are used by its owner only, one call at a time, and
// Direct3D 11 devices may be used from any thread.
unsafe impl Send for Reader {}
