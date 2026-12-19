//! Colour schemes as files (#26): every colour DiffCode draws with, by name, for a light and a dark side. The built-in
//! schemes are such files too (`themes/` at the top of the repository, the same ones the Mac app reads), and a file the
//! user imports may give only some colours: the rest come from the scheme it names as its `base`, or DiffCode's own.
//!
//! The format is JSON, read leniently: comments, trailing commas and a byte order mark are allowed, unknown keys are
//! skipped. Colours are `#RRGGBB` or `#RRGGBBAA` (also `#RGB` and `#RGBA`).

use std::sync::OnceLock;

use crate::core::lang::l;
use crate::core::lf;

macro_rules! slots {
    ($($variant:ident = $key:literal,)*) => {
        /// One colour of a scheme, by the name theme files give it.
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Slot {
            $($variant,)*
        }

        impl Slot {
            /// Every colour, in the order theme files list them.
            pub const ALL: &'static [Slot] = &[$(Slot::$variant,)*];

            pub fn key(self) -> &'static str {
                match self {
                    $(Slot::$variant => $key,)*
                }
            }
        }
    };
}

slots! {
    Window = "ui.window",
    Sidebar = "ui.sidebar",
    Panel = "ui.panel",
    Elevated = "ui.elevated",
    Border = "ui.border",
    Hairline = "ui.hairline",
    Text = "ui.text",
    TextSecondary = "ui.textSecondary",
    TextTertiary = "ui.textTertiary",
    Accent = "ui.accent",
    OnAccent = "ui.onAccent",
    Hover = "ui.hover",
    Pressed = "ui.pressed",
    Selection = "ui.selection",
    Chip = "ui.chip",
    Warning = "ui.warning",
    GitAdded = "git.added",
    GitRemoved = "git.removed",
    GitModified = "git.modified",
    GitDeleted = "git.deleted",
    GitRenamed = "git.renamed",
    GitUntracked = "git.untracked",
    GitConflicted = "git.conflicted",
    GitIgnored = "git.ignored",
    Lane1 = "graph.lane1",
    Lane2 = "graph.lane2",
    Lane3 = "graph.lane3",
    Lane4 = "graph.lane4",
    Lane5 = "graph.lane5",
    Lane6 = "graph.lane6",
    Lane7 = "graph.lane7",
    Lane8 = "graph.lane8",
    EditorText = "editor.text",
    LineNumber = "editor.lineNumber",
    GutterIcon = "editor.gutterIcon",
    EditorSelection = "editor.selection",
    SearchMatch = "editor.searchMatch",
    SearchCurrent = "editor.searchCurrent",
    CurrentLine = "editor.currentLine",
    Separator = "editor.separator",
    RulerThumb = "editor.rulerThumb",
    ModifiedLine = "diff.modifiedLine",
    ModifiedWord = "diff.modifiedWord",
    ModifiedMark = "diff.modifiedMark",
    AddedLine = "diff.addedLine",
    AddedWord = "diff.addedWord",
    AddedMark = "diff.addedMark",
    DeletedLine = "diff.deletedLine",
    DeletedWord = "diff.deletedWord",
    DeletedMark = "diff.deletedMark",
    RemovedLine = "diff.removedLine",
    RemovedWord = "diff.removedWord",
    RemovedMark = "diff.removedMark",
    Keyword = "syntax.keyword",
    String = "syntax.string",
    Comment = "syntax.comment",
    Number = "syntax.number",
    Annotation = "syntax.annotation",
    Function = "syntax.function",
    Constant = "syntax.constant",
    Tag = "syntax.tag",
    Attribute = "syntax.attribute",
    TerminalBackground = "terminal.background",
    TerminalForeground = "terminal.foreground",
    TerminalCursor = "terminal.cursor",
    TerminalSelection = "terminal.selection",
    AnsiBlack = "terminal.ansiBlack",
    AnsiRed = "terminal.ansiRed",
    AnsiGreen = "terminal.ansiGreen",
    AnsiYellow = "terminal.ansiYellow",
    AnsiBlue = "terminal.ansiBlue",
    AnsiMagenta = "terminal.ansiMagenta",
    AnsiCyan = "terminal.ansiCyan",
    AnsiWhite = "terminal.ansiWhite",
    AnsiBrightBlack = "terminal.ansiBrightBlack",
    AnsiBrightRed = "terminal.ansiBrightRed",
    AnsiBrightGreen = "terminal.ansiBrightGreen",
    AnsiBrightYellow = "terminal.ansiBrightYellow",
    AnsiBrightBlue = "terminal.ansiBrightBlue",
    AnsiBrightMagenta = "terminal.ansiBrightMagenta",
    AnsiBrightCyan = "terminal.ansiBrightCyan",
    AnsiBrightWhite = "terminal.ansiBrightWhite",
}

pub const SLOT_COUNT: usize = Slot::ALL.len();

impl Slot {
    pub fn from_key(key: &str) -> Option<Slot> {
        Slot::ALL.iter().copied().find(|s| s.key() == key)
    }
}

/// The colours of one side of a scheme, each `0xRRGGBBAA`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors([u32; SLOT_COUNT]);

impl Colors {
    pub fn set(&mut self, slot: Slot, rgba: u32) {
        self.0[slot as usize] = rgba;
    }
}

impl std::ops::Index<Slot> for Colors {
    type Output = u32;

    fn index(&self, slot: Slot) -> &u32 {
        &self.0[slot as usize]
    }
}

/// A whole scheme: its name and both sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThemeSpec {
    pub name: String,
    pub light: Colors,
    pub dark: Colors,
}

impl ThemeSpec {
    pub fn side(&self, dark: bool) -> &Colors {
        if dark {
            &self.dark
        } else {
            &self.light
        }
    }
}

// MARK: - Built-in schemes

/// The schemes DiffCode comes with, as settings.ini spells them.
pub const BUILTIN_KEYS: [&str; 3] = ["default", "solarized", "dracula"];

/// What Settings calls a built-in scheme.
pub fn builtin_title(key: &str) -> String {
    match key {
        "solarized" => "Solarized".into(),
        "dracula" => "Dracula".into(),
        _ => l("Default", "默认"),
    }
}

/// A built-in scheme by its key; None for any other key.
pub fn builtin(key: &str) -> Option<&'static ThemeSpec> {
    static BUILTINS: OnceLock<[ThemeSpec; 3]> = OnceLock::new();
    let all = BUILTINS.get_or_init(|| {
        let complete = |text: &str| {
            let file = ThemeFile::read(text).expect("a built-in theme file reads");
            let mut spec = ThemeSpec { name: String::new(), light: Colors([0; SLOT_COUNT]), dark: Colors([0; SLOT_COUNT]) };
            for (side, colors) in [(&file.light, &mut spec.light), (&file.dark, &mut spec.dark)] {
                assert_eq!(side.len(), SLOT_COUNT, "a built-in theme gives every colour");
                for &(slot, rgba) in side {
                    colors.set(slot, rgba);
                }
            }
            spec.name = file.name.unwrap_or_default();
            spec
        };
        [
            complete(include_str!("../../../../themes/default.json")),
            complete(include_str!("../../../../themes/solarized.json")),
            complete(include_str!("../../../../themes/dracula.json")),
        ]
    });
    BUILTIN_KEYS.iter().position(|k| *k == key).map(|i| &all[i])
}

/// DiffCode's own scheme, what anything unknown falls back to.
pub fn standard() -> &'static ThemeSpec {
    builtin("default").expect("the default scheme is built in")
}

// MARK: - Reading

/// What a theme file says, before the colours it leaves out are filled in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThemeFile {
    pub name: Option<String>,
    /// The built-in scheme the colours it leaves out come from.
    pub base: Option<String>,
    pub light: Vec<(Slot, u32)>,
    pub dark: Vec<(Slot, u32)>,
}

impl ThemeFile {
    /// Reads a theme file. The error says what is wrong, for the person who wrote it.
    pub fn read(text: &str) -> Result<ThemeFile, String> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let value = Parser::new(text).document()?;
        let Json::Object(top) = value else {
            return Err(not_a_theme());
        };
        let mut file = ThemeFile::default();
        for (key, value) in &top {
            match (key.as_str(), value) {
                ("name", Json::String(name)) => file.name = Some(name.trim().to_string()).filter(|n| !n.is_empty()),
                ("base", Json::String(base)) => {
                    if !BUILTIN_KEYS.contains(&base.as_str()) {
                        return Err(lf!(
                            "\"base\" is \"{base}\": it can be \"default\", \"solarized\" or \"dracula\".",
                            "“base”是“{base}”：只能是 \"default\"、\"solarized\" 或 \"dracula\"。"
                        ));
                    }
                    file.base = Some(base.clone());
                }
                ("light" | "dark", Json::Object(entries)) => {
                    let side = if key == "light" { &mut file.light } else { &mut file.dark };
                    for (name, value) in entries {
                        let Some(slot) = Slot::from_key(name) else { continue };
                        let rgba = match value {
                            Json::String(text) => parse_color(text),
                            _ => None,
                        };
                        let Some(rgba) = rgba else {
                            return Err(lf!(
                                "\"{key}\" › \"{name}\" isn't a color: write it as #RRGGBB or #RRGGBBAA.",
                                "“{key}”中的“{name}”不是颜色：请写成 #RRGGBB 或 #RRGGBBAA。"
                            ));
                        };
                        side.retain(|(s, _)| *s != slot);
                        side.push((slot, rgba));
                    }
                }
                ("light" | "dark", _) => {
                    return Err(lf!("\"{key}\" should be an object of colors.", "“{key}”应该是一组颜色（一个对象）。"))
                }
                _ => {}
            }
        }
        if file.light.is_empty() && file.dark.is_empty() {
            return Err(not_a_theme());
        }
        Ok(file)
    }

    /// The whole scheme: the colours the file gives, and its base's for the rest. Named after the file when the
    /// file has no name of its own.
    pub fn resolve(&self, fallback_name: &str) -> ThemeSpec {
        let base = self.base.as_deref().and_then(builtin).unwrap_or_else(standard);
        let mut spec = base.clone();
        spec.name = self.name.clone().unwrap_or_else(|| fallback_name.to_string());
        for (side, colors) in [(&self.light, &mut spec.light), (&self.dark, &mut spec.dark)] {
            for &(slot, rgba) in side {
                colors.set(slot, rgba);
            }
        }
        spec
    }
}

fn not_a_theme() -> String {
    l(
        "This isn't a DiffCode theme: it has no \"light\" or \"dark\" colors DiffCode knows.",
        "这不是 DiffCode 的主题文件：里面没有 DiffCode 认识的 “light” 或 “dark” 颜色。",
    )
}

/// `#RGB`, `#RGBA`, `#RRGGBB` or `#RRGGBBAA`, as `0xRRGGBBAA`.
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().strip_prefix('#')?;
    if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(hex, 16).ok()?;
    let double = |v: u32| v * 0x11;
    Some(match hex.len() {
        3 => (double(value >> 8) << 24) | (double((value >> 4) & 0xF) << 16) | (double(value & 0xF) << 8) | 0xFF,
        4 => (double(value >> 12) << 24) | (double((value >> 8) & 0xF) << 16) | (double((value >> 4) & 0xF) << 8) | double(value & 0xF),
        6 => (value << 8) | 0xFF,
        8 => value,
        _ => return None,
    })
}

/// `#RRGGBB`, or `#RRGGBBAA` when it is not opaque.
pub fn format_color(rgba: u32) -> String {
    if rgba & 0xFF == 0xFF {
        format!("#{:06X}", rgba >> 8)
    } else {
        format!("#{rgba:08X}")
    }
}

// MARK: - Writing

/// The whole scheme as a theme file: every colour, both sides, in the order `Slot::ALL` gives (the built-in files
/// are written this way too, so exporting one gives that very file).
pub fn write(spec: &ThemeSpec) -> String {
    let mut out = String::from("{\n");
    out.push_str(&format!("  \"name\": {},\n", json_string(&spec.name)));
    for (title, colors, last) in [("light", &spec.light, false), ("dark", &spec.dark, true)] {
        out.push_str(&format!("  \"{title}\": {{\n"));
        for (i, slot) in Slot::ALL.iter().enumerate() {
            let comma = if i + 1 < SLOT_COUNT { "," } else { "" };
            out.push_str(&format!("    \"{}\": \"{}\"{comma}\n", slot.key(), format_color(colors[*slot])));
        }
        out.push_str(if last { "  }\n" } else { "  },\n" });
    }
    out.push_str("}\n");
    out
}

pub(crate) fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A file name for a scheme called `name`: without the characters Windows refuses, never empty.
pub fn file_stem(name: &str) -> String {
    let cleaned: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '-' } else { c }).collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let stem: String = trimmed.chars().take(64).collect();
    if stem.is_empty() {
        "Theme".into()
    } else {
        stem
    }
}

// MARK: - JSON

/// A JSON value. Objects keep their keys in order.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Json {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    /// A JSON document's value, or None when it is not JSON.
    pub(crate) fn parse(text: &str) -> Option<Json> {
        Parser::new(text.strip_prefix('\u{feff}').unwrap_or(text)).document().ok()
    }

    /// An object's value for `key`.
    pub(crate) fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Json::String(s) => Some(s),
            _ => None,
        }
    }
}

/// A small JSON reader that also takes `//` and `/* */` comments and trailing commas, as hand-edited files have them.
struct Parser<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Parser<'a> {
    fn new(text: &'a str) -> Self {
        Parser { text, at: 0 }
    }

    fn document(&mut self) -> Result<Json, String> {
        let value = self.value(0)?;
        self.space()?;
        if self.at < self.text.len() {
            return Err(self.error(&l("more text after the end", "结尾后还有多余的内容")));
        }
        Ok(value)
    }

    fn error(&self, what: &str) -> String {
        let before = &self.text[..self.at.min(self.text.len())];
        let line = before.matches('\n').count() + 1;
        let column = before.rsplit('\n').next().map_or(0, |s| s.chars().count()) + 1;
        lf!("Not valid JSON (line {line}, column {column}): {what}.", "不是有效的 JSON（第 {line} 行第 {column} 列）：{what}。")
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Skips white space and comments.
    fn space(&mut self) -> Result<(), String> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.at += 1,
                Some(b'/') if self.text[self.at..].starts_with("//") => {
                    self.at = self.text[self.at..].find('\n').map_or(self.text.len(), |n| self.at + n);
                }
                Some(b'/') if self.text[self.at..].starts_with("/*") => match self.text[self.at + 2..].find("*/") {
                    Some(n) => self.at += n + 4,
                    None => return Err(self.error(&l("a comment that never ends", "注释没有结束"))),
                },
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > 64 {
            return Err(self.error(&l("nested too deeply", "嵌套太深")));
        }
        self.space()?;
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => self.string().map(Json::String),
            Some(b't') if self.text[self.at..].starts_with("true") => {
                self.at += 4;
                Ok(Json::Bool(true))
            }
            Some(b'f') if self.text[self.at..].starts_with("false") => {
                self.at += 5;
                Ok(Json::Bool(false))
            }
            Some(b'n') if self.text[self.at..].starts_with("null") => {
                self.at += 4;
                Ok(Json::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.error(&l("unexpected character", "意外的字符"))),
            None => Err(self.error(&l("unexpected end", "意外结束"))),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut entries = Vec::new();
        loop {
            self.space()?;
            match self.peek() {
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Json::Object(entries));
                }
                Some(b'"') => {}
                _ => return Err(self.error(&l("expected a quoted key or }", "这里应该是带引号的键或 }"))),
            }
            let key = self.string()?;
            self.space()?;
            if self.peek() != Some(b':') {
                return Err(self.error(&l("expected :", "这里应该是 :")));
            }
            self.at += 1;
            let value = self.value(depth + 1)?;
            entries.push((key, value));
            self.space()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {}
                _ => return Err(self.error(&l("expected , or }", "这里应该是 , 或 }"))),
            }
        }
    }

    fn array(&mut self, depth: usize) -> Result<Json, String> {
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.space()?;
            if self.peek() == Some(b']') {
                self.at += 1;
                return Ok(Json::Array(items));
            }
            items.push(self.value(depth + 1)?);
            self.space()?;
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {}
                _ => return Err(self.error(&l("expected , or ]", "这里应该是 , 或 ]"))),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.at += 1;
        let mut out = String::new();
        loop {
            let rest = &self.text[self.at..];
            let Some(c) = rest.chars().next() else {
                return Err(self.error(&l("a string that never ends", "字符串没有结束")));
            };
            self.at += c.len_utf8();
            match c {
                '"' => return Ok(out),
                '\\' => {
                    let Some(e) = self.peek() else {
                        return Err(self.error(&l("a string that never ends", "字符串没有结束")));
                    };
                    self.at += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let high = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&high) && self.text[self.at..].starts_with("\\u") {
                                self.at += 2;
                                let low = self.hex4()?;
                                0x10000 + ((high - 0xD800) << 10) + (low.wrapping_sub(0xDC00) & 0x3FF)
                            } else {
                                high
                            };
                            out.push(char::from_u32(code).unwrap_or('\u{fffd}'));
                        }
                        _ => return Err(self.error(&l("an unknown escape", "未知的转义"))),
                    }
                }
                c if (c as u32) < 0x20 => return Err(self.error(&l("a line break inside a string", "字符串里有换行"))),
                c => out.push(c),
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, String> {
        let digits = self.text.get(self.at..self.at + 4).filter(|d| d.bytes().all(|b| b.is_ascii_hexdigit()));
        let Some(digits) = digits else {
            return Err(self.error(&l("expected four hex digits", "这里应该是四位十六进制数")));
        };
        self.at += 4;
        Ok(u32::from_str_radix(digits, 16).unwrap_or(0xFFFD))
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.at;
        while matches!(self.peek(), Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')) {
            self.at += 1;
        }
        self.text[start..self.at].parse().map(Json::Number).map_err(|_| self.error(&l("not a number", "不是数字")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_written_as_web_colours() {
        assert_eq!(parse_color("#1E1F22"), Some(0x1E1F22FF));
        assert_eq!(parse_color("#3574f033"), Some(0x3574F033));
        assert_eq!(parse_color("#fff"), Some(0xFFFFFFFF));
        assert_eq!(parse_color("#0008"), Some(0x00000088));
        for bad in ["1E1F22", "#1E1F2", "#GGGGGG", "", "#", "#+1E1F2"] {
            assert_eq!(parse_color(bad), None, "{bad}");
        }
        assert_eq!(format_color(0x1E1F22FF), "#1E1F22");
        assert_eq!(format_color(0x3574F033), "#3574F033");
    }

    #[test]
    fn the_built_in_schemes_give_every_colour() {
        for key in BUILTIN_KEYS {
            let spec = builtin(key).unwrap();
            assert!(!spec.name.is_empty());
            assert_ne!(spec.light, spec.dark, "{key} has two sides");
        }
        assert_eq!(standard().dark[Slot::Window], 0x1E1F22FF);
        let dracula = builtin("dracula").unwrap();
        assert_eq!(dracula.dark[Slot::Window], 0x282A36FF, "Dracula's background");
        assert_eq!(dracula.light[Slot::Window], 0xFFFBEBFF, "Alucard's background");
        assert_eq!(dracula.dark[Slot::Keyword], 0xFF79C6FF, "keywords are pink");
        assert_eq!(builtin("dracula ").map(|s| s.name.as_str()), None);
    }

    #[test]
    fn exporting_a_built_in_scheme_gives_its_file() {
        assert_eq!(write(standard()), include_str!("../../../../themes/default.json"));
        assert_eq!(write(builtin("solarized").unwrap()), include_str!("../../../../themes/solarized.json"));
        assert_eq!(write(builtin("dracula").unwrap()), include_str!("../../../../themes/dracula.json"));
    }

    #[test]
    fn a_file_may_give_only_some_colours() {
        let text = r##"
            // My own: Solarized with a red accent.
            {
              "name": "Red Solarized",
              "base": "solarized",
              "dark": { "ui.accent": "#DC322F", "something.new": 42, },
              /* nothing for light */
            }
        "##;
        let file = ThemeFile::read(text).unwrap();
        let spec = file.resolve("red");
        assert_eq!(spec.name, "Red Solarized");
        assert_eq!(spec.dark[Slot::Accent], 0xDC322FFF);
        let solarized = builtin("solarized").unwrap();
        assert_eq!(spec.dark[Slot::Window], solarized.dark[Slot::Window]);
        assert_eq!(spec.light, solarized.light);
        // No base, no name: DiffCode's own colours, named after the file.
        let spec = ThemeFile::read("\u{feff}{\"light\": {\"ui.window\": \"#EEEEEE\"}}").unwrap().resolve("Mine");
        assert_eq!((spec.name.as_str(), spec.light[Slot::Window]), ("Mine", 0xEEEEEEFF));
        assert_eq!(spec.dark, standard().dark);
    }

    #[test]
    fn what_is_wrong_with_a_file_is_said() {
        let error = |text: &str| ThemeFile::read(text).unwrap_err();
        assert!(error("{\"dark\": {\"ui.window\": \"red\"}}").contains("ui.window"));
        assert!(error("{\"dark\": {\"ui.window\": 12}}").contains("ui.window"));
        assert!(error("{\"base\": \"monokai\", \"dark\": {\"ui.window\": \"#000\"}}").contains("monokai"));
        assert!(error("{\"dark\": [\"#000\"]}").contains("dark"));
        // A VS Code theme: JSON, but none of DiffCode's colours.
        assert!(error("{\"colors\": {\"editor.background\": \"#282A36\"}}").contains("DiffCode"));
        assert!(error("[1, 2]").contains("DiffCode"));
        let syntax = error("{\n  \"dark\": {\n    \"ui.window\" \"#000\"\n  }\n}");
        assert!(syntax.contains("line 3"), "{syntax}");
        assert!(error("{\"dark\": {\"ui.window\": \"#000\"}} x").contains("JSON"));
        assert!(error("").contains("JSON"));
        assert!(error("{\"a\": \"no end").contains("JSON"));
        assert!(error("/* open").contains("JSON"));
    }

    #[test]
    fn strings_with_escapes_and_names_round_trip() {
        let mut spec = standard().clone();
        spec.name = "My \"Quoted\" \\ theme ☾ \u{1}".into();
        let text = write(&spec);
        let back = ThemeFile::read(&text).unwrap().resolve("x");
        assert_eq!(back.name, spec.name.trim());
        assert_eq!(back, ThemeSpec { name: back.name.clone(), ..spec });
        let value = Parser::new(r#"["🌙", "é", -1.5e3, true, false, null, {}]"#).document().unwrap();
        assert_eq!(
            value,
            Json::Array(vec![
                Json::String("🌙".into()),
                Json::String("é".into()),
                Json::Number(-1500.0),
                Json::Bool(true),
                Json::Bool(false),
                Json::Null,
                Json::Object(vec![]),
            ])
        );
    }

    #[test]
    fn file_names_are_safe_everywhere() {
        assert_eq!(file_stem("Dracula"), "Dracula");
        assert_eq!(file_stem("a/b:c*?"), "a-b-c--");
        assert_eq!(file_stem("  ..  "), "Theme");
        assert_eq!(file_stem(""), "Theme");
        assert_eq!(file_stem(&"x".repeat(100)).len(), 64);
    }

    #[test]
    fn every_slot_has_its_own_key() {
        let keys: std::collections::HashSet<_> = Slot::ALL.iter().map(|s| s.key()).collect();
        assert_eq!(keys.len(), SLOT_COUNT);
        for slot in Slot::ALL {
            assert_eq!(Slot::from_key(slot.key()), Some(*slot));
        }
        assert_eq!(SLOT_COUNT, 82);
    }
}
