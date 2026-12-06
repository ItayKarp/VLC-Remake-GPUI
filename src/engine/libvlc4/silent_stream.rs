//! A silent sound stream on Windows' default output, and how long that output takes to start
//! playing it.
//!
//! [`super::keep_awake`] says what the stream is for. It plays in an audio session of its own
//! ([`SESSION`]), which Windows' volume mixer does not show, so that
//! [`super::audio_session`] can tell it from libVLC's sound.

use std::thread;
use std::time::{Duration, Instant};

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE,
    AUDCLNT_SESSIONFLAGS_EXPIREWHENUNOWNED, AUDCLNT_SHAREMODE_SHARED, IAudioClient, IAudioClock,
    IAudioRenderClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree};
use windows::core::{GUID, Result};

/// The audio session the silent streams play in.
pub const SESSION: GUID = GUID::from_u128(0xc150_a407_aadb_436d_bd5a_6ac4_dab3_dec8);
/// The silence a stream holds when it starts, in units of 100 ns: something for the output to
/// play when it comes awake. The stream is never given more, and runs on empty.
const SILENCE: i64 = 1_000_000;
/// How often a starting stream is asked whether its output plays yet.
const ASKED_EVERY: Duration = Duration::from_millis(5);

/// Windows' sound outputs. COM must be in use on the thread that makes and uses them.
pub struct Outputs(IMMDeviceEnumerator);

impl Outputs {
    /// Fails on a machine without an audio service.
    pub fn new() -> Result<Self> {
        // SAFETY: a COM call, on a thread that uses COM.
        unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }.map(Self)
    }

    /// The output libVLC plays to: Windows' default one. Fails when there is none.
    pub fn default_output(&self) -> Result<Output> {
        // SAFETY: COM calls on live objects; the id is a string Windows allocated for the
        // caller, freed once after it is copied.
        unsafe {
            let device = self.0.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let text = device.GetId()?;
            let id = text.to_hstring().to_string_lossy();
            CoTaskMemFree(Some(text.as_ptr().cast()));
            Ok(Output { id, device })
        }
    }
}

/// One sound output.
pub struct Output {
    /// What Windows calls it: the same for as long as the output exists.
    pub id: String,
    device: IMMDevice,
}

impl Output {
    /// A silent stream on this output, not started yet.
    pub fn open(&self) -> Result<SilentStream> {
        let flags = AUDCLNT_SESSIONFLAGS_DISPLAY_HIDE | AUDCLNT_SESSIONFLAGS_EXPIREWHENUNOWNED;
        // SAFETY: COM calls on live objects; the format is Windows' to allocate and the
        // caller's to free, once, after the stream took its copy.
        unsafe {
            let client: IAudioClient = self.device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let made = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                flags,
                SILENCE,
                0,
                format,
                Some(&SESSION),
            );
            CoTaskMemFree(Some(format.cast()));
            made?;
            let render: IAudioRenderClient = client.GetService()?;
            let frames = client.GetBufferSize()?;
            render.GetBuffer(frames)?;
            render.ReleaseBuffer(frames, AUDCLNT_BUFFERFLAGS_SILENT.0.cast_unsigned())?;
            Ok(SilentStream { clock: client.GetService()?, client })
        }
    }
}

/// A silent stream; it stops when dropped.
pub struct SilentStream {
    client: IAudioClient,
    clock: IAudioClock,
}

impl SilentStream {
    /// Starts the stream and waits until the output plays it. Answers how long that took, or
    /// `None` when it took longer than `patience`; the stream runs on either way.
    pub fn start(&self, patience: Duration) -> Result<Option<Duration>> {
        let from = Instant::now();
        // SAFETY: a COM call on a live object.
        unsafe { self.client.Start()? };
        while from.elapsed() < patience {
            if self.played()? > 0 {
                return Ok(Some(from.elapsed()));
            }
            thread::sleep(ASKED_EVERY);
        }
        Ok(None)
    }

    /// Whether the stream still runs: an output that goes away takes its streams with it.
    pub fn runs(&self) -> bool {
        // SAFETY: a COM call on a live object.
        unsafe { self.client.GetCurrentPadding() }.is_ok()
    }

    /// How much the output has played of the stream, in the output's own unit.
    fn played(&self) -> Result<u64> {
        let mut position = 0;
        // SAFETY: a COM call on a live object, writing to a live integer.
        unsafe { self.clock.GetPosition(&raw mut position, None)? };
        Ok(position)
    }
}

impl Drop for SilentStream {
    fn drop(&mut self) {
        // SAFETY: a COM call on a live object. A stream whose output is gone fails to stop,
        // and is as stopped as it gets.
        _ = unsafe { self.client.Stop() };
    }
}
