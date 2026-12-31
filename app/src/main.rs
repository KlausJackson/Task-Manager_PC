// No console window next to the app.
#![windows_subsystem = "windows"]

mod api;
mod engine;
mod look;
mod mcp;
mod net;
mod pdf;
mod raster;
mod shell;
mod speech;
mod system;
mod toast;
mod ui;
mod watch;

use std::error::Error;
use std::path::PathBuf;

use task_core::Store;
use winit::event_loop::EventLoop;

/// Where the address waits that somebody clicked.
const LINK_FILE: &str = "open.txt";
const IDENTIFIER: &str = "com.klausjackson.taskmanager";

fn main() {
    if let Err(error) = run() {
        system::show_error(&error.to_string());
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    // TASK_MANAGER_DATA lets tests use a folder of their own.
    let folder = match std::env::var_os(system::DATA) {
        Some(folder) => PathBuf::from(folder),
        None => PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA is not set.")?).join(IDENTIFIER),
    };
    if std::env::args().any(|arg| arg == mcp::ARGUMENT) {
        return Ok(mcp::run(&folder)?);
    }
    let link = std::env::args().find(|arg| arg.starts_with(system::LINK));
    if let Some(link) = &link {
        // The app that already runs looks here when it is woken up.
        let _ = std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(folder.join(LINK_FILE), link));
    }
    let Some(instance) = system::Instance::claim(&folder) else { return Ok(()) };
    let _ = system::register_links();
    let store = Store::open(&folder)?;
    // Without this registration toasts still work, they just lack the app's name and icon.
    let _ = toast::register(&folder);

    let event_loop = EventLoop::<shell::Event>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    instance.on_start({
        let proxy = proxy.clone();
        let folder = folder.clone();
        move || drop(proxy.send_event(shell::Event::Open(take_link(&folder))))
    });
    if let Some(request) = take_link(&folder) {
        drop(proxy.send_event(shell::Event::Open(Some(request))));
    }
    let is_minimized = std::env::args().any(|arg| arg == system::MINIMIZED);
    event_loop.run_app(&mut shell::Shell::new(store, proxy, !is_minimized))?;
    Ok(())
}

fn take_link(folder: &std::path::Path) -> Option<ui::Request> {
    let path = folder.join(LINK_FILE);
    let link = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(path);
    read_link(&link)
}

/// taskmanager://note/<id>, new or search?q=words
///
/// Any page on the web can offer such an address, so nothing here starts workflows or deletes something.
fn read_link(link: &str) -> Option<ui::Request> {
    let (path, query) = link.strip_prefix(system::LINK)?.split_once('?').unwrap_or((&link[system::LINK.len()..], ""));
    let get = |name: &str| query.split('&').filter_map(|part| part.split_once('=')).find(|(key, _)| *key == name).map(|(_, value)| task_core::decode(value)).unwrap_or_default();
    Some(match path.trim_end_matches('/').split_once('/').unwrap_or((path.trim_end_matches('/'), "")) {
        ("note", id) => ui::Request::Note(id.into()),
        ("new", _) => ui::Request::NewNote,
        ("search", _) => ui::Request::Search(get("q")),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_read() {
        let read = |link: &str| read_link(link).map(|request| format!("{request:?}"));
        assert_eq!(read("taskmanager://note/abc/").unwrap(), "Note(\"abc\")");
        assert_eq!(read("taskmanager://search?q=a%20b").unwrap(), "Search(\"a b\")");
        assert!(read("taskmanager://run/x").is_none() && read("http://x").is_none());
    }
}
