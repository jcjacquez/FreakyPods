//! Pauses and resumes whatever is playing, through the same Windows media
//! sessions the volume flyout and media keys use.

use std::sync::mpsc::{Sender, channel};

use freakypods_core::MediaAction;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session,
    GlobalSystemMediaTransportControlsSessionManager as SessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus,
};
use windows::Win32::Media::Audio::{
    Headphones, Headset, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator, PKEY_AudioEndpoint_FormFactor, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, STGM_READ,
};
use windows::core::Result;

/// Runs media commands on their own thread: the calls block, and the UI
/// thread must not wait on another app.
pub struct MediaController {
    commands: Sender<MediaAction>,
}

impl MediaController {
    pub fn start() -> Self {
        let (commands, rx) = channel();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            // Only what we paused ourselves is ever resumed.
            let mut paused: Vec<Session> = Vec::new();
            for action in rx {
                let result = match action {
                    MediaAction::Pause => pause(&mut paused),
                    MediaAction::Resume => resume(&mut paused),
                };
                match result {
                    Ok(n) => eprintln!("media: {action:?}, {n} session(s)"),
                    Err(e) => eprintln!("media: {action:?} failed: {e}"),
                }
            }
        });
        Self { commands }
    }

    pub fn send(&self, action: MediaAction) {
        let _ = self.commands.send(action);
    }
}

fn status(session: &Session) -> Result<PlaybackStatus> {
    session.GetPlaybackInfo()?.PlaybackStatus()
}

fn pause(paused: &mut Vec<Session>) -> Result<usize> {
    if !output_is_headphones()? {
        eprintln!("media: output is not headphones, leaving playback alone");
        return Ok(0);
    }
    // Drop anything restarted by hand since; it is caught again just below.
    paused.retain(|s| status(s).is_ok_and(|st| st == PlaybackStatus::Paused));
    let mut count = 0;
    for session in SessionManager::RequestAsync()?.join()?.GetSessions()? {
        // One misbehaving app must not stop us pausing the others.
        if status(&session).is_ok_and(|st| st == PlaybackStatus::Playing)
            && session.TryPauseAsync().and_then(|op| op.join()).unwrap_or(false)
        {
            paused.push(session);
            count += 1;
        }
    }
    Ok(count)
}

fn resume(paused: &mut Vec<Session>) -> Result<usize> {
    let mut count = 0;
    for session in paused.drain(..) {
        if status(&session).is_ok_and(|st| st == PlaybackStatus::Paused)
            && session.TryPlayAsync().and_then(|op| op.join()).unwrap_or(false)
        {
            count += 1;
        }
    }
    Ok(count)
}

/// Whether Windows' default output is headphones or a headset. Without this,
/// taking out buds that are playing from a phone would pause the PC's speakers.
///
/// Asking "is it Bluetooth?" is not reliable: laptops with Intel's Bluetooth
/// audio offload list AirPods under `INTELAUDIO`, not `BTHENUM`.
pub fn output_is_headphones() -> Result<bool> {
    let device = unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eRender, eMultimedia)?
    };
    is_headphones(&device)
}

pub fn is_headphones(device: &IMMDevice) -> Result<bool> {
    let form = unsafe {
        u32::try_from(&device.OpenPropertyStore(STGM_READ)?.GetValue(&PKEY_AudioEndpoint_FormFactor)?)?
    };
    Ok(form == Headphones.0 as u32 || form == Headset.0 as u32)
}
