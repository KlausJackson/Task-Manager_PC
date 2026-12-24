//! What the UI can ask for. Every command is a thin layer over the store.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use task_core::{Millis, Note, NoteInput, Notification, Query, Store, Tag};
use tauri::{ipc::Invoke, AppHandle, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use crate::shell;

type Db<'a> = State<'a, Mutex<Store>>;
type Reply<T = ()> = Result<T, String>;

pub fn now() -> Millis {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |time| time.as_millis() as Millis)
}

/// Unfinished changes are rolled back by SQLite, so a panic elsewhere does not make the store unusable.
pub fn lock(db: &Mutex<Store>) -> MutexGuard<'_, Store> {
    db.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub fn handler() -> impl Fn(Invoke) -> bool + Send + Sync + 'static {
    tauri::generate_handler![
        search_notes, get_note, save_note, set_pinned, set_task_checked,
        get_trash, trash_note, restore_note, delete_note, empty_trash,
        get_tags, save_tag, delete_tag,
        pick_attachments, add_attachments, open_attachment, delete_attachment,
        get_notifications, mark_read, delete_notification,
        get_settings, set_setting, get_autostart, set_autostart,
        take_request, close_window, quit
    ]
}

#[tauri::command]
fn search_notes(db: Db, query: Query) -> Reply<Vec<Note>> {
    lock(&db).search(&query).map_err(text)
}

#[tauri::command]
fn get_note(db: Db, id: &str) -> Reply<Note> {
    lock(&db).note(id).map_err(text)
}

#[tauri::command]
fn save_note(db: Db, note: NoteInput) -> Reply<Note> {
    lock(&db).save_note(note, now()).map_err(text)
}

#[tauri::command]
fn set_pinned(db: Db, id: &str, pinned: bool) -> Reply {
    lock(&db).set_pinned(id, pinned, now()).map_err(text)
}

#[tauri::command]
fn set_task_checked(db: Db, id: &str, index: usize, checked: bool) -> Reply {
    lock(&db).set_task_checked(id, index, checked, now()).map_err(text)
}

#[tauri::command]
fn get_trash(db: Db) -> Reply<Vec<Note>> {
    lock(&db).trash().map_err(text)
}

#[tauri::command]
fn trash_note(db: Db, id: &str) -> Reply {
    lock(&db).move_to_trash(id, now()).map_err(text)
}

#[tauri::command]
fn restore_note(db: Db, id: &str) -> Reply {
    lock(&db).restore(id, now()).map_err(text)
}

#[tauri::command]
fn delete_note(db: Db, id: &str) -> Reply {
    lock(&db).delete_permanently(id).map_err(text)
}

#[tauri::command]
fn empty_trash(db: Db) -> Reply {
    lock(&db).empty_trash().map_err(text)
}

#[tauri::command]
fn get_tags(db: Db) -> Reply<Vec<Tag>> {
    lock(&db).tags().map_err(text)
}

#[tauri::command]
fn save_tag(db: Db, id: Option<String>, name: &str, color: &str) -> Reply<String> {
    lock(&db).save_tag(id, name, color).map_err(text)
}

#[tauri::command]
fn delete_tag(db: Db, id: &str) -> Reply {
    lock(&db).delete_tag(id).map_err(text)
}

/// Async, because the file dialog must not block the main thread.
#[tauri::command]
async fn pick_attachments(app: AppHandle, note_id: String) -> Reply<Note> {
    let picked = app.dialog().file().set_title("Attach files").blocking_pick_files().unwrap_or_default();
    let paths = picked.into_iter().map(|path| path.into_path().map_err(text)).collect::<Reply<Vec<_>>>()?;
    attach(&app, &note_id, paths)
}

#[tauri::command]
async fn add_attachments(app: AppHandle, note_id: String, paths: Vec<PathBuf>) -> Reply<Note> {
    attach(&app, &note_id, paths)
}

fn attach(app: &AppHandle, note_id: &str, paths: Vec<PathBuf>) -> Reply<Note> {
    let db: Db = app.state();
    for source in paths {
        let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
        if !source.is_file() {
            return Err(format!("\"{name}\" is not a file. Folders cannot be attached."));
        }
        let target = lock(&db).new_attachment_path(note_id, &name).map_err(text)?;
        let result = std::fs::copy(&source, &target)
            .map_err(|error| format!("\"{name}\" could not be copied: {error}"))
            .and_then(|_| lock(&db).add_attachment(note_id, &name, &target).map_err(text));
        if result.is_err() {
            let _ = std::fs::remove_file(&target);
            result?;
        }
    }
    let note = lock(&db).note(note_id).map_err(text);
    note
}

#[tauri::command]
fn open_attachment(app: AppHandle, db: Db, id: &str) -> Reply {
    let path = lock(&db).attachment_path(id).map_err(text)?;
    app.opener().open_path(path.to_string_lossy(), None::<&str>).map_err(text)
}

#[tauri::command]
fn delete_attachment(db: Db, id: &str) -> Reply {
    lock(&db).delete_attachment(id).map_err(text)
}

#[tauri::command]
fn get_notifications(db: Db) -> Reply<Vec<Notification>> {
    lock(&db).notifications().map_err(text)
}

#[tauri::command]
fn mark_read(db: Db, id: Option<i64>) -> Reply {
    lock(&db).mark_read(id).map_err(text)
}

#[tauri::command]
fn delete_notification(db: Db, id: i64) -> Reply {
    lock(&db).delete_notification(id).map_err(text)
}

#[tauri::command]
fn get_settings(db: Db) -> Reply<HashMap<String, String>> {
    lock(&db).settings().map_err(text)
}

#[tauri::command]
fn set_setting(app: AppHandle, db: Db, key: &str, value: &str) -> Reply {
    lock(&db).set_setting(key, value).map_err(text)?;
    if key == "theme" {
        shell::apply_theme(&app, value);
    }
    Ok(())
}

#[tauri::command]
fn get_autostart(app: AppHandle) -> Reply<bool> {
    app.autolaunch().is_enabled().map_err(text)
}

#[tauri::command]
fn set_autostart(app: AppHandle, enabled: bool) -> Reply {
    let autostart = app.autolaunch();
    if enabled { autostart.enable() } else { autostart.disable() }.map_err(text)
}

/// What the page should show, if the window was opened for something in particular.
#[tauri::command]
fn take_request(pending: State<shell::Pending>) -> Option<shell::Request> {
    pending.take()
}

/// The UI calls this after "before-close", once the open note is saved.
/// Returns false if the window was opened again in the meantime.
#[tauri::command]
fn close_window(app: AppHandle) -> bool {
    shell::destroy_if_hidden(&app)
}

/// The UI calls this after "before-quit", once the open note is saved.
#[tauri::command]
fn quit(app: AppHandle) {
    app.exit(0);
}
