//! "Start with Windows", through the current user's `Run` registry key.
//!
//! The key itself is the setting, so there is no second copy to disagree with
//! it. Task Manager's Startup page does not remove entries it turns off; it
//! marks them in `StartupApproved`, so that is read (and cleared) too.

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::{HSTRING, Result};

const VALUE: &str = "FreakyPods";

struct Keys {
    run: &'static str,
    approved: &'static str,
}

const KEYS: Keys = Keys {
    run: r"Software\Microsoft\Windows\CurrentVersion\Run",
    approved: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run",
};

/// Whether Windows will start *this* copy of FreakyPods at sign-in.
pub fn is_enabled() -> bool {
    command().is_ok_and(|c| KEYS.is_enabled(&c))
}

pub fn set_enabled(on: bool) -> Result<()> {
    if on { KEYS.enable(&command()?) } else { KEYS.disable() }
}

/// This program's path, quoted because it may contain spaces.
fn command() -> Result<String> {
    Ok(format!("\"{}\"", std::env::current_exe()?.display()))
}

impl Keys {
    fn is_enabled(&self, command: &str) -> bool {
        let same = self.read_command().is_some_and(|c| c.eq_ignore_ascii_case(command));
        same && !self.turned_off_in_task_manager()
    }

    fn enable(&self, command: &str) -> Result<()> {
        let data: Vec<u16> = command.encode_utf16().chain([0]).collect();
        // SAFETY: `data` is a NUL-terminated string of the size given.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(self.run),
                &HSTRING::from(VALUE),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                size_of_val(&data[..]) as u32,
            )
            .ok()?;
        }
        delete(self.approved)
    }

    fn disable(&self) -> Result<()> {
        delete(self.run)?;
        delete(self.approved)
    }

    fn read_command(&self) -> Option<String> {
        let mut data = vec![0u16; 1024];
        let mut size = size_of_val(&data[..]) as u32;
        // SAFETY: `size` is the size of `data` in bytes.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(self.run),
                &HSTRING::from(VALUE),
                RRF_RT_REG_SZ,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        read.is_ok().then(|| {
            let end = data.iter().position(|&c| c == 0).unwrap_or(data.len());
            String::from_utf16_lossy(&data[..end])
        })
    }

    /// The first byte is odd when the entry is turned off.
    fn turned_off_in_task_manager(&self) -> bool {
        let mut data = [0u8; 64];
        let mut size = data.len() as u32;
        // SAFETY: `size` is the size of `data` in bytes.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(self.approved),
                &HSTRING::from(VALUE),
                RRF_RT_REG_BINARY,
                None,
                Some(data.as_mut_ptr().cast()),
                Some(&mut size),
            )
        };
        read.is_ok() && data[0] & 1 == 1
    }
}

/// Delete our value; fine if it was not there.
fn delete(key: &str) -> Result<()> {
    // SAFETY: plain call with valid strings.
    let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &HSTRING::from(key), &HSTRING::from(VALUE)) };
    if r == ERROR_FILE_NOT_FOUND || r == ERROR_PATH_NOT_FOUND { Ok(()) } else { r.ok() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Registry::{REG_BINARY, RegDeleteTreeW};

    /// Uses its own keys, so it never touches the real startup list.
    #[test]
    fn turns_on_and_off_and_respects_task_manager() {
        const ROOT: &str = r"Software\FreakyPods-test";
        let keys = Keys { run: r"Software\FreakyPods-test\Run", approved: r"Software\FreakyPods-test\Approved" };
        let app = r#""C:\Program Files\FreakyPods\freakypods.exe""#;

        keys.disable().unwrap(); // nothing there yet
        assert!(!keys.is_enabled(app));
        keys.enable(app).unwrap();
        assert_eq!(keys.read_command().as_deref(), Some(app));
        assert!(keys.is_enabled(app));
        assert!(!keys.is_enabled(r#""C:\elsewhere\freakypods.exe""#));

        let off = [3u8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        // SAFETY: `off` has the size given.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                &HSTRING::from(keys.approved),
                &HSTRING::from(VALUE),
                REG_BINARY.0,
                Some(off.as_ptr().cast()),
                off.len() as u32,
            )
            .ok()
            .unwrap();
        }
        assert!(!keys.is_enabled(app));
        keys.enable(app).unwrap(); // our menu wins over Task Manager
        assert!(keys.is_enabled(app));

        keys.disable().unwrap();
        assert!(!keys.is_enabled(app));
        // SAFETY: deletes only this test's own key.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(ROOT)).ok().unwrap() };
    }
}
