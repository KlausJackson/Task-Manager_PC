// No console window next to the app.
#![windows_subsystem = "windows"]

mod look;
mod raster;
mod shell;
mod system;
mod toast;
mod ui;

use std::error::Error;
use std::path::PathBuf;

use task_core::Store;
use winit::event_loop::EventLoop;

const IDENTIFIER: &str = "com.klausjackson.taskmanager";

fn main() {
    if let Err(error) = run() {
        system::show_error(&error.to_string());
        std::process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn Error>> {
    // TASK_MANAGER_DATA lets tests use a folder of their own.
    let folder = match std::env::var_os("TASK_MANAGER_DATA") {
        Some(folder) => PathBuf::from(folder),
        None => PathBuf::from(std::env::var_os("APPDATA").ok_or("APPDATA is not set.")?).join(IDENTIFIER),
    };
    let Some(instance) = system::Instance::claim(&folder) else { return Ok(()) };
    let store = Store::open(&folder)?;
    // Without this registration toasts still work, they just lack the app's name and icon.
    let _ = toast::register(&folder);

    let event_loop = EventLoop::<shell::Event>::with_user_event().build()?;
    let proxy = event_loop.create_proxy();
    instance.on_start({
        let proxy = proxy.clone();
        move || drop(proxy.send_event(shell::Event::Open(None)))
    });
    let is_minimized = std::env::args().any(|arg| arg == system::MINIMIZED);
    event_loop.run_app(&mut shell::Shell::new(store, proxy, !is_minimized))?;
    Ok(())
}
