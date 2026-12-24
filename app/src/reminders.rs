//! Looks for reminders and deadlines that are due.

use std::sync::Mutex;
use std::thread;
use std::time::Duration;

use task_core::Store;
use tauri::{AppHandle, Emitter, Manager};

use crate::shell::Request;
use crate::{commands, toast};

const INTERVAL: Duration = Duration::from_secs(5);

/// More than this at once, for example after a holiday, become a single toast.
const MAX_TOASTS: usize = 3;

pub fn start(app: AppHandle) {
    thread::spawn(move || loop {
        // An error here is usually a busy disk. Nothing is lost, the next round tries again.
        if let Ok(due) = commands::lock(&app.state::<Mutex<Store>>()).claim_due(commands::now()) {
            if !due.is_empty() {
                let _ = app.emit("notifications-changed", ());
                if due.len() > MAX_TOASTS {
                    let body = format!("{} reminders and deadlines are due.", due.len());
                    toast::show(&app, "While you were away", &body, Request::Notifications);
                } else {
                    for item in due {
                        let request = item.note_id.map_or(Request::Notifications, Request::Note);
                        toast::show(&app, &item.title, &item.body, request);
                    }
                }
            }
        }
        thread::sleep(INTERVAL);
    });
}
