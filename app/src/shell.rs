//! The window, the tray icon, reminders and quitting.
//!
//! In the tray there is no window at all, and nothing runs until something is due.

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Context, ViewportCommand, ViewportId};
use softbuffer::{Rect as Damage, Surface};
use task_core::Store;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::{DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoopProxy};
use winit::platform::windows::{IconExtWindows, WindowAttributesExtWindows};
use winit::window::{Theme, Window, WindowId};

use crate::raster::Raster;
use crate::ui::{now, Host, Request, View};
use crate::{system, toast};

/// In units that grow with the font size, so that everything has its place at any size.
const MIN_SIZE: LogicalSize<f32> = LogicalSize::new(660.0, 440.0);

/// Drawing more often than this is not visible, but a fast mouse would ask for it.
const FRAME: Duration = Duration::from_millis(16);
/// Windows moves a window that comes back or changes its size for about this long, and may throw away
/// what was drawn meanwhile.
const SETTLED: Duration = Duration::from_millis(250);
/// The longest sleep. The clock of the computer may be changed in the meantime.
const CHECK: Duration = Duration::from_secs(60);
/// More than this at once, for example after a holiday, become a single toast.
const MAX_TOASTS: usize = 3;
/// The number of the icon inside the exe.
const ICON: u16 = 1;

const OPEN: &str = "open";
const NEW_NOTE: &str = "new-note";
const QUIT: &str = "quit";

pub enum Event {
    /// Show the window, and in it something in particular.
    Open(Option<Request>),
    Quit,
    Picked { note: String, paths: Vec<PathBuf> },
    PickedThemes(Vec<PathBuf>),
    Copied { note: String, name: String, result: std::io::Result<PathBuf> },
    Accessibility(accesskit_winit::Event),
}

impl From<accesskit_winit::Event> for Event {
    fn from(event: accesskit_winit::Event) -> Self {
        Event::Accessibility(event)
    }
}

pub struct Shell {
    store: Store,
    proxy: EventLoopProxy<Event>,
    show_at_start: bool,
    _tray: Option<TrayIcon>,
    open: Option<OpenWindow>,
    /// Where the window was when it was closed.
    place: Option<(PhysicalPosition<i32>, PhysicalSize<u32>, bool)>,
    check_at: Instant,
}

struct OpenWindow {
    window: Rc<Window>,
    surface: Surface<Rc<Window>, Rc<Window>>,
    input: egui_winit::State,
    ctx: Context,
    raster: Raster,
    mouse: PhysicalPosition<f64>,
    view: View,
    last_frame: Instant,
    draw_at: Option<Instant>,
    /// When everything is drawn once more, whether it changed or not.
    repair_at: Option<Instant>,
}

impl Shell {
    pub fn new(store: Store, proxy: EventLoopProxy<Event>, show_at_start: bool) -> Self {
        Self { store, proxy, show_at_start, _tray: None, open: None, place: None, check_at: Instant::now() }
    }

    fn show(&mut self, event_loop: &ActiveEventLoop, request: Option<Request>) -> Result<(), Box<dyn std::error::Error>> {
        if self.open.is_none() {
            self.open = Some(OpenWindow::new(event_loop, &self.proxy, &mut self.store, self.place)?);
        }
        if let Some(open) = &mut self.open {
            if let Some(request) = request {
                open.view.open(request, &mut self.store);
            }
            // Drawn before it is visible, so there is no empty window first.
            open.draw(&mut self.store, &self.proxy);
            open.window.set_minimized(false);
            open.window.set_visible(true);
            open.window.focus_window();
            open.raster.invalidate();
            open.draw_soon();
        }
        Ok(())
    }

    /// Only the window goes away, because reminders need the app to keep running.
    fn close(&mut self, event_loop: &ActiveEventLoop) {
        self.save();
        let settings = self.store.settings().unwrap_or_default();
        if settings.get("closeToTray").is_some_and(|value| value == "false") {
            return event_loop.exit();
        }
        if let Some(open) = self.open.take() {
            let window = &open.window;
            let is_maximized = window.is_maximized();
            window.set_maximized(false);
            self.place = window.outer_position().ok().map(|position| (position, window.inner_size(), is_maximized));
        }
        self.store.release_memory();
        system::release_memory();
        if !settings.contains_key("trayHintShown") {
            let _ = self.store.set_setting("trayHintShown", "true");
            let text = "It stays in the tray to remind you. Right-click the icon to quit.";
            self.toast("Task Manager is still running", text, Request::Notifications);
        }
    }

    fn save(&mut self) {
        if let Some(open) = &mut self.open {
            open.view.save(&mut self.store);
        }
    }

    fn toast(&self, title: &str, body: &str, request: Request) {
        let proxy = self.proxy.clone();
        toast::show(title, body, move || drop(proxy.send_event(Event::Open(Some(request.clone())))));
    }

    /// Shows what is due and plans the next look.
    fn remind(&mut self) {
        // An error here is usually a busy disk. Nothing is lost, the next round tries again.
        let next = self.store.next_due().ok().flatten();
        if next.is_some_and(|time| time <= now()) {
            let due = self.store.claim_due(now()).unwrap_or_default();
            if due.len() > MAX_TOASTS {
                let body = format!("{} reminders and deadlines are due.", due.len());
                self.toast("While you were away", &body, Request::Notifications);
            } else {
                for item in &due {
                    let request = item.note_id.clone().map_or(Request::Notifications, Request::Note);
                    self.toast(&item.title, &item.body, request);
                }
            }
            if let Some(open) = self.open.as_mut().filter(|_| !due.is_empty()) {
                open.view.reload(&mut self.store);
                open.draw_soon();
            }
        }
        self.plan_check();
    }

    fn plan_check(&mut self) {
        let next = self.store.next_due().ok().flatten();
        let wait = next.map_or(CHECK, |time| Duration::from_millis((time - now()).max(1000) as u64).min(CHECK));
        self.check_at = Instant::now() + wait;
    }

    fn attach(&mut self, note: &str, name: &str, result: std::io::Result<PathBuf>) {
        let error = match result {
            Ok(path) => self.store.add_attachment(note, name, &path).err().map(|error| {
                let _ = std::fs::remove_file(&path);
                error.to_string()
            }),
            Err(error) => Some(format!("\"{name}\" could not be attached: {error}")),
        };
        if let Some(open) = &mut self.open {
            open.view.files_added(note, error, &mut self.store);
            open.draw_soon();
        }
    }
}

impl ApplicationHandler<Event> for Shell {
    /// On Windows this happens once, at the start.
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self._tray.is_some() {
            return;
        }
        self._tray = create_tray(&self.proxy).ok();
        // Without a tray icon there would be no way to open or quit the app.
        if self.show_at_start || self._tray.is_none() {
            if let Err(error) = self.show(event_loop, None) {
                system::show_error(&error.to_string());
                event_loop.exit();
            }
        } else {
            system::release_memory();
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, _: StartCause) {
        if Instant::now() >= self.check_at {
            self.remind();
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: Event) {
        match event {
            Event::Open(request) => {
                if let Err(error) = self.show(event_loop, request) {
                    system::show_error(&error.to_string());
                }
            }
            Event::Quit => event_loop.exit(),
            Event::Picked { note, paths } => copy_files(&mut self.store, &self.proxy, &note, paths),
            Event::PickedThemes(files) => {
                if let Some(open) = &mut self.open {
                    open.view.import_themes(files, &mut self.store);
                    // Also takes over the window's part of a theme.
                    open.draw_soon();
                }
            }
            Event::Copied { note, name, result } => self.attach(&note, &name, result),
            Event::Accessibility(event) => {
                if let Some(open) = self.open.as_mut().filter(|open| open.window.id() == event.window_id) {
                    match event.window_event {
                        accesskit_winit::WindowEvent::InitialTreeRequested => open.ctx.enable_accesskit(),
                        accesskit_winit::WindowEvent::ActionRequested(request) => open.input.on_accesskit_action_request(request),
                        accesskit_winit::WindowEvent::AccessibilityDeactivated => open.ctx.disable_accesskit(),
                    }
                    open.draw_soon();
                }
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(open) = self.open.as_mut().filter(|open| open.window.id() == id) else { return };
        if let WindowEvent::CursorMoved { position, .. } = event {
            open.mouse = position;
        }
        let needs_drawing = open.input.on_window_event(&open.window, &event).repaint;
        match event {
            WindowEvent::CloseRequested => self.close(event_loop),
            // Windows is not done yet: what is drawn right now may be cut off at the old size. So this
            // waits for `RedrawRequested`. It also comes when the window returns from the taskbar.
            WindowEvent::Resized(_) | WindowEvent::Occluded(false) | WindowEvent::Focused(true) => {
                open.raster.invalidate();
                open.window.request_redraw();
                open.repair_at = Some(Instant::now() + SETTLED);
            }
            WindowEvent::RedrawRequested => {
                // Windows lost its picture, so all of it is needed although nothing changed.
                open.raster.invalidate();
                open.draw(&mut self.store, &self.proxy);
            }
            _ if needs_drawing => open.draw_soon(),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let mut wake_at = self.check_at;
        if let Some(open) = &mut self.open {
            if open.repair_at.is_some_and(|at| at <= Instant::now()) {
                open.repair_at = None;
                open.raster.invalidate();
                open.draw_at = Some(Instant::now());
            }
            if open.draw_at.is_some_and(|at| at <= Instant::now()) {
                if open.draw(&mut self.store, &self.proxy) {
                    // Something was changed, which may have been a reminder.
                    self.plan_check();
                    wake_at = self.check_at;
                }
            }
            if let Some(open) = &self.open {
                wake_at = [open.draw_at, open.repair_at].into_iter().flatten().fold(wake_at, Instant::min);
            }
        }
        event_loop.set_control_flow(ControlFlow::WaitUntil(wake_at));
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        self.save();
        self.open = None;
        self._tray = None;
    }
}

impl OpenWindow {
    fn new(
        event_loop: &ActiveEventLoop,
        proxy: &EventLoopProxy<Event>,
        store: &mut Store,
        place: Option<(PhysicalPosition<i32>, PhysicalSize<u32>, bool)>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let icon = |size: u32| winit::window::Icon::from_resource(ICON, Some(PhysicalSize::new(size, size))).ok();
        let mut attributes = Window::default_attributes()
            .with_title("Task Manager")
            .with_window_icon(icon(16))
            .with_taskbar_icon(icon(32))
            .with_inner_size(first_size(event_loop))
            .with_visible(false);
        if let Some((position, size, is_maximized)) = place {
            attributes = attributes.with_position(position).with_inner_size(size).with_maximized(is_maximized);
        }
        let window = Rc::new(event_loop.create_window(attributes)?);

        let ctx = Context::default();
        let scale = Some(window.scale_factor() as f32);
        let mut input = egui_winit::State::new(ctx.clone(), ViewportId::ROOT, &window, scale, window.theme(), Some(1024));
        input.init_accesskit(event_loop, &window, proxy.clone());
        let surface = Surface::new(&softbuffer::Context::new(window.clone())?, window.clone())?;
        let view = View::new(&ctx, store);
        let raster = Raster::default();
        Ok(Self { window, surface, input, ctx, raster, mouse: PhysicalPosition::default(), view, last_frame: Instant::now(), draw_at: None, repair_at: None })
    }

    fn draw_soon(&mut self) {
        let next = (self.last_frame + FRAME).max(Instant::now());
        self.draw_at = Some(self.draw_at.map_or(next, |at| at.min(next)));
    }

    /// Returns whether the user did something that may have changed data.
    fn draw(&mut self, store: &mut Store, proxy: &EventLoopProxy<Event>) -> bool {
        self.draw_at = None;
        self.last_frame = Instant::now();
        let size = self.window.inner_size();
        let (Some(width), Some(height)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else {
            return false; // minimized
        };

        if system::has_lost_picture(&self.window) {
            self.raster.invalidate();
        }
        let input = self.input.take_egui_input(&self.window);
        let view = &mut self.view;
        let output = self.ctx.run_ui(input, |ui| view.frame(ui, store));
        self.input.handle_platform_output(&self.window, output.platform_output);
        let scale = output.pixels_per_point;
        let shapes = self.ctx.tessellate(output.shapes, scale);

        if self.surface.resize(width, height).is_ok() {
            if let Ok(mut buffer) = self.surface.buffer_mut() {
                if buffer.age() == 0 {
                    self.raster.invalidate();
                }
                let size = (width.get(), height.get());
                let backdrop = self.view.backdrop(size, scale, self.repair_at.is_some());
                let damage = self.raster.draw(&mut buffer, size, &shapes, &output.textures_delta, scale, backdrop);
                let damage: Vec<Damage> = damage
                    .iter()
                    .filter_map(|area| {
                        Some(Damage {
                            x: area.x0 as u32,
                            y: area.y0 as u32,
                            width: NonZeroU32::new((area.x1 - area.x0) as u32)?,
                            height: NonZeroU32::new((area.y1 - area.y0) as u32)?,
                        })
                    })
                    .collect();
                let _ = buffer.present_with_damage(&damage);
            }
        }

        for viewport in output.viewport_output.into_values() {
            for command in viewport.commands {
                let event = match command {
                    ViewportCommand::RequestCopy => egui::Event::Copy,
                    ViewportCommand::RequestCut => egui::Event::Cut,
                    ViewportCommand::RequestPaste => match self.input.clipboard_text() {
                        Some(text) => egui::Event::Paste(text.replace("\r\n", "\n")),
                        None => continue,
                    },
                    _ => continue,
                };
                self.input.egui_input_mut().events.push(event);
                self.draw_soon();
            }
            if let Some(at) = Instant::now().checked_add(viewport.repaint_delay) {
                let at = at.max(self.last_frame + FRAME);
                self.draw_at = Some(self.draw_at.map_or(at, |other| other.min(at)));
            }
        }
        self.serve(store, proxy)
    }

    fn serve(&mut self, store: &mut Store, proxy: &EventLoopProxy<Event>) -> bool {
        for request in std::mem::take(&mut self.view.host) {
            match request {
                Host::ThemeChanged => {
                    self.window.set_theme(self.view.is_dark().map(|is_dark| if is_dark { Theme::Dark } else { Theme::Light }));
                    let is_dark = self.view.is_dark().unwrap_or(self.window.theme() == Some(Theme::Dark));
                    let is_see_through = system::set_material(&self.window, self.view.material(), is_dark);
                    self.view.set_see_through(is_see_through);
                    let zoom = self.ctx.zoom_factor();
                    self.window.set_min_inner_size(Some(LogicalSize::new(MIN_SIZE.width * zoom, MIN_SIZE.height * zoom)));
                    // The mouse did not move, but it is somewhere else in the new units.
                    let moved = WindowEvent::CursorMoved { device_id: DeviceId::dummy(), position: self.mouse };
                    let _ = self.input.on_window_event(&self.window, &moved);
                    self.draw_soon();
                }
                Host::CopyFiles { note, paths } => copy_files(store, proxy, &note, paths),
                Host::PickThemes => {
                    let dialog = rfd::FileDialog::new().set_title("Import themes").add_filter("Themes", &["json"]).set_parent(&self.window);
                    let proxy = proxy.clone();
                    std::thread::spawn(move || {
                        let files = dialog.pick_files().unwrap_or_default();
                        let _ = proxy.send_event(Event::PickedThemes(files));
                    });
                }
                Host::PickFiles { note } => {
                    // On a thread of its own, so that reminders still arrive while the dialog is open.
                    let dialog = rfd::FileDialog::new().set_title("Attach files").set_parent(&self.window);
                    let proxy = proxy.clone();
                    std::thread::spawn(move || {
                        let paths = dialog.pick_files().unwrap_or_default();
                        let _ = proxy.send_event(Event::Picked { note, paths });
                    });
                }
            }
        }
        std::mem::take(&mut self.view.has_changed)
    }
}

/// Large enough for three columns of cards, but never larger than the screen.
fn first_size(event_loop: &ActiveEventLoop) -> LogicalSize<f64> {
    let (width, height) = (1280.0, 820.0);
    let Some(monitor) = event_loop.primary_monitor() else { return LogicalSize::new(width, height) };
    let screen = monitor.size().to_logical::<f64>(monitor.scale_factor());
    LogicalSize::new(width.min(screen.width * 0.92), height.min(screen.height * 0.86))
}

/// Large files take a while, so another thread copies them.
fn copy_files(store: &mut Store, proxy: &EventLoopProxy<Event>, note: &str, paths: Vec<PathBuf>) {
    let mut jobs = Vec::new();
    for source in paths {
        let name = source.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let target = if source.is_file() {
            store.new_attachment_path(note, &name).map_err(std::io::Error::other)
        } else {
            Err(std::io::Error::other("folders cannot be attached"))
        };
        jobs.push((source, name, target));
    }
    if jobs.is_empty() {
        return;
    }
    let (note, proxy) = (note.to_owned(), proxy.clone());
    std::thread::spawn(move || {
        for (source, name, target) in jobs {
            let result = target.and_then(|target| match std::fs::copy(&source, &target) {
                Ok(_) => Ok(target),
                Err(error) => {
                    let _ = std::fs::remove_file(&target);
                    Err(error)
                }
            });
            let _ = proxy.send_event(Event::Copied { note: note.clone(), name, result });
        }
    });
}

fn create_tray(proxy: &EventLoopProxy<Event>) -> Result<TrayIcon, Box<dyn std::error::Error>> {
    let menu = Menu::with_items(&[
        &MenuItem::with_id(OPEN, "Open Task Manager", true, None),
        &MenuItem::with_id(NEW_NOTE, "New note", true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(QUIT, "Quit", true, None),
    ])?;
    let events = proxy.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let event = match event.id.as_ref() {
            OPEN => Event::Open(None),
            NEW_NOTE => Event::Open(Some(Request::NewNote)),
            _ => Event::Quit,
        };
        let _ = events.send_event(event);
    })));
    let events = proxy.clone();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
            let _ = events.send_event(Event::Open(None));
        }
    }));
    let tray = TrayIconBuilder::new()
        .with_tooltip("Task Manager")
        .with_icon(Icon::from_resource(ICON, None)?)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;
    Ok(tray)
}
