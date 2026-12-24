//! Windows notifications.

use std::path::Path;

use tauri::AppHandle;
use tauri_winrt_notification::{Sound, Toast};
use winreg::{enums::HKEY_CURRENT_USER, RegKey};

use crate::shell::{self, Request};

const APP_ID: &str = "KlausJackson.TaskManager";

/// Tells Windows the name and icon to show on this app's toasts.
pub fn register(folder: &Path) -> std::io::Result<()> {
    let icon = folder.join("icon.png");
    std::fs::write(&icon, include_bytes!("../icons/icon.png"))?;
    let (key, _) =
        RegKey::predef(HKEY_CURRENT_USER).create_subkey(format!("Software\\Classes\\AppUserModelId\\{APP_ID}"))?;
    key.set_value("DisplayName", &"Task Manager")?;
    key.set_value("IconUri", &icon.as_os_str())
}

/// `request` is what opens when the toast is clicked.
pub fn show(app: &AppHandle, title: &str, body: &str, request: Request) {
    let app = app.clone();
    let toast = Toast::new(APP_ID).title(title).text1(body).sound(Some(Sound::Reminder)).on_activated(move |_| {
        shell::open(&app, Some(request.clone()));
        Ok(())
    });
    // Can fail when notifications are turned off in Windows. The bell in the app still shows it.
    if let Err(error) = toast.show() {
        eprintln!("toast failed: {error}");
    }
}
