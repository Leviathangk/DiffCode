//! The user's own shortcuts (#74): any command's key changed, taken away or given one where it had none, each back to
//! its default on its own or all at once, and carried to another computer in a file.

use std::path::Path;

use super::commands::{commands, default_commands, Command, Shortcut};
use super::{App, PlatformRequest};
use crate::core::lang::l;
use crate::input::Key;
use crate::core::lf;
use crate::platform::FileKind;

/// Puts the user's shortcuts in place of the defaults: one of the user's replaces both of a command's keys, and an
/// empty one leaves it none. Keys handled outside the table stay as they are.
pub fn apply_shortcuts(list: &mut [Command], shortcuts: &[(String, String)]) {
    for (id, keys) in shortcuts {
        if let Some(c) = list.iter_mut().find(|c| c.id == id.as_str() && !c.fixed()) {
            c.shortcut = Shortcut::parse(keys);
            c.also = None;
        }
    }
}

/// Why a key can't be a command's shortcut, when it can't: the editing keys every text field needs, and keys a field
/// or a list would take for itself.
pub fn refusal(s: Shortcut) -> Option<String> {
    let keys = s.label();
    let editing = s.mods.ctrl
        && !s.mods.alt
        && match s.key {
            Key::Char('z') => true,
            Key::Char('c' | 'v' | 'x' | 'a' | 'y') => !s.mods.shift,
            _ => false,
        };
    if editing {
        return Some(lf!("{keys} is kept for editing: copy, paste, undo.", "{keys} 留给复制、粘贴、撤销等编辑操作。"));
    }
    if !s.mods.ctrl && !s.mods.alt && !matches!(s.key, Key::F(_)) {
        return Some(l("A shortcut needs Ctrl or Alt, unless it is an F key.", "快捷键要带 Ctrl 或 Alt，F1–F12 等功能键除外。"));
    }
    None
}

/// Writes the user's shortcut for `id` into `list`, or none: nothing at all when it is the default again.
fn put(list: &mut Vec<(String, String)>, defaults: &[Command], id: &str, shortcut: Option<Shortcut>) {
    list.retain(|(i, _)| i != id);
    if defaults.iter().any(|d| d.id == id && d.shortcut == shortcut && d.also.is_none()) {
        return;
    }
    list.push((id.to_string(), shortcut.map(|s| s.label()).unwrap_or_default()));
}

const FILE_HEADER: &str = "# DiffCode keymap: a command and its keys on each line; nothing after = no shortcut";

/// The keymap file: the shortcuts the user changed, one "id=keys" a line, "id=" for one taken away.
pub fn keymap_text(shortcuts: &[(String, String)]) -> String {
    let mut out = format!("{FILE_HEADER}\n");
    for (id, keys) in shortcuts {
        out.push_str(&format!("{id}={keys}\n"));
    }
    out
}

/// The shortcuts a keymap file holds, for the commands `known` (each id once, the last line winning); lines that
/// aren't one are passed over.
pub fn parse_keymap(text: &str, known: &[&str]) -> Vec<(String, String)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out: Vec<(String, String)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Some((id, keys)) = line.split_once('=') else { continue };
        let (id, keys) = (id.trim(), keys.trim());
        if !known.contains(&id) || (!keys.is_empty() && Shortcut::parse(keys).is_none()) {
            continue;
        }
        out.retain(|(i, _)| i != id);
        let keys = Shortcut::parse(keys).map(|s| s.label()).unwrap_or_default();
        out.push((id.to_string(), keys));
    }
    out
}

/// Each command's keys, worked out for these shortcuts of the user's.
pub type Labels = (Vec<(String, String)>, std::collections::HashMap<&'static str, String>);

fn keymap_kind() -> FileKind {
    FileKind { name: l("DiffCode keymap", "DiffCode 快捷键"), extension: "txt".into() }
}

impl App {
    /// A command's keys as they are now ("Ctrl+F"), empty when it has none.
    pub fn shortcut_label(&self, id: &str) -> String {
        let mut cache = self.keymap_labels.borrow_mut();
        if cache.as_ref().is_none_or(|(mine, _)| *mine != self.settings.shortcuts) {
            let labels = commands(self).iter().map(|c| (c.id, c.shortcut_label())).collect();
            *cache = Some((self.settings.shortcuts.clone(), labels));
        }
        cache.as_ref().and_then(|(_, labels)| labels.get(id).cloned()).unwrap_or_default()
    }

    /// A tooltip with the command's keys after it, "Find in File (Ctrl+F)", or just the text when it has none: the
    /// keys the user gave it, not the default (#74).
    pub fn tip(&self, text: String, id: &str) -> String {
        match self.shortcut_label(id) {
            keys if keys.is_empty() => text,
            keys => format!("{text} ({keys})"),
        }
    }

    /// Whether the user changed this command's shortcut.
    pub fn shortcut_changed(&self, id: &str) -> bool {
        self.settings.shortcuts.iter().any(|(i, _)| i == id)
    }

    /// Gives a command a shortcut, or none, and takes the key from any other command that had it, saying which. A command
    /// that counts only in a terminal and one that doesn't can have the same key (#121).
    pub fn set_shortcut(&mut self, id: &str, shortcut: Option<Shortcut>) {
        let defaults = default_commands(self);
        let current = commands(self);
        let mut taken = Vec::new();
        if let Some(s) = shortcut {
            let in_terminal = defaults.iter().any(|c| c.id == id && c.in_terminal);
            for c in current.iter().filter(|c| c.id != id && !c.fixed() && c.in_terminal == in_terminal && c.matches(s.key, s.mods)) {
                let rest = [c.shortcut, c.also].into_iter().flatten().find(|k| *k != s);
                put(&mut self.settings.shortcuts, &defaults, c.id, rest);
                taken.push(c.title.replace('…', ""));
            }
        }
        put(&mut self.settings.shortcuts, &defaults, id, shortcut);
        self.settings.save();
        if let (Some(s), false) = (shortcut, taken.is_empty()) {
            let keys = s.label();
            let names = taken.join(l(", ", "、").as_str());
            self.show_toast(lf!("{keys} no longer runs {names}", "{keys} 不再用于「{names}」"));
        }
    }

    /// Puts a command's default shortcut back.
    pub fn reset_shortcut(&mut self, id: &str) {
        self.settings.shortcuts.retain(|(i, _)| i != id);
        self.settings.save();
    }

    /// Puts every default shortcut back, with a way to undo it.
    pub fn reset_all_shortcuts(&mut self) {
        if self.settings.shortcuts.is_empty() {
            return;
        }
        let before = std::mem::take(&mut self.settings.shortcuts);
        self.settings.save();
        self.show_toast_action(l("Default shortcuts are back", "已恢复默认快捷键"), l("Undo", "撤销"), move |app| {
            app.settings.shortcuts = before;
            app.settings.save();
        });
    }

    pub fn present_import_shortcuts(&mut self) {
        self.requests.push(PlatformRequest::PickFile {
            title: l("Import Keymap", "导入快捷键"),
            folder: None,
            kind: keymap_kind(),
            then: Box::new(|app, path| app.import_shortcuts(&path)),
        });
    }

    pub fn present_export_shortcuts(&mut self) {
        self.requests.push(PlatformRequest::SaveFile {
            title: l("Export Keymap", "导出快捷键"),
            name: "DiffCode keymap.txt".into(),
            kind: keymap_kind(),
            then: Box::new(|app, path| app.export_shortcuts(&path)),
        });
    }

    /// Takes the shortcuts in a keymap file in place of the user's own; the rest go back to their defaults.
    pub fn import_shortcuts(&mut self, path: &Path) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) => {
                let error = e.to_string();
                self.show_toast(lf!("Couldn't read the file: {error}", "无法读取这个文件：{error}"));
                return;
            }
        };
        let list = default_commands(self);
        let known: Vec<&str> = list.iter().filter(|c| !c.fixed()).map(|c| c.id).collect();
        let shortcuts = parse_keymap(&text, &known);
        if shortcuts.is_empty() && !text.contains(FILE_HEADER) {
            self.show_toast(l("This file holds no DiffCode shortcuts", "这个文件里没有 DiffCode 的快捷键"));
            return;
        }
        let count = shortcuts.len();
        self.settings.shortcuts = shortcuts;
        self.settings.save();
        self.show_toast(lf!("Imported {count} shortcuts; the others are the defaults", "已导入 {count} 个快捷键，其余为默认"));
    }

    pub fn export_shortcuts(&mut self, path: &Path) {
        match std::fs::write(path, keymap_text(&self.settings.shortcuts)) {
            Ok(()) => {
                let count = self.settings.shortcuts.len();
                self.show_toast(lf!("Exported {count} changed shortcuts", "已导出 {count} 个改过的快捷键"));
            }
            Err(e) => {
                let error = e.to_string();
                self.show_toast(lf!("Couldn't write the file: {error}", "无法写入文件：{error}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::Modifiers;

    fn shortcut(key: Key, ctrl: bool, alt: bool, shift: bool) -> Shortcut {
        Shortcut { key, mods: Modifiers { ctrl, alt, shift } }
    }

    #[test]
    fn a_shortcut_reads_back_from_its_label() {
        let keys = [
            shortcut(Key::Char('k'), true, false, true),
            shortcut(Key::F(4), false, false, false),
            shortcut(Key::F(12), true, true, true),
            shortcut(Key::Left, false, true, false),
            shortcut(Key::Char('+'), true, false, false),
            shortcut(Key::Char(','), true, false, true),
            shortcut(Key::Char('`'), true, false, true),
            shortcut(Key::PageDown, true, false, false),
            shortcut(Key::Space, true, false, false),
        ];
        for s in keys {
            assert_eq!(Shortcut::parse(&s.label()), Some(s), "{}", s.label());
        }
        assert_eq!(Shortcut::parse("ctrl+alt+Left"), Some(shortcut(Key::Left, true, true, false)));
        assert_eq!(Shortcut::parse("+"), Some(shortcut(Key::Char('+'), false, false, false)));
        assert_eq!(Shortcut::parse("Hyper+K"), None);
        assert_eq!(Shortcut::parse("Ctrl+F99"), None);
        assert_eq!(Shortcut::parse("Ctrl+"), None);
    }

    #[test]
    fn editing_keys_and_bare_keys_are_refused() {
        assert!(refusal(shortcut(Key::Char('c'), true, false, false)).is_some());
        assert!(refusal(shortcut(Key::Char('z'), true, false, true)).is_some());
        assert!(refusal(shortcut(Key::Char('k'), false, false, true)).is_some());
        assert!(refusal(shortcut(Key::Enter, false, false, false)).is_some());
        assert!(refusal(shortcut(Key::Char('c'), true, false, true)).is_none());
        assert!(refusal(shortcut(Key::F(6), false, false, true)).is_none());
        assert!(refusal(shortcut(Key::Char('j'), false, true, false)).is_none());
    }

    #[test]
    fn a_keymap_file_carries_the_changed_shortcuts() {
        let mine = vec![("git.commit".to_string(), "Ctrl+Alt+C".to_string()), ("view.log".to_string(), String::new())];
        let text = keymap_text(&mine);
        assert_eq!(parse_keymap(&text, &["git.commit", "view.log"]), mine);
        // Unknown commands, keys that aren't keys and comments are passed over; the last line for a command wins.
        let text = "\u{feff}# notes\nnot.here=Ctrl+J\ngit.commit=Hyper+K\ngit.commit=ctrl+j\n\nview.log = F9\nview.log=f8\n";
        let got = parse_keymap(text, &["git.commit", "view.log"]);
        assert_eq!(got, vec![("git.commit".to_string(), "Ctrl+J".to_string()), ("view.log".to_string(), "F8".to_string())]);
    }

    /// The panes' keys (#121) count only in a terminal, so they share one with a command that counts elsewhere, and take
    /// it only from each other.
    #[test]
    fn a_key_for_terminals_leaves_the_same_key_elsewhere_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(crate::app::settings::Settings::load(&dir.path().join("settings.ini")));
        assert_eq!(app.shortcut_label("term.splitRight"), "Alt+Shift+=");
        assert_eq!(app.shortcut_label("term.paneLeft"), "Alt+Shift+←");
        let ctrl_d = shortcut(Key::Char('d'), true, false, false);
        app.set_shortcut("term.splitRight", Some(ctrl_d));
        assert_eq!(app.shortcut_label("term.splitRight"), "Ctrl+D");
        assert_eq!(app.shortcut_label("nav.showDiff"), "Ctrl+D");
        app.set_shortcut("term.splitDown", Some(ctrl_d));
        assert_eq!(app.shortcut_label("term.splitRight"), "");
        assert_eq!(app.shortcut_label("nav.showDiff"), "Ctrl+D");
        // As they come, no two commands that count in the same place have the same key.
        app.settings.shortcuts.clear();
        let list = commands(&app);
        for (i, c) in list.iter().enumerate() {
            for other in list[i + 1..].iter().filter(|o| o.in_terminal == c.in_terminal) {
                let same = [c.shortcut, c.also].into_iter().flatten().any(|k| other.matches(k.key, k.mods));
                assert!(!same, "{} and {}", c.id, other.id);
            }
        }
    }

    #[test]
    fn a_shortcut_put_back_to_its_default_leaves_nothing_behind() {
        let defaults = vec![Command::for_test("git.commit", Some(shortcut(Key::Char('k'), true, false, false)))];
        let mut list = Vec::new();
        put(&mut list, &defaults, "git.commit", Some(shortcut(Key::Char('j'), true, false, false)));
        assert_eq!(list, vec![("git.commit".to_string(), "Ctrl+J".to_string())]);
        put(&mut list, &defaults, "git.commit", None);
        assert_eq!(list, vec![("git.commit".to_string(), String::new())]);
        put(&mut list, &defaults, "git.commit", Some(shortcut(Key::Char('k'), true, false, false)));
        assert!(list.is_empty());
        let mut commands = defaults;
        apply_shortcuts(&mut commands, &[("git.commit".to_string(), "Alt+F7".to_string())]);
        assert_eq!(commands[0].shortcut, Some(shortcut(Key::F(7), false, true, false)));
    }
}
