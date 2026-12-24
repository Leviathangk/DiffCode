//! Colours and metrics, light and dark, in the colour scheme Settings picked: one DiffCode comes with or a theme file
//! the user imported (#26). The colours themselves live in theme files (`theme_file`); this is how the interface
//! reads them.

use diffcode_core::diff::HunkKind;
use diffcode_core::git::ChangeKind;
use diffcode_core::syntax::TokenKind;
use diffcode_core::three_way_text::Look;

use std::sync::Arc;

use crate::geom::Color;
use crate::paint::{Font, Weight};
use crate::terminal::Palette;
use crate::theme_file::{Colors, Slot, ThemeSpec};

/// Colours of the code canvas.
#[derive(Clone, Debug)]
pub struct CanvasColors {
    pub background: Color,
    pub text: Color,
    pub gutter_text: Color,
    pub gutter_text_strong: Color,
    pub syntax: [Color; TokenKind::COUNT],
    // Side by side follows the IDE convention: blue = modified, green = inserted, grey = deleted.
    pub modified: Color,
    pub modified_word: Color,
    pub modified_mark: Color,
    pub added: Color,
    pub added_word: Color,
    pub added_mark: Color,
    pub deleted: Color,
    pub deleted_word: Color,
    pub deleted_mark: Color,
    // The unified view uses the universal red/green.
    pub removed_line: Color,
    pub removed_word: Color,
    pub removed_mark: Color,
    /// What git could not merge, in three panes (#178); it shows stronger on the dark side of a scheme.
    pub conflict: Color,
    pub dark: bool,
    pub selection: Color,
    pub search_match: Color,
    pub search_current: Color,
    pub focus_line: Color,
    pub separator: Color,
    pub ruler_thumb: Color,
    pub accent: Color,
    /// Text and icons on `accent` (a gutter button under the pointer).
    pub on_accent: Color,
}

/// What a change is drawn in: its lines, what differs in them, and its mark at the ruler or where a side has none of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChangeColors {
    pub line: Color,
    pub word: Color,
    pub mark: Color,
}

impl CanvasColors {
    /// A change of a comparison.
    pub fn change(&self, kind: HunkKind) -> ChangeColors {
        ChangeColors { line: self.line(kind), word: self.word(kind), mark: self.mark(kind) }
    }

    /// One in three panes (#178): what is left to do in the colour of a conflict, what was a conflict in grey, and what git
    /// merged by itself as in any comparison, but paler.
    pub fn look(&self, look: Look) -> ChangeColors {
        let of = |base: Color, line: f32, word: f32, mark: f32| ChangeColors {
            line: base.with_alpha(line),
            word: base.with_alpha(word),
            mark: base.with_alpha(mark),
        };
        let paler = |kind: HunkKind| {
            let pale = |color: Color| color.with_alpha(color.a * 0.6);
            ChangeColors { line: pale(self.line(kind)), word: pale(self.word(kind)), mark: pale(self.mark(kind)) }
        };
        match look {
            Look::Modified => paler(HunkKind::Modified),
            Look::Added => paler(HunkKind::Added),
            Look::Deleted => paler(HunkKind::Deleted),
            Look::Conflict if self.dark => of(self.conflict, 0.22, 0.34, 0.9),
            Look::Conflict => of(self.conflict, 0.15, 0.24, 0.9),
            Look::Settled if self.dark => of(self.text, 0.08, 0.13, 0.35),
            Look::Settled => of(self.text, 0.06, 0.1, 0.35),
        }
    }

    pub fn line(&self, kind: HunkKind) -> Color {
        match kind {
            HunkKind::Modified => self.modified,
            HunkKind::Added => self.added,
            HunkKind::Deleted => self.deleted,
        }
    }

    pub fn word(&self, kind: HunkKind) -> Color {
        match kind {
            HunkKind::Modified => self.modified_word,
            HunkKind::Added => self.added_word,
            HunkKind::Deleted => self.deleted_word,
        }
    }

    pub fn mark(&self, kind: HunkKind) -> Color {
        match kind {
            HunkKind::Modified => self.modified_mark,
            HunkKind::Added => self.added_mark,
            HunkKind::Deleted => self.deleted_mark,
        }
    }

    pub fn token(&self, kind: TokenKind) -> Color {
        self.syntax[kind as usize]
    }

    /// One side of a scheme. The code sits on the window's colour, plain code in the editor's text colour.
    pub fn of(colors: &Colors, dark: bool) -> Self {
        let c = |slot: Slot| Color::rgba(colors[slot]);
        CanvasColors {
            background: c(Slot::Window),
            text: c(Slot::EditorText),
            gutter_text: c(Slot::LineNumber),
            gutter_text_strong: c(Slot::GutterIcon),
            // In `TokenKind` order.
            syntax: [
                c(Slot::EditorText),
                c(Slot::Keyword),
                c(Slot::String),
                c(Slot::Comment),
                c(Slot::Number),
                c(Slot::Annotation),
                c(Slot::Function),
                c(Slot::Constant),
                c(Slot::Tag),
                c(Slot::Attribute),
            ],
            modified: c(Slot::ModifiedLine),
            modified_word: c(Slot::ModifiedWord),
            modified_mark: c(Slot::ModifiedMark),
            added: c(Slot::AddedLine),
            added_word: c(Slot::AddedWord),
            added_mark: c(Slot::AddedMark),
            deleted: c(Slot::DeletedLine),
            deleted_word: c(Slot::DeletedWord),
            deleted_mark: c(Slot::DeletedMark),
            removed_line: c(Slot::RemovedLine),
            removed_word: c(Slot::RemovedWord),
            removed_mark: c(Slot::RemovedMark),
            conflict: c(Slot::GitConflicted),
            dark,
            selection: c(Slot::EditorSelection),
            search_match: c(Slot::SearchMatch),
            search_current: c(Slot::SearchCurrent),
            focus_line: c(Slot::CurrentLine),
            separator: c(Slot::Separator),
            ruler_thumb: c(Slot::RulerThumb),
            accent: c(Slot::Accent),
            on_accent: c(Slot::OnAccent),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Theme {
    pub dark: bool,
    /// Settings → Scroll bars → Prominent: thumbs wide and strong, as VS Code draws them.
    pub strong_scrollbars: bool,
    /// Font families picked in Settings for code and for terminals; None: the default monospace face.
    pub code_family: Option<Arc<str>>,
    pub terminal_family: Option<Arc<str>>,
    /// Interface font size / 13: lengths written for the default size grow with it.
    pub scale: f32,
    pub code_size: f32,
    pub window: Color,
    pub sidebar: Color,
    pub panel: Color,
    pub elevated: Color,
    pub border: Color,
    pub hairline: Color,
    pub text: Color,
    pub text2: Color,
    pub text3: Color,
    pub accent: Color,
    /// Text and icons on `accent`: white in DiffCode's own scheme, dark on Dracula's light purple.
    pub on_accent: Color,
    pub hover: Color,
    pub pressed: Color,
    pub selection: Color,
    pub chip: Color,
    pub added: Color,
    pub removed: Color,
    pub warning: Color,
    pub shadow: Color,
    /// A file's change, in lists and the file tree (added files use `added`).
    pub modified: Color,
    pub deleted: Color,
    pub renamed: Color,
    pub untracked: Color,
    pub conflicted: Color,
    /// Files Git ignores, in the file tree.
    pub ignored: Color,
    /// The commit graph's lanes.
    pub lanes: [Color; 8],
    pub canvas: CanvasColors,
    pub terminal: Palette,
}

pub const BASE_UI_SIZE: f32 = 13.0;

impl Theme {
    /// A prominent scroll bar's thumb: the faint `base` made strong enough to see at a glance, whatever the scheme.
    pub fn strong_thumb(base: Color, hot: bool) -> Color {
        let a = (base.a * 3.5).clamp(0.3, 0.45);
        base.with_alpha(if hot { (a + 0.15).min(0.7) } else { a })
    }

    /// The light or dark side of `spec`, at the interface and code sizes Settings picked.
    pub fn new(spec: &ThemeSpec, dark: bool, ui_size: f32, code_size: f32) -> Theme {
        let colors = spec.side(dark);
        let c = |slot: Slot| Color::rgba(colors[slot]);
        Theme {
            dark,
            strong_scrollbars: false,
            code_family: None,
            terminal_family: None,
            scale: ui_size / BASE_UI_SIZE,
            code_size,
            window: c(Slot::Window),
            sidebar: c(Slot::Sidebar),
            panel: c(Slot::Panel),
            elevated: c(Slot::Elevated),
            border: c(Slot::Border),
            hairline: c(Slot::Hairline),
            text: c(Slot::Text),
            text2: c(Slot::TextSecondary),
            text3: c(Slot::TextTertiary),
            accent: c(Slot::Accent),
            on_accent: c(Slot::OnAccent),
            hover: c(Slot::Hover),
            pressed: c(Slot::Pressed),
            selection: c(Slot::Selection),
            chip: c(Slot::Chip),
            added: c(Slot::GitAdded),
            removed: c(Slot::GitRemoved),
            warning: c(Slot::Warning),
            shadow: Color::hexa(0x000000, if dark { 0.45 } else { 0.18 }),
            modified: c(Slot::GitModified),
            deleted: c(Slot::GitDeleted),
            renamed: c(Slot::GitRenamed),
            untracked: c(Slot::GitUntracked),
            conflicted: c(Slot::GitConflicted),
            ignored: c(Slot::GitIgnored),
            lanes: [
                c(Slot::Lane1),
                c(Slot::Lane2),
                c(Slot::Lane3),
                c(Slot::Lane4),
                c(Slot::Lane5),
                c(Slot::Lane6),
                c(Slot::Lane7),
                c(Slot::Lane8),
            ],
            canvas: CanvasColors::of(colors, dark),
            terminal: Palette::of(colors),
        }
    }

    /// A length written for the default interface size, scaled, in whole DIPs.
    pub fn s(&self, v: f32) -> f32 {
        (v * self.scale).round()
    }

    /// The interface face at a size written for the default interface size.
    pub fn font(&self, size: f32) -> Font {
        Font::ui(size * self.scale)
    }

    pub fn font_w(&self, size: f32, weight: Weight) -> Font {
        Font::ui(size * self.scale).weight(weight)
    }

    /// The monospace face in the interface (hashes, paths in search results).
    pub fn mono(&self, size: f32) -> Font {
        Font::mono(size * self.scale)
    }

    pub fn code_font(&self) -> Font {
        Font::mono(self.code_size)
    }

    pub fn status(&self, kind: Option<ChangeKind>) -> Color {
        match kind {
            Some(ChangeKind::Modified) => self.modified,
            Some(ChangeKind::Added) => self.added,
            Some(ChangeKind::Deleted) => self.deleted,
            Some(ChangeKind::Renamed) => self.renamed,
            Some(ChangeKind::Untracked) => self.untracked,
            Some(ChangeKind::Conflicted) => self.conflicted,
            None => self.text,
        }
    }

    /// The colour of a commit graph lane (and of the gallery's badges).
    pub fn lane(&self, index: u32) -> Color {
        self.lanes[index as usize % self.lanes.len()]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme_file::{builtin, standard};

    #[test]
    fn each_scheme_has_a_light_and_a_dark_side() {
        let theme = |key: &str, dark| Theme::new(builtin(key).unwrap(), dark, 13.0, 13.0);
        assert_eq!(theme("default", false).window, Color::hex(0xFFFFFF));
        assert_eq!(theme("default", true).window, Color::hex(0x1E1F22));
        let (light, dark) = (theme("solarized", false), theme("solarized", true));
        assert_eq!(light.window, Color::hex(0xFDF6E3), "base3");
        assert_eq!(dark.window, Color::hex(0x002B36), "base03");
        assert_eq!(light.sidebar, Color::hex(0xEEE8D5), "base2");
        assert_eq!(dark.accent, Color::hex(0x268BD2));
        assert_eq!(light.status(Some(ChangeKind::Modified)), Color::hex(0x268BD2));
        assert_eq!(light.status(None), light.text);
        assert_eq!(light.lane(0), Color::hex(0x268BD2));
        for key in crate::theme_file::BUILTIN_KEYS {
            for dark in [false, true] {
                let t = theme(key, dark);
                assert_eq!(t.canvas.background, t.window, "the diff sits on the window's colour");
                assert_eq!(t.canvas.accent, t.accent);
                assert_eq!(t.dark, dark);
            }
        }
        assert_eq!(light.canvas.text, Color::hex(0x657B83), "base00");
        assert_eq!(dark.canvas.text, Color::hex(0x839496), "base0");
        assert_eq!(light.canvas.token(TokenKind::Keyword), Color::hex(0x859900), "keywords are green");
        assert_eq!(theme("default", false).canvas.removed_mark, Color::hex(0xE5534B));
        assert_eq!(theme("default", true).on_accent, Color::WHITE);
        // Dracula's light purple takes dark text; Alucard's dark purple light text.
        assert_eq!(theme("dracula", true).on_accent, Color::hex(0x282A36));
        assert_eq!(theme("dracula", false).on_accent, Color::hex(0xFFFBEB));
    }

    #[test]
    fn colours_with_alpha_keep_it() {
        let t = Theme::new(standard(), true, 13.0, 13.0);
        assert_eq!(t.hover, Color::rgba(0xFFFFFF0F));
        assert!((t.canvas.modified.a - 0.2).abs() < 0.002, "{:?}", t.canvas.modified);
        assert_eq!(t.terminal.selection, (0x2F65CA, 0x8C as f32 / 255.0));
    }

    #[test]
    fn a_strong_thumb_is_visible_whatever_the_scheme() {
        // The built-in schemes' faint thumbs (10 %, 12 %, Solarized's 16 %), a scheme with none, one already strong.
        for a in [0.1, 0.12, 0.16, 0.0, 0.9] {
            let base = Color { r: 0.0, g: 0.0, b: 0.0, a };
            assert!((0.3..=0.45).contains(&Theme::strong_thumb(base, false).a), "{a}");
            assert!(Theme::strong_thumb(base, true).a > Theme::strong_thumb(base, false).a);
        }
        let t = Theme::new(standard(), false, 13.0, 13.0);
        assert!(!t.strong_scrollbars, "standard scroll bars unless Settings says otherwise");
    }
}
