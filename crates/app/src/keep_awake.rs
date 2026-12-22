//! "Low audio latency": keeps the headphones from going into standby.
//!
//! When nothing plays, Windows stops the Bluetooth audio stream and the buds
//! doze off, so the next sound starts late or loses its beginning. Playing
//! silence keeps the stream open. It does not shorten the delay Bluetooth adds
//! to sound that is already playing.
//!
//! An open stream also keeps the PC from going to sleep, so it stops when
//! nobody has touched the PC for a while and starts again on the next input.

use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::Duration;

use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, IAudioClient, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, eMultimedia, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree,
};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows::core::Result;

use crate::media::is_headphones;

const CHECK: Duration = Duration::from_millis(500);
/// Longer than `CHECK`, so a late wake-up does not let the stream run dry.
const BUFFER: Duration = Duration::from_secs(2);
const IDLE_LIMIT: Duration = Duration::from_secs(3 * 60);

pub struct KeepAwake(Sender<bool>);

impl KeepAwake {
    pub fn start(on: bool) -> Self {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let mut on = on;
            let mut stream: Option<SilentStream> = None;
            let mut last_error = None;
            loop {
                // Nothing to do while off, so sleep until switched on.
                let message = if on { rx.recv_timeout(CHECK) } else { rx.recv().map_err(|_| RecvTimeoutError::Disconnected) };
                match message {
                    Ok(value) => on = value,
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
                let was_playing = stream.is_some();
                let error = update(on, &mut stream).err();
                if error.is_some() {
                    stream = None; // e.g. the headphones just disconnected
                }
                if was_playing != stream.is_some() {
                    eprintln!("low latency: {}", if stream.is_some() { "keeping headphones awake" } else { "stopped" });
                }
                // Once per problem, not twice a second.
                if let Some(e) = error.as_ref().filter(|e| last_error != Some(e.code())) {
                    eprintln!("low latency: {e}");
                }
                last_error = error.map(|e| e.code());
            }
        });
        Self(tx)
    }

    pub fn set(&self, on: bool) {
        let _ = self.0.send(on);
    }
}

/// Start, feed, move or stop the silent stream, whichever is due.
fn update(on: bool, stream: &mut Option<SilentStream>) -> Result<()> {
    if !on || idle_time() >= IDLE_LIMIT {
        *stream = None;
        return Ok(());
    }
    let device = default_output()?;
    if !is_headphones(&device)? {
        *stream = None;
        return Ok(());
    }
    let id = device_id(&device)?;
    match stream {
        Some(s) if s.device == id => s.feed(),
        _ => {
            *stream = None; // close the old one first
            *stream = Some(SilentStream::open(&device, id)?);
            Ok(())
        }
    }
}

struct SilentStream {
    device: String,
    client: IAudioClient,
    render: IAudioRenderClient,
    frames: u32,
}

impl SilentStream {
    fn open(device: &IMMDevice, id: String) -> Result<Self> {
        // SAFETY: standard WASAPI set-up; the format is freed after its last use.
        let stream = unsafe {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = client.GetMixFormat()?;
            let duration = BUFFER.as_nanos() as i64 / 100;
            let ready = client.Initialize(AUDCLNT_SHAREMODE_SHARED, 0, duration, 0, format, None);
            CoTaskMemFree(Some(format.cast()));
            ready?;
            let render = client.GetService()?;
            let frames = client.GetBufferSize()?;
            SilentStream { device: id, client, render, frames }
        };
        stream.feed()?;
        unsafe { stream.client.Start()? };
        Ok(stream)
    }

    /// Top the buffer up with silence.
    fn feed(&self) -> Result<()> {
        // SAFETY: the SILENT flag means the buffer we get is never read.
        unsafe {
            let free = self.frames - self.client.GetCurrentPadding()?;
            if free > 0 {
                self.render.GetBuffer(free)?;
                self.render.ReleaseBuffer(free, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)?;
            }
        }
        Ok(())
    }
}

impl Drop for SilentStream {
    fn drop(&mut self) {
        let _ = unsafe { self.client.Stop() };
    }
}

fn default_output() -> Result<IMMDevice> {
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        devices.GetDefaultAudioEndpoint(eRender, eMultimedia)
    }
}

fn device_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: GetId returns a NUL-terminated string that we must free.
    unsafe {
        let id = device.GetId()?;
        let text = String::from_utf16_lossy(id.as_wide());
        CoTaskMemFree(Some(id.0.cast()));
        Ok(text)
    }
}

/// Time since the last key press or mouse movement.
fn idle_time() -> Duration {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `info` has its size set. Both counters wrap together.
    unsafe {
        if !GetLastInputInfo(&mut info).as_bool() {
            return Duration::ZERO;
        }
        Duration::from_millis(GetTickCount().wrapping_sub(info.dwTime).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Plays silence on whatever output this PC has (nothing is heard).
    #[test]
    fn silent_stream_runs_and_refills() {
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let Ok(device) = default_output() else {
            eprintln!("no audio output here, skipping");
            return;
        };
        let stream = SilentStream::open(&device, device_id(&device).unwrap()).unwrap();
        let queued = || unsafe { stream.client.GetCurrentPadding().unwrap() };
        std::thread::sleep(Duration::from_millis(700));
        let before = queued();
        assert!(before < stream.frames, "the device is not consuming the stream");
        assert!(before > 0, "ran dry");
        stream.feed().unwrap();
        assert!(queued() > before);
    }
}
