# Task Manager for Windows

Notes, tasks and reminders in a small desktop app. Everything stays on your PC: no account, no server.

This is the desktop sibling of [Task-Manager](https://github.com/KlausJackson/Task-Manager), a REST API with accounts and shared groups. This version keeps the personal features and leaves those two out.

("Task" as in to-do. It does not manage operating system processes.)

**Stack:** Rust, Tauri 2, SQLite. The interface is plain HTML, CSS and JavaScript, so there is no Node.js build step.

## What it does

- **Notes** made of text and tasks, saved while you type
- **Pin** notes to the top
- **Group** by tag, priority or deadline; colored **tags** in the sidebar
- **Search** in titles and tasks, and sort by edit time, creation time, title, priority or deadline
- **Windows notifications** for reminders and passed deadlines. Click one to open its note
- **File attachments**, by button or drag and drop
- **Trash** with restore and permanent deletion
- **Light and dark** theme, tray icon, optional start with Windows

## Run it

You need [Rust](https://rustup.rs) with the MSVC toolchain. WebView2 is part of Windows 11.

```bash
cargo run --release -p task-manager
```

The finished program is the single file `target/release/task-manager.exe`. Move it to a permanent place before turning on "Start with Windows", because Windows remembers its path.

## Reminders need the app to run

Closing the window moves the app to the tray, where it keeps checking every 5 seconds. The window and its browser engine are unloaded there, so only the small Rust part stays in memory. After you quit it, nothing can remind you. Anything you missed is shown at the next start.

## Keyboard

| Keys | Action |
| --- | --- |
| `Ctrl+N` / `Ctrl+F` | New note / search |
| `Esc` | Back to the list |
| `Enter` in a task | Next task. On an empty task: back to text |
| `Shift+Enter` in a task | New line |
| `Backspace` at the start of a task | Turn it into text |
| `Alt+↑` / `Alt+↓` | Move the line |

## Code

| Folder | What it is |
| --- | --- |
| `core/` | Data, rules and SQLite storage, with tests. Knows nothing about windows |
| `app/` | The program: commands for the UI, reminders, toasts, tray |
| `ui/` | The interface |

```bash
cargo test -p task-core
```

## Your data

Notes are in `%APPDATA%\com.klausjackson.taskmanager`: the database `tasks.db` and a folder with attached files. They are not encrypted. To make a backup, quit the app and copy the folder. Set the environment variable `TASK_MANAGER_DATA` to use a different folder.
