//! Editable text for filters, search boxes, dialogs and the commit message.

use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use diffcode_core::text_editing::{character_boundary, word_boundary};

use crate::geom::{Point, Rect};
use crate::input::{EditCommand, Event, Key};
use crate::paint::{CursorIcon, Font, Overflow, TextLayout, TextRequest, TextStyle};
use crate::ui::{Id, Response, Ui};
use crate::widgets::{scroll_area, Scroll};

/// Where text is copied to and pasted from.
pub trait Clipboard {
    fn get(&mut self) -> Option<String>;
    fn set(&mut self, text: &str);
    /// A picture on the clipboard (a screenshot), as PNG.
    fn image(&mut self) -> Option<Vec<u8>> {
        None
    }
    /// Files on the clipboard (copied in the file manager).
    fn files(&mut self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    /// Puts files on the clipboard, as a file manager's Copy does, so they can be pasted elsewhere.
    fn put_files(&mut self, _paths: &[std::path::PathBuf]) {}
}

/// Each character of a secret.
const DOT: &str = "•";

/// What a key press did to a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldOutcome {
    /// Not for this field.
    Ignored,
    /// Handled; the text is the same.
    Handled,
    Changed,
    /// Enter in a one-line field (Ctrl+Enter in a multi-line one).
    Submit,
    Cancel,
}

#[derive(Clone, Debug, Default)]
pub struct TextField {
    pub text: String,
    /// Byte offsets: where the caret is and where the selection started.
    pub caret: usize,
    pub anchor: usize,
    pub multiline: bool,
    /// Text to read, select and copy, not to change: typing, pasting, cutting and undo do nothing, and no caret shows.
    pub read_only: bool,
    /// A secret: shown as dots, and never copied or cut.
    pub masked: bool,
    scroll_x: f32,
    scroll_y: Scroll,
    /// The wheel or the bar moved the view: it stays there until the caret moves or the text changes (#184).
    scrolled: bool,
    preedit: Option<(String, Option<usize>)>,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// Since this instant the caret is shown solid (it blinks after).
    blink_from: Option<Instant>,
    layout: Option<Rc<dyn TextLayout>>,
    /// A click lands a frame later than the layout it was made on; this keeps a drag's anchor.
    dragging: bool,
}

impl std::fmt::Debug for dyn TextLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TextLayout")
    }
}

impl TextField {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn multiline() -> Self {
        TextField { multiline: true, ..Default::default() }
    }

    /// Several lines to select and copy from, such as a commit's message in the Log (#65).
    pub fn read_only() -> Self {
        TextField { multiline: true, read_only: true, ..Default::default() }
    }

    pub fn with_text(text: &str) -> Self {
        let mut f = TextField::default();
        f.set_text(text);
        f
    }

    /// Replaces the text, the caret at its end, everything selected when `select` is set.
    pub fn set_text(&mut self, text: &str) {
        self.text = text.to_string();
        self.caret = self.text.len();
        self.anchor = self.caret;
        self.scrolled = false;
        self.preedit = None;
        self.undo.clear();
        self.redo.clear();
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn is_composing(&self) -> bool {
        self.preedit.is_some()
    }

    /// Where the byte offset `at` of `text` is in what is shown: for a secret, a dot for each character.
    fn shown_offset(&self, text: &str, at: usize) -> usize {
        if self.masked {
            text[..at].chars().count() * DOT.len()
        } else {
            at
        }
    }

    /// The offset in the text for one in what is shown.
    fn text_offset(&self, shown: usize) -> usize {
        if self.masked {
            self.text.char_indices().nth(shown / DOT.len()).map_or(self.text.len(), |(at, _)| at)
        } else {
            shown.min(self.text.len())
        }
    }

    /// After every change and every move: the caret is solid again, and in view.
    fn touch(&mut self) {
        self.blink_from = Some(Instant::now());
        self.scrolled = false;
    }

    fn snapshot(&mut self) {
        self.undo.push((self.text.clone(), self.caret));
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    /// Replaces the selection with `s`.
    pub fn insert(&mut self, s: &str) {
        let s = if self.multiline { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.replace(['\r', '\n'], " ") };
        self.snapshot();
        let r = self.selection();
        self.text.replace_range(r.clone(), &s);
        self.caret = r.start + s.len();
        self.anchor = self.caret;
        self.touch();
    }

    fn delete_range(&mut self, r: std::ops::Range<usize>) -> bool {
        if r.is_empty() {
            return false;
        }
        self.snapshot();
        self.text.replace_range(r.clone(), "");
        self.caret = r.start;
        self.anchor = r.start;
        self.touch();
        true
    }

    fn move_to(&mut self, pos: usize, select: bool) {
        self.caret = pos.min(self.text.len());
        if !select {
            self.anchor = self.caret;
        }
        self.touch();
    }

    fn line_start(&self, pos: usize) -> usize {
        self.text[..pos].rfind('\n').map_or(0, |i| i + 1)
    }

    fn line_end(&self, pos: usize) -> usize {
        self.text[pos..].find('\n').map_or(self.text.len(), |i| pos + i)
    }

    /// One visual line up or down, keeping the caret's x, from the layout drawn last.
    fn vertical(&self, down: bool, lines: f32) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        let c = layout.caret(self.caret);
        let y = if down { c.top + c.height * (lines - 1.0) + c.height * 1.5 } else { c.top - c.height * (lines - 1.0) - c.height * 0.5 };
        if y < 0.0 {
            return Some(0);
        }
        if y > layout.size().h {
            return Some(self.text.len());
        }
        Some(layout.hit_test(Point::new(c.x, y)).min(self.text.len()))
    }

    pub fn command(&mut self, cmd: EditCommand, clipboard: &mut dyn Clipboard) -> FieldOutcome {
        use EditCommand::*;
        if self.read_only && matches!(cmd, Backspace { .. } | Delete { .. } | Cut | Paste | Undo | Redo | Newline) {
            return FieldOutcome::Handled;
        }
        if self.masked && matches!(cmd, Copy | Cut) {
            return FieldOutcome::Handled;
        }
        let before = self.text.len();
        let changed = match cmd {
            Left { word, select } => {
                let r = self.selection();
                let to = if !select && !r.is_empty() {
                    r.start
                } else if word {
                    word_boundary(&self.text, self.caret, false)
                } else {
                    character_boundary(&self.text, self.caret, false)
                };
                self.move_to(to, select);
                false
            }
            Right { word, select } => {
                let r = self.selection();
                let to = if !select && !r.is_empty() {
                    r.end
                } else if word {
                    word_boundary(&self.text, self.caret, true)
                } else {
                    character_boundary(&self.text, self.caret, true)
                };
                self.move_to(to, select);
                false
            }
            Up { select } | PageUp { select } if self.multiline => {
                let lines = if matches!(cmd, PageUp { .. }) { 10.0 } else { 1.0 };
                let to = self.vertical(false, lines).unwrap_or(0);
                self.move_to(to, select);
                false
            }
            Down { select } | PageDown { select } if self.multiline => {
                let lines = if matches!(cmd, PageDown { .. }) { 10.0 } else { 1.0 };
                let to = self.vertical(true, lines).unwrap_or(self.text.len());
                self.move_to(to, select);
                false
            }
            Home { select } => {
                let to = if self.multiline { self.line_start(self.caret) } else { 0 };
                self.move_to(to, select);
                false
            }
            End { select } => {
                let to = if self.multiline { self.line_end(self.caret) } else { self.text.len() };
                self.move_to(to, select);
                false
            }
            DocStart { select } => {
                self.move_to(0, select);
                false
            }
            DocEnd { select } => {
                self.move_to(self.text.len(), select);
                false
            }
            Backspace { word } => {
                let r = self.selection();
                let r = if !r.is_empty() {
                    r
                } else if word {
                    word_boundary(&self.text, self.caret, false)..self.caret
                } else {
                    character_boundary(&self.text, self.caret, false)..self.caret
                };
                self.delete_range(r)
            }
            Delete { word } => {
                let r = self.selection();
                let r = if !r.is_empty() {
                    r
                } else if word {
                    self.caret..word_boundary(&self.text, self.caret, true)
                } else {
                    self.caret..character_boundary(&self.text, self.caret, true)
                };
                self.delete_range(r)
            }
            SelectAll => {
                self.select_all();
                false
            }
            Copy => {
                let r = self.selection();
                if !r.is_empty() {
                    clipboard.set(&self.text[r]);
                }
                false
            }
            Cut => {
                let r = self.selection();
                if !r.is_empty() {
                    clipboard.set(&self.text[r.clone()]);
                }
                self.delete_range(r)
            }
            Paste => match clipboard.get() {
                Some(s) if !s.is_empty() => {
                    self.insert(&s);
                    true
                }
                _ => false,
            },
            Undo => match self.undo.pop() {
                Some((text, caret)) => {
                    self.redo.push((std::mem::replace(&mut self.text, text), self.caret));
                    self.move_to(caret, false);
                    true
                }
                None => false,
            },
            Redo => match self.redo.pop() {
                Some((text, caret)) => {
                    self.undo.push((std::mem::replace(&mut self.text, text), self.caret));
                    self.move_to(caret, false);
                    true
                }
                None => false,
            },
            Newline if self.multiline => {
                self.insert("\n");
                true
            }
            Newline => return FieldOutcome::Submit,
            _ => return FieldOutcome::Ignored,
        };
        if changed || self.text.len() != before {
            FieldOutcome::Changed
        } else {
            FieldOutcome::Handled
        }
    }

    /// Takes a keyboard or text event while the field has the focus.
    pub fn handle(&mut self, event: &Event, clipboard: &mut dyn Clipboard) -> FieldOutcome {
        match event {
            Event::Key { key: Key::Escape, .. } if self.preedit.is_none() => FieldOutcome::Cancel,
            Event::Key { key: Key::Enter, mods, .. } if self.multiline && mods.ctrl => FieldOutcome::Submit,
            Event::Key { key, mods, .. } => {
                if self.preedit.is_some() {
                    return FieldOutcome::Handled;
                }
                match EditCommand::from_key(*key, *mods) {
                    Some(EditCommand::Tab { .. }) => FieldOutcome::Ignored,
                    Some(cmd) => self.command(cmd, clipboard),
                    None => FieldOutcome::Ignored,
                }
            }
            Event::Text(_) | Event::Preedit { .. } if self.read_only => FieldOutcome::Handled,
            Event::Text(s) => {
                self.preedit = None;
                let s: String = s.chars().filter(|c| !c.is_control() || (*c == '\n' && self.multiline)).collect();
                if s.is_empty() {
                    return FieldOutcome::Handled;
                }
                self.insert(&s);
                FieldOutcome::Changed
            }
            Event::Preedit { text, caret } => {
                self.preedit = (!text.is_empty()).then(|| (text.clone(), *caret));
                self.touch();
                FieldOutcome::Handled
            }
            _ => FieldOutcome::Ignored,
        }
    }

    /// Draws the field in `rect` (its box included) and handles the mouse. Clicking it takes the focus.
    pub fn show(&mut self, ui: &mut Ui, id: Id, rect: Rect, placeholder: &str, font: Font) -> Response {
        let t = ui.theme;
        let focused = ui.has_focus(id);
        let r = ui.interact(id, rect);
        if r.hovered || r.dragging {
            ui.set_cursor(CursorIcon::Text);
        }
        let radius = t.s(5.0);
        ui.round(rect, radius, t.window);
        let border = if focused { t.accent } else { t.hairline.lerp(t.text3, 0.3) };
        ui.painter.stroke_round_rect(rect.inset(0.5), radius, if focused { 1.5 } else { 1.0 }, border);
        let pad = t.s(8.0);
        let inner = if self.multiline { rect.inset_xy(pad, t.s(6.0)) } else { rect.inset_xy(pad, 0.0) };
        self.draw_text(ui, id, inner, placeholder, font, focused, &r);
        r
    }

    /// Draws just the text, selection and caret in `inner` (for fields with their own box), handling the mouse.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(&mut self, ui: &mut Ui, id: Id, inner: Rect, placeholder: &str, font: Font, focused: bool, r: &Response) {
        let t = ui.theme;
        if r.pressed && !focused {
            ui.focus(id);
        }
        let focused = ui.has_focus(id);
        if focused {
            ui.mark_text_input(id);
        }
        // What is shown: the text with any composition in it.
        let (display, pre_range) = match &self.preedit {
            Some((p, _)) => {
                let mut s = self.text.clone();
                let at = self.caret.min(s.len());
                s.insert_str(at, p);
                (s, Some(at..at + p.len()))
            }
            None => (self.text.clone(), None),
        };
        let dots = self.masked.then(|| DOT.repeat(display.chars().count()));
        let pre_range = pre_range.map(|r| self.shown_offset(&display, r.start)..self.shown_offset(&display, r.end));
        let mut style = TextStyle::new(font);
        if self.multiline {
            style.max_width = Some(inner.w.max(1.0));
            style.overflow = Overflow::Wrap;
        }
        let layout =
            ui.layout(TextRequest { text: Arc::from(dots.as_deref().unwrap_or(&display)), style, runs: Vec::new(), bold_ranges: Vec::new() });
        if self.preedit.is_none() {
            self.layout = Some(layout.clone());
        }
        let size = layout.size();
        let caret_byte = match (&self.preedit, &pre_range) {
            (Some((_, Some(c))), Some(range)) if !self.masked => range.start + c,
            (Some(_), Some(range)) => range.end,
            _ => self.shown_offset(&self.text, self.caret),
        };
        let caret = layout.caret(caret_byte.min(dots.as_ref().unwrap_or(&display).len()));

        // Keep the caret in view, unless the wheel left it.
        if self.multiline {
            if !self.scrolled {
                self.scroll_y.reveal(caret.top, caret.height, inner.h);
            }
            self.scroll_y.clamp(size.h, inner.h);
            // A field that shows all of its text leaves the wheel to what it is in. The bar is in the margin every box
            // has right of its text.
            if size.h > inner.h + 0.5 {
                let area = inner.with_w(inner.w + t.s(9.0));
                self.scrolled |= scroll_area(ui, id.with("scroll"), area, size.h, &mut self.scroll_y);
            }
        } else {
            let view = inner.w - 2.0;
            if caret.x < self.scroll_x {
                self.scroll_x = caret.x;
            } else if caret.x > self.scroll_x + view {
                self.scroll_x = caret.x - view;
            }
            self.scroll_x = self.scroll_x.clamp(0.0, (size.w - view).max(0.0));
        }
        let origin = if self.multiline {
            Point::new(inner.x, inner.y - self.scroll_y.offset)
        } else {
            Point::new(inner.x - self.scroll_x, inner.y + ((inner.h - size.h) / 2.0).round())
        };

        // Mouse: place the caret, drag to select, double-click a word, triple-click everything.
        if self.preedit.is_none() {
            let local = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
            if r.pressed {
                let at = self.text_offset(layout.hit_test(local(ui.mouse())));
                if r.triple_clicked || (self.masked && r.double_clicked) {
                    self.select_all();
                } else if r.double_clicked {
                    self.anchor = word_boundary(&self.text, character_boundary(&self.text, at, true), false).min(at);
                    self.caret = word_boundary(&self.text, self.anchor, true);
                } else {
                    self.caret = at;
                    if !r.mods.shift {
                        self.anchor = at;
                    }
                    self.dragging = true;
                }
                self.touch();
            } else if r.dragging && self.dragging {
                let at = self.text_offset(layout.hit_test(local(ui.mouse())));
                // Past the edge the view follows again, also after the wheel turned on the way.
                self.scrolled &= at == self.caret;
                self.caret = at;
            } else if !r.dragging {
                self.dragging = false;
            }
        }

        ui.push_clip(inner.inset_xy(-1.0, 0.0));
        if display.is_empty() {
            ui.label(inner.with_h(if self.multiline { font.size * 1.4 } else { inner.h }), placeholder, font, t.text3);
        }
        let sel = self.selection();
        if focused && !sel.is_empty() && self.preedit.is_none() {
            let sel = self.shown_offset(&self.text, sel.start)..self.shown_offset(&self.text, sel.end);
            for rr in layout.range_rects(sel) {
                ui.fill(rr.offset(origin.x, origin.y), t.canvas.selection);
            }
        }
        ui.painter.text(layout.as_ref(), origin, t.text);
        if let Some(range) = pre_range {
            for rr in layout.range_rects(range) {
                let y = origin.y + rr.bottom() - 1.0;
                ui.fill(Rect::new(origin.x + rr.x, y, rr.w, 1.0), t.text);
            }
        }
        if focused && !self.read_only {
            let elapsed = self.blink_from.map_or(Duration::ZERO, |b| b.elapsed());
            let period = Duration::from_millis(530);
            let on = (elapsed.as_millis() / period.as_millis()).is_multiple_of(2);
            let caret_rect = Rect::new((origin.x + caret.x).round(), origin.y + caret.top, t.s(1.5).max(1.0), caret.height);
            if on {
                ui.fill(caret_rect, t.text);
            }
            ui.repaint_after(period - Duration::from_millis((elapsed.as_millis() % period.as_millis()) as u64));
            // With the caret scrolled away, the input method's window opens at the edge it went past.
            let y = if self.multiline { caret_rect.y.clamp(inner.y, (inner.bottom() - caret_rect.h).max(inner.y)) } else { caret_rect.y };
            ui.st.ime_area = Some(Rect { y, ..caret_rect });
        }
        ui.pop_clip();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::Size;
    use crate::input::{Modifiers, MouseButton};
    use crate::markdown::export::NoPainter;
    use crate::paint::{Backend, Caret, FontMetrics, ImageSource};
    use crate::theme::Theme;
    use crate::ui::UiState;

    struct Board(Option<String>);
    impl Clipboard for Board {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }

    fn key(k: Key, mods: Modifiers) -> Event {
        Event::Key { key: k, mods, repeat: false }
    }

    #[test]
    fn a_secret_is_typed_and_pasted_but_never_copied() {
        let mut board = Board(Some("sk-é1".into()));
        let mut f = TextField { masked: true, ..Default::default() };
        f.handle(&key(Key::Char('v'), Modifiers::CTRL), &mut board);
        assert_eq!(f.text, "sk-é1");
        board.0 = None;
        f.select_all();
        f.handle(&key(Key::Char('c'), Modifiers::CTRL), &mut board);
        f.handle(&key(Key::Char('x'), Modifiers::CTRL), &mut board);
        assert_eq!((f.text.as_str(), board.0.as_deref()), ("sk-é1", None));
        // A dot for each character, whatever its size, both ways.
        assert_eq!(f.shown_offset("sk-é1", 5), 4 * DOT.len());
        assert_eq!(f.text_offset(4 * DOT.len()), 5);
        assert_eq!(f.text_offset(99), f.text.len());
    }

    #[test]
    fn edits_like_a_windows_field() {
        let mut board = Board(None);
        let mut f = TextField::with_text("hello world");
        f.handle(&key(Key::Backspace, Modifiers::CTRL), &mut board);
        assert_eq!(f.text, "hello ");
        f.handle(&Event::Text("你好".into()), &mut board);
        assert_eq!(f.text, "hello 你好");
        f.handle(&key(Key::Left, Modifiers::SHIFT), &mut board);
        f.handle(&key(Key::Char('x'), Modifiers::CTRL), &mut board);
        assert_eq!(f.text, "hello 你");
        assert_eq!(board.0.as_deref(), Some("好"));
        f.handle(&key(Key::Char('z'), Modifiers::CTRL), &mut board);
        assert_eq!(f.text, "hello 你好");
        f.handle(&key(Key::Home, Modifiers::NONE), &mut board);
        f.handle(&key(Key::Char('v'), Modifiers::CTRL), &mut board);
        assert_eq!(f.text, "好hello 你好");
        assert_eq!(f.handle(&key(Key::Enter, Modifiers::NONE), &mut board), FieldOutcome::Submit);
        assert_eq!(f.handle(&key(Key::Escape, Modifiers::NONE), &mut board), FieldOutcome::Cancel);
    }

    #[test]
    fn read_only_text_selects_and_copies_but_does_not_change() {
        let mut board = Board(Some("pasted".into()));
        let mut f = TextField::read_only();
        f.set_text("Fix the build\n\nIt broke on Linux");
        for event in [
            Event::Text("x".into()),
            key(Key::Backspace, Modifiers::NONE),
            key(Key::Enter, Modifiers::NONE),
            key(Key::Char('v'), Modifiers::CTRL),
            key(Key::Char('x'), Modifiers::CTRL),
        ] {
            assert_eq!(f.handle(&event, &mut board), FieldOutcome::Handled);
        }
        assert_eq!(f.text, "Fix the build\n\nIt broke on Linux");
        f.handle(&key(Key::Home, Modifiers::NONE), &mut board);
        f.handle(&key(Key::Left, Modifiers::SHIFT), &mut board);
        assert_eq!(f.handle(&key(Key::Char('c'), Modifiers::CTRL), &mut board), FieldOutcome::Handled);
        assert_eq!(board.0.as_deref(), Some("\n"));
        f.handle(&key(Key::Char('a'), Modifiers::CTRL), &mut board);
        f.handle(&key(Key::Char('c'), Modifiers::CTRL), &mut board);
        assert_eq!(board.0.as_deref(), Some("Fix the build\n\nIt broke on Linux"));
    }

    /// Text whose characters are 5 wide and whose lines are 10 tall.
    struct Lines(String);

    impl TextLayout for Lines {
        fn size(&self) -> Size {
            Size::new(100.0, self.line_count() as f32 * 10.0)
        }
        fn baseline(&self) -> f32 {
            8.0
        }
        fn line_count(&self) -> usize {
            self.0.split('\n').count()
        }
        fn is_truncated(&self) -> bool {
            false
        }
        fn hit_test(&self, p: Point) -> usize {
            let line = ((p.y / 10.0).max(0.0) as usize).min(self.line_count() - 1);
            self.0.split('\n').take(line).map(|l| l.len() + 1).sum()
        }
        fn caret(&self, byte: usize) -> Caret {
            let before = &self.0[..byte];
            let start = before.rfind('\n').map_or(0, |i| i + 1);
            Caret { x: (byte - start) as f32 * 5.0, top: before.matches('\n').count() as f32 * 10.0, height: 10.0 }
        }
        fn range_rects(&self, _: std::ops::Range<usize>) -> Vec<Rect> {
            Vec::new()
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    impl Backend for Lines {
        fn layout(&self, request: &TextRequest) -> Rc<dyn TextLayout> {
            Rc::new(Lines(request.text.to_string()))
        }
        fn metrics(&self, font: Font) -> FontMetrics {
            FontMetrics { ascent: 8.0, descent: 2.0, char_width: font.size / 2.0 }
        }
        fn image_size(&self, _: &ImageSource) -> Option<Size> {
            None
        }
    }

    /// A field of 100 x 50 in an area that scrolls too.
    struct Window {
        field: TextField,
        st: UiState,
        theme: Theme,
        /// The wheel the area around the field got.
        outside: f32,
    }

    impl Window {
        fn new(lines: usize) -> Window {
            let mut field = TextField::multiline();
            field.set_text(&vec!["line"; lines].join("\n"));
            let theme = Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
            let mut window = Window { field, st: UiState::default(), theme, outside: 0.0 };
            window.frame(None);
            window.frame(None);
            window
        }

        /// How far down the field is after a frame with `event`.
        fn frame(&mut self, event: Option<Event>) -> f32 {
            if let Some(event) = &event {
                self.st.observe(event);
            }
            let (id, rect) = (Id::new("field"), Rect::new(0.0, 0.0, 100.0, 50.0));
            let (mut painter, backend) = (NoPainter, Lines(String::new()));
            let mut ui = Ui::begin(&mut self.st, &mut painter, &backend, &self.theme, event.clone(), Size::new(200.0, 100.0));
            ui.focus(id);
            if let Some(event) = &event {
                self.field.handle(event, &mut Board(None));
            }
            self.outside += ui.scroll_target(Id::new("outside"), Rect::new(0.0, 0.0, 200.0, 100.0)).map_or(0.0, |d| d.y);
            let r = ui.interact(id, rect);
            self.field.draw_text(&mut ui, id, rect, "", self.theme.font(12.0), true, &r);
            ui.finish();
            self.field.scroll_y.offset
        }

        fn wheel(&mut self, y: f32) -> f32 {
            self.frame(Some(Event::Wheel { pos: Point::new(50.0, 25.0), delta: Point::new(0.0, y), mods: Modifiers::NONE }));
            self.frame(None);
            self.frame(None)
        }

        /// The left button down at `at`, moved to `to` and let go.
        fn drag(&mut self, at: Point, to: Point) -> f32 {
            self.frame(Some(Event::MouseMove(at)));
            self.frame(None);
            self.frame(Some(Event::MouseDown { pos: at, button: MouseButton::Left, clicks: 1, mods: Modifiers::NONE }));
            self.frame(Some(Event::MouseMove(to)));
            self.frame(None);
            self.frame(Some(Event::MouseUp { pos: to, button: MouseButton::Left, mods: Modifiers::NONE }));
            self.frame(None)
        }
    }

    #[test]
    fn the_wheel_leaves_the_caret_until_it_moves() {
        let mut w = Window::new(30);
        // After its text a field shows the caret, at the end.
        assert_eq!(w.frame(None), 250.0);
        assert_eq!(w.wheel(-100.0), 150.0);
        // Copying changes nothing; the input method's window stays inside the field.
        assert_eq!(w.frame(Some(key(Key::Char('c'), Modifiers::CTRL))), 150.0);
        assert_eq!(w.st.ime_area.map(|r| r.y), Some(40.0));
        // Typing and moving bring the caret back.
        assert_eq!(w.frame(Some(Event::Text("x".into()))), 250.0);
        assert_eq!(w.wheel(-1000.0), 0.0);
        assert_eq!(w.frame(Some(key(Key::Left, Modifiers::NONE))), 250.0);
        assert_eq!(w.wheel(-1000.0), 0.0);
        assert_eq!(w.frame(Some(Event::Preedit { text: "ni".into(), caret: Some(2) })), 250.0);
        assert_eq!(w.frame(Some(Event::Preedit { text: String::new(), caret: None })), 250.0);
        // So does another text.
        assert_eq!(w.wheel(-1000.0), 0.0);
        w.field.set_text(&vec!["other"; 20].join("\n"));
        assert_eq!(w.frame(None), 150.0);
    }

    #[test]
    fn the_mouse_scrolls_a_field_by_its_bar_and_past_its_edge() {
        let mut w = Window::new(30);
        assert_eq!(w.wheel(-150.0), 100.0);
        // A click puts the caret in the line under it, and the view stays.
        assert_eq!(w.drag(Point::new(10.0, 25.0), Point::new(10.0, 25.0)), 100.0);
        assert_eq!(w.field.caret, 12 * "line\n".len());
        // The bar is right of the text; it leaves the caret as the wheel does.
        let to = w.drag(Point::new(105.0, 25.0), Point::new(105.0, 0.0));
        assert_eq!((to, w.field.caret), (0.0, 12 * "line\n".len()));
        // A selection drawn past the lower edge takes the view along.
        let to = w.drag(Point::new(10.0, 25.0), Point::new(10.0, 75.0));
        assert!(to > 0.0 && w.field.selection().len() > 3 * "line\n".len(), "{to} {:?}", w.field.selection());
    }

    #[test]
    fn a_field_that_shows_all_its_text_leaves_the_wheel_to_what_it_is_in() {
        let mut w = Window::new(3);
        assert_eq!((w.wheel(30.0), w.outside), (0.0, 30.0));
        let mut w = Window::new(30);
        assert_eq!((w.wheel(-30.0), w.outside), (220.0, 0.0));
    }

    #[test]
    fn composition_does_not_touch_the_text() {
        let mut board = Board(None);
        let mut f = TextField::with_text("a");
        f.handle(&Event::Preedit { text: "ni".into(), caret: Some(2) }, &mut board);
        assert_eq!(f.text, "a");
        assert!(f.is_composing());
        f.handle(&Event::Text("你".into()), &mut board);
        assert_eq!(f.text, "a你");
        assert!(!f.is_composing());
    }
}
