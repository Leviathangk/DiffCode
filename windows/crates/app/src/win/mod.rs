//! The Windows shell: one top-level Win32 window, its messages turned into `Event`s, and a frame drawn with
//! Direct2D for each. Per-monitor DPI aware; input methods through IMM32; files dropped on the window open.
//!
//! The window has no system caption: the client area reaches the top edge, the interface draws the caption
//! buttons in its top bar, and hit testing gives Windows the caption (to drag, snap and double-click), the top
//! resize edge and the maximize button (for the Windows 11 snap layouts) back from what the last frame drew.

mod ai;
mod notify;
mod print;
mod render;
mod update;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use diffcode_ui::app::terminal_request::TerminalRequest;
use diffcode_ui::geom::{Point, Rect, Size};
use diffcode_ui::input::{Event, Key, Modifiers, MouseButton};
use diffcode_ui::paint::CursorIcon;
use diffcode_ui::platform::{kept_inside, FileKind, HttpBytes, HttpGet, OpeningSize, Platform, Program, Thumbnailer, Waker, WindowCommand, WindowPlace};
use diffcode_ui::text_field::Clipboard;
use diffcode_ui::ui::{maximize_button_id, window_drag_id, Ui, UiState};
use render::{DxBackend, DxPainter};
use windows::core::{implement, w, Interface, BOOL, HSTRING, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, InvalidateRect, MonitorFromPoint, MonitorFromRect, MonitorFromWindow, ScreenToClient, ValidateRect,
    HBITMAP, HMONITOR, HPALETTE, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTONULL, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::Graphics::Imaging::{
    IWICBitmapFrameDecode, IWICBitmapSource, IWICImagingFactory, CLSID_WICImagingFactory, GUID_ContainerFormatPng,
    GUID_WICPixelFormat32bppBGRA, GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, WICBitmapEncoderNoCache,
    WICBitmapIgnoreAlpha, WICBitmapInterpolationModeFant, WICBitmapPaletteTypeMedianCut, WICDecodeMetadataCacheOnDemand,
};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::Networking::WinInet::{
    HttpQueryInfoW, InternetCloseHandle, InternetOpenUrlW, InternetOpenW, InternetReadFile, InternetSetOptionW,
    HTTP_QUERY_CONTENT_LENGTH, HTTP_QUERY_FLAG_NUMBER, HTTP_QUERY_STATUS_CODE, INTERNET_FLAG_NO_CACHE_WRITE, INTERNET_FLAG_NO_COOKIES,
    INTERNET_FLAG_NO_UI, INTERNET_FLAG_RELOAD, INTERNET_OPEN_TYPE_PRECONFIG, INTERNET_OPTION_CONNECT_TIMEOUT,
    INTERNET_OPTION_RECEIVE_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT,
};
use windows::Win32::Storage::FileSystem::{GetFileType, FILE_TYPE_UNKNOWN};
use windows::Win32::System::Com::*;
use windows::Win32::System::Console::{AttachConsole, GetStdHandle, SetStdHandle, ATTACH_PARENT_PROCESS, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::LibraryLoader::{FindResourceW, GetModuleHandleW, LoadResource, LockResource, SizeofResource};
use windows::Win32::System::Memory::*;
use windows::Win32::System::Ole::{
    IDropSource, IDropTarget, IDropTarget_Impl, OleInitialize, RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop, CF_BITMAP,
    CF_HDROP, CF_UNICODETEXT, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::Common::{COMDLG_FILTERSPEC, ITEMIDLIST};
use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2};
use windows::Win32::System::Registry::*;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, WaitForSingleObject};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::Ime::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

const WM_WAKE: u32 = WM_APP + 1;
/// From the common controls headers; the same value everywhere.
const WM_MOUSELEAVE: u32 = 0x02A3;
const TIMER_REPAINT: usize = 1;
/// Stands in for the WM_PAINT a wake asked for, should none come.
const TIMER_WAKE: usize = 2;

/// Holds this DiffCode's locks while it runs: its window's, and the one every DiffCode holds.
pub struct Instance(Vec<HANDLE>);

impl Drop for Instance {
    fn drop(&mut self) {
        for handle in &self.0 {
            unsafe {
                let _ = CloseHandle(*handle);
            }
        }
    }
}

impl Instance {
    /// Also holds the lock by which the installer knows that a DiffCode, any window of it, is running (it closes
    /// them before replacing the program).
    fn running(mut self) -> Instance {
        if let Ok(handle) = unsafe { CreateMutexW(None, false, w!("Local\\DiffCode.Running")) } {
            self.0.push(handle);
        }
        self
    }
}

/// Takes the one-instance lock of the main window, or brings the DiffCode already running forward and returns
/// `None`, handing it `paths` (a folder with no repository, which it says so of, or what another window has it show) and a
/// `terminal` to open (#226). `relaunch`: started by a DiffCode that is closing to restart; wait for it to go instead.
pub fn single_instance(relaunch: bool, paths: &[PathBuf], terminal: Option<&TerminalRequest>) -> Option<Instance> {
    let instance = take_lock(&HSTRING::from("Local\\DiffCode.Instance"), relaunch)?;
    if instance.is_err() {
        // One still starting has its window in a moment: what is handed to it waits for that.
        let give_up = Instant::now() + if paths.is_empty() && terminal.is_none() { Duration::ZERO } else { Duration::from_secs(5) };
        let mut other = find_window(0);
        while other.is_none() && Instant::now() < give_up {
            std::thread::sleep(Duration::from_millis(50));
            other = find_window(0);
        }
        if let Some(other) = other {
            for path in paths {
                send_folder(other, path);
            }
            if let Some(terminal) = terminal {
                send_terminal(other, terminal);
            } else {
                bring_forward(other);
            }
        }
        return None;
    }
    instance.ok().map(Instance::running)
}

/// Takes the lock of the window of one folder's repositories, or of one file, known as `key`, or brings that window
/// forward and returns `None`: a folder opened again goes to its window (#27).
pub fn single_window(key: u64, relaunch: bool) -> Option<Instance> {
    let instance = take_lock(&HSTRING::from(format!("Local\\DiffCode.Repository.{key:016x}")), relaunch)?;
    match instance {
        Ok(instance) => {
            WINDOW_KEY.store(key, Ordering::Relaxed);
            Some(instance.running())
        }
        Err(()) => {
            // Not there yet when the other copy is still starting: it shows itself.
            if let Some(other) = find_window(key) {
                bring_forward(other);
            }
            None
        }
    }
}

/// A window that compares two texts (#135) or two folders (#146): it needs no lock of its own, only the one the
/// installer looks for, and is not taken for the main window.
pub fn comparison_window() -> Instance {
    WINDOW_KEY.store(u64::MAX, Ordering::Relaxed);
    Instance(Vec::new()).running()
}

/// The named lock, taken at once or within a few seconds of a restarting copy closing; `Err` when another copy
/// holds it, `None` when it cannot be made at all.
fn take_lock(name: &HSTRING, relaunch: bool) -> Option<Result<Instance, ()>> {
    unsafe {
        let handle = CreateMutexW(None, false, name).ok()?;
        let wait = if relaunch { 15_000 } else { 0 };
        let r = WaitForSingleObject(handle, wait);
        if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
            return Some(Ok(Instance(vec![handle])));
        }
        let _ = CloseHandle(handle);
        Some(Err(()))
    }
}

/// The key of this process's window of one folder's repositories or one file; 0 for the main window, all ones for two
/// texts.
static WINDOW_KEY: AtomicU64 = AtomicU64::new(0);
/// The window property holding that key, so that another copy can find the window.
const KEY_PROPERTY: PCWSTR = w!("DiffCodeRepository");
/// WM_COPYDATA's tag for a folder or a file handed over (UTF-16).
const COPY_FOLDER: usize = 0xD1FC_0027;

/// The same for a terminal to open (#226): the request as `TerminalRequest::encode` writes it.
const COPY_TERMINAL: usize = 0xD1FC_0028;

/// What another copy hands over.
enum Handed {
    Folder(PathBuf),
    Terminal(TerminalRequest),
}

/// DiffCode's window known as `key` (0: the main window), in another process.
fn find_window(key: u64) -> Option<HWND> {
    unsafe {
        let mut after: Option<HWND> = None;
        loop {
            let hwnd = FindWindowExW(None, after, w!("DiffCodeWindow"), PCWSTR::null()).ok()?;
            if GetPropW(hwnd, KEY_PROPERTY).0 as usize as u64 == key {
                return Some(hwnd);
            }
            after = Some(hwnd);
        }
    }
}

fn bring_forward(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Hands a folder to DiffCode's window in another process, which adds it as a project, or a file, which it opens in its
/// repository.
fn send_folder(hwnd: HWND, folder: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = folder.as_os_str().encode_wide().collect();
    send(hwnd, COPY_FOLDER, (wide.as_ptr() as *const u8, wide.len() * 2));
}

/// Hands a terminal to open to the main window in another process, which comes forward with it unless that is not wanted.
/// False when that window did not take it.
fn send_terminal(hwnd: HWND, request: &TerminalRequest) -> bool {
    let bytes = request.encode();
    let taken = send(hwnd, COPY_TERMINAL, (bytes.as_ptr(), bytes.len()));
    if taken && !request.background {
        bring_forward(hwnd);
    }
    taken
}

fn send(hwnd: HWND, tag: usize, (bytes, length): (*const u8, usize)) -> bool {
    let data = COPYDATASTRUCT { dwData: tag, cbData: length as u32, lpData: bytes as *mut _ };
    let mut answer = 0;
    unsafe {
        let sent = SendMessageTimeoutW(hwnd, WM_COPYDATA, WPARAM(0), LPARAM(&data as *const _ as isize), SMTO_ABORTIFHUNG, 5000, Some(&mut answer));
        sent.0 != 0 && answer == 1
    }
}

/// Hands a terminal to open to the main window of the DiffCode running, if there is one: whether that took it.
pub fn hand_terminal(request: &TerminalRequest) -> Option<bool> {
    find_window(0).map(|hwnd| send_terminal(hwnd, request))
}

/// Prints for whoever started this: where the output was sent, else in the terminal it was started in, which a program
/// with windows is not given by itself.
pub fn say(text: &str, is_error: bool) {
    unsafe {
        let id = if is_error { STD_ERROR_HANDLE } else { STD_OUTPUT_HANDLE };
        // In a terminal Git Bash gives a handle, but one of nothing.
        let is_none = |handle: HANDLE| handle.is_invalid() || handle.0.is_null() || GetFileType(handle) == FILE_TYPE_UNKNOWN;
        if GetStdHandle(id).map_or(true, is_none) {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            let Ok(console) = std::fs::OpenOptions::new().read(true).write(true).open("CONOUT$") else { return };
            // Kept open: it is what the lines below write to, up to the end of the process.
            if SetStdHandle(id, HANDLE(std::os::windows::io::IntoRawHandle::into_raw_handle(console))).is_err() {
                return;
            }
            // The terminal, which does not wait for a program with windows, has its next prompt there already.
            print_to(is_error, "");
        }
    }
    print_to(is_error, text);
}

/// Not `println!`, which ends the program where nobody reads.
fn print_to(is_error: bool, text: &str) {
    use std::io::Write;
    let _ = if is_error { writeln!(std::io::stderr(), "{text}") } else { writeln!(std::io::stdout(), "{text}") };
}

/// What is in a WM_COPYDATA another copy sent, if it is something of ours.
unsafe fn received(lparam: LPARAM) -> Option<Handed> {
    use std::os::windows::ffi::OsStringExt;
    let data = &*(lparam.0 as *const COPYDATASTRUCT);
    if data.lpData.is_null() {
        return None;
    }
    match data.dwData {
        COPY_FOLDER => {
            let units = std::slice::from_raw_parts(data.lpData as *const u16, data.cbData as usize / 2);
            Some(Handed::Folder(PathBuf::from(std::ffi::OsString::from_wide(units))))
        }
        COPY_TERMINAL => TerminalRequest::decode(std::slice::from_raw_parts(data.lpData as *const u8, data.cbData as usize)).map(Handed::Terminal),
        _ => None,
    }
}

/// The desktop folders, the user's and everyone's. DiffCode's desktop shortcut names no start folder, so opened from
/// the desktop it starts in one of these.
pub fn desktop_folders() -> Vec<PathBuf> {
    [&FOLDERID_Desktop, &FOLDERID_PublicDesktop]
        .into_iter()
        .filter_map(|id| unsafe {
            let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let folder = path.to_string().ok().map(PathBuf::from);
            CoTaskMemFree(Some(path.0 as *const _));
            folder
        })
        .collect()
}

/// Whether Windows shows its own interface in Chinese.
pub fn system_chinese() -> bool {
    const LANG_CHINESE: u16 = 0x04;
    unsafe { GetUserDefaultUILanguage() & 0x3FF == LANG_CHINESE }
}

/// Runs the program in a window until it closes. `in_background`: the window goes to the taskbar, and what the user is at
/// stays in front.
pub fn run(program: Box<dyn Program>, in_background: bool) {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        // OLE, not just COM: dragging files in and out needs it.
        let _ = OleInitialize(None);
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("DiffCodeWindow");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES(0),
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: load_icon(instance.into(), SM_CXSMICON, GetDpiForSystem()).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);

        let dpi = GetDpiForSystem().max(96);
        let scale = dpi as f32 / 96.0;
        let backend = match DxBackend::new() {
            Ok(b) => Rc::new(b),
            Err(e) => {
                let text = HSTRING::from(format!("DiffCode could not start Direct2D: {e}"));
                MessageBoxW(None, &text, w!("DiffCode"), MB_ICONERROR);
                return;
            }
        };
        let window = Box::new(Window {
            hwnd: HWND::default(),
            program,
            st: UiState::default(),
            painter: None,
            backend,
            platform: None,
            dark: system_dark(),
            dpi,
            laid_out: Size::new(0.0, 0.0),
            meanwhile: Rc::default(),
            last_click: None,
            surrogate: None,
            ime_area: None,
            ime_enabled: true,
            focus: None,
            tracking: false,
            tracking_nc: false,
            closing: false,
            takes_drops: false,
        });
        let placement = window.program.window_placement();
        let size = window.program.window_size();
        let raw = Box::into_raw(window);
        let style = WS_OVERLAPPEDWINDOW;
        let pixels = |points: i32| (points as f32 * scale).round() as i32;
        let (width, height) = match size {
            OpeningSize::Content(w, h) => {
                let mut rect = RECT { left: 0, top: 0, right: pixels(w), bottom: pixels(h) };
                let _ = AdjustWindowRectExForDpi(&mut rect, style, false, WINDOW_EX_STYLE(0), dpi);
                // No caption or top frame: the client area starts at the window's top edge.
                (rect.right - rect.left, rect.bottom)
            }
            OpeningSize::Whole(w, h) => (pixels(w), pixels(h)),
        };
        let hwnd = CreateWindowExW(
            WS_EX_ACCEPTFILES,
            class,
            w!("DiffCode"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            Some(raw as *const _),
        );
        let Ok(hwnd) = hwnd else {
            drop(Box::from_raw(raw));
            return;
        };
        // A window of one folder's repositories or one file, found by the next copy asked for the same.
        let key = WINDOW_KEY.load(Ordering::Relaxed);
        if key != 0 {
            let _ = SetPropW(hwnd, KEY_PROPERTY, Some(HANDLE(key as usize as *mut _)));
        }
        let mut show = SW_SHOWDEFAULT;
        if let Some(place) = placement.filter(|p| p.width > 0 && p.height > 0) {
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                wp.rcNormalPosition = fit_on_monitor(&place);
                wp.showCmd = SW_HIDE.0 as u32;
                let _ = SetWindowPlacement(hwnd, &wp);
            }
            show = if place.maximized { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL };
        } else {
            keep_in_view(hwnd);
        }
        if let Some(place) = place_of(hwnd) {
            (*raw).program.window_opened(place.size_in_points());
        }
        // Files dragged in light up where they would land; WM_DROPFILES stays as the fallback.
        let target: IDropTarget = DropTarget { hwnd, accepts: Cell::new(false) }.into();
        (*raw).takes_drops = RegisterDragDrop(hwnd, &target).is_ok();
        set_icons(hwnd, GetDpiForWindow(hwnd).max(96));
        // The frame without a caption from the start (WM_NCCALCSIZE below).
        let _ = SetWindowPos(hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        if in_background {
            // Laid out as large as it will be; minimized it has no size of its own.
            let (width, height) = (*raw).client_pixels();
            (*raw).laid_out = Size::new(width as f32 / scale, height as f32 / scale);
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
            if show == SW_SHOWMAXIMIZED && GetWindowPlacement(hwnd, &mut wp).is_ok() {
                wp.flags |= WPF_RESTORETOMAXIMIZED;
                wp.showCmd = SW_SHOWMINNOACTIVE.0 as u32;
                let _ = SetWindowPlacement(hwnd, &wp);
            }
            // The first frame, which no paint asks for.
            let _ = PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0));
        } else {
            let _ = ShowWindow(hwnd, show);
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        drop(Box::from_raw(raw));
    }
}

/// Where Windows puts a new window, its far edges may be off a small screen or under the taskbar.
unsafe fn keep_in_view(hwnd: HWND) {
    let mut at = RECT::default();
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetWindowRect(hwnd, &mut at).is_err() || !GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
        return;
    }
    let work = info.rcWork;
    let (x, y, w, h) = kept_inside((at.left, at.top, at.right - at.left, at.bottom - at.top), (work.left, work.top, work.right, work.bottom));
    let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
}

/// Where a window is now, as it is saved.
unsafe fn place_of(hwnd: HWND) -> Option<WindowPlace> {
    let mut wp = WINDOWPLACEMENT { length: std::mem::size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
    GetWindowPlacement(hwnd, &mut wp).ok()?;
    let r = wp.rcNormalPosition;
    let maximized = wp.showCmd == SW_SHOWMAXIMIZED.0 as u32 || (wp.flags.0 & WPF_RESTORETOMAXIMIZED.0) != 0 && wp.showCmd == SW_SHOWMINIMIZED.0 as u32;
    let dpi = monitor_dpi(MonitorFromRect(&on_screen(r), MONITOR_DEFAULTTONEAREST));
    Some(WindowPlace { x: r.left, y: r.top, width: r.right - r.left, height: r.bottom - r.top, maximized, dpi })
}

/// Where a window saved at `place` opens (#103): there, at the size it had in points if its monitor's scale is not
/// the one it was saved at, and on the nearest monitor if its own is gone. In workspace coordinates, as
/// WINDOWPLACEMENT keeps them.
unsafe fn fit_on_monitor(place: &WindowPlace) -> RECT {
    let saved = RECT { left: place.x, top: place.y, right: place.x + place.width, bottom: place.y + place.height };
    let screen = on_screen(saved);
    let shown = !MonitorFromRect(&screen, MONITOR_DEFAULTTONULL).is_invalid();
    let monitor = MonitorFromRect(&screen, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !GetMonitorInfoW(monitor, &mut info).as_bool() {
        return saved;
    }
    let (dx, dy) = workspace_origin();
    let work = info.rcWork;
    let (x, y, w, h) = place.fitted((work.left - dx, work.top - dy, work.right - dx, work.bottom - dy), monitor_dpi(monitor), shown);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

/// A rectangle in workspace coordinates (WINDOWPLACEMENT's) on the screen.
unsafe fn on_screen(r: RECT) -> RECT {
    let (dx, dy) = workspace_origin();
    RECT { left: r.left + dx, top: r.top + dy, right: r.right + dx, bottom: r.bottom + dy }
}

/// Where workspace coordinates start on the screen: the top left of the primary monitor's work area, away from its
/// corner when the taskbar is along its top or left.
unsafe fn workspace_origin() -> (i32, i32) {
    let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
    if GetMonitorInfoW(primary, &mut info).as_bool() {
        (info.rcWork.left - info.rcMonitor.left, info.rcWork.top - info.rcMonitor.top)
    } else {
        (0, 0)
    }
}

/// A monitor's DPI as its scale setting makes it (96 at 100 %), 0 when Windows does not say.
fn monitor_dpi(monitor: HMONITOR) -> u32 {
    let (mut x, mut y) = (0, 0);
    if unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) }.is_ok() { x } else { 0 }
}

/// What the window's messages and its drop target look at and leave while the window itself is in use, in a nested message
/// loop's: a modal dialog's or a drag's. It stands apart from the `Window`, which that use has for itself alone: inside it
/// the compiler took `busy` for something nobody reads during a drag and left it out of the released program, whose window
/// then took back the files dragged out of it.
#[derive(Default)]
struct Meanwhile {
    /// Messages that arrive now must not touch the window's state.
    busy: Cell<bool>,
    /// A paint or a wake came while `busy`: the next frame takes it in.
    missed: Cell<bool>,
    /// What another copy handed over while a frame was running, taken in after it.
    handed: RefCell<Vec<Handed>>,
}

struct Window {
    hwnd: HWND,
    program: Box<dyn Program>,
    st: UiState,
    painter: Option<DxPainter>,
    backend: Rc<DxBackend>,
    platform: Option<WinPlatform>,
    dark: bool,
    dpi: u32,
    /// The size of the last frame, kept while the window is minimized.
    laid_out: Size,
    meanwhile: Rc<Meanwhile>,
    last_click: Option<(Instant, POINT, MouseButton, u8)>,
    surrogate: Option<u16>,
    ime_area: Option<Rect>,
    ime_enabled: bool,
    /// The widget with the keyboard after the last frame: a composition does not follow the focus elsewhere.
    focus: Option<diffcode_ui::ui::Id>,
    tracking: bool,
    /// Watching for the mouse to leave the maximize button, which Windows treats as part of the frame.
    tracking_nc: bool,
    closing: bool,
    /// The window is a drop target: files come by that way alone.
    takes_drops: bool,
}

impl Window {
    fn scale(&self) -> f32 {
        self.dpi as f32 / 96.0
    }

    fn client_pixels(&self) -> (u32, u32) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32)
    }

    fn dip(&self, lparam: LPARAM) -> Point {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        Point::new(x / self.scale(), y / self.scale())
    }

    /// Runs one frame for `event` (or none), drawing it unless more input is already waiting.
    fn frame(&mut self, event: Option<Event>) {
        if let Some(e) = &event {
            self.st.observe(e);
        }
        self.st.held = modifiers();
        // The frame takes in all there is so far; what comes from here on wakes the window anew.
        if let Some(p) = &self.platform {
            if p.wake.swap(false, Ordering::SeqCst) {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), TIMER_WAKE);
                }
            }
        }
        // A minimized window has no size, nor for a moment does one coming back, which no longer counts as minimized. Laid
        // out at none, a terminal would tell its shell of a screen two columns wide, and the prompt came back with its end
        // alone (#200).
        let pixels = self.client_pixels();
        let scale = self.scale();
        let hidden = pixels.0 == 0 || pixels.1 == 0;
        let size = if hidden { self.laid_out } else { Size::new(pixels.0 as f32 / scale, pixels.1 as f32 / scale) };
        self.laid_out = size;
        let theme = self.program.theme(self.dark);
        // While input is queued, intermediate frames handle their event without drawing.
        let behind = event.is_some() && unsafe { GetQueueStatus(QS_INPUT) } >> 16 != 0;
        let (Some(painter), Some(platform)) = (self.painter.as_mut(), self.platform.as_mut()) else { return };
        let drawing = !behind && pixels.0 > 0 && pixels.1 > 0 && painter.begin(pixels, self.dpi as f32, theme.window);
        self.meanwhile.busy.set(true);
        {
            let mut ui = Ui::begin(&mut self.st, painter, &*self.backend, &theme, event, size);
            self.program.frame(&mut ui, platform);
            ui.finish();
        }
        self.meanwhile.busy.set(false);
        if drawing {
            painter.end();
            if self.st.repaint_now {
                // A frame that asks for the next (an animation's) waits for the compositor to show it first: frames
                // are presented without waiting for the display, and an animation would otherwise draw as fast as
                // it can, not once a refresh.
                unsafe {
                    let _ = DwmFlush();
                }
            }
        } else if pixels.0 > 0 && pixels.1 > 0 {
            // Drawn once the input waiting has been handled (a minimized window has nothing to draw).
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
        self.after_frame();
    }

    /// What another copy handed over: shown by the next frame, which has to come also where nothing is painted.
    fn take(&mut self, handed: Handed) {
        match handed {
            Handed::Folder(folder) => self.program.open_folders(vec![folder]),
            Handed::Terminal(request) => self.program.open_terminal(request),
        }
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_WAKE, WPARAM(0), LPARAM(0));
        }
    }

    fn after_frame(&mut self) {
        if let Some(paths) = self.platform.as_mut().and_then(|p| p.pending_drag.take()) {
            self.drag_out(&paths);
        }
        let handed = self.meanwhile.handed.take();
        if !handed.is_empty() {
            handed.into_iter().for_each(|handed| self.take(handed));
            self.st.repaint_now = true;
        }
        if let Some(command) = self.platform.as_mut().and_then(|p| p.pending_command.take()) {
            unsafe {
                match command {
                    WindowCommand::Minimize => {
                        let _ = ShowWindow(self.hwnd, SW_MINIMIZE);
                    }
                    WindowCommand::ToggleMaximize => {
                        let _ = ShowWindow(self.hwnd, if IsZoomed(self.hwnd).as_bool() { SW_RESTORE } else { SW_MAXIMIZE });
                    }
                    WindowCommand::Close => {
                        let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
        unsafe {
            if self.st.mouse_inside {
                SetCursor(Some(cursor(self.st.cursor)));
            }
            if let Some(d) = self.st.repaint_after {
                SetTimer(Some(self.hwnd), TIMER_REPAINT, d.as_millis().clamp(1, 60_000) as u32, None);
            }
            if self.meanwhile.missed.take() | self.st.repaint_now {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
            // Input methods: only while a text field has the caret, with their windows by it.
            if self.st.ime_reset || self.st.focus != self.focus {
                self.focus = self.st.focus;
                // Not when the composition goes on in the field that took the keyboard (#132).
                let himc = ImmGetContext(self.hwnd);
                if !himc.is_invalid() {
                    if self.st.ime_reset || !self.st.ime_hand_over {
                        let _ = ImmNotifyIME(himc, NI_COMPOSITIONSTR, CPS_CANCEL, 0);
                    }
                    let _ = ImmReleaseContext(self.hwnd, himc);
                }
            }
            let area = self.st.ime_area;
            if area.is_some() != self.ime_enabled {
                self.ime_enabled = area.is_some();
                let _ = ImmAssociateContextEx(self.hwnd, HIMC::default(), if self.ime_enabled { IACE_DEFAULT } else { 0 });
            }
            if area != self.ime_area {
                self.ime_area = area;
                if let Some(a) = area {
                    self.place_ime(a);
                }
            }
            if self.platform.as_ref().is_some_and(|p| p.quit) && !self.closing {
                self.closing = true;
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }

    /// Drags files out of the window as the shell would from a folder, so every target knows what it gets. The
    /// shell's loop runs until the drop; the window keeps still meanwhile, and takes no drop from itself.
    fn drag_out(&mut self, paths: &[PathBuf]) {
        unsafe {
            let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
            for path in paths {
                let mut pidl = std::ptr::null_mut();
                if SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut pidl, 0, None).is_ok() && !pidl.is_null() {
                    pidls.push(pidl);
                }
            }
            if !pidls.is_empty() {
                if let Some(data) = drag_data_object(&pidls) {
                    self.meanwhile.busy.set(true);
                    let _ = SHDoDragDrop(Some(self.hwnd), &data, None::<&IDropSource>, DROPEFFECT_COPY);
                    self.meanwhile.busy.set(false);
                }
            }
            for pidl in pidls {
                ILFree(Some(pidl as *const ITEMIDLIST));
            }
            // The button went up inside the shell's loop, where the window never saw it.
            let mut at = POINT::default();
            let _ = GetCursorPos(&mut at);
            let _ = ScreenToClient(self.hwnd, &mut at);
            let s = self.scale();
            self.frame(Some(Event::MouseUp { pos: Point::new(-10_000.0, -10_000.0), button: MouseButton::Left, mods: Modifiers::NONE }));
            self.frame(Some(Event::MouseMove(Point::new(at.x as f32 / s, at.y as f32 / s))));
        }
    }

    fn frame_thickness(&self) -> i32 {
        frame_thickness(self.dpi)
    }

    /// The client point under a screen point, in DIPs.
    fn client_dip(&self, x: i32, y: i32) -> Point {
        let mut p = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        Point::new(p.x as f32 / self.scale(), p.y as f32 / self.scale())
    }

    /// What part of the window a screen point is, for the caption-less frame: the top resize edge, the empty top
    /// bar as the caption, the maximize button as itself, everything else the interface's.
    fn hit_test(&self, x: i32, y: i32) -> u32 {
        let mut p = POINT { x, y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
            if !IsZoomed(self.hwnd).as_bool() && p.y >= 0 && p.y < self.frame_thickness() {
                return HTTOP;
            }
        }
        let at = Point::new(p.x as f32 / self.scale(), p.y as f32 / self.scale());
        match self.st.hit_at(at) {
            Some(id) if id == window_drag_id() => HTCAPTION,
            Some(id) if id == maximize_button_id() => HTMAXBUTTON,
            _ => HTCLIENT,
        }
    }

    fn track_leave(&mut self, nonclient: bool) {
        let tracking = if nonclient { self.tracking_nc } else { self.tracking };
        if tracking {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: if nonclient { TME_LEAVE | TME_NONCLIENT } else { TME_LEAVE },
            hwndTrack: self.hwnd,
            dwHoverTime: 0,
        };
        unsafe {
            let _ = TrackMouseEvent(&mut tme);
        }
        if nonclient {
            self.tracking_nc = true;
        } else {
            self.tracking = true;
        }
    }

    /// The mouse left the client area or the maximize button: unless it went from one to the other, the interface
    /// hears it has gone.
    fn mouse_left(&mut self) {
        let mut at = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut at);
            if WindowFromPoint(at) == self.hwnd {
                let hit = self.hit_test(at.x, at.y);
                if hit == HTCLIENT || hit == HTMAXBUTTON {
                    return;
                }
            }
        }
        self.frame(Some(Event::MouseLeave));
    }

    fn place_ime(&self, a: Rect) {
        let s = self.scale();
        let px = |v: f32| (v * s).round() as i32;
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if himc.is_invalid() {
                return;
            }
            let at = POINT { x: px(a.x), y: px(a.bottom()) };
            let comp = COMPOSITIONFORM { dwStyle: CFS_POINT, ptCurrentPos: at, rcArea: RECT::default() };
            let _ = ImmSetCompositionWindow(himc, &comp);
            let cand = CANDIDATEFORM {
                dwIndex: 0,
                dwStyle: CFS_EXCLUDE,
                ptCurrentPos: at,
                rcArea: RECT { left: px(a.x), top: px(a.y), right: px(a.right()), bottom: px(a.bottom()) },
            };
            let _ = ImmSetCandidateWindow(himc, &cand);
            let _ = ImmReleaseContext(self.hwnd, himc);
        }
    }

    fn mouse_down(&mut self, button: MouseButton, lparam: LPARAM) {
        let p = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
        let now = Instant::now();
        let (limit, slop) = unsafe { (GetDoubleClickTime(), GetSystemMetrics(SM_CXDOUBLECLK).max(4) / 2) };
        let clicks = match self.last_click {
            Some((t, q, b, n))
                if b == button
                    && now.duration_since(t).as_millis() <= limit as u128
                    && (p.x - q.x).abs() <= slop
                    && (p.y - q.y).abs() <= slop =>
            {
                if n >= 3 {
                    1
                } else {
                    n + 1
                }
            }
            _ => 1,
        };
        self.last_click = Some((now, p, button, clicks));
        unsafe {
            SetCapture(self.hwnd);
        }
        let pos = self.dip(lparam);
        self.frame(Some(Event::MouseDown { pos, button, clicks, mods: modifiers() }));
    }

    fn mouse_up(&mut self, button: MouseButton, lparam: LPARAM) {
        let pos = self.dip(lparam);
        self.frame(Some(Event::MouseUp { pos, button, mods: modifiers() }));
        if !self.st.buttons.iter().any(|b| *b) {
            unsafe {
                let _ = ReleaseCapture();
            }
        }
    }

    fn wheel(&mut self, wparam: WPARAM, lparam: LPARAM, horizontal: bool) {
        let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
        let mut lines = 3u32;
        unsafe {
            let _ = SystemParametersInfoW(SPI_GETWHEELSCROLLLINES, 0, Some(&mut lines as *mut u32 as *mut _), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0));
        }
        let step = 19.0 * lines.clamp(1, 20) as f32;
        let mut p = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        let pos = Point::new(p.x as f32 / self.scale(), p.y as f32 / self.scale());
        let mods = modifiers();
        let d = if horizontal {
            Point::new(delta * step, 0.0)
        } else if mods.shift {
            Point::new(-delta * step, 0.0)
        } else {
            Point::new(0.0, -delta * step)
        };
        self.frame(Some(Event::Wheel { pos, delta: d, mods }));
    }

    fn composition(&mut self, lparam: LPARAM) {
        let flags = lparam.0 as u32;
        unsafe {
            let himc = ImmGetContext(self.hwnd);
            if himc.is_invalid() {
                return;
            }
            let read = |kind: IME_COMPOSITION_STRING| -> String {
                let bytes = ImmGetCompositionStringW(himc, kind, None, 0);
                if bytes <= 0 {
                    return String::new();
                }
                let mut buf = vec![0u16; bytes as usize / 2];
                ImmGetCompositionStringW(himc, kind, Some(buf.as_mut_ptr() as *mut _), bytes as u32);
                String::from_utf16_lossy(&buf)
            };
            let result = (flags & GCS_RESULTSTR.0 != 0).then(|| read(GCS_RESULTSTR));
            let comp = (flags & GCS_COMPSTR.0 != 0).then(|| {
                let text = read(GCS_COMPSTR);
                let caret = (flags & GCS_CURSORPOS.0 != 0).then(|| {
                    let c16 = ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0).max(0) as usize;
                    // UTF-16 caret → byte offset.
                    let mut units = 0;
                    let mut byte = text.len();
                    for (i, ch) in text.char_indices() {
                        if units >= c16 {
                            byte = i;
                            break;
                        }
                        units += ch.len_utf16();
                    }
                    byte
                });
                (text, caret)
            });
            let _ = ImmReleaseContext(self.hwnd, himc);
            if let Some(r) = result {
                if !r.is_empty() {
                    self.frame(Some(Event::Preedit { text: String::new(), caret: None }));
                    self.frame(Some(Event::Text(r)));
                }
            }
            match comp {
                Some((text, caret)) => self.frame(Some(Event::Preedit { text, caret })),
                None if flags & GCS_RESULTSTR.0 != 0 => self.frame(Some(Event::Preedit { text: String::new(), caret: None })),
                None => {}
            }
        }
    }
}

fn modifiers() -> Modifiers {
    unsafe {
        Modifiers {
            ctrl: GetKeyState(VK_CONTROL.0 as i32) < 0,
            shift: GetKeyState(VK_SHIFT.0 as i32) < 0,
            alt: GetKeyState(VK_MENU.0 as i32) < 0,
        }
    }
}

fn key_of(vk: u32) -> Option<Key> {
    let vk16 = VIRTUAL_KEY(vk as u16);
    Some(match vk16 {
        VK_RETURN => Key::Enter,
        VK_ESCAPE => Key::Escape,
        VK_TAB => Key::Tab,
        VK_BACK => Key::Backspace,
        VK_DELETE => Key::Delete,
        VK_INSERT => Key::Insert,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_SPACE => Key::Space,
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT => Key::Shift,
        VK_ADD => Key::Char('+'),
        VK_SUBTRACT => Key::Char('-'),
        _ if (VK_F1.0..=VK_F24.0).contains(&vk16.0) => Key::F((vk16.0 - VK_F1.0 + 1) as u8),
        _ if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&vk16.0) => Key::Char((b'0' + (vk16.0 - VK_NUMPAD0.0) as u8) as char),
        _ if (b'A' as u32..=b'Z' as u32).contains(&vk) => Key::Char((vk as u8 + 32) as char),
        _ if (b'0' as u32..=b'9' as u32).contains(&vk) => Key::Char(vk as u8 as char),
        _ => {
            // Punctuation, by what the key types on the current layout.
            let ch = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) } & 0x7FFF;
            match char::from_u32(ch) {
                Some(c) if c.is_ascii_graphic() => Key::Char(c.to_ascii_lowercase()),
                _ => return None,
            }
        }
    })
}

fn cursor(icon: CursorIcon) -> HCURSOR {
    let id = match icon {
        CursorIcon::Arrow => IDC_ARROW,
        CursorIcon::Hand => IDC_HAND,
        CursorIcon::Text => IDC_IBEAM,
        CursorIcon::ResizeHorizontal => IDC_SIZEWE,
        CursorIcon::ResizeVertical => IDC_SIZENS,
        CursorIcon::Busy => IDC_WAIT,
    };
    unsafe { LoadCursorW(None, id).unwrap_or_default() }
}

/// Whether apps should be dark, from the personalisation setting.
fn system_dark() -> bool {
    let mut value: u32 = 1;
    let mut size = std::mem::size_of::<u32>() as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r == ERROR_SUCCESS && value == 0
}

fn set_dark_title_bar(hwnd: HWND, dark: bool) {
    let value = BOOL::from(dark);
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &value as *const BOOL as *const _, std::mem::size_of::<BOOL>() as u32);
    }
}

/// Thickness of the resize frame Windows would draw, in pixels: the caption-less top keeps one this tall.
fn frame_thickness(dpi: u32) -> i32 {
    unsafe { GetSystemMetricsForDpi(SM_CYSIZEFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi) }
}

/// WM_NCCALCSIZE: Windows' frame on the left, right and bottom; on top, none, so the client area takes the
/// caption's place. Maximized, the window hangs over the screen's edges by the frame, so the top steps in by it.
unsafe fn client_area(hwnd: HWND, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        // The proposed window rect comes in and the client rect goes out in the same place, either way.
        let rect: *mut RECT = if wparam.0 != 0 { (lparam.0 as *mut NCCALCSIZE_PARAMS).cast() } else { lparam.0 as *mut RECT };
        let top = (*rect).top;
        let r = DefWindowProcW(hwnd, WM_NCCALCSIZE, wparam, lparam);
        if r.0 != 0 {
            return r;
        }
        let rect = &mut *rect;
        rect.top = top;
        if IsZoomed(hwnd).as_bool() {
            rect.top += frame_thickness(GetDpiForWindow(hwnd).max(96));
            // An auto-hiding taskbar comes back when the mouse reaches its edge of the screen, which a maximized
            // window that covers that edge would keep from happening: leave it a sliver.
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi).as_bool() {
                for edge in [ABE_LEFT, ABE_TOP, ABE_RIGHT, ABE_BOTTOM] {
                    let mut bar = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, uEdge: edge, rc: mi.rcMonitor, ..Default::default() };
                    if SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut bar) != 0 {
                        match edge {
                            ABE_LEFT => rect.left += 2,
                            ABE_TOP => rect.top += 2,
                            ABE_RIGHT => rect.right -= 2,
                            _ => rect.bottom -= 2,
                        }
                    }
                }
            }
        }
        LRESULT(0)
    }
}

/// The app's icon (resource 1) at the size Windows uses for `metric` at `dpi`.
fn load_icon(instance: HINSTANCE, metric: SYSTEM_METRICS_INDEX, dpi: u32) -> Option<HICON> {
    unsafe {
        let size = GetSystemMetricsForDpi(metric, dpi);
        let h = LoadImageW(Some(instance), PCWSTR(1 as _), IMAGE_ICON, size, size, LR_DEFAULTCOLOR).ok()?;
        Some(HICON(h.0))
    }
}

/// The window's icons for the taskbar and Alt+Tab, drawn for the monitor it is on.
fn set_icons(hwnd: HWND, dpi: u32) {
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        for (which, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            if let Some(icon) = load_icon(instance, metric, dpi) {
                let old = SendMessageW(hwnd, WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize)));
                if old.0 != 0 {
                    let _ = DestroyIcon(HICON(old.0 as *mut _));
                }
            }
        }
    }
}

/// An HTTPS GET with WinINet, which goes through the proxy set in Windows' Internet settings, as a browser would.
fn web_get(url: &str) -> Result<String, String> {
    let body = web_fetch(url, "Accept: application/vnd.github+json\r\n", 4 << 20)?;
    String::from_utf8(body).map_err(|_| "reply is not text".into())
}

/// The same for a picture of a Markdown page.
fn web_picture(url: &str) -> Result<Vec<u8>, String> {
    web_fetch(url, "Accept: image/*\r\n", 25 << 20)
}

/// The body of `url`, which must answer 200, of `limit` bytes at most.
fn web_fetch(url: &str, accept: &str, limit: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    web_stream(url, accept, &mut |piece, _| {
        body.extend_from_slice(piece);
        if body.len() > limit {
            return Err("reply too large".into());
        }
        Ok(())
    })?;
    Ok(body)
}

/// Takes a reply's body a piece at a time, with its whole size when the server says it.
type BodySink<'a> = dyn FnMut(&[u8], Option<u64>) -> Result<(), String> + 'a;

/// Hands the body of `url`, which must answer 200, to `sink` piece by piece as it comes.
fn web_stream(url: &str, accept: &str, sink: &mut BodySink) -> Result<(), String> {
    struct Handle(*mut core::ffi::c_void);
    impl Drop for Handle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = InternetCloseHandle(self.0);
                }
            }
        }
    }
    let failed = || {
        use diffcode_ui::core::lang::l;
        // WinINet's own codes (wininet.h); the system has no text for them outside wininet.dll.
        match unsafe { GetLastError() }.0 {
            12002 => l("the connection timed out", "连接超时"),
            12007 => l("the server could not be found", "找不到服务器"),
            12029 | 12030 => l("could not connect to the server", "无法连接到服务器"),
            12175 | 12157 | 12045 | 12038 | 12037 => l("the secure connection failed", "安全连接失败"),
            code => l(&format!("network error {code}"), &format!("网络错误 {code}")),
        }
    };
    unsafe {
        let agent = HSTRING::from(format!("DiffCode/{}", env!("CARGO_PKG_VERSION")));
        let session = Handle(InternetOpenW(&agent, INTERNET_OPEN_TYPE_PRECONFIG.0, PCWSTR::null(), PCWSTR::null(), 0));
        if session.0.is_null() {
            return Err(failed());
        }
        let timeout: u32 = 20_000;
        for option in [INTERNET_OPTION_CONNECT_TIMEOUT, INTERNET_OPTION_SEND_TIMEOUT, INTERNET_OPTION_RECEIVE_TIMEOUT] {
            let _ = InternetSetOptionW(Some(session.0), option, Some(&timeout as *const u32 as *const _), 4);
        }
        let headers: Vec<u16> = accept.encode_utf16().collect();
        let flags = INTERNET_FLAG_RELOAD | INTERNET_FLAG_NO_CACHE_WRITE | INTERNET_FLAG_NO_COOKIES | INTERNET_FLAG_NO_UI;
        let request = Handle(InternetOpenUrlW(session.0, &HSTRING::from(url), Some(&headers), flags, None));
        if request.0.is_null() {
            return Err(failed());
        }
        let mut status = 0u32;
        let mut len = 4u32;
        let _ = HttpQueryInfoW(request.0, HTTP_QUERY_STATUS_CODE | HTTP_QUERY_FLAG_NUMBER, Some(&mut status as *mut u32 as *mut _), &mut len, None);
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }
        let mut size = 0u32;
        let mut len = 4u32;
        let total = HttpQueryInfoW(request.0, HTTP_QUERY_CONTENT_LENGTH | HTTP_QUERY_FLAG_NUMBER, Some(&mut size as *mut u32 as *mut _), &mut len, None)
            .is_ok()
            .then_some(size as u64);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            if InternetReadFile(request.0, buf.as_mut_ptr() as *mut _, buf.len() as u32, &mut read).is_err() {
                return Err(failed());
            }
            if read == 0 {
                break;
            }
            sink(&buf[..read as usize], total)?;
        }
        Ok(())
    }
}

/// Bytes of one of the executable's own resources.
fn resource(name: PCWSTR, kind: PCWSTR) -> Option<&'static [u8]> {
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let info = FindResourceW(Some(module), name, kind);
        if info.is_invalid() {
            return None;
        }
        let data = LoadResource(Some(module), info).ok()?;
        let p = LockResource(data) as *const u8;
        let len = SizeofResource(Some(module), info) as usize;
        (!p.is_null() && len > 0).then(|| std::slice::from_raw_parts(p, len))
    }
}

/// The PNG image in the app's icon best for `pixels`, read from the executable's resources (where an icon file's
/// directory becomes a group of 14-byte entries naming each image's own resource).
fn icon_png(pixels: u32) -> Option<&'static [u8]> {
    let group = resource(PCWSTR(1 as _), RT_GROUP_ICON)?;
    let count = u16::from_le_bytes([*group.get(4)?, *group.get(5)?]) as usize;
    let entry = |i: usize| group.get(6 + 14 * i..6 + 14 * (i + 1));
    let sizes: Vec<u32> = (0..count).map(|i| entry(i).map_or(0, |e| if e[0] == 0 { 256 } else { e[0] as u32 })).collect();
    let e = entry(diffcode_ui::paint::icon_size_for(&sizes, pixels)?)?;
    let id = u16::from_le_bytes([e[12], e[13]]);
    let png = resource(PCWSTR(id as usize as _), RT_ICON)?;
    png.starts_with(b"\x89PNG").then_some(png)
}

fn dropped_files(hdrop: HDROP) -> Vec<PathBuf> {
    let out = files_of(hdrop);
    unsafe { DragFinish(hdrop) };
    out
}

fn files_of(hdrop: HDROP) -> Vec<PathBuf> {
    let mut out = Vec::new();
    unsafe {
        let count = DragQueryFileW(hdrop, u32::MAX, None);
        for i in 0..count {
            let len = DragQueryFileW(hdrop, i, None) as usize;
            let mut buf = vec![0u16; len + 1];
            let n = DragQueryFileW(hdrop, i, Some(&mut buf)) as usize;
            out.push(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
        }
    }
    out
}

/// The files as a Shell data object, the way Explorer offers them: `CF_HDROP` for applications and the shell ID list
/// for Explorer itself. Absolute PIDLs are children of the desktop's empty ID list, so that is the parent folder; with
/// none, the object offers no format at all and no target accepts the drag.
unsafe fn drag_data_object(pidls: &[*mut ITEMIDLIST]) -> Option<IDataObject> {
    if pidls.is_empty() {
        return None;
    }
    let list: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const ITEMIDLIST).collect();
    let desktop: u16 = 0;
    let root = (&desktop as *const u16).cast::<ITEMIDLIST>();
    SHCreateDataObject::<_, IDataObject>(Some(root), Some(&list), None::<&IDataObject>).ok()
}

// MARK: - Files dragged in

unsafe fn meanwhile_of(window: *const Window) -> Rc<Meanwhile> {
    Rc::clone(&(*window).meanwhile)
}

fn window_of(hwnd: HWND) -> Option<&'static mut Window> {
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Window;
        (!ptr.is_null() && !meanwhile_of(ptr).busy.get()).then(|| &mut *ptr)
    }
}

fn hdrop_format() -> FORMATETC {
    FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }
}

/// The window as a drop target: tells the interface where files are hovering, so it can light up where they would
/// land, then hands them over.
#[implement(IDropTarget)]
struct DropTarget {
    hwnd: HWND,
    /// What is being dragged includes files.
    accepts: Cell<bool>,
}

impl DropTarget {
    /// The window, unless it is inside a frame (a drag that started in it, which it does not take back). It lives
    /// as long as the message loop that calls here.
    fn window(&self) -> Option<&'static mut Window> {
        window_of(self.hwnd)
    }

    fn client_point(&self, pt: &POINTL, scale: f32) -> Point {
        let mut p = POINT { x: pt.x, y: pt.y };
        unsafe {
            let _ = ScreenToClient(self.hwnd, &mut p);
        }
        Point::new(p.x as f32 / scale, p.y as f32 / scale)
    }

    fn over(&self, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let window = if self.accepts.get() { self.window() } else { None };
        unsafe {
            *effect = if window.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
        }
        if let Some(w) = window {
            let at = self.client_point(pt, w.scale());
            w.frame(Some(Event::FilesHover(Some(at))));
        }
        Ok(())
    }
}

impl IDropTarget_Impl for DropTarget_Impl {
    fn DragEnter(&self, data: windows::core::Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let accepts = data.ok().is_ok_and(|d| unsafe { d.QueryGetData(&hdrop_format()) } == S_OK);
        self.accepts.set(accepts);
        self.over(pt, effect)
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        self.over(pt, effect)
    }

    fn DragLeave(&self) -> windows::core::Result<()> {
        if let Some(w) = self.window() {
            w.frame(Some(Event::FilesHover(None)));
        }
        Ok(())
    }

    fn Drop(&self, data: windows::core::Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, pt: &POINTL, effect: *mut DROPEFFECT) -> windows::core::Result<()> {
        let window = self.window();
        let files = match (data.ok(), &window) {
            (Ok(d), Some(_)) => unsafe {
                match d.GetData(&hdrop_format()) {
                    Ok(mut medium) => {
                        let files = files_of(HDROP(medium.u.hGlobal.0));
                        ReleaseStgMedium(&mut medium);
                        files
                    }
                    Err(_) => Vec::new(),
                }
            },
            _ => Vec::new(),
        };
        unsafe {
            *effect = if files.is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_COPY };
        }
        if let Some(w) = window {
            let at = self.client_point(pt, w.scale());
            w.frame(Some(Event::FilesHover(None)));
            if !files.is_empty() {
                unsafe {
                    let _ = SetForegroundWindow(self.hwnd);
                }
                w.frame(Some(Event::MouseMove(at)));
                w.frame(Some(Event::Files(files)));
            }
        }
        Ok(())
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            let cs = &*(lparam.0 as *const CREATESTRUCTW);
            let w = cs.lpCreateParams as *mut Window;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, w as isize);
            (*w).hwnd = hwnd;
            (*w).dpi = GetDpiForWindow(hwnd).max(96);
            let waker_flag = Arc::new(AtomicBool::new(false));
            (*w).platform = Some(WinPlatform {
                hwnd,
                backend: (*w).backend.clone(),
                quit: false,
                clipboard: WinClipboard { hwnd },
                wake: waker_flag,
                pending_drag: None,
                pending_command: None,
                notes: notify::Notes::new(hwnd),
            });
            (*w).painter = Some(DxPainter::new((*w).backend.clone(), hwnd));
            set_dark_title_bar(hwnd, (*w).dark);
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut Window;
        if ptr.is_null() {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        // A nested message loop inside a frame: keep the window alive without touching the state.
        let meanwhile = meanwhile_of(ptr);
        if meanwhile.busy.get() {
            return match msg {
                // For the frame after this one: a wake lost here would hold back every later one, up to the next frame.
                // Not by invalidating the window here and now: its paint comes back at once, and again, for as long as
                // the dialog is open, which keeps a processor busy and every timer, the dialog's own too, from its turn.
                WM_PAINT => {
                    let _ = ValidateRect(Some(hwnd), None);
                    meanwhile.missed.set(true);
                    LRESULT(0)
                }
                WM_WAKE => {
                    meanwhile.missed.set(true);
                    LRESULT(0)
                }
                WM_ERASEBKGND => LRESULT(1),
                WM_NCCALCSIZE => client_area(hwnd, wparam, lparam),
                WM_COPYDATA => match received(lparam) {
                    Some(handed) => {
                        meanwhile.handed.borrow_mut().push(handed);
                        LRESULT(1)
                    }
                    None => DefWindowProcW(hwnd, msg, wparam, lparam),
                },
                _ => DefWindowProcW(hwnd, msg, wparam, lparam),
            };
        }
        let w = &mut *ptr;
        match msg {
            // Validated before the frame, not after: a frame that asks for the next one (an animation's next step)
            // invalidates the window again, and validating afterwards would undo that, so the animation only moved
            // on when some other message came (#30).
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                w.frame(None);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_COPYDATA => match received(lparam) {
                Some(handed) => {
                    w.take(handed);
                    LRESULT(1)
                }
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            },
            WM_SIZE => {
                let _ = ValidateRect(Some(hwnd), None);
                w.frame(None);
                LRESULT(0)
            }
            WM_DPICHANGED => {
                w.dpi = ((wparam.0 & 0xFFFF) as u32).max(96);
                let r = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                set_icons(hwnd, w.dpi);
                let _ = InvalidateRect(Some(hwnd), None, false);
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                let dark = system_dark();
                if dark != w.dark {
                    w.dark = dark;
                    set_dark_title_bar(hwnd, dark);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_TIMER if wparam.0 == TIMER_REPAINT => {
                let _ = KillTimer(Some(hwnd), TIMER_REPAINT);
                w.frame(None);
                LRESULT(0)
            }
            // Posted messages come before the mouse and the keyboard, and WM_PAINT after them. Drawn right here, a
            // terminal that prints without end has the next wake waiting by the time the frame is done, and what the
            // user does waits for as long as it prints (#137).
            WM_WAKE => {
                if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                    w.frame(None);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    SetTimer(Some(hwnd), TIMER_WAKE, 200, None);
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_WAKE => {
                let _ = KillTimer(Some(hwnd), TIMER_WAKE);
                w.frame(None);
                LRESULT(0)
            }
            WM_SETCURSOR => {
                if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                    SetCursor(Some(cursor(w.st.cursor)));
                    LRESULT(1)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_MOUSEMOVE => {
                w.track_leave(false);
                let pos = w.dip(lparam);
                w.st.observe(&Event::MouseMove(pos));
                // Drags follow the mouse at once; hovering waits for the next paint.
                if w.st.buttons.iter().any(|b| *b) {
                    w.frame(None);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                w.tracking = false;
                w.mouse_left();
                LRESULT(0)
            }
            WM_NCMOUSELEAVE => {
                w.tracking_nc = false;
                w.mouse_left();
                LRESULT(0)
            }
            WM_NCCALCSIZE => client_area(hwnd, wparam, lparam),
            WM_NCHITTEST => {
                // The frame Windows still has (sides, bottom, corners) is its own.
                let r = DefWindowProcW(hwnd, msg, wparam, lparam);
                if r.0 as u32 != HTCLIENT {
                    return r;
                }
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                LRESULT(w.hit_test(x, y) as isize)
            }
            // The maximize button belongs to the frame as far as Windows knows, so it hears the mouse there through
            // these; handing them on would have Windows draw its own button over the interface's.
            WM_NCMOUSEMOVE => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                if wparam.0 as u32 == HTMAXBUTTON {
                    w.track_leave(true);
                    let pos = w.client_dip(x, y);
                    w.frame(Some(Event::MouseMove(pos)));
                } else if w.st.mouse_inside {
                    w.frame(Some(Event::MouseLeave));
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if wparam.0 as u32 == HTMAXBUTTON => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let pos = w.client_dip(x, y);
                w.frame(Some(Event::MouseDown { pos, button: MouseButton::Left, clicks: 1, mods: modifiers() }));
                LRESULT(0)
            }
            WM_NCLBUTTONUP if w.st.buttons[0] => {
                let (x, y) = ((lparam.0 & 0xFFFF) as i16 as i32, ((lparam.0 >> 16) & 0xFFFF) as i16 as i32);
                let pos = w.client_dip(x, y);
                w.frame(Some(Event::MouseUp { pos, button: MouseButton::Left, mods: modifiers() }));
                if wparam.0 as u32 == HTMAXBUTTON {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_LBUTTONDOWN => {
                w.mouse_down(MouseButton::Left, lparam);
                LRESULT(0)
            }
            WM_RBUTTONDOWN => {
                w.mouse_down(MouseButton::Right, lparam);
                LRESULT(0)
            }
            WM_MBUTTONDOWN => {
                w.mouse_down(MouseButton::Middle, lparam);
                LRESULT(0)
            }
            WM_XBUTTONDOWN => {
                let b = if (wparam.0 >> 16) & 0xFFFF == 1 { MouseButton::Back } else { MouseButton::Forward };
                w.mouse_down(b, lparam);
                LRESULT(1)
            }
            WM_LBUTTONUP => {
                w.mouse_up(MouseButton::Left, lparam);
                LRESULT(0)
            }
            WM_RBUTTONUP => {
                w.mouse_up(MouseButton::Right, lparam);
                LRESULT(0)
            }
            WM_MBUTTONUP => {
                w.mouse_up(MouseButton::Middle, lparam);
                LRESULT(0)
            }
            WM_XBUTTONUP => {
                let b = if (wparam.0 >> 16) & 0xFFFF == 1 { MouseButton::Back } else { MouseButton::Forward };
                w.mouse_up(b, lparam);
                LRESULT(1)
            }
            WM_CAPTURECHANGED => {
                // Lost the mouse mid-drag (another window took it): finish the drag where it is.
                if lparam.0 != hwnd.0 as isize {
                    let pos = w.st.mouse;
                    for (i, b) in [MouseButton::Left, MouseButton::Right, MouseButton::Middle].into_iter().enumerate() {
                        if w.st.buttons[i] {
                            w.frame(Some(Event::MouseUp { pos, button: b, mods: Modifiers::NONE }));
                        }
                    }
                }
                LRESULT(0)
            }
            WM_MOUSEWHEEL => {
                w.wheel(wparam, lparam, false);
                LRESULT(0)
            }
            WM_MOUSEHWHEEL => {
                w.wheel(wparam, lparam, true);
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wparam.0 as u32;
                let repeat = (lparam.0 >> 30) & 1 == 1;
                if let Some(key) = key_of(vk) {
                    w.frame(Some(Event::Key { key, mods: modifiers(), repeat }));
                } else if vk == VK_CONTROL.0 as u32 && !repeat {
                    // Ctrl alone: what is under the pointer may show itself as a link (#106).
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                if msg == WM_SYSKEYDOWN && vk == VK_F4.0 as u32 {
                    return DefWindowProcW(hwnd, msg, wparam, lparam);
                }
                LRESULT(0)
            }
            WM_KEYUP => {
                if wparam.0 as u32 == VK_CONTROL.0 as u32 {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SYSKEYUP => {
                // Alt and F10 alone would open the (absent) menu bar and swallow the next key.
                let vk = wparam.0 as u32;
                if vk == VK_MENU.0 as u32 || vk == VK_F10.0 as u32 {
                    LRESULT(0)
                } else {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
            }
            WM_CHAR => {
                let unit = wparam.0 as u16;
                let text = if (0xD800..0xDC00).contains(&unit) {
                    w.surrogate = Some(unit);
                    None
                } else if (0xDC00..0xE000).contains(&unit) {
                    w.surrogate.take().map(|hi| String::from_utf16_lossy(&[hi, unit]))
                } else {
                    char::from_u32(unit as u32).filter(|c| !c.is_control()).map(String::from)
                };
                if let Some(t) = text {
                    w.frame(Some(Event::Text(t)));
                }
                LRESULT(0)
            }
            WM_SYSCHAR => {
                // Alt+Space opens the window menu; other Alt+letters would only beep.
                if wparam.0 == ' ' as usize {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                } else {
                    LRESULT(0)
                }
            }
            WM_IME_SETCONTEXT => {
                // The composition is drawn in the field itself.
                let l = LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
                DefWindowProcW(hwnd, msg, wparam, l)
            }
            WM_IME_STARTCOMPOSITION => {
                if let Some(a) = w.ime_area {
                    w.place_ime(a);
                }
                LRESULT(0)
            }
            WM_IME_COMPOSITION => {
                w.composition(lparam);
                LRESULT(0)
            }
            WM_IME_ENDCOMPOSITION => {
                w.frame(Some(Event::Preedit { text: String::new(), caret: None }));
                LRESULT(0)
            }
            WM_DROPFILES => {
                let hdrop = HDROP(wparam.0 as *mut _);
                // Windows sends this for what the drop target has just refused: a file dragged out of this very window,
                // which is not to open in one of its own.
                if w.takes_drops {
                    DragFinish(hdrop);
                    return LRESULT(0);
                }
                // Where it was dropped, so a drop on a terminal types the paths there.
                let mut at = POINT::default();
                let _ = DragQueryPoint(hdrop, &mut at);
                let files = dropped_files(hdrop);
                if !files.is_empty() {
                    let _ = SetForegroundWindow(hwnd);
                    let s = w.scale();
                    w.frame(Some(Event::MouseMove(Point::new(at.x as f32 / s, at.y as f32 / s))));
                    w.frame(Some(Event::Files(files)));
                }
                LRESULT(0)
            }
            notify::WM_NOTE => {
                if let Some(note) = w.platform.as_ref().and_then(|p| p.notes.clicked(lparam)) {
                    if let Some(p) = w.platform.as_mut() {
                        p.notes.clear();
                    }
                    w.program.note_clicked(&note);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                    // Last: the window hears of the keyboard while this runs.
                    bring_forward(hwnd);
                }
                LRESULT(0)
            }
            WM_SETFOCUS => {
                if let Some(p) = w.platform.as_mut() {
                    p.notes.clear();
                }
                w.frame(Some(Event::FocusChanged(true)));
                LRESULT(0)
            }
            WM_KILLFOCUS => {
                w.frame(Some(Event::FocusChanged(false)));
                LRESULT(0)
            }
            WM_GETMINMAXINFO => {
                let info = &mut *(lparam.0 as *mut MINMAXINFO);
                let s = w.scale();
                let (width, height) = w.program.least_size();
                info.ptMinTrackSize = POINT { x: (width as f32 * s) as i32, y: (height as f32 * s) as i32 };
                LRESULT(0)
            }
            WM_CLOSE => {
                let allowed = match w.platform.as_mut() {
                    Some(p) => {
                        w.meanwhile.busy.set(true);
                        let ok = w.program.close_requested(p);
                        w.meanwhile.busy.set(false);
                        ok
                    }
                    None => true,
                };
                if allowed {
                    w.closing = true;
                    let _ = DestroyWindow(hwnd);
                } else {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_DESTROY => {
                if let Some(place) = place_of(hwnd) {
                    w.program.save_window_placement(place);
                }
                if let Some(p) = w.painter.as_mut() {
                    p.release();
                }
                if let Some(p) = w.platform.as_mut() {
                    p.notes.clear();
                }
                let _ = RevokeDragDrop(hwnd);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }
}

// MARK: - Platform services

struct WinClipboard {
    hwnd: HWND,
}

impl Clipboard for WinClipboard {
    fn get(&mut self) -> Option<String> {
        unsafe {
            OpenClipboard(Some(self.hwnd)).ok()?;
            let text = (|| {
                let h = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u16;
                if p.is_null() {
                    return None;
                }
                let size = GlobalSize(g) / 2;
                let mut len = 0;
                while len < size && *p.add(len) != 0 {
                    len += 1;
                }
                let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
                let _ = GlobalUnlock(g);
                Some(s)
            })();
            let _ = CloseClipboard();
            text.map(|t| t.replace("\r\n", "\n"))
        }
    }

    fn set(&mut self, text: &str) {
        let units: Vec<u16> = text.replace("\r\n", "\n").replace('\n', "\r\n").encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                return;
            }
            let _ = EmptyClipboard();
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2) {
                let p = GlobalLock(g) as *mut u16;
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
                    let _ = GlobalUnlock(g);
                    if SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(g.0))).is_err() {
                        let _ = GlobalFree(Some(g));
                    }
                } else {
                    let _ = GlobalFree(Some(g));
                }
            }
            let _ = CloseClipboard();
        }
    }

    fn image(&mut self) -> Option<Vec<u8>> {
        unsafe {
            OpenClipboard(Some(self.hwnd)).ok()?;
            let png = (|| {
                // Browsers and the Snipping Tool put the picture itself as PNG; a screenshot is a bitmap.
                let format = RegisterClipboardFormatW(w!("PNG"));
                if format != 0 && IsClipboardFormatAvailable(format).is_ok() {
                    if let Some(bytes) = GetClipboardData(format).ok().and_then(|h| global_bytes(HGLOBAL(h.0))) {
                        return Some(bytes);
                    }
                }
                IsClipboardFormatAvailable(CF_BITMAP.0 as u32).ok()?;
                let bitmap = GetClipboardData(CF_BITMAP.0 as u32).ok()?;
                png_of_bitmap(HBITMAP(bitmap.0))
            })();
            let _ = CloseClipboard();
            png
        }
    }

    fn put_files(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        // CF_HDROP is a DROPFILES header followed by the paths, each ending in a null, and then one more null.
        let mut wide: Vec<u16> = Vec::new();
        for path in paths {
            use std::os::windows::ffi::OsStrExt;
            wide.extend(path.as_os_str().encode_wide());
            wide.push(0);
        }
        wide.push(0);
        let header = std::mem::size_of::<DROPFILES>();
        let bytes = header + wide.len() * 2;
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                return;
            }
            let _ = EmptyClipboard();
            if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes) {
                let p = GlobalLock(g) as *mut u8;
                if !p.is_null() {
                    let drop = p as *mut DROPFILES;
                    (*drop).pFiles = header as u32;
                    (*drop).fWide = true.into();
                    std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, p.add(header), wide.len() * 2);
                    let _ = GlobalUnlock(g);
                    if SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(g.0))).is_err() {
                        let _ = GlobalFree(Some(g));
                    }
                } else {
                    let _ = GlobalFree(Some(g));
                }
            }
            let _ = CloseClipboard();
        }
    }

    fn files(&mut self) -> Vec<PathBuf> {
        unsafe {
            if OpenClipboard(Some(self.hwnd)).is_err() {
                return Vec::new();
            }
            let files = match IsClipboardFormatAvailable(CF_HDROP.0 as u32).and_then(|_| GetClipboardData(CF_HDROP.0 as u32)) {
                Ok(h) => files_of(HDROP(h.0)),
                Err(_) => Vec::new(),
            };
            let _ = CloseClipboard();
            files
        }
    }
}

/// The bytes of a block of global memory, as the clipboard holds them.
unsafe fn global_bytes(g: HGLOBAL) -> Option<Vec<u8>> {
    let p = GlobalLock(g) as *const u8;
    if p.is_null() {
        return None;
    }
    let bytes = std::slice::from_raw_parts(p, GlobalSize(g)).to_vec();
    let _ = GlobalUnlock(g);
    (!bytes.is_empty()).then_some(bytes)
}

/// A bitmap (a screenshot on the clipboard) as a PNG file, through the system's encoder.
unsafe fn png_of_bitmap(bitmap: HBITMAP) -> Option<Vec<u8>> {
    let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
    let source = wic.CreateBitmapFromHBITMAP(bitmap, HPALETTE::default(), WICBitmapIgnoreAlpha).ok()?;
    png_of_source(&wic, &source.cast().ok()?, None)
}

/// A picture file's bytes (PNG, ICO, JPEG…) as a PNG at most `pixels` on a side: a project's icon. Runs on a worker
/// thread, so it starts COM there (and leaves a thread that had it as it was).
fn thumbnail_png(bytes: &[u8], pixels: u32) -> Option<Vec<u8>> {
    unsafe {
        let started = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let png = (|| {
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let head = &bytes[..bytes.len().min(4096)];
            if diffcode_ui::project_icon::describe(head).map(|(kind, _)| kind) == Some(diffcode_ui::project_icon::Kind::Svg) {
                let drawn = render::svg_bitmap(&wic, bytes, pixels)?;
                let straight = wic.CreateFormatConverter().ok()?;
                straight.Initialize(&drawn, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
                return png_of_source(&wic, &straight.cast().ok()?, Some(GUID_WICPixelFormat32bppBGRA));
            }
            let stream = wic.CreateStream().ok()?;
            stream.InitializeFromMemory(bytes).ok()?;
            let decoder = wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand).ok()?;
            // The largest image (an .ico holds several sizes, the first often the smallest).
            let mut best: Option<(IWICBitmapFrameDecode, u32, u32)> = None;
            for i in 0..decoder.GetFrameCount().ok()?.min(32) {
                let Ok(frame) = decoder.GetFrame(i) else { continue };
                let (mut w, mut h) = (0u32, 0u32);
                if frame.GetSize(&mut w, &mut h).is_ok() && best.as_ref().is_none_or(|(_, bw, bh)| w * h > bw * bh) {
                    best = Some((frame, w, h));
                }
            }
            let (frame, w, h) = best?;
            if w == 0 || h == 0 {
                return None;
            }
            // Scaled with its alpha premultiplied, so transparent edges do not darken.
            let premultiplied = wic.CreateFormatConverter().ok()?;
            premultiplied
                .Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)
                .ok()?;
            let scale = (pixels as f64 / w.max(h) as f64).min(1.0);
            let (tw, th) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
            let scaled: IWICBitmapSource = if scale < 1.0 {
                let scaler = wic.CreateBitmapScaler().ok()?;
                scaler.Initialize(&premultiplied, tw, th, WICBitmapInterpolationModeFant).ok()?;
                scaler.cast().ok()?
            } else {
                premultiplied.cast().ok()?
            };
            let straight = wic.CreateFormatConverter().ok()?;
            straight.Initialize(&scaled, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut).ok()?;
            png_of_source(&wic, &straight.cast().ok()?, Some(GUID_WICPixelFormat32bppBGRA))
        })();
        if started {
            CoUninitialize();
        }
        png
    }
}

/// A picture as a PNG file, through the system's encoder; `format`, the pixel format to write it in.
unsafe fn png_of_source(wic: &IWICImagingFactory, source: &IWICBitmapSource, format: Option<windows::core::GUID>) -> Option<Vec<u8>> {
    let stream = SHCreateMemStream(None)?;
    let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null()).ok()?;
    encoder.Initialize(&stream, WICBitmapEncoderNoCache).ok()?;
    let (mut frame, mut options) = (None, None);
    encoder.CreateNewFrame(&mut frame, &mut options).ok()?;
    let frame = frame?;
    frame.Initialize(options.as_ref()).ok()?;
    if let Some(mut format) = format {
        let (mut w, mut h) = (0u32, 0u32);
        source.GetSize(&mut w, &mut h).ok()?;
        frame.SetSize(w, h).ok()?;
        frame.SetPixelFormat(&mut format).ok()?;
    }
    frame.WriteSource(source, std::ptr::null()).ok()?;
    frame.Commit().ok()?;
    encoder.Commit().ok()?;
    let mut size = 0u64;
    stream.Seek(0, STREAM_SEEK_END, Some(&mut size)).ok()?;
    stream.Seek(0, STREAM_SEEK_SET, None).ok()?;
    let mut bytes = vec![0u8; usize::try_from(size).ok()?];
    let mut read = 0u32;
    stream.Read(bytes.as_mut_ptr().cast(), bytes.len() as u32, Some(&mut read)).ok().ok()?;
    bytes.truncate(read as usize);
    (!bytes.is_empty()).then_some(bytes)
}

/// Where a file dialog's pick is on disk.
unsafe fn item_path(item: &IShellItem) -> Option<PathBuf> {
    let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
    let path = name.to_string().ok();
    CoTaskMemFree(Some(name.0 as *const _));
    path.map(PathBuf::from)
}

/// A file dialog's filters, as (name, pattern): files of `kind` and, with `any`, every file.
fn file_types(kind: &FileKind, any: bool) -> Vec<(HSTRING, HSTRING)> {
    let pattern = kind.patterns().join(";");
    let mut types = vec![(HSTRING::from(format!("{} ({pattern})", kind.name)), HSTRING::from(pattern))];
    if any {
        types.push((HSTRING::from(diffcode_ui::core::lang::l("All Files (*.*)", "所有文件 (*.*)")), HSTRING::from("*.*")));
    }
    types
}

/// `types` as the dialog takes them; they point into `types`, which must outlive them.
fn filter_specs(types: &[(HSTRING, HSTRING)]) -> Vec<COMDLG_FILTERSPEC> {
    types.iter().map(|(name, pattern)| COMDLG_FILTERSPEC { pszName: PCWSTR(name.as_ptr()), pszSpec: PCWSTR(pattern.as_ptr()) }).collect()
}

/// Opens a file dialog in Documents until Windows remembers a folder of the user's own for DiffCode. Without it the
/// dialog starts in the working folder, which can be DiffCode's install folder: an export would end up out of sight.
unsafe fn start_in_documents(dialog: &IFileDialog) {
    if let Ok(documents) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_Documents, KF_FLAG_DEFAULT, None) {
        let _ = dialog.SetDefaultFolder(&documents);
    }
}

/// Opens a file dialog in `folder`, or without one where `start_in_documents` does.
unsafe fn start_in(dialog: &IFileDialog, folder: Option<&Path>) {
    match folder.and_then(|f| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(f), None).ok()) {
        Some(item) => {
            let _ = dialog.SetFolder(&item);
        }
        None => start_in_documents(dialog),
    }
}

struct WinPlatform {
    hwnd: HWND,
    backend: Rc<DxBackend>,
    quit: bool,
    clipboard: WinClipboard,
    /// A wake message is on its way: further wakes wait for it.
    wake: Arc<AtomicBool>,
    /// Files to drag out, once the frame that asked has finished.
    pending_drag: Option<Vec<PathBuf>>,
    /// A caption button's command, carried out once the frame that asked has finished.
    pending_command: Option<WindowCommand>,
    /// The notifications of finished commands (#134).
    notes: notify::Notes,
}

impl WinPlatform {
    /// The folder picker, for one or `several` (#227), opening in `folder` when there is one (a WSL distro's share, #112).
    fn pick_folders_from(&mut self, title: &str, folder: Option<&Path>, several: bool) -> Option<Vec<PathBuf>> {
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let options = dialog.GetOptions().ok()?;
            let several = if several { FOS_ALLOWMULTISELECT } else { Default::default() };
            dialog.SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | several).ok()?;
            let _ = dialog.SetTitle(&HSTRING::from(title));
            if let Some(item) = folder.and_then(|f| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(f), None).ok()) {
                let _ = dialog.SetFolder(&item);
            }
            dialog.Show(Some(self.hwnd)).ok()?;
            picked_paths(&dialog)
        }
    }
}

/// What was picked in a dialog that may give several.
unsafe fn picked_paths(dialog: &IFileOpenDialog) -> Option<Vec<PathBuf>> {
    let items = dialog.GetResults().ok()?;
    let count = items.GetCount().ok()?;
    Some((0..count).filter_map(|i| item_path(&items.GetItemAt(i).ok()?)).collect())
}

/// The WSL distros registered for this user (`HKCU\…\Lxss`, one key each with its `DistributionName`), the default
/// one first (#112).
fn wsl_distros() -> Vec<String> {
    const LXSS: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Lxss");
    let text = |key: HKEY, sub: PCWSTR, name: PCWSTR| -> Option<String> {
        let mut size = 0u32;
        unsafe {
            if RegGetValueW(key, sub, name, RRF_RT_REG_SZ, None, None, Some(&mut size)) != ERROR_SUCCESS || size < 2 {
                return None;
            }
            let mut buf = vec![0u16; size as usize / 2];
            if RegGetValueW(key, sub, name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size)) != ERROR_SUCCESS {
                return None;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        }
    };
    let mut root = HKEY::default();
    if unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, LXSS, None, KEY_READ, &mut root) } != ERROR_SUCCESS {
        return Vec::new();
    }
    let default = text(root, PCWSTR::null(), w!("DefaultDistribution"));
    let mut found: Vec<(bool, String)> = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 128];
        let mut len = name.len() as u32;
        let r = unsafe { RegEnumKeyExW(root, index, Some(windows::core::PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) };
        if r != ERROR_SUCCESS {
            break;
        }
        let key = String::from_utf16_lossy(&name[..len as usize]);
        let sub = HSTRING::from(key.as_str());
        if let Some(distro) = text(root, PCWSTR(sub.as_ptr()), w!("DistributionName")) {
            found.push((default.as_deref().is_some_and(|d| d.eq_ignore_ascii_case(&key)), distro));
        }
    }
    unsafe {
        let _ = RegCloseKey(root);
    }
    found.sort_by_key(|(is_default, _)| !is_default);
    found.into_iter().map(|(_, name)| name).collect()
}

/// When the process started, in Windows' own count; None when it has gone or won't say.
fn process_started(pid: u32) -> Option<u64> {
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let [mut started, mut ended, mut kernel, mut user] = [FILETIME::default(); 4];
        let known = GetProcessTimes(process, &mut started, &mut ended, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(process);
        known.then_some(u64::from(started.dwHighDateTime) << 32 | u64::from(started.dwLowDateTime))
    }
}

impl Platform for WinPlatform {
    fn clipboard(&mut self) -> &mut dyn Clipboard {
        &mut self.clipboard
    }

    fn monospace_families(&self) -> (String, Vec<String>) {
        render::monospace_families()
    }

    fn pick_folder(&mut self, title: &str) -> Option<PathBuf> {
        self.pick_folders_from(title, None, false)?.pop()
    }

    fn pick_folders(&mut self, title: &str, folder: Option<&Path>) -> Vec<PathBuf> {
        self.pick_folders_from(title, folder, true).unwrap_or_default()
    }

    fn pick_folder_in(&mut self, title: &str, folder: &Path) -> Option<PathBuf> {
        self.pick_folders_from(title, Some(folder), false)?.pop()
    }

    fn wsl_distros(&mut self) -> Vec<String> {
        wsl_distros()
    }

    fn pick_file(&mut self, title: &str, folder: Option<&Path>, kind: &FileKind) -> Option<PathBuf> {
        let types = file_types(kind, true);
        unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let options = dialog.GetOptions().ok()?;
            dialog.SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST).ok()?;
            let _ = dialog.SetTitle(&HSTRING::from(title));
            let _ = dialog.SetFileTypes(&filter_specs(&types));
            start_in(&dialog, folder);
            dialog.Show(Some(self.hwnd)).ok()?;
            item_path(&dialog.GetResult().ok()?)
        }
    }

    fn pick_files(&mut self, title: &str, folder: Option<&Path>, several: bool) -> Vec<PathBuf> {
        let pick = || unsafe {
            let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let options = dialog.GetOptions().ok()?;
            let several = if several { FOS_ALLOWMULTISELECT } else { Default::default() };
            dialog.SetOptions(options | FOS_FORCEFILESYSTEM | FOS_FILEMUSTEXIST | several).ok()?;
            let _ = dialog.SetTitle(&HSTRING::from(title));
            start_in(&dialog, folder);
            dialog.Show(Some(self.hwnd)).ok()?;
            picked_paths(&dialog)
        };
        pick().unwrap_or_default()
    }

    fn save_file(&mut self, title: &str, name: &str, kind: &FileKind) -> Option<PathBuf> {
        self.save_file_in(title, None, name, kind)
    }

    fn save_file_in(&mut self, title: &str, folder: Option<&Path>, name: &str, kind: &FileKind) -> Option<PathBuf> {
        let types = file_types(kind, false);
        unsafe {
            let dialog: IFileSaveDialog = CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let options = dialog.GetOptions().ok()?;
            // Replacing a file that is there is asked about first.
            dialog.SetOptions(options | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT).ok()?;
            let _ = dialog.SetTitle(&HSTRING::from(title));
            let _ = dialog.SetFileTypes(&filter_specs(&types));
            let _ = dialog.SetDefaultExtension(&HSTRING::from(kind.extension.as_str()));
            let _ = dialog.SetFileName(&HSTRING::from(name));
            start_in_documents(&dialog);
            if let Some(item) = folder.and_then(|f| SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(f), None).ok()) {
                let _ = dialog.SetFolder(&item);
            }
            dialog.Show(Some(self.hwnd)).ok()?;
            item_path(&dialog.GetResult().ok()?)
        }
    }

    fn open_url(&mut self, url: &str) {
        unsafe {
            ShellExecuteW(Some(self.hwnd), w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }

    fn write_pdf(&mut self, path: &Path, document: &mut dyn diffcode_ui::platform::PdfDocument) -> Result<(), String> {
        print::write_pdf(&self.backend, path, document)
    }

    fn open_folder(&mut self, path: &Path) {
        unsafe {
            ShellExecuteW(Some(self.hwnd), w!("open"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL);
        }
    }

    fn reveal(&mut self, path: &Path) {
        let args = HSTRING::from(format!("/select,\"{}\"", path.display()));
        unsafe {
            ShellExecuteW(Some(self.hwnd), w!("open"), w!("explorer.exe"), &args, PCWSTR::null(), SW_SHOWNORMAL);
        }
    }

    fn waker(&self) -> Waker {
        let hwnd = self.hwnd.0 as isize;
        let flag = self.wake.clone();
        Arc::new(move || {
            if !flag.swap(true, Ordering::SeqCst) {
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_WAKE, WPARAM(0), LPARAM(0));
                }
            }
        })
    }

    fn set_title(&mut self, title: &str) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(title));
        }
    }

    fn quit(&mut self) {
        self.quit = true;
    }

    fn foreground_process(&self, shell: u32) -> Option<String> {
        use windows::Win32::System::Diagnostics::ToolHelp::*;
        let mut all: Vec<(u32, u32, String)> = Vec::new();
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
            let mut entry = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    let exe = &entry.szExeFile;
                    let len = exe.iter().position(|&c| c == 0).unwrap_or(exe.len());
                    all.push((entry.th32ProcessID, entry.th32ParentProcessID, String::from_utf16_lossy(&exe[..len])));
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
        diffcode_ui::terminal::foreground_among(&all, shell, &process_started)
    }

    fn drag_files(&mut self, paths: Vec<PathBuf>) {
        self.pending_drag = Some(paths);
    }

    fn caption_buttons(&self) -> bool {
        true
    }

    fn is_maximized(&self) -> bool {
        unsafe { IsZoomed(self.hwnd).as_bool() }
    }

    fn window_command(&mut self, command: WindowCommand) {
        self.pending_command = Some(command);
    }

    fn http_get(&self) -> Option<HttpGet> {
        Some(Arc::new(web_get))
    }

    fn http_bytes(&self) -> Option<HttpBytes> {
        Some(Arc::new(web_picture))
    }

    fn http_post(&self) -> Option<diffcode_ui::ai_api::HttpPost> {
        Some(ai::http_post())
    }

    fn key_store(&self) -> Arc<dyn diffcode_ui::ai_api::KeyStore> {
        ai::key_store()
    }

    fn http_download(&self) -> Option<diffcode_ui::platform::HttpDownload> {
        Some(update::download())
    }

    fn update_installer(&self) -> Option<diffcode_ui::platform::UpdateInstall> {
        update::installer()
    }

    fn thumbnailer(&self) -> Option<Thumbnailer> {
        Some(Arc::new(thumbnail_png))
    }

    fn app_icon(&self, pixels: u32) -> Option<Arc<Vec<u8>>> {
        icon_png(pixels).map(|png| Arc::new(png.to_vec()))
    }

    fn request_attention(&mut self) {
        let info = FLASHWINFO {
            cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
            hwnd: self.hwnd,
            dwFlags: FLASHW_TRAY | FLASHW_TIMERNOFG,
            uCount: 0,
            dwTimeout: 0,
        };
        unsafe {
            let _ = FlashWindowEx(&info);
        }
    }

    fn notify(&mut self, note: &diffcode_ui::platform::Note) {
        self.notes.show(note, unsafe { GetDpiForWindow(self.hwnd) }.max(96));
    }

    fn clear_notes(&mut self) {
        self.notes.clear();
    }

    fn memory_mb(&self) -> f64 {
        unsafe {
            // The private working set, as Task Manager's Memory column shows it, where Windows reports it (newer
            // builds); the whole working set elsewhere.
            let mut c = PROCESS_MEMORY_COUNTERS_EX2 { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32, ..Default::default() };
            if !K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c as *mut _ as *mut PROCESS_MEMORY_COUNTERS, c.cb).as_bool() {
                return 0.0;
            }
            let bytes = if c.PrivateWorkingSetSize > 0 { c.PrivateWorkingSetSize } else { c.WorkingSetSize };
            bytes as f64 / (1024.0 * 1024.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::process_started;
    use diffcode_ui::app::update::{parse_release, LATEST};
    use diffcode_ui::paint::{Backend, Font};

    /// A PNG of one colour, `side` pixels square, through WIC.
    fn solid_png(side: u32) -> Vec<u8> {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
            let wic: super::IWICImagingFactory = super::CoCreateInstance(&super::CLSID_WICImagingFactory, None, super::CLSCTX_INPROC_SERVER).unwrap();
            let pixels: Vec<u8> = (0..side * side).flat_map(|_| [40u8, 80, 200, 255]).collect();
            let bitmap = wic.CreateBitmapFromMemory(side, side, &super::GUID_WICPixelFormat32bppBGRA, side * 4, &pixels).unwrap();
            use windows::core::Interface;
            super::png_of_source(&wic, &bitmap.cast().unwrap(), None).unwrap()
        }
    }

    fn png_side(png: &[u8]) -> (u32, u32) {
        (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap()))
    }

    /// What Explorer would paste. For CI: `cargo test -p diffcode -- --ignored clipboard`.
    #[test]
    #[ignore = "writes the clipboard"]
    fn files_go_through_the_clipboard() {
        use super::*;
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), WINDOW_STYLE(0), 0, 0, 0, 0, Some(HWND_MESSAGE), None, None, None) }.unwrap();
        let mut board = WinClipboard { hwnd };
        let files = [r"C:\Windows\win.ini", r"C:\资料\一 二.txt"].map(PathBuf::from);
        board.put_files(&files);
        assert_eq!(board.files(), files);
    }

    /// Dragging files out offers them to any application as `CF_HDROP`, from any folder. Without the desktop's ID
    /// list as the parent folder the object has no formats, so Explorer and other applications refuse the drop.
    #[test]
    fn dragged_files_are_offered_as_files() {
        use super::*;
        let files = [r"C:\Windows\win.ini", r"C:\Windows\System32\drivers\etc\hosts"].map(PathBuf::from);
        unsafe {
            let _ = OleInitialize(None);
            let mut pidls: Vec<*mut ITEMIDLIST> = Vec::new();
            for path in &files {
                let mut pidl = std::ptr::null_mut();
                assert!(SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut pidl, 0, None).is_ok());
                pidls.push(pidl);
            }
            let data = drag_data_object(&pidls).expect("a data object for the files");
            assert_eq!(data.QueryGetData(&hdrop_format()), S_OK, "a drop target must see the files");
            let mut medium = data.GetData(&hdrop_format()).expect("CF_HDROP");
            let offered = files_of(HDROP(medium.u.hGlobal.0));
            ReleaseStgMedium(&mut medium);
            for pidl in pidls {
                ILFree(Some(pidl));
            }
            assert_eq!(offered, files);
        }
    }

    #[test]
    fn a_process_starts_after_its_parent() {
        let me = std::process::id();
        let mut child = std::process::Command::new("cmd.exe").args(["/c", "ping -n 3 127.0.0.1 >nul"]).spawn().unwrap();
        let (mine, its) = (process_started(me).unwrap(), process_started(child.id()).unwrap());
        let _ = child.kill();
        child.wait().unwrap();
        assert!(its > mine, "{its} {mine}");
        assert_eq!(process_started(u32::MAX - 1), None);
    }

    #[test]
    fn project_icons_are_kept_small() {
        // A big PNG comes back 96 pixels square; a small one as it is.
        let big = super::thumbnail_png(&solid_png(512), 96).expect("a PNG is read");
        assert_eq!(png_side(&big), (96, 96));
        assert_eq!(png_side(&super::thumbnail_png(&solid_png(48), 96).unwrap()), (48, 48));
        // An .ico of bitmaps or PNGs: its largest image.
        let (small, large) = (solid_png(16), solid_png(128));
        let mut ico = vec![0, 0, 1, 0, 2, 0];
        for (side, len, offset) in [(16u8, small.len(), 38), (128u8, large.len(), 38 + small.len())] {
            ico.extend([side, side, 0, 0, 1, 0, 32, 0]);
            ico.extend((len as u32).to_le_bytes());
            ico.extend((offset as u32).to_le_bytes());
        }
        ico.extend(&small);
        ico.extend(&large);
        assert_eq!(png_side(&super::thumbnail_png(&ico, 96).expect("an .ico is read")), (96, 96));
        // An SVG, drawn by Direct2D, fills the square in its colour.
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect width="10" height="10" fill="#d03020"/></svg>"##;
        let drawn = super::thumbnail_png(svg, 96).expect("an SVG is drawn");
        assert_eq!(png_side(&drawn), (96, 96));
        assert!(super::thumbnail_png(b"not a picture", 96).is_none());
    }

    #[test]
    fn lists_the_installed_monospace_fonts() {
        let (default, list) = super::render::monospace_families();
        assert!(["Cascadia Mono", "Consolas", "Courier New"].contains(&default.as_str()), "default {default}");
        assert!(list.iter().any(|f| f == "Consolas") && list.iter().any(|f| f == "Courier New"), "{list:?}");
        assert!(!list.iter().any(|f| f == "Segoe UI" || f == "Arial" || f == "Wingdings"), "{list:?}");
        eprintln!("default {default}; {} monospace families: {list:?}", list.len());
    }

    #[test]
    fn draws_in_the_faces_picked_in_settings() {
        let backend = super::render::DxBackend::new().expect("DirectWrite");
        let (code, terminal) = (Font::mono(12.0), Font::terminal(12.0));
        let default = backend.metrics(code);
        assert_eq!(backend.metrics(terminal), default);
        assert!(backend.set_families(Some("Courier New"), None));
        assert!(!backend.set_families(Some("Courier New"), None), "the same pick again changes nothing");
        let courier = backend.metrics(code);
        assert_ne!(courier, default);
        assert_eq!(backend.metrics(terminal), default, "the terminal keeps its own face");
        assert!(backend.set_families(Some("Courier New"), Some("Courier New")));
        assert_eq!(backend.metrics(terminal), courier);
        // A family that is not installed draws in the default face.
        assert!(backend.set_families(Some("No Such Font 4F2A"), None));
        assert_eq!(backend.metrics(code), default);
        assert_eq!(backend.metrics(terminal), default);
    }

    /// The real request the update check makes, through WinINet and whatever proxy Windows is set to use. It needs
    /// the network, so it runs only when asked: `cargo test -p diffcode -- --ignored`.
    #[test]
    #[ignore]
    fn asks_github_for_the_latest_release() {
        let reply = super::web_get(LATEST).expect("the request fails");
        assert!(reply.contains("\"tag_name\""), "unexpected reply: {}", &reply[..reply.len().min(300)]);
        parse_release(&reply).expect("the reply does not parse");
        eprintln!("latest release: {:?}", parse_release(&reply));
    }
}
