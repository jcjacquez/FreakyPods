//! BLE advertisement scanning through WinRT. No driver needed.

use std::sync::Mutex;

use freakypods_core::APPLE_COMPANY_ID;
use windows::Devices::Bluetooth::Advertisement::{
    BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
    BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEScanningMode,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::{DataReader, IBuffer};
use windows::core::Ref;

/// One Apple manufacturer-data section from one advertisement.
#[derive(Debug, Clone)]
pub struct AppleAdvert {
    /// Random (rotating) BLE address: not stable, do not use as an identity.
    pub address: u64,
    pub rssi: i16,
    /// Payload after the company ID; byte 0 is the Continuity message type.
    pub data: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum ScanEvent {
    Advert(AppleAdvert),
    /// The watcher stopped, e.g. Bluetooth was turned off. Carries the reason.
    Stopped(String),
}

/// Keeps the watcher alive; scanning stops when this is dropped.
pub struct Scanner {
    watcher: BluetoothLEAdvertisementWatcher,
}

impl Scanner {
    pub fn start(on_event: impl FnMut(ScanEvent) + Send + 'static) -> windows::core::Result<Self> {
        let watcher = BluetoothLEAdvertisementWatcher::new()?;
        // Passive is enough: proximity pairing is in the advertisement itself,
        // and it does not wake every BLE device nearby with scan requests.
        watcher.SetScanningMode(BluetoothLEScanningMode::Passive)?;

        let on_event = std::sync::Arc::new(Mutex::new(on_event));

        let cb = on_event.clone();
        watcher.Received(&TypedEventHandler::new(
            move |_: Ref<BluetoothLEAdvertisementWatcher>,
                  args: Ref<BluetoothLEAdvertisementReceivedEventArgs>| {
                if let Some(args) = args.as_ref() {
                    let address = args.BluetoothAddress()?;
                    let rssi = args.RawSignalStrengthInDBm()?;
                    for section in args.Advertisement()?.ManufacturerData()? {
                        if section.CompanyId()? != APPLE_COMPANY_ID {
                            continue;
                        }
                        let data = read_buffer(&section.Data()?)?;
                        if let Ok(mut f) = cb.lock() {
                            f(ScanEvent::Advert(AppleAdvert { address, rssi, data }));
                        }
                    }
                }
                Ok(())
            },
        ))?;

        let cb = on_event;
        watcher.Stopped(&TypedEventHandler::new(
            move |_: Ref<BluetoothLEAdvertisementWatcher>,
                  args: Ref<BluetoothLEAdvertisementWatcherStoppedEventArgs>| {
                let reason = match args.as_ref() {
                    Some(a) => format!("{:?}", a.Error()?),
                    None => "unknown".to_owned(),
                };
                if let Ok(mut f) = cb.lock() {
                    f(ScanEvent::Stopped(reason));
                }
                Ok(())
            },
        ))?;

        watcher.Start()?;
        Ok(Self { watcher })
    }
}

impl Drop for Scanner {
    fn drop(&mut self) {
        let _ = self.watcher.Stop();
    }
}

fn read_buffer(buf: &IBuffer) -> windows::core::Result<Vec<u8>> {
    let mut out = vec![0u8; buf.Length()? as usize];
    DataReader::FromBuffer(buf)?.ReadBytes(&mut out)?;
    Ok(out)
}
