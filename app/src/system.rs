//! Small things that only Windows can do.

use std::io::{Error, Result};
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, RECT, WAIT_OBJECT_0};
use windows_sys::Win32::Graphics::Dwm::{
    DwmEnableBlurBehindWindow, DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMWA_SYSTEMBACKDROP_TYPE,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND,
};
use windows_sys::Win32::Graphics::Gdi::{
    CreateRectRgn, DeleteObject, GetMonitorInfoW, GetUpdateRect, MonitorFromRect, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows_sys::Win32::System::Memory::{HeapOptimizeResources, HeapSetInformation};
use windows_sys::Win32::System::Threading::{
    CreateEventW, GetCurrentProcess, SetEvent, SetProcessWorkingSetSize, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::Controls::MARGINS;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, MessageBoxW, ASFW_ANY, MB_ICONERROR, SW_SHOWNORMAL,
};
use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE};
use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use winit::window::Window;
use winreg::RegKey;

use crate::look::Material;

/// How addresses start that this app opens.
pub const LINK: &str = "taskmanager://";

/// Passed when Windows starts the app at sign-in: stay in the tray.
pub const MINIMIZED: &str = "--minimized";

pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// Makes sure that the app runs only once per data folder.
pub struct Instance(HANDLE);

// SAFETY: a handle of an event may be used from any thread.
unsafe impl Send for Instance {}

impl Instance {
    /// `None` if the app already runs. That one is asked to show its window.
    pub fn claim(folder: &Path) -> Option<Self> {
        // Slashes have a meaning in names of events.
        let folder = folder.to_string_lossy().to_lowercase().replace(['\\', '/'], "|");
        let name = wide(format!("Local\\KlausJackson.TaskManager.{folder}"));
        // SAFETY: the name ends with a zero. The handle is checked before it is used.
        unsafe {
            let event = CreateEventW(null(), 0, 0, name.as_ptr());
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            if !event.is_null() && exists {
                AllowSetForegroundWindow(ASFW_ANY);
                SetEvent(event);
                CloseHandle(event);
                return None;
            }
            Some(Self(event))
        }
    }

    /// Calls back every time the app is started again.
    pub fn on_start(self, mut callback: impl FnMut() + Send + 'static) {
        if self.0.is_null() {
            return;
        }
        // It only sleeps, so it needs next to no stack.
        let _ = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || {
            let instance = self;
            // SAFETY: the handle stays open until the app ends.
            while unsafe { WaitForSingleObject(instance.0, INFINITE) } == WAIT_OBJECT_0 {
                callback();
            }
        });
    }
}

/// Starts the app without its window, and without anything of the program that asks for it.
pub fn start_in_tray(folder: &Path) -> std::io::Result<()> {
    use std::process::Stdio;
    let mut command = std::process::Command::new(std::env::current_exe()?);
    if std::env::var_os(DATA).is_some() {
        command.env(DATA, folder);
    }
    command.arg(MINIMIZED).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().map(drop)
}

pub fn show_error(text: &str) {
    let (text, title) = (wide(text), wide("Task Manager could not start"));
    // SAFETY: both texts end with a zero.
    unsafe { MessageBoxW(null_mut(), text.as_ptr(), title.as_ptr(), MB_ICONERROR) };
}

/// Where the data is, if it is not at the usual place.
pub const DATA: &str = "TASK_MANAGER_DATA";

/// Starts the app once more, for other data.
pub fn open_workspace(folder: &Path) -> Result<()> {
    std::process::Command::new(std::env::current_exe()?).env(DATA, folder).spawn().map(drop)
}

/// The name of the program, and of the workspace if it is another one.
pub fn title() -> String {
    match std::env::var_os(DATA).as_deref().and_then(|folder| Path::new(folder).file_name()) {
        Some(name) => format!("{} – Task Manager", name.to_string_lossy()),
        None => "Task Manager".into(),
    }
}

/// Lets Windows end a program as soon as this app is gone, however that happens.
pub fn end_with_app(child: &std::process::Child) {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::System::JobObjects::*;
    static JOB: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    // SAFETY: the job is never closed, and the structure fits the kind of information that is named.
    unsafe {
        let job = *JOB.get_or_init(|| {
            let job = CreateJobObjectW(null(), null());
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32);
            job as usize
        });
        if job != 0 {
            AssignProcessToJobObject(job as HANDLE, child.as_raw_handle() as HANDLE);
        }
    }
}

/// Opens a file with the program Windows has chosen for it.
pub fn open_file(path: &Path) -> Result<()> {
    let (path, verb) = (wide(path), wide("open"));
    // SAFETY: the texts end with a zero, everything else is optional.
    let result = unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), path.as_ptr(), null(), null(), SW_SHOWNORMAL) };
    // For historical reasons this is a number, and more than 32 means success.
    if result as usize > 32 { Ok(()) } else { Err(Error::last_os_error()) }
}

/// Width, height and RGBA of a picture.
pub fn read_png(path: &Path) -> Result<(usize, usize, Vec<u8>)> {
    let mut decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path)?));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info()?;
    let size = reader.output_buffer_size().filter(|size| *size <= 512 << 20).ok_or_else(|| Error::other("the picture is too large"))?;
    let mut pixels = vec![0; size];
    let info = reader.next_frame(&mut pixels)?;
    pixels.truncate(info.buffer_size());
    let rgba = |pixel: &[u8]| match *pixel {
        [grey] => [grey, grey, grey, 255],
        [grey, alpha] => [grey, grey, grey, alpha],
        [r, g, b] => [r, g, b, 255],
        [r, g, b, a, ..] => [r, g, b, a],
        [] => [0; 4],
    };
    let samples = info.color_type.samples();
    let pixels = if samples == 4 { pixels } else { pixels.chunks_exact(samples).flat_map(rgba).collect() };
    Ok((info.width as usize, info.height as usize, pixels))
}

pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let file = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut encoder = png::Encoder::new(file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_compression(png::Compression::Fast);
    encoder.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// The part of the nearest screen that the taskbar leaves free: left, top, right and bottom.
pub fn work_area([left, top, right, bottom]: [i32; 4]) -> [i32; 4] {
    let place = RECT { left, top, right, bottom };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    // SAFETY: both structures live on the stack, and the size of the second one is set.
    unsafe {
        GetMonitorInfoW(MonitorFromRect(&place, MONITOR_DEFAULTTONEAREST), &mut info);
    }
    let area = info.rcWork;
    [area.left, area.top, area.right, area.bottom]
}

/// Lets the user cut something out of the screen with the tool of Windows. Waits until that is done.
pub fn capture() -> std::result::Result<arboard::ImageData<'static>, String> {
    // SAFETY: this only reads a number.
    let count = || unsafe { GetClipboardSequenceNumber() };
    let before = count();
    open_file(Path::new("ms-screenclip:")).map_err(|error| format!("The snipping tool did not start: {error}"))?;
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(250));
        if count() != before {
            if let Ok(picture) = clipboard_picture() {
                return Ok(picture);
            }
        }
    }
    Err("No screenshot was taken.".into())
}

pub fn clipboard_picture() -> std::result::Result<arboard::ImageData<'static>, String> {
    let picture = arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_image());
    picture.map(|picture| picture.to_owned_img()).map_err(|_| "There is no picture in the clipboard.".into())
}

/// Hands memory that is not needed in the tray back to Windows.
pub fn release_memory() {
    // HEAP_OPTIMIZE_RESOURCES_INFORMATION: version 1, no flags.
    let info = [1_u32, 0];
    // SAFETY: the pointer and size describe `info`. The other call only concerns this process.
    unsafe {
        HeapSetInformation(null_mut(), HeapOptimizeResources, (&raw const info).cast(), size_of_val(&info));
        SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

/// Whether Windows lost a part of the window's picture and is about to ask for it.
///
/// Has to be checked before every drawing: showing a frame tells Windows that all is well again, so
/// the question would never come, and parts that did not change would stay empty.
pub fn has_lost_picture(window: &Window) -> bool {
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw()) else { return false };
    // SAFETY: the window is alive, and leaving out the area is allowed.
    unsafe { GetUpdateRect(handle.hwnd.get() as HWND, null_mut(), 0) != 0 }
}

/// Sets what is behind the see-through parts of the window. Returns whether there can be any.
pub fn set_material(window: &Window, material: Material, is_dark: bool) -> bool {
    let Ok(RawWindowHandle::Win32(handle)) = window.window_handle().map(|handle| handle.as_raw()) else { return false };
    let handle = handle.hwnd.get() as HWND;
    // SAFETY: the window belongs to this thread, and every pointer is to something on the stack.
    unsafe {
        let set = |what: i32, value: i32| DwmSetWindowAttribute(handle, what as u32, (&raw const value).cast(), 4) >= 0;
        let kind = match material {
            Material::Solid | Material::Clear => 1, // none, because 0 lets Windows choose
            Material::Mica => 2,
            Material::Acrylic => 3,
            Material::MicaAlt => 4,
        };
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, i32::from(is_dark));
        // Windows knows materials since 11 22H2.
        let has_material = set(DWMWA_SYSTEMBACKDROP_TYPE, kind) && kind > 1;
        // They are a part of the frame, so the frame has to reach everywhere.
        let all = if has_material { -1 } else { 0 };
        let margins = MARGINS { cxLeftWidth: all, cxRightWidth: all, cyTopHeight: all, cyBottomHeight: all };
        DwmExtendFrameIntoClientArea(handle, &margins);
        // An empty area to blur makes Windows look at how solid each pixel is.
        let is_see_through = has_material || material == Material::Clear;
        let nothing = CreateRectRgn(0, 0, -1, -1);
        let blur = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: i32::from(is_see_through),
            hRgnBlur: nothing,
            fTransitionOnMaximized: 0,
        };
        let is_done = DwmEnableBlurBehindWindow(handle, &blur) >= 0;
        DeleteObject(nothing);
        is_see_through && is_done
    }
}

/// Lets Windows open addresses of notes with this app.
pub fn register_links() -> Result<()> {
    let (key, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey("Software\\Classes\\taskmanager")?;
    key.set_value("", &"URL:Task Manager")?;
    key.set_value("URL Protocol", &"")?;
    let (command, _) = key.create_subkey("shell\\open\\command")?;
    command.set_value("", &format!("\"{}\" \"%1\"", std::env::current_exe()?.display()))
}

// --------------------------------------------------------------- autostart

const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
/// Where Windows keeps what was turned off in its own settings.
const APPROVED: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run";
const RUN_NAME: &str = "Task Manager";

pub fn is_autostart() -> bool {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let command = user.open_subkey(RUN).and_then(|key| key.get_value::<String, _>(RUN_NAME));
    let approved = user.open_subkey(APPROVED).and_then(|key| key.get_raw_value(RUN_NAME));
    // An odd first number means that it was turned off.
    let is_off = approved.is_ok_and(|value| value.bytes.first().is_some_and(|first| first % 2 == 1));
    command.is_ok() && !is_off
}

pub fn set_autostart(enabled: bool) -> Result<()> {
    let user = RegKey::predef(HKEY_CURRENT_USER);
    let (run, _) = user.create_subkey(RUN)?;
    if let Ok(approved) = user.open_subkey_with_flags(APPROVED, KEY_SET_VALUE) {
        let _ = approved.delete_value(RUN_NAME);
    }
    if enabled {
        let exe = std::env::current_exe()?;
        return run.set_value(RUN_NAME, &format!("\"{}\" {MINIMIZED}", exe.display()));
    }
    match run.delete_value(RUN_NAME) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}
