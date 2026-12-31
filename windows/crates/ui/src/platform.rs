//! What the interface asks of the operating system, and what the shell runs. The Windows shell implements these
//! with Win32; the Mac harness with stand-ins.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::app::terminal_request::TerminalRequest;
use crate::text_field::Clipboard;
use crate::theme::Theme;
use crate::ui::Ui;

/// What the window's own caption buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowCommand {
    Minimize,
    ToggleMaximize,
    Close,
}

/// Fetches a URL's body as text, from any thread (an HTTPS GET through the system's proxy settings).
pub type HttpGet = Arc<dyn Fn(&str) -> Result<String, String> + Send + Sync>;

/// Fetches a URL's body as bytes (a picture of a Markdown page), from any thread: an HTTP GET through the system's
/// proxy settings, without cookies, of 25 MB at most.
pub type HttpBytes = Arc<dyn Fn(&str) -> Result<Vec<u8>, String> + Send + Sync>;

/// Saves a URL's body to a file, from any thread, telling `progress` the bytes so far and the whole size when the
/// server says it: an update's package (#67).
pub type HttpDownload = Arc<dyn Fn(&str, &Path, &dyn Fn(u64, Option<u64>)) -> Result<(), String> + Send + Sync>;

/// Installs an update's package, downloaded and checked, from any thread (#67). `Ok(None)`: installed, and starting
/// DiffCode again starts the new version (Linux). `Ok(Some((program, arguments)))`: what installs it once DiffCode
/// has closed, and opens it again (the installer, on Windows).
pub type UpdateInstall = Arc<dyn Fn(&Path) -> Result<Option<(PathBuf, Vec<String>)>, String> + Send + Sync>;

/// Wakes the interface from another thread: the shell runs a frame soon after, on its own thread.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Reads a picture file's bytes (PNG, ICO, JPEG…) and returns it as PNG at most `pixels` on a side, from any thread;
/// None when it cannot read it. For a project's icon (`project_icon`): a 1024-pixel app icon then costs no more to
/// keep and draw than a small one.
pub type Thumbnailer = Arc<dyn Fn(&[u8], u32) -> Option<Vec<u8>> + Send + Sync>;

/// What Export as PDF prints (#42): pages of one size, each painted as the interface paints.
pub trait PdfDocument {
    /// Lays it out on sheets of `paper` (in DIPs, 1/96 inch) with the backend that will paint it, and says how many
    /// pages it takes.
    fn paginate(&mut self, paper: crate::geom::Size, backend: &dyn crate::paint::Backend) -> usize;
    /// Paints page `index` (from 0), the sheet's top left corner at 0, 0.
    fn paint(&mut self, index: usize, painter: &mut dyn crate::paint::Painter, backend: &dyn crate::paint::Backend);
}

/// Sheets of paper in DIPs: A4, and Letter where that is what people print on.
pub const A4: crate::geom::Size = crate::geom::Size { w: 793.7, h: 1122.5 };
pub const LETTER: crate::geom::Size = crate::geom::Size { w: 816.0, h: 1056.0 };

/// Where a window was when it closed: its normal (not maximised) place in pixels, whether it was maximised, and the
/// DPI of the monitor that place was on, 0 when not known (saved by an older version, or on a system that sizes
/// windows in its own units).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WindowPlace {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
    pub dpi: u32,
}

/// Where a program finds its `Platform::activation_token`: on Wayland and on X11.
pub const ACTIVATION_TOKEN: [&str; 2] = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"];

/// How large a window opens, in points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpeningSize {
    Content(i32, i32),
    Whole(i32, i32),
}

/// Where a window at (x, y, width, height) goes for all of it to be in the work area (left, top, right, bottom): in from
/// its edges, and no larger than there is room for.
pub fn kept_inside(window: (i32, i32, i32, i32), work: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    let ((x, y, width, height), (left, top, right, bottom)) = (window, work);
    let (w, h) = (width.min(right - left).max(1), height.min(bottom - top).max(1));
    (x.min(right - w).max(left), y.min(bottom - h).max(top), w, h)
}

impl WindowPlace {
    /// Its width and height in points.
    pub fn size_in_points(&self) -> (i32, i32) {
        let points = |pixels: i32| (pixels as f32 * 96.0 / if self.dpi > 0 { self.dpi as f32 } else { 96.0 }).round() as i32;
        (points(self.width), points(self.height))
    }

    /// The place (x, y, width, height) to open at on the monitor whose work area is `work` (left, top, right,
    /// bottom) and whose DPI is `dpi` (#103). Saved at another DPI, the window keeps its size in points rather than
    /// in pixels, so one sized on a 1080p screen is not half as big on a 200 % one; with its monitor gone
    /// (`on_screen` false) it opens in the middle of this one. Moved either way, it fits the work area.
    pub fn fitted(&self, work: (i32, i32, i32, i32), dpi: u32, on_screen: bool) -> (i32, i32, i32, i32) {
        let rescale = self.dpi > 0 && dpi > 0 && self.dpi != dpi;
        if !rescale && on_screen {
            return (self.x, self.y, self.width, self.height);
        }
        let scale = |n: i32| if rescale { (n as f64 * dpi as f64 / self.dpi as f64).round() as i32 } else { n };
        let (x, y, w, h) = kept_inside((self.x, self.y, scale(self.width), scale(self.height)), work);
        if on_screen {
            return (x, y, w, h);
        }
        let (left, top, right, bottom) = work;
        (left + (right - left - w) / 2, top + (bottom - top - h) / 2, w, h)
    }
}

/// The files a file dialog offers, as its filter shows them: "DiffCode theme (*.json)".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileKind {
    /// What they are: "DiffCode theme".
    pub name: String,
    /// Their extension, without the dot: "json". Several have spaces between them, the usual one first: "png svg ico".
    pub extension: String,
}

impl FileKind {
    /// What a file picker lists of them: "*.png", "*.svg". None for files of any kind.
    pub fn patterns(&self) -> Vec<String> {
        self.extension.split_whitespace().map(|e| format!("*.{e}")).collect()
    }
}

/// A system notification about a terminal nobody looks at: a command finished (#134), a program calls (#190).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    pub title: String,
    pub body: String,
    /// The terminal it is about, and that one's project: what a click shows.
    pub terminal: u64,
    pub project: Option<u64>,
    /// DiffCode was in front, with that terminal out of sight.
    pub in_front: bool,
}

pub trait Platform {
    fn clipboard(&mut self) -> &mut dyn Clipboard;
    /// The system's folder picker; `None` when cancelled.
    fn pick_folder(&mut self, title: &str) -> Option<PathBuf>;
    /// The folder picker, opening in `folder` where the system can (WSL's distros, #112).
    fn pick_folder_in(&mut self, title: &str, folder: &Path) -> Option<PathBuf> {
        let _ = folder;
        self.pick_folder(title)
    }
    /// The folder picker for one or several folders at once (#227), opening in `folder`; none when cancelled.
    fn pick_folders(&mut self, title: &str, folder: Option<&Path>) -> Vec<PathBuf>;
    /// The WSL distros set up for this user, the default one first (#112); none on systems without WSL.
    fn wsl_distros(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The system's file picker, offering files of one kind, opening in `folder`; `None` when cancelled.
    fn pick_file(&mut self, title: &str, folder: Option<&Path>, kind: &FileKind) -> Option<PathBuf> {
        let _ = (title, folder, kind);
        None
    }
    /// The system's file picker for files of any kind, opening in `folder`: one, or `several` at once; none when
    /// cancelled.
    fn pick_files(&mut self, title: &str, folder: Option<&Path>, several: bool) -> Vec<PathBuf> {
        let _ = (title, folder, several);
        Vec::new()
    }
    /// The system's save dialog, starting with the file name `name`; `None` when cancelled. It asks before
    /// replacing a file that is there.
    fn save_file(&mut self, title: &str, name: &str, kind: &FileKind) -> Option<PathBuf> {
        let _ = (title, name, kind);
        None
    }
    /// The save dialog, starting in `folder` when there is one (the system's choice otherwise).
    fn save_file_in(&mut self, title: &str, folder: Option<&Path>, name: &str, kind: &FileKind) -> Option<PathBuf> {
        let _ = folder;
        self.save_file(title, name, kind)
    }
    /// Writes `document` to a PDF file at `path` (#42).
    fn write_pdf(&mut self, path: &Path, document: &mut dyn PdfDocument) -> Result<(), String> {
        let _ = (path, document);
        Err(crate::core::lang::l("PDF files can't be written here.", "这里无法写 PDF 文件。"))
    }
    /// Opens a folder in the file manager.
    fn open_folder(&mut self, path: &Path) {
        self.reveal(path);
    }
    /// Leave for another program's window to come to the front of this one, where a desktop wants to see that (Linux).
    fn activation_token(&mut self) -> Option<String> {
        None
    }
    /// Starts DiffCode again for another window, or to have one that is open come forward: of the kind `argument` tells,
    /// with these paths.
    fn start_another(&mut self, argument: Option<&str>, paths: &[PathBuf]) {
        let Ok(exe) = std::env::current_exe() else { return };
        let token = self.activation_token();
        let mut command = std::process::Command::new(exe);
        for name in ACTIVATION_TOKEN {
            // Never the one this DiffCode was started with: that is used up.
            match &token {
                Some(token) => command.env(name, token),
                None => command.env_remove(name),
            };
        }
        let _ = command.args(argument).args(paths).spawn();
    }
    /// Opens a folder's repositories in a DiffCode window of their own, or a file. For a folder that holds no repository
    /// that one goes back to the main window, with a word (#27).
    fn open_window(&mut self, path: &Path) {
        self.start_another(None, &[path.to_path_buf()]);
    }
    /// Has the main window, which opens if it is not there, add these folders or show this file in its repository.
    fn open_in_main_window(&mut self, paths: &[PathBuf]) {
        self.start_another(Some(crate::app::launch::IN_MAIN), paths);
    }
    /// Opens a DiffCode window that compares two texts (#135), or the two `files` named.
    fn open_text_comparison(&mut self, files: &[PathBuf]) {
        self.start_another(Some(crate::app::text_comparison::ARGUMENT), files);
    }
    /// Opens a DiffCode window that compares two folders (#146), those named if any are.
    fn open_folder_comparison(&mut self, folders: &[PathBuf]) {
        self.start_another(Some(crate::app::folder_comparison::ARGUMENT), folders);
    }
    /// Opens a DiffCode window with the turns of Codex's that changed a file of the project at `root` (#206), or brings the
    /// one that has them forward.
    fn open_codex_turns(&mut self, root: &Path, path: &str) {
        self.start_another(Some(crate::app::codex_turns::ARGUMENT), &[root.to_path_buf(), PathBuf::from(path)]);
    }
    fn open_url(&mut self, url: &str);
    /// Shows the file selected in the file manager.
    fn reveal(&mut self, path: &Path);
    fn waker(&self) -> Waker;
    fn set_title(&mut self, title: &str);
    /// Ends the program after this frame.
    fn quit(&mut self);
    /// What the process holds in memory right now, in megabytes (its working set).
    fn memory_mb(&self) -> f64 {
        0.0
    }
    /// The program a terminal's shell (process `shell`) is running in the foreground, by name; None when the shell
    /// itself is waiting for a command.
    fn foreground_process(&self, shell: u32) -> Option<String> {
        let _ = shell;
        None
    }
    /// Draws the user's eye to the window when it is behind others (the taskbar button flashes).
    fn request_attention(&mut self) {}
    /// Shows a system notification, unless a DiffCode window is in front and the note does not say it is; a click brings the window forward and comes
    /// back through `Program::note_clicked`. Nothing where the system shows none.
    fn notify(&mut self, note: &Note) {
        let _ = note;
    }
    /// What the notifications showing told was looked at.
    fn clear_notes(&mut self) {}
    /// The window has no system title bar: the interface draws the caption buttons in its top bar and marks where
    /// the window is dragged from.
    fn caption_buttons(&self) -> bool {
        false
    }
    fn is_maximized(&self) -> bool {
        false
    }
    fn window_command(&mut self, command: WindowCommand) {
        let _ = command;
    }
    /// Fetching from the web, for the update check; None where DiffCode does not look for updates itself.
    fn http_get(&self) -> Option<HttpGet> {
        None
    }
    /// Downloading an update's package; None where DiffCode does not update itself.
    fn http_download(&self) -> Option<HttpDownload> {
        None
    }
    /// Installing an update DiffCode downloaded; None where this copy cannot install one itself (one not put there by
    /// DiffCode's installer, or in a folder it cannot write to): Download then saves the package for the user to
    /// install.
    fn update_installer(&self) -> Option<UpdateInstall> {
        None
    }
    /// Fetching pictures from the web, for Markdown pages; None where the system has no way to.
    fn http_bytes(&self) -> Option<HttpBytes> {
        None
    }
    /// Sending a commit message's prompt to the AI service the user set up (#123); None where the system has no way to.
    fn http_post(&self) -> Option<crate::ai_api::HttpPost> {
        None
    }
    /// Where that service's key is kept.
    fn key_store(&self) -> Arc<dyn crate::ai_api::KeyStore> {
        Arc::new(crate::ai_api::MemoryKeys::default())
    }
    /// What makes the small pictures project icons are kept as (None: the files are drawn as they are).
    fn thumbnailer(&self) -> Option<Thumbnailer> {
        None
    }
    /// The app's icon as PNG, the size nearest `pixels` (the smallest at least that big, when there is one).
    fn app_icon(&self, pixels: u32) -> Option<Arc<Vec<u8>>> {
        let _ = pixels;
        None
    }
    /// The default monospace face, and the installed families whose characters all share one width (the code view
    /// and the terminal put characters in columns), sorted, for the font settings.
    fn monospace_families(&self) -> (String, Vec<String>) {
        (String::new(), Vec::new())
    }
    /// Starts dragging files out of the window (a copy, never a move), while the button that started it is held.
    fn drag_files(&mut self, paths: Vec<PathBuf>) {
        let _ = paths;
    }
}

/// The whole interface, as the shell drives it.
pub trait Program {
    /// The look for the next frame. `system_dark`: the system's app mode.
    fn theme(&mut self, system_dark: bool) -> Theme;
    /// Draws one frame and handles the event in it.
    fn frame(&mut self, ui: &mut Ui, platform: &mut dyn Platform);
    /// The window is about to close; `false` keeps it open (and the program shows why).
    fn close_requested(&mut self, platform: &mut dyn Platform) -> bool {
        let _ = platform;
        true
    }
    /// Where the window was last time.
    fn window_placement(&self) -> Option<WindowPlace> {
        None
    }
    /// The size of a window with no place of its own, in points: its content's, or the whole window's for one that
    /// opens as large as the last of its kind was made.
    fn window_size(&self) -> OpeningSize {
        OpeningSize::Content(1280, 820)
    }
    /// The least the window can be made, in points.
    fn least_size(&self) -> (i32, i32) {
        (720, 480)
    }
    /// The window is up, that large in points: smaller than `window_size` where the screen has no room for that.
    fn window_opened(&mut self, size: (i32, i32)) {
        let _ = size;
    }
    /// The window is closing at this place; it opens there next time.
    fn save_window_placement(&mut self, placement: WindowPlace) {
        let _ = placement;
    }
    /// Another DiffCode, started with these folders, handed them to this window: add them as projects (#27).
    fn open_folders(&mut self, folders: Vec<PathBuf>) {
        let _ = folders;
    }
    /// `DiffCode terminal` handed this window a tab to open (#226).
    fn open_terminal(&mut self, request: TerminalRequest) {
        let _ = request;
    }
    /// For systems that draw no frames of a window out of sight: called every now and then from when such a request came,
    /// until there is nothing left to do for it.
    fn serve_terminals(&mut self) -> bool {
        false
    }
    /// A notification was clicked, and the window has come forward.
    fn note_clicked(&mut self, note: &Note) {
        let _ = note;
    }
    /// For systems that draw no frames of a window out of sight: called every few seconds from when the window lost the
    /// keyboard, until it says that nothing is left to wait for.
    fn background(&mut self, platform: &mut dyn Platform) -> bool {
        let _ = platform;
        false
    }
}

/// The system for tests: the program in the foreground of every shell, as it would be told, and what was posted.
#[cfg(test)]
pub mod desk {
    use super::*;

    #[derive(Default)]
    pub struct Desk {
        pub running: Option<String>,
        pub notes: Vec<Note>,
        /// What the folder picker answers, and where it opened.
        pub folders: Vec<PathBuf>,
        pub picked_in: Option<PathBuf>,
        /// How many times what they told was looked at.
        pub cleared: usize,
    }

    impl Clipboard for Desk {
        fn get(&mut self) -> Option<String> {
            None
        }
        fn set(&mut self, _: &str) {}
    }

    impl Platform for Desk {
        fn clipboard(&mut self) -> &mut dyn Clipboard {
            self
        }
        fn pick_folder(&mut self, _: &str) -> Option<PathBuf> {
            None
        }
        fn pick_folders(&mut self, _: &str, folder: Option<&Path>) -> Vec<PathBuf> {
            self.picked_in = folder.map(Path::to_path_buf);
            self.folders.clone()
        }
        fn open_url(&mut self, _: &str) {}
        fn reveal(&mut self, _: &Path) {}
        fn waker(&self) -> Waker {
            Arc::new(|| {})
        }
        fn set_title(&mut self, _: &str) {}
        fn quit(&mut self) {}
        fn foreground_process(&self, _: u32) -> Option<String> {
            self.running.clone()
        }
        fn notify(&mut self, note: &Note) {
            self.notes.push(note.clone());
        }
        fn clear_notes(&mut self) {
            self.cleared += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{kept_inside, WindowPlace};

    fn place(x: i32, y: i32, width: i32, height: i32, dpi: u32) -> WindowPlace {
        WindowPlace { x, y, width, height, maximized: false, dpi }
    }

    /// A window opens where it was while its monitor and that monitor's scale stay the same.
    #[test]
    fn a_window_opens_where_it_was() {
        let work = (0, 0, 1920, 1040);
        assert_eq!(place(100, 80, 1280, 820, 96).fitted(work, 96, true), (100, 80, 1280, 820));
        // Saved by an older version, its DPI unknown: as it was.
        assert_eq!(place(100, 80, 1280, 820, 0).fitted(work, 192, true), (100, 80, 1280, 820));
        // Partly off the work area, as the user left it.
        assert_eq!(place(-40, 900, 1280, 820, 96).fitted(work, 96, true), (-40, 900, 1280, 820));
    }

    /// Sized on a 1080p screen at 100 % and opened on a 3200 × 2000 one at 200 % (#103): twice the pixels, the
    /// same size to the eye; and back again.
    #[test]
    fn a_window_keeps_its_size_on_a_screen_of_another_scale() {
        let laptop = (0, 0, 3200, 1920);
        assert_eq!(place(1920 + 100, 80, 1280, 820, 96).fitted(laptop, 192, false), (320, 140, 2560, 1640));
        let monitor = (0, 0, 1920, 1040);
        assert_eq!(place(320, 140, 2560, 1640, 192).fitted(monitor, 96, false), (320, 110, 1280, 820));
        // The same monitor, its scale changed: the corner stays, the window kept on the work area.
        assert_eq!(place(100, 80, 1280, 820, 96).fitted(monitor, 144, true), (0, 0, 1920, 1040));
        assert_eq!(place(1000, 300, 800, 500, 96).fitted(monitor, 120, true), (920, 300, 1000, 625));
    }

    /// A new window is on screen as a whole: a laptop's 1280 × 672 points have no room for 820, wherever it starts.
    #[test]
    fn a_new_window_is_on_screen_as_a_whole() {
        let laptop = (0, 0, 1280, 672);
        assert_eq!(kept_inside((52, 52, 960, 820), laptop), (52, 0, 960, 672));
        assert_eq!(kept_inside((104, 104, 1296, 828), laptop), (0, 0, 1280, 672));
        assert_eq!(kept_inside((400, 104, 960, 600), laptop), (320, 72, 960, 600));
        assert_eq!(kept_inside((52, 52, 960, 600), laptop), (52, 52, 960, 600));
        // The taskbar on the left, and a monitor left of the first.
        assert_eq!(kept_inside((10, 10, 960, 820), (62, 0, 1280, 720)), (62, 0, 960, 720));
        assert_eq!(kept_inside((-100, 200, 960, 820), (-1920, 0, 0, 1040)), (-960, 200, 960, 820));
    }

    /// A window whose monitor is gone opens in the middle of the one left, no bigger than its work area.
    #[test]
    fn a_window_off_every_screen_comes_back_to_the_middle() {
        assert_eq!(place(2500, 100, 1000, 700, 96).fitted((0, 0, 1920, 1040), 96, false), (460, 170, 1000, 700));
        assert_eq!(place(2500, 100, 2400, 1400, 96).fitted((0, 0, 1920, 1040), 96, false), (0, 0, 1920, 1040));
    }
}
