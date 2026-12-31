//! The Linux shell: one GTK window, Cairo drawing, and the services the interface asks of the system.
//!
//! GTK owns the window, the input methods, the clipboard, the folder picker and the event loop; the interface draws
//! every frame itself. Input waits in a queue and one event is handled per frame, as the Win32 shell handles one
//! message, so a burst of keys is never folded into a single frame. Signals only touch that queue — never the shell —
//! so an input method answering synchronously cannot borrow the frame state a second time.

pub mod instance;
mod notify;
mod paint;
mod web;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use diffcode_ui::app::terminal_request::TerminalRequest;
use diffcode_ui::geom::{Point, Size};
use diffcode_ui::input::{Event, Key, Modifiers, MouseButton};
use diffcode_ui::paint::CursorIcon;
use diffcode_ui::platform::{FileKind, HttpBytes, HttpGet, Note, OpeningSize, Platform, Program, Thumbnailer, Waker, WindowCommand, WindowPlace};
use diffcode_ui::text_field::Clipboard;
use diffcode_ui::ui::{Id, Ui, UiState};

use gtk::gdk;
use gtk::glib;
use gtk::glib::translate::ToGlibPtr;
use gtk::prelude::*;
use paint::{LinuxBackend, LinuxPainter};

/// Where settings and the window placement live: `$XDG_CONFIG_HOME/DiffCode`, else `~/.config/DiffCode`.
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("DiffCode")
}

/// Whether the desktop's language is Chinese.
pub fn system_chinese() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|v| !v.is_empty()))
        .is_some_and(|lang| lang.to_ascii_lowercase().starts_with("zh"))
}

/// Whether the desktop asks for a dark interface.
fn system_dark() -> bool {
    if let Some(settings) = gtk::Settings::default() {
        if settings.is_gtk_application_prefer_dark_theme() {
            return true;
        }
        if let Some(name) = settings.gtk_theme_name() {
            if name.to_ascii_lowercase().contains("dark") {
                return true;
            }
        }
    }
    std::env::var("GTK_THEME").is_ok_and(|theme| theme.to_ascii_lowercase().contains("dark"))
}

/// Runs `program` in a window until it closes. `instance`: the window's lock, through which later launches for it
/// bring it forward (and hand the main window folders). `in_background`: what the user is at keeps the keyboard, as far as
/// the desktop lets a window say so.
pub fn run(program: Box<dyn Program>, instance: Option<instance::Instance>, in_background: bool) {
    if gtk::init().is_err() {
        eprintln!("DiffCode needs a display (X11 or Wayland).");
        std::process::exit(1);
    }
    let backend = Rc::new(LinuxBackend::new());
    let area = gtk::DrawingArea::new();
    area.set_can_focus(true);
    area.add_events(
        gdk::EventMask::BUTTON_PRESS_MASK
            | gdk::EventMask::BUTTON_RELEASE_MASK
            | gdk::EventMask::POINTER_MOTION_MASK
            | gdk::EventMask::SCROLL_MASK
            | gdk::EventMask::SMOOTH_SCROLL_MASK
            | gdk::EventMask::KEY_PRESS_MASK
            | gdk::EventMask::ENTER_NOTIFY_MASK
            | gdk::EventMask::LEAVE_NOTIFY_MASK
            | gdk::EventMask::FOCUS_CHANGE_MASK,
    );
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title("DiffCode");
    window.add(&area);
    if let Some(icon) = decode_icon(paint::APP_ICON_PNG) {
        window.set_icon(Some(&icon));
    }
    let (least_width, least_height) = program.least_size();
    let geometry = gdk::Geometry::new(least_width, least_height, 0, 0, 0, 0, 0, 0, 0.0, 0.0, gdk::Gravity::NorthWest);
    window.set_geometry_hints(Some(&area), Some(&geometry), gdk::WindowHints::MIN_SIZE);

    let waker = start_waker(&area);
    let mono = paint::monospace_families();
    let clicked: Rc<RefCell<Vec<Note>>> = Rc::default();
    let notes = {
        let (window, area, clicked) = (window.clone(), area.clone(), clicked.clone());
        notify::Notes::new(move |note, token| {
            clicked.borrow_mut().push(note);
            area.queue_draw();
            bring_forward(&window, token.as_deref());
        })
    };
    let platform = LinuxPlatform {
        window: window.clone(),
        backend: backend.clone(),
        quit: false,
        command: None,
        waker,
        mono,
        clipboard: LinuxClipboard,
        notes,
    };
    let queue = EventQueue::default();
    let handed: Rc<RefCell<Vec<PathBuf>>> = Rc::default();
    let terminals: Rc<RefCell<Vec<TerminalRequest>>> = Rc::default();
    let dark = Rc::new(Cell::new(system_dark()));
    let ime_enabled = Rc::new(Cell::new(false));
    let im_context = gtk::IMMulticontext::new();
    let held: Rc<Cell<Modifiers>> = Rc::default();
    let shell = Rc::new(RefCell::new(Shell {
        window: window.clone(),
        area: area.clone(),
        program,
        st: UiState::default(),
        backend,
        platform,
        events: VecDeque::new(),
        incoming: queue.clone(),
        handed: handed.clone(),
        terminals: terminals.clone(),
        serving: false,
        clicked,
        background: None,
        dark: dark.clone(),
        closing: false,
        generation: Rc::new(Cell::new(0)),
        focus: None,
        ime_enabled: ime_enabled.clone(),
        im_context: im_context.clone(),
        cursors: HashMap::new(),
        held: held.clone(),
    }));

    let (placement, size) = {
        let program = &shell.borrow().program;
        (program.window_placement(), program.window_size())
    };
    if let Some(p) = placement {
        window.move_(p.x, p.y);
        window.resize(p.width.max(720), p.height.max(480));
        if p.maximized {
            window.maximize();
        }
    } else {
        // GTK sizes windows in its own units, without the frame the system may put around them.
        let (OpeningSize::Content(width, height) | OpeningSize::Whole(width, height)) = size;
        let (most_wide, most_high) = room_for_a_window();
        let (width, height) = (width.min(most_wide).max(least_width), height.min(most_high).max(least_height));
        window.set_default_size(width, height);
        shell.borrow_mut().program.window_opened((width, height));
    }

    connect_input(&area, &window, &im_context, &queue, &ime_enabled, &held, &shell);
    connect_background(&area, &shell);
    connect_draw(&area, &shell);
    setup_drop(&area, &queue);
    setup_ime(&im_context, &queue, &area);
    connect_look(&area, &dark);

    window.set_focus_on_map(!in_background);
    window.show_all();
    area.grab_focus();
    if let Some(gdk_window) = area.window() {
        im_context.set_client_window(Some(&gdk_window));
    }
    area.queue_draw();
    if let Some(instance) = &instance {
        let (window, area, shell) = (window.clone(), area.clone(), shell.clone());
        instance.listen(move |message| {
            if let Some(request) = message.terminal {
                let in_background = request.background;
                terminals.borrow_mut().push(request);
                serve_terminals(&shell);
                if !in_background {
                    bring_forward(&window, message.startup.as_deref());
                }
                return;
            }
            if !message.paths.is_empty() {
                handed.borrow_mut().extend(message.paths);
                area.queue_draw();
            }
            bring_forward(&window, message.startup.as_deref());
        });
    }
    gtk::main();
    drop(instance);
    // The scratch folder holds deleted-file undo copies for this run; nothing needs them after the loop ends.
    diffcode_core::diff::cleanup();
}

/// Events from GTK signals wait here until a frame takes one.
#[derive(Clone, Default)]
struct EventQueue(Rc<RefCell<VecDeque<Event>>>);

impl EventQueue {
    fn push(&self, event: Event, area: &gtk::DrawingArea) {
        {
            let mut queue = self.0.borrow_mut();
            // A drag or a moving mouse only needs its latest position; keeping every one would lag a frame behind.
            if matches!(event, Event::MouseMove(_)) {
                if let Some(at) = queue.iter().position(|e| matches!(e, Event::MouseMove(_))) {
                    queue.remove(at);
                }
            }
            queue.push_back(event);
        }
        area.queue_draw();
    }

    fn drain_into(&self, into: &mut VecDeque<Event>) {
        let mut queue = self.0.borrow_mut();
        for event in queue.drain(..) {
            if matches!(event, Event::MouseMove(_)) {
                if let Some(Event::MouseMove(_)) = into.back() {
                    into.pop_back();
                }
            }
            into.push_back(event);
        }
    }
}

/// Wakes the main thread from a worker (a terminal, a Git job, a watcher) and queues one frame.
fn start_waker(area: &gtk::DrawingArea) -> Waker {
    let (tx, rx) = async_channel::bounded::<()>(1);
    let pending = Arc::new(AtomicBool::new(false));
    let flag = pending.clone();
    let waker = Arc::new(move || {
        if !flag.swap(true, Ordering::SeqCst) {
            let _ = tx.try_send(());
        }
    });
    let area = area.clone();
    glib::spawn_future_local(async move {
        while rx.recv().await.is_ok() {
            pending.store(false, Ordering::SeqCst);
            area.queue_draw();
        }
    });
    waker
}

fn connect_draw(area: &gtk::DrawingArea, shell: &Rc<RefCell<Shell>>) {
    let weak = Rc::downgrade(shell);
    area.connect_draw(move |area, cr| {
        let Some(shell) = weak.upgrade() else {
            return glib::Propagation::Proceed;
        };
        // A modal dialog (the folder picker) runs a nested loop; its draw requests leave the frame alone.
        let Ok(mut shell) = shell.try_borrow_mut() else {
            return glib::Propagation::Proceed;
        };
        shell.draw(area, cr);
        glib::Propagation::Proceed
    });
}

fn connect_input(
    area: &gtk::DrawingArea,
    window: &gtk::Window,
    im_context: &gtk::IMMulticontext,
    queue: &EventQueue,
    ime_enabled: &Rc<Cell<bool>>,
    held: &Rc<Cell<Modifiers>>,
    shell: &Rc<RefCell<Shell>>,
) {
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_button_press_event(move |_, event| {
            target.grab_focus();
            let (x, y) = event.position();
            let at = Point::new(x as f32, y as f32);
            let button = match event.button() {
                1 => MouseButton::Left,
                3 => MouseButton::Right,
                2 => MouseButton::Middle,
                8 => MouseButton::Back,
                9 => MouseButton::Forward,
                _ => return glib::Propagation::Proceed,
            };
            // GTK tags the press events of a double or triple click itself; counting here as well
            // would make every double click a triple one.
            let count = match event.event_type() {
                gdk::EventType::ButtonPress => 1,
                gdk::EventType::DoubleButtonPress => 2,
                gdk::EventType::TripleButtonPress => 3,
                _ => return glib::Propagation::Proceed,
            };
            queue.push(
                Event::MouseDown {
                    pos: at,
                    button,
                    clicks: count,
                    mods: modifiers(event.state()),
                },
                &target,
            );
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_button_release_event(move |_, event| {
            let (x, y) = event.position();
            let button = match event.button() {
                1 => MouseButton::Left,
                3 => MouseButton::Right,
                2 => MouseButton::Middle,
                8 => MouseButton::Back,
                9 => MouseButton::Forward,
                _ => return glib::Propagation::Proceed,
            };
            queue.push(
                Event::MouseUp {
                    pos: Point::new(x as f32, y as f32),
                    button,
                    mods: modifiers(event.state()),
                },
                &target,
            );
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        let held = held.clone();
        area.connect_motion_notify_event(move |_, event| {
            let (x, y) = event.position();
            held.set(modifiers(event.state()));
            queue.push(Event::MouseMove(Point::new(x as f32, y as f32)), &target);
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_enter_notify_event(move |_, event| {
            let (x, y) = event.position();
            queue.push(Event::MouseMove(Point::new(x as f32, y as f32)), &target);
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_leave_notify_event(move |_, _| {
            queue.push(Event::MouseLeave, &target);
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_scroll_event(move |_, event| {
            wheel(&queue, &target, event);
            glib::Propagation::Stop
        });
    }
    let shift_held = Rc::new(Cell::new(false));
    {
        let queue = queue.clone();
        let target = area.clone();
        let im_context = im_context.clone();
        let ime_enabled = ime_enabled.clone();
        let shift_held = shift_held.clone();
        let held = held.clone();
        area.connect_key_press_event(move |area, event| {
            if is_ctrl(event.keyval()) {
                held.set(Modifiers { ctrl: true, ..modifiers(event.state()) });
                area.queue_draw();
            }
            if ime_enabled.get() && im_context.filter_keypress(event) {
                return glib::Propagation::Stop;
            }
            // Auto-repeat produces a press per repeat; only the first one is a new press.
            let repeat = is_shift(event.keyval()) && shift_held.replace(true);
            key_pressed(&queue, &target, event, repeat);
            glib::Propagation::Stop
        });
    }
    {
        let shift_held = shift_held.clone();
        let held = held.clone();
        area.connect_key_release_event(move |area, event| {
            if is_shift(event.keyval()) {
                shift_held.set(false);
            }
            // GDK gives the state before the release: Ctrl let go is Ctrl no longer held.
            if is_ctrl(event.keyval()) {
                held.set(Modifiers { ctrl: false, ..modifiers(event.state()) });
                area.queue_draw();
            }
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        let im_context = im_context.clone();
        let window = window.clone();
        area.connect_focus_in_event(move |_, _| {
            window.set_urgency_hint(false);
            im_context.focus_in();
            queue.push(Event::FocusChanged(true), &target);
            glib::Propagation::Proceed
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        let im_context = im_context.clone();
        area.connect_focus_out_event(move |_, _| {
            im_context.focus_out();
            queue.push(Event::FocusChanged(false), &target);
            glib::Propagation::Proceed
        });
    }
    {
        let weak = Rc::downgrade(shell);
        window.connect_delete_event(move |_, _| {
            if let Some(shell) = weak.upgrade() {
                let Ok(mut shell) = shell.try_borrow_mut() else {
                    return glib::Propagation::Stop;
                };
                if shell.close() {
                    gtk::main_quit();
                }
            }
            glib::Propagation::Stop
        });
    }
}

/// A window that is minimised or on another workspace draws no frames, so what goes on without them (#134) has a timer
/// of its own, from when the window lost the keyboard until the program has nothing left to wait for.
fn connect_background(area: &gtk::DrawingArea, shell: &Rc<RefCell<Shell>>) {
    let weak = Rc::downgrade(shell);
    area.connect_focus_out_event(move |_, _| {
        let Some(shell) = weak.upgrade() else { return glib::Propagation::Proceed };
        // Borrowed: a dialog of DiffCode's own took the keyboard, in the middle of a frame.
        let Ok(mut shell) = shell.try_borrow_mut() else { return glib::Propagation::Proceed };
        shell.stop_background();
        let weak = weak.clone();
        shell.background = Some(glib::timeout_add_local(BACKGROUND, move || {
            let Some(shell) = weak.upgrade() else { return glib::ControlFlow::Break };
            let Ok(mut shell) = shell.try_borrow_mut() else { return glib::ControlFlow::Continue };
            let shell = &mut *shell;
            if shell.program.background(&mut shell.platform) {
                return glib::ControlFlow::Continue;
            }
            shell.background = None;
            glib::ControlFlow::Break
        }));
        glib::Propagation::Proceed
    });
    let weak = Rc::downgrade(shell);
    area.connect_focus_in_event(move |_, _| {
        if let Some(shell) = weak.upgrade() {
            if let Ok(mut shell) = shell.try_borrow_mut() {
                shell.stop_background();
                shell.platform.notes.clear();
            }
        }
        glib::Propagation::Proceed
    });
}

/// A terminal asked for by another program (#226) opens and runs also where the window draws no frames: seen to by a timer
/// until there is nothing left to do for it.
fn serve_terminals(shell: &Rc<RefCell<Shell>>) {
    match shell.try_borrow_mut() {
        Ok(shell) if shell.serving => return,
        Ok(mut shell) => shell.serving = true,
        // In the middle of a frame: another timer, should there be one, does no harm.
        Err(_) => {}
    }
    let weak = Rc::downgrade(shell);
    glib::timeout_add_local(SERVING, move || {
        let Some(shell) = weak.upgrade() else { return glib::ControlFlow::Break };
        let Ok(mut shell) = shell.try_borrow_mut() else { return glib::ControlFlow::Continue };
        shell.take_terminals();
        if shell.program.serve_terminals() {
            return glib::ControlFlow::Continue;
        }
        shell.serving = false;
        shell.area.queue_draw();
        glib::ControlFlow::Break
    });
}

/// How often that is.
const SERVING: std::time::Duration = std::time::Duration::from_millis(200);

/// How often the program is asked while the window is in the background.
const BACKGROUND: std::time::Duration = std::time::Duration::from_millis(1500);

fn setup_ime(im_context: &gtk::IMMulticontext, queue: &EventQueue, area: &gtk::DrawingArea) {
    {
        let queue = queue.clone();
        let target = area.clone();
        im_context.connect_commit(move |_, text| {
            queue.push(Event::Text(text.to_string()), &target);
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        im_context.connect_preedit_changed(move |context| {
            let (text, _, cursor) = context.preedit_string();
            let text = text.to_string();
            let event = if text.is_empty() {
                Event::Preedit { text, caret: None }
            } else {
                Event::Preedit {
                    text,
                    caret: Some(cursor.max(0) as usize),
                }
            };
            queue.push(event, &target);
        });
    }
}

fn setup_drop(area: &gtk::DrawingArea, queue: &EventQueue) {
    area.drag_dest_set(
        gtk::DestDefaults::MOTION | gtk::DestDefaults::HIGHLIGHT,
        &[gtk::TargetEntry::new("text/uri-list", gtk::TargetFlags::OTHER_APP, 0)],
        gdk::DragAction::COPY,
    );
    area.connect_drag_drop(move |area, context, _, _, time| {
        area.drag_get_data(context, &gdk::Atom::intern("text/uri-list"), time);
        true
    });
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_drag_motion(move |_, context, x, y, time| {
            context.drag_status(gdk::DragAction::COPY, time);
            queue.push(Event::FilesHover(Some(Point::new(x as f32, y as f32))), &target);
            true
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_drag_leave(move |_, _, _| {
            queue.push(Event::FilesHover(None), &target);
        });
    }
    {
        let queue = queue.clone();
        let target = area.clone();
        area.connect_drag_data_received(move |_, context, _, _, data, _, time| {
            let paths: Vec<PathBuf> = data
                .uris()
                .iter()
                .filter_map(|uri| gtk::gio::File::for_uri(uri).path())
                .collect();
            context.drag_finish(!paths.is_empty(), false, time);
            if !paths.is_empty() {
                queue.push(Event::Files(paths), &target);
            }
            queue.push(Event::FilesHover(None), &target);
        });
    }
}

/// The desktop's dark/light choice can change while DiffCode runs.
fn connect_look(area: &gtk::DrawingArea, dark: &Rc<Cell<bool>>) {
    let Some(settings) = gtk::Settings::default() else {
        return;
    };
    let area = area.clone();
    let dark = dark.clone();
    settings.connect_notify_local(None, move |_, _| {
        let now = system_dark();
        if dark.get() != now {
            dark.set(now);
            area.queue_draw();
        }
    });
}

/// A picture file's bytes (PNG, ICO, JPEG, SVG with its loader…) as a PNG at most `pixels` on a side: a project's
/// icon. Runs on a worker thread; gdk-pixbuf's loaders allow it.
fn thumbnail_png(bytes: &[u8], pixels: u32) -> Option<Vec<u8>> {
    let stream = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
    let pixbuf = gtk::gdk_pixbuf::Pixbuf::from_stream(&stream, None::<&gtk::gio::Cancellable>).ok()?;
    let (w, h) = (pixbuf.width().max(1), pixbuf.height().max(1));
    let scale = (pixels as f64 / w.max(h) as f64).min(1.0);
    let small = if scale < 1.0 {
        let (tw, th) = (((w as f64 * scale).round() as i32).max(1), ((h as f64 * scale).round() as i32).max(1));
        pixbuf.scale_simple(tw, th, gtk::gdk_pixbuf::InterpType::Hyper)?
    } else {
        pixbuf
    };
    small.save_to_bufferv("png", &[]).ok()
}

fn decode_icon(png: &[u8]) -> Option<gtk::gdk_pixbuf::Pixbuf> {
    let stream = gtk::gio::MemoryInputStream::from_bytes(&glib::Bytes::from(png));
    gtk::gdk_pixbuf::Pixbuf::from_stream(&stream, None::<&gtk::gio::Cancellable>).ok()
}

/// Brings the window to the front. `token`: the desktop's leave to do so, had by the program the user comes from.
fn bring_forward(window: &gtk::Window, token: Option<&str>) {
    let display = window.display();
    if token.is_none() && display.type_().name() == "GdkX11Display" {
        // Asked for from a terminal, which has no such leave to pass on: as of now, or the desktop goes by when this
        // window was last used and leaves it behind the others. Looked up, as GTK need not have been built for X11.
        type ServerTime = unsafe extern "C" fn(*mut gdk::ffi::GdkWindow) -> u32;
        let server_time = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"gdk_x11_get_server_time".as_ptr()) };
        if let (Some(of), false) = (window.window(), server_time.is_null()) {
            let now = unsafe { std::mem::transmute::<*mut libc::c_void, ServerTime>(server_time)(of.to_glib_none().0) };
            return window.present_with_time(now);
        }
    }
    if let Some(token) = token {
        // On Wayland `set_startup_id` does nothing in older versions of GTK (Ubuntu 22.04's). The call for it there is
        // looked up, as GTK need not have been built for Wayland.
        type SetToken = unsafe extern "C" fn(*mut gdk::ffi::GdkDisplay, *const std::ffi::c_char);
        let set_token = unsafe { libc::dlsym(libc::RTLD_DEFAULT, c"gdk_wayland_display_set_startup_notification_id".as_ptr()) };
        match std::ffi::CString::new(token) {
            Ok(token) if display.type_().name() == "GdkWaylandDisplay" && !set_token.is_null() => unsafe {
                std::mem::transmute::<*mut libc::c_void, SetToken>(set_token)(display.to_glib_none().0, token.as_ptr());
            },
            _ => window.set_startup_id(token),
        }
    }
    window.present();
}

/// How large a window can be to be on screen as a whole. Some of the height is left over: for its title, which GTK does
/// not count, and for the desktop's bar, which GTK does not know of on Wayland (GNOME's two take 69 points).
fn room_for_a_window() -> (i32, i32) {
    let monitor = gdk::Display::default().and_then(|d| d.primary_monitor().or_else(|| d.monitor(0)));
    monitor.map_or((i32::MAX, i32::MAX), |m| (m.workarea().width(), m.workarea().height() - 80))
}

struct Shell {
    window: gtk::Window,
    area: gtk::DrawingArea,
    program: Box<dyn Program>,
    st: UiState,
    backend: Rc<LinuxBackend>,
    platform: LinuxPlatform,
    /// Input that arrived while a frame was running, and input not handled yet.
    incoming: EventQueue,
    events: VecDeque<Event>,
    /// Folders another launch handed over, for the next frame to add.
    handed: Rc<RefCell<Vec<PathBuf>>>,
    /// Terminals another launch asked for (#226).
    terminals: Rc<RefCell<Vec<TerminalRequest>>>,
    /// A timer sees to those.
    serving: bool,
    /// Notifications that were clicked, for the next frame to show what they are about (#134).
    clicked: Rc<RefCell<Vec<Note>>>,
    /// The timer that stands in for frames in the background.
    background: Option<glib::SourceId>,
    dark: Rc<Cell<bool>>,
    closing: bool,
    /// Bumped every frame, so a timer scheduled by an earlier frame does nothing when it fires.
    generation: Rc<Cell<u64>>,
    focus: Option<Id>,
    ime_enabled: Rc<Cell<bool>>,
    im_context: gtk::IMMulticontext,
    cursors: HashMap<&'static str, gdk::Cursor>,
    /// The modifier keys held, from the last mouse move or key: a link in the terminal shows while Ctrl is (#106).
    held: Rc<Cell<Modifiers>>,
}

impl Shell {
    fn draw(&mut self, area: &gtk::DrawingArea, cr: &gtk::cairo::Context) {
        let size = Size::new(area.allocated_width() as f32, area.allocated_height() as f32);
        if size.w < 1.0 || size.h < 1.0 {
            return;
        }
        self.incoming.drain_into(&mut self.events);
        let handed = std::mem::take(&mut *self.handed.borrow_mut());
        if !handed.is_empty() {
            self.program.open_folders(handed);
        }
        self.take_terminals();
        let clicked = std::mem::take(&mut *self.clicked.borrow_mut());
        for note in &clicked {
            self.program.note_clicked(note);
        }
        let event = self.events.pop_front();
        if let Some(event) = &event {
            self.st.observe(event);
        }
        self.st.held = self.held.get();
        let theme = self.program.theme(self.dark.get());
        let clicked = matches!(event, Some(Event::MouseUp { .. }));
        {
            let mut painter = LinuxPainter::new(cr, &self.backend);
            let mut ui = Ui::begin(&mut self.st, &mut painter, self.backend.as_ref(), &theme, event, size);
            self.program.frame(&mut ui, &mut self.platform);
            ui.finish();
        }
        self.set_cursor();
        self.sync_ime();
        if self.st.repaint_now || clicked || !self.events.is_empty() {
            area.queue_draw();
        }
        if let Some(delay) = self.st.repaint_after {
            let area = area.clone();
            let generation = self.generation.clone();
            let frame = self.st.frame();
            generation.set(frame);
            glib::timeout_add_local_once(delay, move || {
                if generation.get() == frame {
                    area.queue_draw();
                }
            });
        }
        if self.platform.quit {
            self.platform.quit = false;
            let window = self.window.clone();
            glib::idle_add_local_once(move || window.close());
        }
        if let Some(command) = self.platform.command.take() {
            match command {
                WindowCommand::Minimize => self.window.iconify(),
                WindowCommand::ToggleMaximize if self.window.is_maximized() => self.window.unmaximize(),
                WindowCommand::ToggleMaximize => self.window.maximize(),
                WindowCommand::Close => {
                    if self.close() {
                        gtk::main_quit();
                    }
                }
            }
        }
    }

    /// Hands the program the terminals asked for.
    fn take_terminals(&mut self) {
        let asked = std::mem::take(&mut *self.terminals.borrow_mut());
        for request in asked {
            self.program.open_terminal(request);
        }
    }

    fn stop_background(&mut self) {
        if let Some(timer) = self.background.take() {
            timer.remove();
        }
    }

    /// The window is closing: `true` when the program agrees.
    fn close(&mut self) -> bool {
        if self.closing {
            return true;
        }
        if !self.program.close_requested(&mut self.platform) {
            return false;
        }
        let (x, y) = self.window.position();
        let (w, h) = self.window.size();
        // GTK sizes windows in its own units, which follow each monitor's scale: no DPI to keep.
        let maximized = self.window.is_maximized();
        self.program.save_window_placement(WindowPlace { x, y, width: w, height: h, maximized, dpi: 0 });
        self.platform.notes.clear();
        self.closing = true;
        true
    }

    fn set_cursor(&mut self) {
        let Some(gdk_window) = self.area.window() else { return };
        let Some(display) = gdk::Display::default() else { return };
        let name = match self.st.cursor {
            CursorIcon::Arrow => "default",
            CursorIcon::Hand => "pointer",
            CursorIcon::Text => "text",
            CursorIcon::ResizeHorizontal => "ew-resize",
            CursorIcon::ResizeVertical => "ns-resize",
            CursorIcon::Busy => "wait",
        };
        if !self.cursors.contains_key(name) {
            let made = gdk::Cursor::from_name(&display, name)
                .or_else(|| gdk::Cursor::for_display(&display, gdk::CursorType::LeftPtr));
            let Some(made) = made else { return };
            self.cursors.insert(name, made);
        }
        if let Some(cursor) = self.cursors.get(name) {
            gdk_window.set_cursor(Some(cursor));
        }
    }

    fn sync_ime(&mut self) {
        let wants = self.st.ime_area.is_some();
        if wants != self.ime_enabled.replace(wants) {
            if wants {
                self.im_context.focus_in();
            } else {
                self.im_context.focus_out();
                self.im_context.reset();
            }
        }
        if self.st.focus != self.focus {
            self.focus = self.st.focus;
            // Not when the composition goes on in the field that took the keyboard (#132).
            if !self.st.ime_hand_over {
                self.im_context.reset();
            }
        }
        if let Some(area) = self.st.ime_area {
            let rect = gdk::Rectangle::new(area.x.round() as i32, area.bottom().round() as i32, 1, 1);
            self.im_context.set_cursor_location(&rect);
        }
        if self.st.ime_reset {
            self.im_context.reset();
        }
    }
}

fn modifiers(state: gdk::ModifierType) -> Modifiers {
    Modifiers {
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        alt: state.contains(gdk::ModifierType::MOD1_MASK),
    }
}

fn wheel(queue: &EventQueue, area: &gtk::DrawingArea, event: &gdk::EventScroll) {
    let (x, y) = event.position();
    let (dx, dy) = event.delta();
    let mods = modifiers(event.state());
    let delta = scroll_delta(event.direction(), dx, dy, mods.shift);
    // The end of a touchpad scroll comes as an event that moves nothing.
    if delta == Point::new(0.0, 0.0) {
        return;
    }
    queue.push(
        Event::Wheel {
            pos: Point::new(x as f32, y as f32),
            delta,
            mods,
        },
        area,
    );
}

const FKEYS: [gdk::keys::Key; 12] = [
    gdk::keys::constants::F1,
    gdk::keys::constants::F2,
    gdk::keys::constants::F3,
    gdk::keys::constants::F4,
    gdk::keys::constants::F5,
    gdk::keys::constants::F6,
    gdk::keys::constants::F7,
    gdk::keys::constants::F8,
    gdk::keys::constants::F9,
    gdk::keys::constants::F10,
    gdk::keys::constants::F11,
    gdk::keys::constants::F12,
];

fn is_shift(keyval: gdk::keys::Key) -> bool {
    matches!(keyval, gdk::keys::constants::Shift_L | gdk::keys::constants::Shift_R)
}

fn is_ctrl(keyval: gdk::keys::Key) -> bool {
    matches!(keyval, gdk::keys::constants::Control_L | gdk::keys::constants::Control_R)
}

fn key_pressed(queue: &EventQueue, area: &gtk::DrawingArea, event: &gdk::EventKey, repeat: bool) {
    let mut mods = modifiers(event.state());
    // GDK reports the state before the key press, so Shift does not include itself yet.
    if is_shift(event.keyval()) {
        mods.shift = true;
    }
    if let Some(key) = key_of(event.keyval()) {
        queue.push(Event::Key { key, mods, repeat }, area);
    }
    if mods.ctrl || mods.alt {
        return;
    }
    if let Some(text) = typed(event.keyval()) {
        queue.push(Event::Text(text.to_string()), area);
    }
}

fn key_of(keyval: gdk::keys::Key) -> Option<Key> {
    use gdk::keys::constants as gk;
    if let Some(index) = FKEYS.iter().position(|candidate| *candidate == keyval) {
        return Some(Key::F(index as u8 + 1));
    }
    Some(match keyval {
        gk::Return | gk::KP_Enter | gk::ISO_Enter => Key::Enter,
        gk::Escape => Key::Escape,
        gk::Tab | gk::ISO_Left_Tab => Key::Tab,
        gk::BackSpace => Key::Backspace,
        gk::Delete | gk::KP_Delete => Key::Delete,
        gk::Insert | gk::KP_Insert => Key::Insert,
        gk::Left | gk::KP_Left => Key::Left,
        gk::Right | gk::KP_Right => Key::Right,
        gk::Up | gk::KP_Up => Key::Up,
        gk::Down | gk::KP_Down => Key::Down,
        gk::Home | gk::KP_Home => Key::Home,
        gk::End | gk::KP_End => Key::End,
        gk::Page_Up | gk::KP_Page_Up => Key::PageUp,
        gk::Page_Down | gk::KP_Page_Down => Key::PageDown,
        gk::Shift_L | gk::Shift_R => Key::Shift,
        gk::space => Key::Space,
        _ => {
            let letter = keyval.to_unicode()?;
            if letter.is_ascii_alphabetic() {
                Key::Char(letter.to_ascii_lowercase())
            } else if !letter.is_control() {
                Key::Char(letter)
            } else {
                return None;
            }
        }
    })
}

/// The characters a key press types, as opposed to the commands it may mean.
fn typed(keyval: gdk::keys::Key) -> Option<char> {
    let c = keyval.to_unicode()?;
    (!c.is_control()).then_some(c)
}

struct LinuxClipboard;

impl Clipboard for LinuxClipboard {
    fn get(&mut self) -> Option<String> {
        let display = gdk::Display::default()?;
        let board = gtk::Clipboard::default(&display)?;
        board.wait_for_text().map(|text| text.replace("\r\n", "\n"))
    }

    fn set(&mut self, text: &str) {
        let Some(display) = gdk::Display::default() else { return };
        let Some(board) = gtk::Clipboard::default(&display) else {
            return;
        };
        board.set_text(text);
        board.store();
    }

    fn image(&mut self) -> Option<Vec<u8>> {
        let display = gdk::Display::default()?;
        let board = gtk::Clipboard::default(&display)?;
        if !board.wait_is_image_available() {
            return None;
        }
        board.wait_for_image()?.save_to_bufferv("png", &[]).ok()
    }

    fn put_files(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let Some(board) = gdk::Display::default().and_then(|display| gtk::Clipboard::default(&display)) else {
            return;
        };
        // As a file manager's Copy: the files as URIs, once more in the form that GNOME's and Xfce's file managers paste
        // from, and their paths for a text field.
        let uris: Vec<String> = paths.iter().map(|path| gtk::gio::File::for_path(path).uri().to_string()).collect();
        let text = paths.iter().map(|path| path.display().to_string()).collect::<Vec<_>>().join("\n");
        let kinds = [("text/uri-list", URIS), ("x-special/gnome-copied-files", COPIED), ("UTF8_STRING", TEXT), ("text/plain", TEXT)];
        const URIS: u32 = 0;
        const COPIED: u32 = 1;
        const TEXT: u32 = 2;
        let targets = kinds.map(|(name, kind)| gtk::TargetEntry::new(name, gtk::TargetFlags::empty(), kind));
        board.set_with_data(&targets, move |_, selection, kind| match kind {
            URIS => {
                selection.set_uris(&uris.iter().map(String::as_str).collect::<Vec<_>>());
            }
            COPIED => selection.set(&selection.target(), 8, format!("copy\n{}", uris.join("\n")).as_bytes()),
            _ => {
                selection.set_text(&text);
            }
        });
    }

    fn files(&mut self) -> Vec<PathBuf> {
        let Some(board) = gdk::Display::default().and_then(|display| gtk::Clipboard::default(&display)) else {
            return Vec::new();
        };
        if !board.wait_is_uris_available() {
            return Vec::new();
        }
        board.wait_for_uris().iter().filter_map(|uri| gtk::gio::File::for_uri(uri).path()).collect()
    }
}

struct LinuxPlatform {
    window: gtk::Window,
    backend: Rc<LinuxBackend>,
    quit: bool,
    command: Option<WindowCommand>,
    waker: Waker,
    mono: (String, Vec<String>),
    clipboard: LinuxClipboard,
    /// The notifications of finished commands (#134).
    notes: notify::Notes,
}

impl LinuxPlatform {
    /// A modal file dialog over the window, with Cancel and `accept`.
    fn file_dialog(&self, title: &str, action: gtk::FileChooserAction, accept: &str) -> gtk::FileChooserDialog {
        let dialog = gtk::FileChooserDialog::builder()
            .title(title)
            .transient_for(&self.window)
            .modal(true)
            .destroy_with_parent(true)
            .action(action)
            .build();
        dialog.add_button(&diffcode_core::lang::l("Cancel", "取消"), gtk::ResponseType::Cancel);
        dialog.add_button(accept, gtk::ResponseType::Accept);
        dialog.set_default_response(gtk::ResponseType::Accept);
        dialog
    }
}

/// The folder picked. The location entry completes a typed repository path to its ".git" folder; the project is the
/// work tree around it.
fn work_tree(picked: PathBuf) -> PathBuf {
    match picked.parent() {
        Some(parent) if picked.file_name().is_some_and(|n| n == ".git") => parent.to_path_buf(),
        _ => picked,
    }
}

/// Files of `kind` and, with `any`, every file.
fn add_file_filters(dialog: &gtk::FileChooserDialog, kind: &FileKind, any: bool) {
    // No extension (programs, #104): any file.
    let patterns = kind.patterns();
    if patterns.is_empty() {
        return;
    }
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&format!("{} ({})", kind.name, patterns.join(", "))));
    for pattern in &patterns {
        // GTK minds the case: "*.[pP][nN][gG]" finds LOGO.PNG too.
        let any_case = pattern.chars().map(|c| if c.is_ascii_lowercase() { format!("[{c}{}]", c.to_ascii_uppercase()) } else { c.to_string() });
        filter.add_pattern(&any_case.collect::<String>());
    }
    dialog.add_filter(filter);
    if any {
        let all = gtk::FileFilter::new();
        all.set_name(Some(&diffcode_core::lang::l("All Files", "所有文件")));
        all.add_pattern("*");
        dialog.add_filter(all);
    }
}

impl Platform for LinuxPlatform {
    fn clipboard(&mut self) -> &mut dyn Clipboard {
        &mut self.clipboard
    }

    fn pick_folder(&mut self, title: &str) -> Option<PathBuf> {
        let dialog = self.file_dialog(title, gtk::FileChooserAction::SelectFolder, &diffcode_core::lang::l("Select", "选择"));
        let path = if dialog.run() == gtk::ResponseType::Accept {
            dialog.filename()
        } else {
            None
        };
        dialog.close();
        path.map(work_tree)
    }

    fn pick_folders(&mut self, title: &str, folder: Option<&Path>) -> Vec<PathBuf> {
        let dialog = self.file_dialog(title, gtk::FileChooserAction::SelectFolder, &diffcode_core::lang::l("Select", "选择"));
        dialog.set_select_multiple(true);
        if let Some(folder) = folder {
            dialog.set_current_folder(folder);
        }
        let folders = if dialog.run() == gtk::ResponseType::Accept { dialog.filenames() } else { Vec::new() };
        dialog.close();
        folders.into_iter().map(work_tree).collect()
    }

    fn pick_file(&mut self, title: &str, folder: Option<&Path>, kind: &FileKind) -> Option<PathBuf> {
        let dialog = self.file_dialog(title, gtk::FileChooserAction::Open, &diffcode_core::lang::l("Open", "打开"));
        add_file_filters(&dialog, kind, true);
        if let Some(folder) = folder {
            dialog.set_current_folder(folder);
        }
        let path = if dialog.run() == gtk::ResponseType::Accept { dialog.filename() } else { None };
        dialog.close();
        path
    }

    fn pick_files(&mut self, title: &str, folder: Option<&Path>, several: bool) -> Vec<PathBuf> {
        let dialog = self.file_dialog(title, gtk::FileChooserAction::Open, &diffcode_core::lang::l("Open", "打开"));
        dialog.set_select_multiple(several);
        if let Some(folder) = folder {
            dialog.set_current_folder(folder);
        }
        let files = if dialog.run() == gtk::ResponseType::Accept { dialog.filenames() } else { Vec::new() };
        dialog.close();
        files
    }

    fn save_file(&mut self, title: &str, name: &str, kind: &FileKind) -> Option<PathBuf> {
        self.save_file_in(title, None, name, kind)
    }

    fn save_file_in(&mut self, title: &str, folder: Option<&Path>, name: &str, kind: &FileKind) -> Option<PathBuf> {
        let dialog = self.file_dialog(title, gtk::FileChooserAction::Save, &diffcode_core::lang::l("Save", "保存"));
        add_file_filters(&dialog, kind, false);
        // Replacing a file that is there is asked about first.
        dialog.set_do_overwrite_confirmation(true);
        if let Some(folder) = folder {
            dialog.set_current_folder(folder);
        }
        dialog.set_current_name(name);
        let path = if dialog.run() == gtk::ResponseType::Accept { dialog.filename() } else { None };
        dialog.close();
        path
    }

    /// As GTK asks for one when it starts a program. Without it a desktop only says that the window is ready.
    fn activation_token(&mut self) -> Option<String> {
        let flags = gtk::gio::AppInfoCreateFlags::SUPPORTS_STARTUP_NOTIFICATION;
        let program = gtk::gio::AppInfo::create_from_commandline("diffcode", Some("DiffCode"), flags).ok()?;
        let token = self.window.display().app_launch_context()?.startup_notify_id(&program, &[])?;
        Some(token.to_string()).filter(|token| !token.is_empty())
    }

    fn open_url(&mut self, url: &str) {
        let _ = gtk::gio::AppInfo::launch_default_for_uri(url, None::<&gtk::gio::AppLaunchContext>);
    }

    fn write_pdf(&mut self, path: &Path, document: &mut dyn diffcode_ui::platform::PdfDocument) -> Result<(), String> {
        // The paper the locale prints on; a sheet's DIPs are three quarters of a point.
        let letter = gtk::PaperSize::default().is_some_and(|name| name.starts_with("na_letter") || name.starts_with("na_legal"));
        let paper = if letter { diffcode_ui::platform::LETTER } else { diffcode_ui::platform::A4 };
        let pages = document.paginate(paper, self.backend.as_ref());
        let surface = cairo::PdfSurface::new(f64::from(paper.w) * 0.75, f64::from(paper.h) * 0.75, path).map_err(|e| e.to_string())?;
        let result = (|| -> Result<(), String> {
            let cr = cairo::Context::new(&surface).map_err(|e| e.to_string())?;
            cr.scale(0.75, 0.75);
            for index in 0..pages {
                {
                    let mut painter = LinuxPainter::new(&cr, &self.backend);
                    document.paint(index, &mut painter, self.backend.as_ref());
                }
                cr.show_page().map_err(|e| e.to_string())?;
            }
            Ok(())
        })();
        surface.finish();
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }

    fn open_folder(&mut self, path: &Path) {
        let uri = gtk::gio::File::for_path(path).uri();
        let _ = gtk::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk::gio::AppLaunchContext>);
    }

    fn reveal(&mut self, path: &Path) {
        let folder = path.parent().unwrap_or(path);
        let uri = gtk::gio::File::for_path(folder).uri();
        let _ = gtk::gio::AppInfo::launch_default_for_uri(&uri, None::<&gtk::gio::AppLaunchContext>);
    }

    fn waker(&self) -> Waker {
        self.waker.clone()
    }

    fn set_title(&mut self, title: &str) {
        self.window.set_title(title);
    }

    fn quit(&mut self) {
        self.quit = true;
    }

    fn memory_mb(&self) -> f64 {
        let Ok(statm) = std::fs::read_to_string("/proc/self/statm") else {
            return 0.0;
        };
        let pages: f64 = statm
            .split_whitespace()
            .nth(1)
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0);
        pages * page_size() / (1024.0 * 1024.0)
    }

    fn foreground_process(&self, shell: u32) -> Option<String> {
        let mut all: Vec<(u32, u32, String)> = Vec::new();
        let entries = std::fs::read_dir("/proc").ok()?;
        for entry in entries.flatten() {
            let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(status) = std::fs::read_to_string(entry.path().join("status")) else {
                continue;
            };
            let mut name = String::new();
            let mut parent = 0;
            for line in status.lines() {
                if let Some(v) = line.strip_prefix("Name:") {
                    name = v.trim().to_string();
                } else if let Some(v) = line.strip_prefix("PPid:") {
                    parent = v.trim().parse().unwrap_or(0);
                }
            }
            if !name.is_empty() {
                all.push((pid, parent, name));
            }
        }
        // A process whose parent has gone is given another here: the parents are the real ones.
        diffcode_ui::terminal::foreground_among(&all, shell, &|_| None)
    }

    fn request_attention(&mut self) {
        self.window.set_urgency_hint(true);
    }

    fn notify(&mut self, note: &Note) {
        self.notes.show(note);
    }

    fn clear_notes(&mut self) {
        self.notes.clear();
    }

    fn is_maximized(&self) -> bool {
        self.window.is_maximized()
    }

    fn window_command(&mut self, command: WindowCommand) {
        self.command = Some(command);
    }

    fn http_get(&self) -> Option<HttpGet> {
        // Without curl or wget there is no update check, and Settings does not offer one.
        let tool = web::WebTool::find()?;
        Some(Arc::new(move |url: &str| tool.get(url)))
    }

    fn http_bytes(&self) -> Option<HttpBytes> {
        let tool = web::WebTool::find()?;
        Some(Arc::new(move |url: &str| tool.picture(url)))
    }

    fn http_post(&self) -> Option<diffcode_ui::ai_api::HttpPost> {
        crate::linux_ai::http_post()
    }

    fn key_store(&self) -> Arc<dyn diffcode_ui::ai_api::KeyStore> {
        crate::linux_ai::key_store(&config_dir())
    }

    fn http_download(&self) -> Option<diffcode_ui::platform::HttpDownload> {
        let tool = web::WebTool::find()?;
        Some(Arc::new(move |url: &str, path: &Path, progress: &dyn Fn(u64, Option<u64>)| tool.download(url, path, progress)))
    }

    fn update_installer(&self) -> Option<diffcode_ui::platform::UpdateInstall> {
        crate::linux_update::installer()
    }

    fn thumbnailer(&self) -> Option<Thumbnailer> {
        Some(Arc::new(thumbnail_png))
    }

    fn app_icon(&self, _pixels: u32) -> Option<Arc<Vec<u8>>> {
        Some(Arc::new(paint::APP_ICON_PNG.to_vec()))
    }

    fn monospace_families(&self) -> (String, Vec<String>) {
        self.mono.clone()
    }
}

fn page_size() -> f64 {
    // Linux reports memory in pages; the page size is fixed for the life of the process.
    let size = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    if size <= 0 {
        4096.0
    } else {
        size as f64
    }
}

/// Wheel units: positive `delta` is a wheel turn up (or right for a horizontal wheel), as in the Windows backend.
/// How far one scroll event moves the content, in DIPs (positive is down and right).
///
/// GTK 3 measures scrolling in wheel notches. A notch comes as a discrete step, or, on most desktops (XInput 2,
/// Wayland), as a smooth delta of 1.0; a touchpad gives fractions of a notch. A notch is 57 DIPs, three lines, as on
/// Windows. Shift turns a vertical wheel into a horizontal one.
fn scroll_delta(direction: gdk::ScrollDirection, dx: f64, dy: f64, shift: bool) -> Point {
    const NOTCH: f64 = 57.0;
    let (dx, dy) = match direction {
        gdk::ScrollDirection::Up => (0.0, -1.0),
        gdk::ScrollDirection::Down => (0.0, 1.0),
        gdk::ScrollDirection::Left => (-1.0, 0.0),
        gdk::ScrollDirection::Right => (1.0, 0.0),
        _ => (dx, dy),
    };
    let (dx, dy) = if shift && dx == 0.0 { (dy, 0.0) } else { (dx, dy) };
    Point::new((dx * NOTCH) as f32, (dy * NOTCH) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_png(side: i32) -> Vec<u8> {
        let pixbuf = gtk::gdk_pixbuf::Pixbuf::new(gtk::gdk_pixbuf::Colorspace::Rgb, true, 8, side, side).unwrap();
        pixbuf.fill(0x2850c8ff);
        pixbuf.save_to_bufferv("png", &[]).unwrap()
    }

    fn png_side(png: &[u8]) -> (u32, u32) {
        (u32::from_be_bytes(png[16..20].try_into().unwrap()), u32::from_be_bytes(png[20..24].try_into().unwrap()))
    }

    /// What another app would paste. For CI: `xvfb-run cargo test -p diffcode -- --ignored clipboard`.
    #[test]
    #[ignore = "writes the clipboard, and needs a display"]
    fn files_go_through_the_clipboard() {
        gtk::init().unwrap();
        let files = ["/etc/hosts", "/tmp/一 二.txt"].map(PathBuf::from);
        LinuxClipboard.put_files(&files);
        assert_eq!(LinuxClipboard.files(), files);
        assert_eq!(LinuxClipboard.get().as_deref(), Some("/etc/hosts\n/tmp/一 二.txt"));
        let board = gtk::Clipboard::default(&gdk::Display::default().unwrap()).unwrap();
        let copied = board.wait_for_contents(&gdk::Atom::intern("x-special/gnome-copied-files")).unwrap().data();
        assert_eq!(String::from_utf8(copied).unwrap(), "copy\nfile:///etc/hosts\nfile:///tmp/%E4%B8%80%20%E4%BA%8C.txt");
    }

    #[test]
    fn project_icons_are_kept_small() {
        assert_eq!(png_side(&thumbnail_png(&solid_png(512), 96).expect("a PNG is read")), (96, 96));
        assert_eq!(png_side(&thumbnail_png(&solid_png(48), 96).unwrap()), (48, 48));
        assert!(thumbnail_png(b"not a picture", 96).is_none());
        // An SVG where the desktop has gdk-pixbuf's SVG loader (librsvg).
        let svg_loader = gtk::gdk_pixbuf::Pixbuf::formats().iter().any(|f| f.name().is_some_and(|n| n == "svg"));
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="200" viewBox="0 0 10 10"><rect width="10" height="10" fill="#d03020"/></svg>"##;
        if svg_loader {
            assert_eq!(png_side(&thumbnail_png(svg, 96).expect("an SVG is drawn")), (96, 96));
        }
    }

    #[test]
    fn wheel_matches_the_windows_directions() {
        use gdk::ScrollDirection::*;
        assert_eq!(scroll_delta(Up, 0.0, 0.0, false), Point::new(0.0, -57.0));
        assert_eq!(scroll_delta(Down, 0.0, 0.0, false), Point::new(0.0, 57.0));
        assert_eq!(scroll_delta(Up, 0.0, 0.0, true), Point::new(-57.0, 0.0));
        assert_eq!(scroll_delta(Right, 0.0, 0.0, false), Point::new(57.0, 0.0));
        assert_eq!(scroll_delta(Right, 0.0, 0.0, true), Point::new(57.0, 0.0));
    }

    // #11: most desktops send a wheel notch as a smooth delta of 1.0, which scrolled 1 DIP instead of a notch.
    #[test]
    fn a_smooth_notch_scrolls_as_far_as_a_discrete_one() {
        use gdk::ScrollDirection::*;
        assert_eq!(scroll_delta(Smooth, 0.0, 1.0, false), scroll_delta(Down, 0.0, 0.0, false));
        assert_eq!(scroll_delta(Smooth, 0.0, -1.0, false), scroll_delta(Up, 0.0, 0.0, false));
        assert_eq!(scroll_delta(Smooth, 0.0, -1.0, true), scroll_delta(Up, 0.0, 0.0, true));
        assert_eq!(scroll_delta(Smooth, -1.0, 0.0, false), scroll_delta(Left, 0.0, 0.0, false));
        // A touchpad: fractions of a notch, on both axes at once.
        assert_eq!(scroll_delta(Smooth, 0.5, 0.25, false), Point::new(28.5, 14.25));
        assert_eq!(scroll_delta(Smooth, 0.0, 0.0, false), Point::new(0.0, 0.0));
    }

    #[test]
    fn both_shift_keys_are_recognized() {
        assert!(is_shift(gdk::keys::constants::Shift_L));
        assert!(is_shift(gdk::keys::constants::Shift_R));
        assert!(!is_shift(gdk::keys::constants::Control_L));
    }

    #[test]
    fn page_size_is_usable() {
        assert!(page_size() > 0.0);
    }
}
