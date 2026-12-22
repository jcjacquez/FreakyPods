//! Per-user settings, stored under `HKCU\Software\FreakyPods`.

use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_DWORD, RRF_RT_REG_DWORD, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, Result, w};

pub const AUTO_PAUSE: &str = "AutoPause";
pub const LOW_LATENCY: &str = "LowLatency";

pub fn get_bool(name: &str, default: bool) -> bool {
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\FreakyPods"),
            &HSTRING::from(name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&mut size),
        )
    };
    if read.is_ok() { value != 0 } else { default }
}

pub fn set_bool(name: &str, on: bool) -> Result<()> {
    let value = u32::from(on);
    unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\FreakyPods"),
            &HSTRING::from(name),
            REG_DWORD.0,
            Some((&raw const value).cast()),
            size_of::<u32>() as u32,
        )
        .ok()
    }
}
