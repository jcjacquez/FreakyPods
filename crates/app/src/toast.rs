//! Windows toast notifications for an unpackaged desktop app.
//!
//! Toasts need an AppUserModelID that Windows knows about. Packaged apps get
//! one for free; we register ours under
//! `HKCU\Software\Classes\AppUserModelId\<AUMID>` (per-user, no admin), which
//! is the same mechanism the Windows App SDK uses for unpackaged apps.

use windows::Data::Xml::Dom::XmlDocument;
use windows::UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegSetValueExW,
};
use windows::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID;
use windows::core::{HSTRING, PCWSTR, Result};

pub const AUMID: &str = "FreakyPods.FreakyPods";
const DISPLAY_NAME: &str = "FreakyPods";

/// Register the app with the notification platform. Safe to call every launch.
pub fn register() -> Result<()> {
    let key_path = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{AUMID}"));
    unsafe {
        let mut key = HKEY::default();
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &key_path,
            None,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut key,
            None,
        )
        .ok()?;
        let name: Vec<u16> = DISPLAY_NAME.encode_utf16().chain(Some(0)).collect();
        let bytes = std::slice::from_raw_parts(name.as_ptr().cast::<u8>(), name.len() * 2);
        let set = RegSetValueExW(key, &HSTRING::from("DisplayName"), None, REG_SZ, Some(bytes)).ok();
        let _ = RegCloseKey(key);
        set?;
        SetCurrentProcessExplicitAppUserModelID(PCWSTR(HSTRING::from(AUMID).as_ptr()))?;
    }
    Ok(())
}

/// Whether the user (or Focus Assist policy) allows our toasts.
pub fn setting() -> Result<NotificationSetting> {
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Setting()
}

pub fn show(title: &str, body: &str) -> Result<()> {
    let xml = format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual></toast>"#,
        escape(title),
        escape(body)
    );
    let doc = XmlDocument::new()?;
    doc.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&doc)?;
    ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(AUMID))?.Show(&toast)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(test)]
mod tests {
    #[test]
    fn escapes_xml() {
        assert_eq!(super::escape(r#"<L&R "x">"#), "&lt;L&amp;R &quot;x&quot;&gt;");
    }
}
