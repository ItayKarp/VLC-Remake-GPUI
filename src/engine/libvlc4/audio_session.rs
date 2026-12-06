//! Whether Windows plays a sound stream of this process.
//!
//! libVLC's WASAPI output can come to play by itself under a pause ([`super::pause`]). libVLC
//! does not say so, but Windows does: the streams a process plays on an output device form
//! audio sessions, and a session counts as active exactly while one of its streams runs. A
//! pause that libVLC carried out stops the stream, so an active session under a pause is the
//! stream that plays by itself. The silent stream that keeps a slow output awake
//! ([`super::keep_awake`]) runs under a pause too, in a session of its own, which is not
//! counted.

use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
    CoUninitialize,
};
use windows::core::{GUID, Interface as _, Result};

use super::silent_stream::SESSION;

/// Whether a sound stream of libVLC's runs in this process, on any output device. `None` when
/// Windows could not be asked.
pub fn runs() -> Option<bool> {
    // SAFETY: COM is told this thread uses it, and told that it no longer does only when the
    // first call took, after every COM object made in between is gone.
    let taken = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let runs = any_device_plays(std::process::id(), Some(SESSION));
    if taken {
        // SAFETY: as above.
        unsafe { CoUninitialize() };
    }
    runs.inspect_err(|error| {
        tracing::warn!("libvlc4: couldn't ask for the audio sessions: {error}");
    })
    .ok()
}

/// Whether a stream of `process` runs on any output, not counting the session `apart`.
fn any_device_plays(process: u32, apart: Option<GUID>) -> Result<bool> {
    // SAFETY: COM calls on objects that live until the end of the block.
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        for index in 0..devices.GetCount()? {
            if device_plays(&devices.Item(index)?, process, apart)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// Whether a stream of `process` runs on `device`, not counting the session `apart`.
///
/// # Safety
///
/// COM is in use on this thread.
unsafe fn device_plays(device: &IMMDevice, process: u32, apart: Option<GUID>) -> Result<bool> {
    // SAFETY: COM calls on objects that live until the end of the block.
    unsafe {
        let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
        let sessions = manager.GetSessionEnumerator()?;
        for index in 0..sessions.GetCount()? {
            let session: IAudioSessionControl2 = sessions.GetSession(index)?.cast()?;
            // A session of several processes, as the system sounds are, answers with an error.
            let ours = session.GetProcessId().is_ok_and(|id| id == process);
            if ours
                && session.GetState()? == AudioSessionStateActive
                && !apart.is_some_and(|apart| names(&identifier(&session), apart))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// What Windows calls `session`; empty when it won't say.
///
/// # Safety
///
/// COM is in use on this thread.
unsafe fn identifier(session: &IAudioSessionControl2) -> String {
    // SAFETY: a COM call on a live object; the string is Windows' to allocate and the
    // caller's to free, once, after it is copied.
    unsafe {
        let Ok(text) = session.GetSessionIdentifier() else { return String::new() };
        let identifier = text.to_hstring().to_string_lossy();
        CoTaskMemFree(Some(text.as_ptr().cast()));
        identifier
    }
}

/// Whether a session's identifier, which ends in the id the session's streams were opened
/// with, names `session`.
fn names(identifier: &str, session: GUID) -> bool {
    identifier.to_ascii_uppercase().contains(&format!("{session:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_process_that_plays_no_sound_has_no_running_stream() {
        // A machine without an audio service can't be asked at all.
        assert_ne!(runs(), Some(true));
    }

    #[test]
    fn a_session_is_known_by_the_id_its_identifier_ends_in() {
        let device = r"{0.0.0.00000000}.{5c0391e4-a392-4cb8-bf42-da2d92d34a9c}";
        let program = r"\Device\HarddiskVolume3\RedesignedVLC.exe";
        let silent = format!("{device}|{program}%b{{c150a407-aadb-436d-bd5a-6ac4dab3dec8}}");
        let other = format!("{device}|{program}%b{{00000000-0000-0000-0000-000000000000}}");

        assert!(names(&silent, SESSION));
        assert!(!names(&other, SESSION));
    }

    #[test]
    #[ignore = "needs a sound output"]
    fn the_silent_stream_that_keeps_an_output_awake_does_not_count_as_sound() {
        use std::time::Duration;

        use crate::engine::libvlc4::silent_stream::Outputs;

        // SAFETY: this thread uses COM until the test ends; nothing is uninitialized after.
        _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let stream = Outputs::new().unwrap().default_output().unwrap().open().unwrap();
        stream.start(Duration::from_secs(1)).unwrap();

        assert!(any_device_plays(std::process::id(), None).unwrap());
        assert_eq!(runs(), Some(false));
    }
}
