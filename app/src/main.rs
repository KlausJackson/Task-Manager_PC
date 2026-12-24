// No console window next to the app.
#![windows_subsystem = "windows"]

mod commands;
mod reminders;
mod shell;
mod toast;

use std::path::PathBuf;
use std::sync::Mutex;

use task_core::Store;
use tauri::{App, Manager, RunEvent};

/// Passed when Windows starts the app at sign-in: stay in the tray.
const MINIMIZED: &str = "--minimized";

fn main() {
    tauri::Builder::default()
        // Must be the first plugin. A second start only brings up the running app.
        .plugin(tauri_plugin_single_instance::init(|app, _, _| shell::open(app, None)))
        .plugin(tauri_plugin_autostart::Builder::new().arg(MINIMIZED).build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(commands::handler())
        .on_window_event(shell::on_window_event)
        .setup(|app| {
            if let Err(error) = setup(app) {
                use tauri_plugin_dialog::DialogExt;
                app.dialog().message(error.to_string()).title("Task Manager could not start").blocking_show();
                std::process::exit(1);
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("the app could not be created")
        .run(|_, event| {
            // In the tray there is no window, which is no reason to quit. `exit(0)` has a code.
            if let RunEvent::ExitRequested { code: None, api, .. } = event {
                api.prevent_exit();
            }
        });
}

fn setup(app: &mut App) -> Result<(), Box<dyn std::error::Error>> {
    // TASK_MANAGER_DATA lets tests use a folder of their own.
    let folder = match std::env::var_os("TASK_MANAGER_DATA") {
        Some(folder) => PathBuf::from(folder),
        None => app.path().app_data_dir()?,
    };
    let store = Store::open(&folder)?;
    let theme = store.settings()?.remove("theme").unwrap_or_default();
    app.manage(Mutex::new(store));
    app.manage(shell::Pending::default());

    shell::apply_theme(app.handle(), &theme);
    shell::create_tray(app)?;
    // Without this registration toasts still work, they just lack the app's name and icon.
    let _ = toast::register(&folder);
    reminders::start(app.handle().clone());

    if !std::env::args().any(|arg| arg == MINIMIZED) {
        shell::open(app.handle(), None);
    }
    Ok(())
}
