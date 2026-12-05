//! User preferences, kept in a small `key=value` file (on Windows, `%APPDATA%\DiffCode\settings.ini`).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::core::external_editor::{self, ExternalEditor};
use crate::core::lang::l;

pub const UI_FONT_RANGE: (f32, f32) = (11.0, 17.0);
pub const CODE_FONT_RANGE: (f32, f32) = (9.0, 24.0);
pub const TERMINAL_FONT_RANGE: (f32, f32) = (9.0, 24.0);
/// Unchanged lines kept on each side of a change when unchanged code is folded.
pub const FOLD_CONTEXT_RANGE: (usize, usize) = (0, 20);
/// The sidebar holds the project list and the file tree, so it may grow wider than a plain list.
pub const SIDEBAR_RANGE: (f32, f32) = (200.0, 480.0);
/// The commit message box with its button row; dragged by the line above it.
pub const COMMIT_BOX_RANGE: (f32, f32) = (96.0, 640.0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    System,
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Appearance; 3] = [Appearance::System, Appearance::Light, Appearance::Dark];

    pub fn title(self) -> String {
        match self {
            Appearance::System => l("System", "跟随系统"),
            Appearance::Light => l("Light", "浅色"),
            Appearance::Dark => l("Dark", "深色"),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Appearance::System => "system",
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        }
    }
}

/// The interface language; read once at launch, so a change shows after a restart.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    System,
    English,
    Chinese,
}

impl Language {
    pub const ALL: [Language; 3] = [Language::System, Language::English, Language::Chinese];

    /// Language names in their own language, so people find theirs whatever the interface shows.
    pub fn title(self) -> String {
        match self {
            Language::System => l("System", "跟随系统"),
            Language::English => "English".into(),
            Language::Chinese => "简体中文".into(),
        }
    }

    pub fn is_chinese(self, system_chinese: bool) -> bool {
        match self {
            Language::System => system_chinese,
            Language::English => false,
            Language::Chinese => true,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Language::System => "system",
            Language::English => "en",
            Language::Chinese => "zh-Hans",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub appearance: Appearance,
    /// The colours the window is drawn in, `appearance` picking their light or dark side: a built-in scheme
    /// ("default", "solarized", "dracula") or `custom:` and the name of a file in the themes folder (#26). Kept as
    /// written even when unknown (a later version's, a file since removed): it then draws in the default colours.
    pub scheme: String,
    pub language: Language,
    /// Code size in the viewer.
    pub font_size: f32,
    /// Interface text (lists, headers, popups); everything in the chrome scales from it.
    pub ui_font_size: f32,
    pub terminal_font_size: f32,
    /// Font families picked for code and for terminals; None: the default monospace face.
    pub code_font: Option<String>,
    pub terminal_font: Option<String>,
    pub unified: bool,
    /// Soft-wrap long lines in the viewer instead of scrolling sideways.
    pub wrap_lines: bool,
    /// Fold unchanged code away, keeping `fold_context` lines on each side of every change (#22).
    pub fold_unchanged: bool,
    pub fold_context: usize,
    pub ignore_whitespace: bool,
    pub flat_list: bool,
    pub sidebar_width: f32,
    pub list_width: f32,
    pub terminal_height: f32,
    pub commit_box_height: f32,
    /// How tall the projects may grow above the file tree, as the user dragged it (unscaled); None is automatic.
    pub projects_height: Option<f32>,
    /// How tall the selected commit's details are under the Log's commits, as the user dragged them (unscaled); None
    /// is the usual height.
    pub log_details_height: Option<f32>,
    /// The most a commit's message may take of those details, as the user dragged the line under it (unscaled); None
    /// shares them out by itself.
    pub log_message_height: Option<f32>,
    /// The Git graph dropdown over the whole window (its Maximize button).
    pub git_graph_maximized: bool,
    /// How wide the Git graph's branch list is, as the user dragged it (unscaled); None is the usual width.
    pub git_graph_branches_width: Option<f32>,
    /// How much of the side-by-side diff the left side takes, as the user dragged the line between them; None is half.
    pub diff_split: Option<f32>,
    /// Keep the file tree's selection on whatever file the viewer shows.
    pub follow_file: bool,
    /// The file tree lists files `.gitignore` leaves out as well (#24, #34).
    pub show_ignored_files: bool,
    /// The Changes list is git's index, staged and unstaged, and Commit commits what is staged (#35); off, ticks pick
    /// what to commit and the index is left alone.
    pub use_staging_area: bool,
    /// The terminals sit under the diff only, so the sidebar and the Changes list run to the bottom of the window
    /// (#38); off, they run the full width of the window. On unless full width was picked: the file holds the key
    /// only once a placement was picked.
    pub terminal_under_diff: bool,
    /// The terminals were on screen when DiffCode last quit, so they come back with it (#40).
    pub terminal_visible: bool,
    /// Projects in the sidebar, in order, and the one selected.
    pub projects: Vec<PathBuf>,
    pub selected_project: Option<PathBuf>,
    /// The projects whose repositories inside are folded away in the sidebar, and the groups folded away.
    pub collapsed: Vec<PathBuf>,
    /// Plain folders the user added (not repositories themselves): the repositories in each are listed under it as
    /// a group (#32).
    pub groups: Vec<PathBuf>,
    /// The window's place: x, y, width, height in pixels, and whether maximised.
    pub window: Option<(i32, i32, i32, i32, bool)>,
    pub recent_actions: Vec<String>,
    /// Look for a newer release at launch and daily (Windows).
    pub check_updates: bool,
    /// A release the user chose to skip: not offered again until a newer one.
    pub skipped_update: Option<String>,
    /// The editor F4 opens files in; None until the user picks one.
    pub editor: Option<ExternalEditor>,
    /// The AI tool that writes commit messages and reviews commits (#35), a command line such as `claude -p`; None
    /// until one is chosen.
    pub ai_command: Option<String>,
    /// What was last typed to add a repository over SSH (#13): `me@server:/srv/app`.
    pub last_ssh_location: Option<String>,
    /// A window of one folder's repositories: what it saves leaves the project list, the selected and folded
    /// projects and the window's place to the main window.
    pub single_repository: bool,
    file: Option<PathBuf>,
    /// The values as this program last read or wrote them (see `save`).
    written: Written,
}

/// Each key's values as last read from or written to the file, in the file's order. Not compared: two settings are
/// equal when their values are.
#[derive(Clone, Debug, Default)]
struct Written(RefCell<Vec<(String, Vec<String>)>>);

impl PartialEq for Written {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Lines grouped by key, keys in the order they first appear (`project` and the like take a line per value).
fn grouped(lines: Vec<(String, String)>) -> Vec<(String, Vec<String>)> {
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for (k, v) in lines {
        match groups.iter_mut().find(|(key, _)| *key == k) {
            Some((_, values)) => values.push(v),
            None => groups.push((k, vec![v])),
        }
    }
    groups
}

fn values<'a>(groups: &'a [(String, Vec<String>)], key: &str) -> &'a [String] {
    groups.iter().find(|(k, _)| k == key).map_or(&[], |(_, v)| v.as_slice())
}

/// What a window of one folder's repositories never writes.
const MAIN_WINDOW_KEYS: [&str; 5] = ["project", "selectedProject", "collapsed", "group", "window"];

fn clamp(v: f32, (lo, hi): (f32, f32)) -> f32 {
    v.clamp(lo, hi)
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            // First launch is dark; a choice made in Settings is kept.
            appearance: Appearance::Dark,
            scheme: "default".into(),
            language: Language::System,
            font_size: 12.0,
            ui_font_size: 13.0,
            terminal_font_size: 12.0,
            code_font: None,
            terminal_font: None,
            unified: false,
            wrap_lines: false,
            fold_unchanged: false,
            fold_context: 3,
            ignore_whitespace: false,
            flat_list: false,
            sidebar_width: 240.0,
            list_width: 300.0,
            terminal_height: 280.0,
            commit_box_height: 140.0,
            projects_height: None,
            log_details_height: None,
            log_message_height: None,
            git_graph_maximized: false,
            git_graph_branches_width: None,
            diff_split: None,
            follow_file: false,
            show_ignored_files: false,
            use_staging_area: false,
            terminal_under_diff: true,
            terminal_visible: false,
            projects: Vec::new(),
            selected_project: None,
            collapsed: Vec::new(),
            groups: Vec::new(),
            window: None,
            recent_actions: Vec::new(),
            check_updates: true,
            skipped_update: None,
            editor: None,
            ai_command: None,
            last_ssh_location: None,
            single_repository: false,
            file: None,
            written: Written::default(),
        }
    }
}

impl Settings {
    /// Reads the settings in `file`; missing or unreadable values keep their defaults.
    pub fn load(file: &Path) -> Settings {
        let mut s = Settings { file: Some(file.to_path_buf()), ..Settings::default() };
        let text = std::fs::read_to_string(file).unwrap_or_default();
        // Notepad may have saved it with a byte order mark, which would hide the first key.
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut map: HashMap<&str, &str> = HashMap::new();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "project" => s.projects.push(PathBuf::from(v)),
                "collapsed" => s.collapsed.push(PathBuf::from(v)),
                "group" => s.groups.push(PathBuf::from(v)),
                "recentAction" => s.recent_actions.push(v.to_string()),
                _ => {
                    map.insert(k, v);
                }
            }
        }
        let f = |k: &str| map.get(k).and_then(|v| v.parse::<f32>().ok());
        let b = |k: &str| map.get(k).map(|v| *v == "true");
        if let Some(v) = map.get("appearance") {
            s.appearance = Appearance::ALL.into_iter().find(|a| a.key() == *v).unwrap_or(Appearance::Dark);
        }
        if let Some(v) = map.get("colorScheme").filter(|v| !v.is_empty()) {
            s.scheme = v.to_string();
        }
        if let Some(v) = map.get("language") {
            s.language = Language::ALL.into_iter().find(|a| a.key() == *v).unwrap_or(Language::System);
        }
        if let Some(v) = f("fontSize") {
            s.font_size = clamp(v, CODE_FONT_RANGE);
        }
        if let Some(v) = f("uiFontSize") {
            s.ui_font_size = clamp(v, UI_FONT_RANGE);
        }
        if let Some(v) = f("terminalFontSize") {
            s.terminal_font_size = clamp(v, TERMINAL_FONT_RANGE);
        }
        let name = |k: &str| map.get(k).filter(|v| !v.is_empty()).map(|v| v.to_string());
        s.code_font = name("codeFont");
        s.terminal_font = name("terminalFont");
        s.unified = b("unified").unwrap_or(false);
        s.wrap_lines = b("wrapLines").unwrap_or(false);
        s.fold_unchanged = b("foldUnchanged").unwrap_or(false);
        if let Some(v) = map.get("foldContext").and_then(|v| v.parse::<usize>().ok()) {
            s.fold_context = v.clamp(FOLD_CONTEXT_RANGE.0, FOLD_CONTEXT_RANGE.1);
        }
        s.ignore_whitespace = b("ignoreWhitespace").unwrap_or(false);
        s.flat_list = b("flatList").unwrap_or(false);
        if let Some(v) = f("sidebarWidth") {
            s.sidebar_width = clamp(v, SIDEBAR_RANGE);
        }
        if let Some(v) = f("listWidth") {
            s.list_width = v.max(160.0);
        }
        if let Some(v) = f("terminalHeight") {
            s.terminal_height = v.max(80.0);
        }
        if let Some(v) = f("commitBoxHeight") {
            s.commit_box_height = clamp(v, COMMIT_BOX_RANGE);
        }
        s.projects_height = f("projectsHeight").map(|v| v.max(0.0));
        s.log_details_height = f("logDetailsHeight").map(|v| v.max(0.0));
        s.log_message_height = f("logMessageHeight").map(|v| v.max(0.0));
        s.git_graph_maximized = b("gitGraphMaximized").unwrap_or(false);
        s.git_graph_branches_width = f("gitGraphBranchesWidth").map(|v| v.max(0.0));
        s.diff_split = f("diffSplit").map(|v| v.clamp(0.05, 0.95));
        s.follow_file = b("followFile").unwrap_or(false);
        s.show_ignored_files = b("showIgnoredFiles").unwrap_or(false);
        s.use_staging_area = b("useStagingArea").unwrap_or(false);
        s.terminal_under_diff = b("terminalUnderDiff").unwrap_or(true);
        s.terminal_visible = b("terminalVisible").unwrap_or(false);
        s.check_updates = b("checkUpdates").unwrap_or(true);
        s.skipped_update = map.get("skippedUpdate").filter(|v| !v.is_empty()).map(|v| v.to_string());
        if let Some(command) = name("editorCommand") {
            let name = name("editorName").unwrap_or_else(|| external_editor::name_of(&command));
            s.editor = Some(ExternalEditor { name, command });
        }
        s.ai_command = name("aiCommand");
        s.last_ssh_location = name("lastSSHLocation");
        s.selected_project = map.get("selectedProject").map(PathBuf::from);
        if let Some(v) = map.get("window") {
            let parts: Vec<&str> = v.split(',').collect();
            if parts.len() == 5 {
                let n = |i: usize| parts[i].trim().parse::<i32>().ok();
                if let (Some(x), Some(y), Some(w), Some(h)) = (n(0), n(1), n(2), n(3)) {
                    s.window = Some((x, y, w, h, parts[4].trim() == "1"));
                }
            }
        }
        *s.written.0.borrow_mut() = grouped(s.lines());
        s
    }

    /// Where imported theme files are kept: `themes` beside settings.ini.
    pub fn themes_dir(&self) -> Option<PathBuf> {
        Some(self.file.as_ref()?.parent()?.join("themes"))
    }

    /// The file's lines for these settings, key and value.
    fn lines(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut put = |k: &str, v: String| out.push((k.to_string(), v));
        put("appearance", self.appearance.key().into());
        put("colorScheme", self.scheme.clone());
        put("language", self.language.key().into());
        put("fontSize", self.font_size.to_string());
        put("uiFontSize", self.ui_font_size.to_string());
        put("terminalFontSize", self.terminal_font_size.to_string());
        if let Some(v) = &self.code_font {
            put("codeFont", v.clone());
        }
        if let Some(v) = &self.terminal_font {
            put("terminalFont", v.clone());
        }
        put("unified", self.unified.to_string());
        put("wrapLines", self.wrap_lines.to_string());
        put("foldUnchanged", self.fold_unchanged.to_string());
        put("foldContext", self.fold_context.to_string());
        put("ignoreWhitespace", self.ignore_whitespace.to_string());
        put("flatList", self.flat_list.to_string());
        put("sidebarWidth", self.sidebar_width.to_string());
        put("listWidth", self.list_width.to_string());
        put("terminalHeight", self.terminal_height.to_string());
        put("commitBoxHeight", self.commit_box_height.to_string());
        if let Some(v) = self.projects_height {
            put("projectsHeight", v.to_string());
        }
        if let Some(v) = self.log_details_height {
            put("logDetailsHeight", v.to_string());
        }
        if let Some(v) = self.log_message_height {
            put("logMessageHeight", v.to_string());
        }
        put("gitGraphMaximized", self.git_graph_maximized.to_string());
        if let Some(v) = self.git_graph_branches_width {
            put("gitGraphBranchesWidth", v.to_string());
        }
        if let Some(v) = self.diff_split {
            put("diffSplit", v.to_string());
        }
        put("followFile", self.follow_file.to_string());
        put("showIgnoredFiles", self.show_ignored_files.to_string());
        put("useStagingArea", self.use_staging_area.to_string());
        put("terminalUnderDiff", self.terminal_under_diff.to_string());
        put("terminalVisible", self.terminal_visible.to_string());
        put("checkUpdates", self.check_updates.to_string());
        if let Some(v) = &self.skipped_update {
            put("skippedUpdate", v.clone());
        }
        if let Some(e) = &self.editor {
            put("editorName", e.name.clone());
            put("editorCommand", e.command.clone());
        }
        if let Some(c) = &self.ai_command {
            put("aiCommand", c.clone());
        }
        if let Some(t) = &self.last_ssh_location {
            put("lastSSHLocation", t.clone());
        }
        if let Some(p) = &self.selected_project {
            put("selectedProject", p.display().to_string());
        }
        if let Some((x, y, w, h, max)) = self.window {
            put("window", format!("{x},{y},{w},{h},{}", if max { 1 } else { 0 }));
        }
        for p in &self.projects {
            put("project", p.display().to_string());
        }
        for p in &self.collapsed {
            put("collapsed", p.display().to_string());
        }
        for p in &self.groups {
            put("group", p.display().to_string());
        }
        for a in &self.recent_actions {
            put("recentAction", a.clone());
        }
        out
    }

    /// Writes what changed since this program last read or wrote the file, over what the file holds now: several
    /// DiffCode windows share the file, and each keeps the others' changes. Keys this version does not know stay.
    pub fn save(&self) {
        let Some(file) = &self.file else { return };
        let now = grouped(self.lines());
        let mut changed: Vec<String> = {
            let before = self.written.0.borrow();
            let mut keys: Vec<String> = now.iter().chain(before.iter()).map(|(k, _)| k.clone()).collect();
            keys.sort();
            keys.dedup();
            keys.retain(|k| values(&now, k) != values(&before, k));
            keys
        };
        if self.single_repository {
            changed.retain(|k| !MAIN_WINDOW_KEYS.contains(&k.as_str()));
        }
        *self.written.0.borrow_mut() = now.clone();
        if changed.is_empty() {
            return;
        }
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let mut out = String::new();
        let mut put = |k: &str, v: &str| {
            out.push_str(k);
            out.push('=');
            out.push_str(v);
            out.push('\n');
        };
        // The file's keys in their order, each changed one with this program's values; then the new ones.
        let mut done: Vec<String> = Vec::new();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            if !changed.iter().any(|c| c == k) {
                put(k, v);
            } else if !done.iter().any(|d| d == k) {
                for v in values(&now, k) {
                    put(k, v);
                }
                done.push(k.to_string());
            }
        }
        for k in changed.iter().filter(|k| !done.contains(*k)) {
            for v in values(&now, k) {
                put(k, v);
            }
        }
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Written beside and moved over, so a crash mid-write never leaves half a file.
        let temp = file.with_extension("ini.tmp");
        if std::fs::write(&temp, out).is_ok() {
            let _ = std::fs::rename(&temp, file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        let mut s = Settings::load(&file);
        assert_eq!(s.appearance, Appearance::Dark);
        assert_eq!(s.scheme, "default");
        s.scheme = "custom:My Theme".into();
        s.unified = true;
        s.wrap_lines = true;
        s.fold_unchanged = true;
        s.fold_context = 5;
        s.ui_font_size = 15.0;
        s.projects = vec![PathBuf::from("C:\\work\\a"), PathBuf::from("D:\\b c")];
        s.selected_project = Some(PathBuf::from("D:\\b c"));
        s.window = Some((10, 20, 1200, 800, true));
        s.check_updates = false;
        s.log_details_height = Some(480.0);
        s.log_message_height = Some(96.0);
        s.git_graph_maximized = true;
        s.git_graph_branches_width = Some(312.0);
        s.diff_split = Some(0.375);
        s.groups = vec![PathBuf::from("C:\\work"), PathBuf::from("D:\\x y")];
        s.skipped_update = Some("0.3.1".into());
        s.code_font = Some("JetBrainsMono Nerd Font Mono".into());
        s.terminal_font = Some("Cascadia Mono NF".into());
        s.editor = Some(ExternalEditor {
            name: "GoLand".into(),
            command: r#""C:\Program Files\JetBrains\GoLand 2024.1\bin\goland64.exe" --line {line} --column {column} {file}"#.into(),
        });
        s.ai_command = Some("codex exec -".into());
        s.save();
        let t = Settings::load(&file);
        assert_eq!(t, s);
    }

    /// Two windows share the file: each writes only what it changed, over what the other wrote (#27).
    #[test]
    fn two_windows_keep_each_others_changes() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        std::fs::write(&file, "fontSize=14\nproject=C:\\a\nproject=C:\\b\nfutureKey=kept\n").unwrap();
        let mut main = Settings::load(&file);
        let mut other = Settings::load(&file);
        main.scheme = "solarized".into();
        main.projects.push(PathBuf::from("C:\\c"));
        main.save();
        other.font_size = 16.0;
        other.save();
        let both = Settings::load(&file);
        assert_eq!(both.scheme, "solarized");
        assert_eq!(both.font_size, 16.0);
        assert_eq!(both.projects, vec![PathBuf::from("C:\\a"), PathBuf::from("C:\\b"), PathBuf::from("C:\\c")]);
        // A key a later version wrote stays; nothing changed, nothing is written.
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(text.contains("futureKey=kept"), "{text}");
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        both.save();
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), before);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    }

    /// A window of one folder's repositories keeps its settings but leaves the main window's own (#27).
    #[test]
    fn a_repository_window_leaves_the_project_list() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        std::fs::write(&file, "project=C:\\a\nselectedProject=C:\\a\nwindow=1,2,800,600,0\n").unwrap();
        let mut repo = Settings::load(&file);
        repo.single_repository = true;
        repo.projects = vec![PathBuf::from("D:\\work\\app")];
        repo.selected_project = Some(PathBuf::from("D:\\work\\app"));
        repo.collapsed = vec![PathBuf::from("D:\\work\\app")];
        repo.groups = vec![PathBuf::from("D:\\work")];
        repo.window = Some((50, 60, 900, 700, true));
        repo.scheme = "dracula".into();
        repo.save();
        let t = Settings::load(&file);
        assert_eq!(t.projects, vec![PathBuf::from("C:\\a")]);
        assert_eq!(t.selected_project, Some(PathBuf::from("C:\\a")));
        assert!(t.collapsed.is_empty());
        assert!(t.groups.is_empty());
        assert_eq!(t.window, Some((1, 2, 800, 600, false)));
        assert_eq!(t.scheme, "dracula");
    }

    /// The terminals sit under the diff unless full width was picked (#38). That reaches whoever updates because a save
    /// writes only what changed: an earlier version wrote the key only once a placement was picked.
    #[test]
    fn the_terminals_sit_under_the_diff_unless_full_width_was_picked() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        let mut s = Settings::load(&file);
        assert!(s.terminal_under_diff);
        s.font_size = 14.0;
        s.save();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("terminalUnderDiff"), "{text}");
        s.terminal_under_diff = false;
        s.save();
        assert!(!Settings::load(&file).terminal_under_diff);
        std::fs::write(&file, "terminalUnderDiff=true\n").unwrap();
        assert!(Settings::load(&file).terminal_under_diff);
    }

    /// Edited by hand and saved by Notepad as UTF-8 with a byte order mark.
    #[test]
    fn reads_a_file_saved_with_a_byte_order_mark() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        std::fs::write(&file, "\u{feff}language=en\r\nterminalFont=MesloLGS NF\r\n").unwrap();
        let s = Settings::load(&file);
        assert_eq!(s.language, Language::English);
        assert_eq!(s.terminal_font.as_deref(), Some("MesloLGS NF"));
        assert_eq!(s.code_font, None);
    }

    /// A scheme this version does not know (written by a later one) stays as written; `Themes` draws it in the
    /// default colours.
    #[test]
    fn reads_the_color_scheme() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.ini");
        std::fs::write(&file, "colorScheme=solarized\n").unwrap();
        assert_eq!(Settings::load(&file).scheme, "solarized");
        std::fs::write(&file, "colorScheme=monokai\n").unwrap();
        assert_eq!(Settings::load(&file).scheme, "monokai");
        std::fs::write(&file, "colorScheme=\n").unwrap();
        assert_eq!(Settings::load(&file).scheme, "default");
        assert_eq!(Settings::load(&file).themes_dir(), Some(dir.path().join("themes")));
    }
}
