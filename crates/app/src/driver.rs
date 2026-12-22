//! Talks to AirPods through the FreakyPods kernel driver (`driver/`).
//!
//! The driver turns a file handle into the AAP channel: opening connects,
//! each read is one received packet, each write one sent packet. A background
//! thread waits for connected AirPods, opens the channel, and starts over
//! whenever it drops.

use std::sync::Arc;
use std::time::Duration;

use freakypods_core::Model;
use freakypods_core::aap::Session;
use windows::Win32::Devices::Bluetooth::{BLUETOOTH_DEVICE_INFO, BluetoothGetDeviceInfo};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW, CM_Get_Device_Interface_ListW,
    CR_SUCCESS,
};
use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE, OPEN_EXISTING, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::{GUID, PCWSTR};

use crate::link::{Link, LinkError, LinkEvent, OnEvent};

/// Keep in sync with `driver/public.h`.
const INTERFACE: GUID = GUID::from_u128(0xb5e9a5c2_6f0d_4e4b_9c53_2d1f7a86e0b4);

const POLL: Duration = Duration::from_secs(3);
/// After a failed or dropped connection, give the AirPods a moment.
const RETRY: Duration = Duration::from_secs(5);
/// Between the opening packets, so the buds can act on each one.
const SETTLE: Duration = Duration::from_millis(200);
const WRITE_TIMEOUT_MS: u32 = 2000;

/// Watch for AirPods until the program ends.
pub fn start(mut on_event: OnEvent) {
    std::thread::spawn(move || {
        let mut last = None;
        loop {
            let (error, wait) = match find() {
                Err(e) => (e, POLL),
                Ok(path) => match run_channel(&path, &mut on_event) {
                    Ok(never) => match never {},
                    Err(e) => (LinkError::Io(e.message()), RETRY),
                },
            };
            // `run_channel` may have reported Up in between, so always
            // report I/O errors, but do not repeat the idle states.
            if matches!(error, LinkError::Io(_)) || last.as_ref() != Some(&error) {
                on_event(LinkEvent::Down(error.clone()));
            }
            last = Some(error);
            std::thread::sleep(wait);
        }
    });
}

/// Open the channel, then feed packets to `on_event` until it breaks.
fn run_channel(path: &[u16], on_event: &mut OnEvent) -> windows::core::Result<std::convert::Infallible> {
    let channel = Arc::new(Channel::open(path)?);
    let model = model_from_path(&String::from_utf16_lossy(path));
    on_event(LinkEvent::Up { link: Box::new(DriverLink(channel.clone())), model });
    // Read while sending: the buds answer with a burst of packets, and the
    // Bluetooth stack drops what does not fit in its queue.
    let opening = channel.clone();
    std::thread::spawn(move || {
        for packet in Session::opening_packets() {
            if let Err(e) = opening.write(packet) {
                eprintln!("AAP: opening packet failed: {e}");
                return; // the reader notices a dead channel by itself
            }
            std::thread::sleep(SETTLE);
        }
    });
    let mut buffer = vec![0u8; 4096];
    loop {
        let n = channel.read(&mut buffer)?;
        on_event(LinkEvent::Packet(buffer[..n].to_vec()));
    }
}

struct DriverLink(Arc<Channel>);

impl Link for DriverLink {
    fn send(&mut self, packet: &[u8]) -> Result<(), LinkError> {
        self.0.write(packet).map_err(|e| LinkError::Io(e.message()))
    }
}

struct Handle(HANDLE);

// SAFETY: file and event handles may be used and closed from any thread.
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: we own the handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

struct Channel(Handle);

impl Channel {
    /// `path` is NUL-terminated. Blocks while the channel connects (up to 10 s).
    fn open(path: &[u16]) -> windows::core::Result<Channel> {
        assert_eq!(path.last(), Some(&0));
        // SAFETY: `path` is a valid NUL-terminated string.
        let handle = unsafe {
            CreateFileW(
                PCWSTR(path.as_ptr()),
                GENERIC_READ.0 | GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )?
        };
        Ok(Channel(Handle(handle)))
    }

    fn read(&self, buffer: &mut [u8]) -> windows::core::Result<usize> {
        self.transfer(INFINITE, |ov| {
            // SAFETY: `transfer` keeps `buffer` and `ov` alive until the read ends.
            unsafe { ReadFile(self.0.0, Some(&mut *buffer), None, Some(ov)) }
        })
    }

    fn write(&self, packet: &[u8]) -> windows::core::Result<()> {
        self.transfer(WRITE_TIMEOUT_MS, |ov| {
            // SAFETY: as in `read`.
            unsafe { WriteFile(self.0.0, Some(packet), None, Some(ov)) }
        })
        .map(|_| ())
    }

    /// Start an overlapped operation and wait for it. Never returns while the
    /// kernel may still use the buffer: on timeout it cancels, then waits.
    fn transfer(
        &self,
        timeout_ms: u32,
        start: impl FnOnce(*mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> windows::core::Result<usize> {
        // SAFETY: plain event creation; `event` outlives the operation.
        let event = Handle(unsafe { CreateEventW(None, true, false, None)? });
        let mut ov = OVERLAPPED { hEvent: event.0, ..Default::default() };
        let ov = &raw mut ov;
        if let Err(e) = start(ov) {
            if e.code() != ERROR_IO_PENDING.to_hresult() {
                return Err(e);
            }
        }
        let mut done = 0u32;
        // SAFETY: `ov` stays valid until GetOverlappedResult (waiting) returns.
        unsafe {
            if WaitForSingleObject(event.0, timeout_ms) != WAIT_OBJECT_0 {
                let _ = CancelIoEx(self.0.0, Some(ov));
            }
            GetOverlappedResult(self.0.0, ov, &mut done, true)?;
        }
        Ok(done as usize)
    }
}

/// Interface path of AirPods that are connected to this PC right now.
///
/// Checked before opening, because opening the channel to AirPods that are
/// busy with a phone would make Windows try to connect to them.
fn find() -> Result<Vec<u16>, LinkError> {
    let paths = interfaces().map_err(LinkError::Io)?;
    if paths.is_empty() {
        return Err(LinkError::DriverMissing);
    }
    paths
        .into_iter()
        .find(|p| address_from_path(&String::from_utf16_lossy(p)).is_some_and(is_connected))
        .ok_or(LinkError::NotConnected)
}

/// NUL-terminated paths of every AirPods our driver is attached to.
fn interfaces() -> Result<Vec<Vec<u16>>, String> {
    let mut len = 0u32;
    // SAFETY: the buffer is as long as we say; the list may only shrink.
    let list = unsafe {
        let flags = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
        let r = CM_Get_Device_Interface_List_SizeW(&mut len, &INTERFACE, None, flags);
        if r != CR_SUCCESS {
            return Err(format!("could not look for the driver ({})", r.0));
        }
        let mut list = vec![0u16; len as usize];
        let r = CM_Get_Device_Interface_ListW(&INTERFACE, None, &mut list, flags);
        if r != CR_SUCCESS {
            return Err(format!("could not look for the driver ({})", r.0));
        }
        list
    };
    Ok(split_list(&list))
}

/// Split a double-NUL-terminated list, keeping each entry's NUL.
fn split_list(list: &[u16]) -> Vec<Vec<u16>> {
    list.split_inclusive(|&c| c == 0).filter(|s| s.len() > 1).map(<[u16]>::to_vec).collect()
}

/// `\\?\BTHENUM#{…}_VID&…#7&…&0&AABBCCDDEEFF_C00000000#{…}` → the address.
fn address_from_path(path: &str) -> Option<u64> {
    let instance = path.split('#').nth(2)?;
    let address = instance.rsplit('&').next()?.split('_').next()?;
    (address.len() == 12).then(|| u64::from_str_radix(address, 16).ok()).flatten()
}

/// The Bluetooth product ID is the same number the broadcasts use.
fn model_from_path(path: &str) -> Option<Model> {
    let id = path.split('#').nth(1)?.to_ascii_uppercase();
    let (_, pid) = id.rsplit_once("PID&")?;
    u16::from_str_radix(pid, 16).ok().map(Model::from_id)
}

fn is_connected(address: u64) -> bool {
    let mut info =
        BLUETOOTH_DEVICE_INFO { dwSize: size_of::<BLUETOOTH_DEVICE_INFO>() as u32, ..Default::default() };
    info.Address.Anonymous.ullLong = address;
    // SAFETY: `info` is initialised as documented (size and address).
    let status = unsafe { BluetoothGetDeviceInfo(None, &mut info) };
    if status != 0 {
        eprintln!("AAP: BluetoothGetDeviceInfo failed ({status})");
        return false;
    }
    info.fConnected.as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_address_from_an_interface_path() {
        let path = r"\\?\BTHENUM#{74ec2172-0bad-4d01-8f77-997b2be0722a}_VID&0001004c_PID&2027#7&3b5cea3a&0&A1B2C3D4E5F6_C00000000#{b5e9a5c2-6f0d-4e4b-9c53-2d1f7a86e0b4}";
        assert_eq!(address_from_path(path), Some(0xA1B2_C3D4_E5F6));
        assert_eq!(model_from_path(path), Some(Model::AirPodsPro3));
        assert_eq!(model_from_path(&path.to_lowercase()), Some(Model::AirPodsPro3));
        assert_eq!(model_from_path("nonsense"), None);
        assert_eq!(address_from_path(r"\\?\BTHENUM#x#nonsense#y"), None);
        assert_eq!(address_from_path(""), None);
    }

    /// A named pipe stands in for the driver: same calls, same overlapped I/O.
    #[test]
    fn reads_while_writing_and_notices_a_disconnect() {
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_DUPLEX;
        use windows::Win32::System::Pipes::{
            CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_MESSAGE, PIPE_TYPE_MESSAGE,
        };
        let name = format!(r"\\.\pipe\freakypods-test-{}", std::process::id());
        let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
        // SAFETY: `name` is NUL-terminated and outlives the call.
        let server = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE,
                1,
                4096,
                4096,
                0,
                None,
            )
        };
        assert!(!server.is_invalid());
        let server = Channel(Handle(server));
        let client = Arc::new(Channel::open(&name).unwrap());

        let reader = client.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match reader.read(&mut buf) {
                    Ok(n) => tx.send(buf[..n].to_vec()).unwrap(),
                    Err(_) => return,
                }
            }
        });
        std::thread::sleep(Duration::from_millis(100)); // the read is now pending

        client.write(b"to the buds").unwrap(); // must not wait for the read
        let mut buf = [0u8; 64];
        let n = server.read(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"to the buds");

        server.write(b"one").unwrap();
        server.write(b"two").unwrap();
        let wait = Duration::from_secs(5);
        assert_eq!(rx.recv_timeout(wait).unwrap(), b"one");
        assert_eq!(rx.recv_timeout(wait).unwrap(), b"two");

        // SAFETY: valid pipe handle.
        unsafe { DisconnectNamedPipe(server.0.0).unwrap() };
        thread.join().unwrap(); // the pending read failed instead of hanging
        assert!(client.write(b"x").is_err());
    }

    #[test]
    fn splits_interface_lists() {
        let list: Vec<u16> = "one\0two\0\0".encode_utf16().collect();
        let paths: Vec<String> = split_list(&list).iter().map(|p| String::from_utf16_lossy(p)).collect();
        assert_eq!(paths, ["one\0", "two\0"]);
        assert!(split_list(&[0]).is_empty());
        assert!(split_list(&[0, 0]).is_empty());
    }
}
