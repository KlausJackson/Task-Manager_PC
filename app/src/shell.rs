//! The window, the tray icon and quitting.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use task_core::Store;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{App, AppHandle, Emitter, Manager, Theme, WebviewWindowBuilder, Window, WindowEvent};

use crate::{commands, toast};

const MAIN: &str = "main";

/// How long the page may take to save before the window goes away regardless.
const SAVE_TIME: Duration = Duration::from_secs(2);

/// Something the window should show when it opens.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase", tag = "page", content = "id")]
pub enum Request {
    Note(String),
    NewNote,
    Notifications,
}

/// Kept until the page asks for it, because a new window needs a moment to load.
#[derive(Default)]
pub struct Pending(Mutex<Option<Request>>);

impl Pending {
    fn slot(&self) -> MutexGuard<'_, Option<Request>> {
        self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn take(&self) -> Option<Request> {
        self.slot().take()
    }
}

/// Shows the window, creating it if the app is in the tray.
pub fn open(app: &AppHandle, request: Option<Request>) {
    if request.is_some() {
        *app.state::<Pending>().slot() = request;
    }
    let app = app.clone();
    // On Windows, creating a window inside an event handler deadlocks.
    std::thread::spawn(move || {
        static OPENING: Mutex<()> = Mutex::new(()); // a double click must not create two
        let _guard = OPENING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());

        let window = match app.get_webview_window(MAIN) {
            Some(window) => window,
            None => match WebviewWindowBuilder::from_config(&app, &app.config().app.windows[0]).and_then(|w| w.build()) {
                Ok(window) => window,
                Err(error) => return eprintln!("could not open the window: {error}"),
            },
        };
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
        let _ = app.emit("request", ());
    });
}

/// Frees the browser engine behind the window, which needs far more memory than everything else.
pub fn destroy_if_hidden(app: &AppHandle) -> bool {
    match app.get_webview_window(MAIN) {
        Some(window) if window.is_visible().unwrap_or(true) => false,
        Some(window) => window.destroy().is_ok(),
        None => true,
    }
}

/// Also decides `prefers-color-scheme` in the UI. Anything but "light" and "dark" follows Windows.
pub fn apply_theme(app: &AppHandle, theme: &str) {
    app.set_theme(match theme {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    });
}

pub fn create_tray(app: &App) -> tauri::Result<()> {
    let open_item = MenuItem::with_id(app, "open", "Open Task Manager", true, None::<&str>)?;
    let new_note = MenuItem::with_id(app, "new-note", "New note", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open_item, &new_note, &PredefinedMenuItem::separator(app)?, &quit])?;

    let mut tray = TrayIconBuilder::new()
        .tooltip("Task Manager")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => open(app, None),
            "new-note" => open(app, Some(Request::NewNote)),
            "quit" => request_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                open(tray.app_handle(), None);
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Closing only removes the window, because reminders need the app to keep running.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let WindowEvent::CloseRequested { api, .. } = event else { return };
    api.prevent_close();

    let app = window.app_handle();
    let db = app.state::<Mutex<Store>>();
    let settings = commands::lock(&db).settings().unwrap_or_default();
    if settings.get("closeToTray").is_some_and(|value| value == "false") {
        return request_quit(app);
    }
    // Hidden at once, destroyed as soon as the page has saved the open note.
    let _ = window.hide();
    let _ = app.emit("before-close", ());
    let closing = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SAVE_TIME);
        destroy_if_hidden(&closing);
    });
    if !settings.contains_key("trayHintShown") {
        let _ = commands::lock(&db).set_setting("trayHintShown", "true");
        toast::show(
            app,
            "Task Manager is still running",
            "It stays in the tray to remind you. Right-click the icon to quit.",
            Request::Notifications,
        );
    }
}

/// Gives the UI a moment to save the open note. It answers with the `quit` command.
fn request_quit(app: &AppHandle) {
    if app.get_webview_window(MAIN).is_none() {
        return app.exit(0);
    }
    let _ = app.emit("before-quit", ());
    let app = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(SAVE_TIME);
        app.exit(0);
    });
}
