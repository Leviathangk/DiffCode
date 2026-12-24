//! A file in conflict in three panes (#178): HEAD's version, the result, which is typed into, and the incoming version.
//!
//! The canvas that has the document shows the first two of them as it shows any comparison. The third has a canvas of its own
//! with the result on its left once more, so that what joins those two is drawn, dragged and clicked there the same way; the
//! result itself is drawn by the first one alone. The third text, `DiffDocument::incoming`, stays with the document and is
//! lent to that canvas for as long as it is asked for something (`with_incoming`). Both scroll as one: the two documents
//! have the same rows to scroll through.

use std::collections::HashMap;
use std::ops::Range;

use super::{CanvasAction, CodeCanvas, Drag, Scroll, TextSel, ARROW_ROOM, CONNECTOR, RULER};
use crate::core::diff::{DiffDocument, Side};
use crate::core::editor_session::Selection;
use crate::core::lang::l;
use crate::core::remote::ConflictSide;
use crate::core::text_editing::TextPosition;
use crate::core::three_way::Answer;
use crate::core::three_way_text::{Changes, Decision, ThreeWayText};
use crate::geom::{Point, Rect};
use crate::input::{EditCommand, Key, Modifiers};
use crate::paint::{CursorIcon, Placement, VectorPath};
use crate::text_field::Clipboard;
use crate::theme::{CanvasColors, ChangeColors};
use crate::ui::{Id, Ui};

/// HEAD's version, the result and the incoming one share the room evenly until a strip between them is dragged.
const EVEN: (f32, f32) = (1.0 / 3.0, 1.0 / 3.0);

/// What a canvas keeps for three panes beside the document.
pub(super) struct ThreePanes {
    /// The canvas of the incoming version, which has its document only while it is asked for something.
    incoming: Option<Box<CodeCanvas>>,
    /// This is that canvas.
    is_incoming: bool,
    /// The incoming version was clicked last: what is selected in it is what gets copied, and nothing typed goes into the
    /// result. In the canvas of that version: it was clicked just now.
    pub is_active: bool,
    /// How much of the room HEAD's version takes, and the incoming one; the result has the rest.
    shares: (f32, f32),
    /// How wide HEAD's version is.
    pub first_width: f32,
    /// What the strip in this canvas was just dragged to.
    pub border: Option<Border>,
    /// What the canvas of the incoming version is told: how far all three texts scroll sideways, and whether the result can be
    /// typed into.
    max_x: f32,
    is_editable: bool,
    /// The buttons in view, relative to the canvas, and the one the mouse is over.
    buttons: Vec<(Rect, AnswerButton)>,
    hovered: Option<AnswerButton>,
}

impl Default for ThreePanes {
    fn default() -> Self {
        ThreePanes {
            incoming: None,
            is_incoming: false,
            is_active: false,
            shares: EVEN,
            first_width: 0.0,
            border: None,
            max_x: 0.0,
            is_editable: false,
            buttons: Vec::new(),
            hovered: None,
        }
    }
}

/// Where a strip between two panes goes: it starts at this place of the canvas it is in, or the three share the room evenly.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Border {
    To(f32),
    Even,
}

/// A button on a conflict: a side's lines go into the result, or stay out of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AnswerButton {
    conflict: usize,
    takes: bool,
}

impl CodeCanvas {
    // MARK: The two canvases

    /// What goes for all three texts, and which side this canvas shows beside the result; None but in three panes.
    pub(super) fn merge(&self) -> Option<(&ThreeWayText, ConflictSide)> {
        let three = self.doc.as_ref()?.three_way.as_deref()?;
        Some((three, if self.three.is_incoming { ConflictSide::Theirs } else { ConflictSide::Ours }))
    }

    pub(super) fn shows_incoming(&self) -> bool {
        self.three.is_incoming
    }

    /// The result is what this pane shows.
    pub(super) fn is_result(&self, pane: Side) -> bool {
        self.merge().is_some_and(|(_, side)| pane == if side == ConflictSide::Ours { Side::Right } else { Side::Left })
    }

    /// The ruler is at the right end of all there is.
    pub(super) fn has_ruler(&self) -> bool {
        !matches!(self.merge(), Some((_, ConflictSide::Ours)))
    }

    /// One bar moves all three texts sideways.
    pub(super) fn has_sideways_bar(&self) -> bool {
        !self.shows_incoming() && self.max_x() > 0.0
    }

    /// There is another document, or none.
    pub(super) fn update_panes(&mut self) {
        self.three.is_active = false;
        self.three.border = None;
        self.three.buttons.clear();
        self.three.hovered = None;
        if self.merge().is_none() {
            self.three.incoming = None;
            return;
        }
        let canvas = self.three.incoming.get_or_insert_with(|| {
            let mut canvas = CodeCanvas::new();
            canvas.three.is_incoming = true;
            Box::new(canvas)
        });
        canvas.selection = None;
        canvas.drag = Drag::None;
        canvas.matches_by_line = Default::default();
    }

    /// Asks the canvas of the incoming version for something, with its document lent to it and scrolled to where this one is;
    /// it may scroll both. None where there is none.
    fn with_incoming<R>(&mut self, ask: impl FnOnce(&mut CodeCanvas) -> R) -> Option<R> {
        let (max_x, is_editable) = (self.max_x(), self.editor.is_some());
        let doc = self.doc.as_mut()?;
        let canvas = self.three.incoming.as_deref_mut()?;
        let mut incoming = doc.incoming.take()?;
        incoming.three_way = doc.three_way.take();
        canvas.doc = Some(*incoming);
        canvas.origin = self.origin;
        (canvas.three.max_x, canvas.three.is_editable) = (max_x, is_editable);
        let answer = ask(canvas);
        if let Some(mut incoming) = canvas.doc.take() {
            doc.three_way = incoming.three_way.take();
            doc.incoming = Some(Box::new(incoming));
        }
        if canvas.origin != self.origin {
            self.origin = canvas.origin;
            self.animation = None;
        }
        Some(answer)
    }

    // MARK: How they share the room

    /// The least a pane keeps: its line numbers and a few characters.
    fn least_pane(&self, room: f32) -> f32 {
        let theirs = self.doc.as_ref().and_then(|d| d.incoming.as_ref()).map_or(0, |d| Self::digits(d.right.len()));
        let gutter = self.width_of_digits(self.gutter_digits().max(theirs)) + ARROW_ROOM;
        (room / 3.0).floor().min(gutter + 80.0)
    }

    /// Where HEAD's version ends in a canvas `width` wide, and where the result does: the titles above the panes follow them.
    /// None but in three panes.
    pub fn borders_in(&self, width: f32) -> Option<(f32, f32)> {
        self.merge()?;
        let room = (width - RULER - CONNECTOR * 2.0).max(0.0);
        let least = self.least_pane(room);
        let ours = (room * self.three.shares.0).round().max(least).min(room - least * 2.0);
        let theirs = (room * self.three.shares.1).round().max(least).min(room - ours - least);
        Some((ours, (width - RULER - CONNECTOR - theirs).max(0.0)))
    }

    /// Whether a canvas `width` wide has room for three panes with some code in each.
    pub fn fits_three_panes(&self, width: f32) -> bool {
        let character = self.font().char_width;
        width >= 3.0 * (4.0 * character + 30.0 + 24.0 * character) + CONNECTOR * 2.0 + RULER
    }

    /// Where this canvas goes in `rect`: the incoming version's has the right end of it, from where the result ends, with the
    /// strip between those two and the ruler.
    pub(super) fn place_panes(&mut self, rect: Rect) -> Rect {
        let Some((ours, end)) = self.borders_in(rect.w) else { return rect };
        self.three.first_width = ours;
        if let Some(canvas) = &mut self.three.incoming {
            canvas.bounds = Rect::new(rect.x + end, rect.y, rect.w - end, rect.h);
            canvas.font = self.font;
            canvas.colors.clone_from(&self.colors);
        }
        Rect::new(rect.x, rect.y, end, rect.h)
    }

    /// The strips were dragged: the one in this canvas (`first`), or the one in the incoming version's. The pane beyond the
    /// result keeps its width.
    fn move_borders(&mut self, first: Option<Border>, second: Option<Border>) {
        let Some(incoming) = self.three.incoming.as_ref().map(|c| c.bounds).filter(|_| first.is_some() || second.is_some()) else { return };
        let whole = Rect::new(self.bounds.x, self.bounds.y, self.bounds.w + incoming.w, self.bounds.h);
        let room = whole.w - RULER - CONNECTOR * 2.0;
        if room <= 0.0 {
            return;
        }
        let least = self.least_pane(room);
        let theirs = incoming.w - RULER - CONNECTOR;
        let share = |width: f32, other: f32| width.max(least).min(room - other - least) / room;
        for border in [first, second].into_iter().flatten() {
            match border {
                Border::Even => self.three.shares = EVEN,
                Border::To(x) if first.is_some() => self.three.shares.0 = share(x, theirs),
                Border::To(x) => self.three.shares.1 = share(theirs - x, self.three.first_width),
            }
        }
        self.bounds = self.place_panes(whole);
        self.clamp_scroll();
    }

    /// The widest line of the incoming version and the room it has, for how far all three texts scroll sideways: that is one
    /// distance, by the widest line of any of them and the narrowest pane.
    pub(super) fn incoming_columns(&self) -> (usize, f32) {
        let incoming = self.doc.as_ref().and_then(|d| d.incoming.as_ref());
        let (Some(doc), Some(canvas)) = (incoming, &self.three.incoming) else { return (0, f32::INFINITY) };
        let gutter = self.width_of_digits(Self::digits(doc.right.len())) + ARROW_ROOM;
        (doc.right.max_columns(), (canvas.bounds.w - RULER - CONNECTOR - gutter).max(0.0))
    }

    /// In the canvas of the incoming version: what the other one found.
    pub(super) fn shared_max_x(&self) -> Option<f32> {
        self.shows_incoming().then_some(self.three.max_x)
    }

    // MARK: The mouse

    /// The mouse over the incoming version, and over the buttons of both sides, once it was seen to over the other two panes.
    pub(super) fn handle_panes(&mut self, ui: &mut Ui, id: Id, focused: bool) {
        let Some(rect) = self.three.incoming.as_ref().map(|c| c.bounds) else { return };
        let r = ui.interact(id.with("incoming"), rect);
        if r.pressed {
            self.end_typing();
        }
        self.with_incoming(|canvas| canvas.handle_mouse(ui, id, &r, focused));
        let Some(canvas) = self.three.incoming.as_deref_mut() else { return };
        self.actions.append(&mut canvas.actions);
        if r.secondary {
            self.context_location = canvas.context_location.take();
        }
        if std::mem::take(&mut canvas.three.is_active) {
            self.three.is_active = true;
            // One pane at a time has something selected. The caret stays in the result.
            self.selection = self.selection.filter(|s| s.pane == Side::Right).map(|s| TextSel::caret(s.pane, s.head));
        }
        let second = canvas.three.border.take();
        let first = self.three.border.take();
        self.move_borders(first, second);
        self.press_buttons(ui, id);
    }

    /// A click ends whatever an input method was composing, wherever it goes.
    fn end_typing(&mut self) {
        self.commit_composition();
        if let Some(e) = self.editor.as_mut() {
            e.close_group();
        }
        self.goal_x = None;
    }

    /// The file was read again while the incoming version had the keyboard, which it keeps.
    pub fn read_incoming(&mut self) {
        self.three.is_active = self.three.incoming.is_some();
    }

    /// Text of this canvas was clicked, or the caret moved in it: what is selected in the other one is not any more, and the
    /// keyboard is here.
    pub(super) fn take_keyboard(&mut self) {
        self.three.is_active = self.three.is_incoming;
        if let Some(canvas) = &mut self.three.incoming {
            canvas.selection = None;
        }
    }

    // MARK: The buttons

    /// Lays out the buttons of the conflicts in view that a side is yet to be decided about, on both sides.
    pub(super) fn layout_answers(&mut self, scroll: &Scroll) {
        self.layout_side(scroll);
        self.with_incoming(|canvas| {
            let scroll = canvas.resolve();
            canvas.layout_side(&scroll);
        });
    }

    /// On the ribbon of a conflict one button takes the side's lines into the result, beside the result, and one leaves them
    /// out, beside the side's own text.
    fn layout_side(&mut self, scroll: &Scroll) {
        self.three.buttons.clear();
        let is_editable = if self.shows_incoming() { self.three.is_editable } else { self.editor.is_some() };
        let (Some(doc), Some((three, side)), true) = (&self.doc, self.merge(), is_editable) else { return };
        let (lh, h, size) = (self.lh(), self.bounds.h, self.revert_size());
        let is_ours = side == ConflictSide::Ours;
        let (near, far) = ((self.pane_width() + 4.0).round(), (self.pane_width() + CONNECTOR - size - 4.0).round());
        let first = |side: Side, top: f32| Self::first_hunk(doc, side, self.row_at(side, top).max(0) as usize);
        let first = first(Side::Left, scroll.left).min(first(Side::Right, scroll.right));
        let mut buttons = Vec::new();
        for (index, hunk) in doc.hunks().iter().enumerate().skip(first) {
            let (l0, r0) = (self.row_y(Side::Left, hunk.left_start) - scroll.left, self.row_y(Side::Right, hunk.right_start) - scroll.right);
            if l0.min(r0) > h {
                break;
            }
            let (l1, r1) = (self.row_y(Side::Left, hunk.left_end()) - scroll.left, self.row_y(Side::Right, hunk.right_end()) - scroll.right);
            let Some(conflict) = three.conflict_of_change(index, side).filter(|_| l1.max(r1) >= 0.0) else { continue };
            if three.merge().conflicts[conflict].answer(side) != Answer::Open {
                continue;
            }
            for takes in [true, false] {
                // In the first line of its end of the ribbon, and in sight for as long as any of that end is. How far down or
                // up the ribbon is there: its curve is an eighth of the way under the first of the two buttons.
                let way = if takes == is_ours { 0.87 } else { 0.13 };
                let along = |left: f32, right: f32| left + (right - left) * way;
                let line = along(if hunk.left_count > 0 { lh / 2.0 } else { 0.0 }, if hunk.right_count > 0 { lh / 2.0 } else { 0.0 });
                let y = (along(l0, r0) + line - size / 2.0).max((along(l1, r1) - size - 3.0).min(3.0)).round();
                buttons.push((Rect::new(if takes == is_ours { far } else { near }, y, size, size), AnswerButton { conflict, takes }));
            }
        }
        self.three.buttons = buttons;
    }

    /// The buttons are widgets of their own, over the canvases.
    fn press_buttons(&mut self, ui: &mut Ui, id: Id) {
        for side in [ConflictSide::Ours, ConflictSide::Theirs] {
            let is_ours = side == ConflictSide::Ours;
            let canvas = if is_ours { Some(&*self) } else { self.three.incoming.as_deref() };
            let Some((bounds, buttons)) = canvas.map(|c| (c.bounds, c.three.buttons.clone())) else { continue };
            let mut hovered = None;
            for (rect, button) in buttons {
                let area = rect.offset(bounds.x, bounds.y).inset(-3.0);
                let r = ui.clipped(bounds, |ui| ui.interact(id.with(("answer", is_ours, button.conflict, button.takes)), area));
                if r.pressed {
                    ui.focus(id);
                    self.end_typing();
                }
                if r.clicked {
                    self.actions.push(CanvasAction::AnswerConflict { index: button.conflict, side, take: button.takes });
                }
                if r.hovered {
                    hovered = Some(button);
                    ui.set_cursor(CursorIcon::Hand);
                    ui.tooltip(&r, &self.hint(side, button));
                }
            }
            let canvas = if is_ours { Some(&mut *self) } else { self.three.incoming.as_deref_mut() };
            if let Some(canvas) = canvas {
                canvas.three.hovered = hovered;
            }
        }
    }

    /// What a button does.
    fn hint(&self, side: ConflictSide, button: AnswerButton) -> String {
        let conflict = self.merge().and_then(|(three, _)| three.merge().conflicts.get(button.conflict));
        if !button.takes {
            l("Leave these lines out", "不要这一侧的内容")
        } else if conflict.is_some_and(|c| c.adds_below(side)) {
            l("Add these lines below the other side’s", "加到另一侧内容的下面")
        } else {
            l("Take these lines", "采用这一侧的内容")
        }
    }

    /// Where the button that takes a side's lines of a conflict into the result, or leaves them out, is in the window; None
    /// where it is not in view, or there is none any more.
    pub fn answer_button(&self, index: usize, side: ConflictSide, take: bool) -> Option<Rect> {
        let canvas = if side == ConflictSide::Ours { Some(self) } else { self.three.incoming.as_deref() }?;
        let button = AnswerButton { conflict: index, takes: take };
        let rect = canvas.three.buttons.iter().find(|(_, b)| *b == button)?.0;
        Some(rect.offset(canvas.bounds.x, canvas.bounds.y))
    }

    // MARK: Drawing

    pub(super) fn draw_incoming(&mut self, ui: &mut Ui, c: &CanvasColors) {
        self.with_incoming(|canvas| {
            let scroll = canvas.resolve();
            canvas.draw(ui, &scroll, c, false);
        });
    }

    /// What change `index` of the document shows in.
    pub(super) fn change_colors(&self, index: usize, c: &CanvasColors) -> ChangeColors {
        let hunk = self.doc.as_ref().map(|d| &d.hunks()[index]);
        match (hunk, self.merge()) {
            (Some(hunk), Some((three, side))) => c.look(three.look(index, side, hunk)),
            (Some(hunk), None) => c.change(hunk.kind()),
            (None, _) => c.change(crate::core::diff::HunkKind::Modified),
        }
    }

    /// The changes in the result: those of both sides, once each.
    pub(super) fn draw_bands(&self, ui: &mut Ui, rows: &Range<usize>, top: f32, band: Rect, c: &CanvasColors) {
        let Some((three, _)) = self.merge() else { return };
        let y_of = |row: usize| band.y + self.row_y(Side::Right, row) - top;
        let bands = three.bands();
        let first = bands.partition_point(|b| b.rows.end < rows.start);
        for change in bands[first..].iter().take_while(|b| b.rows.start <= rows.end) {
            let shown = c.look(change.look);
            if change.rows.is_empty() {
                ui.fill(Rect::new(band.x, y_of(change.rows.start) - 1.0, band.w, 2.0), shown.mark);
                continue;
            }
            let (from, to) = (y_of(change.rows.start.max(rows.start)), y_of(change.rows.end.min(rows.end)));
            if from < to {
                ui.fill(Rect::new(band.x, from, band.w, to - from), shown.line);
            }
        }
    }

    /// The same at the ruler.
    pub(super) fn draw_marks_of_bands(&self, ui: &mut Ui, x: f32, y0: f32, scale: f32, c: &CanvasColors) {
        let (Some(doc), Some((three, _))) = (&self.doc, self.merge()) else { return };
        let result = if self.shows_incoming() { Side::Left } else { Side::Right };
        for change in three.bands() {
            let start = doc.virtual_start_of_rows(&change.rows, result);
            let end = if change.rows.is_empty() { start } else { doc.virtual_position(change.rows.end, result) };
            let (y, height) = (y0 + start as f32 * scale, ((end - start) as f32 * scale).max(2.0));
            ui.fill(Rect::new(x + 3.0, y, RULER - 6.0, height), c.look(change.look).mark);
        }
    }

    pub(super) fn draw_answers(&self, ui: &mut Ui, c: &CanvasColors) {
        let Some((three, side)) = self.merge() else { return };
        for (rect, button) in &self.three.buttons {
            let Some(conflict) = three.merge().conflicts.get(button.conflict) else { continue };
            let r = rect.offset(self.bounds.x, self.bounds.y);
            let hot = self.three.hovered == Some(*button);
            if hot {
                ui.round(r, 4.0, c.accent);
            }
            let ink = if hot {
                c.on_accent
            } else if button.takes && conflict.is_open() {
                c.accent
            } else {
                c.gutter_text_strong
            };
            // Towards the result.
            let right = side == ConflictSide::Ours;
            let at = |x: f32, y: f32| Point::new(r.x + r.w * if right { x } else { 1.0 - x }, r.y + r.h * y);
            let mut path = VectorPath::new();
            let mut stroke = |points: &[(f32, f32)]| {
                for (index, &(x, y)) in points.iter().enumerate() {
                    let p = at(x, y);
                    if index == 0 {
                        path.move_to(p.x, p.y);
                    } else {
                        path.line_to(p.x, p.y);
                    }
                }
            };
            if !button.takes {
                stroke(&[(0.3, 0.3), (0.7, 0.7)]);
                stroke(&[(0.7, 0.3), (0.3, 0.7)]);
            } else if conflict.adds_below(side) {
                // An arrow that turns down: below what is there.
                stroke(&[(0.18, 0.28), (0.6, 0.28), (0.6, 0.76)]);
                stroke(&[(0.4, 0.56), (0.6, 0.76), (0.8, 0.56)]);
            } else {
                stroke(&[(0.24, 0.28), (0.46, 0.5), (0.24, 0.72)]);
                stroke(&[(0.53, 0.28), (0.75, 0.5), (0.53, 0.72)]);
            }
            ui.painter.stroke_path(&path, Placement { offset: Point::default(), scale: 1.0 }, (r.w * 0.1).max(1.4), ink);
        }
    }

    // MARK: Moving about

    /// The caret goes to rows of the result, and they into view.
    pub fn go_to_rows(&mut self, rows: &Range<usize>, animated: bool) {
        self.place_caret(rows.start, 0);
        self.show_rows(rows, 0.25, animated);
    }

    fn show_rows(&mut self, rows: &Range<usize>, fraction: f32, animated: bool) {
        if let Some(row) = self.doc.as_ref().map(|d| d.virtual_start_of_rows(rows, Side::Right)) {
            self.scroll_to_row_at(row, fraction, animated);
        }
    }

    /// The first view: at the first conflict still open, or the last one; with none open, at a change.
    pub(super) fn start_at_a_stop(&mut self, last: bool) {
        let mut stops = self.merge().map(|(three, _)| three.stops()).unwrap_or_default();
        let stop = if last { stops.pop() } else { stops.into_iter().next() };
        let Some(rows) = stop.map(|s| s.rows) else {
            if self.edit_selection().is_none() {
                self.place_caret(0, 0);
            }
            return;
        };
        self.place_caret(rows.start, 0);
        let row = self.doc.as_ref().map_or(0.0, |d| d.virtual_start_of_rows(&rows, Side::Right));
        if row as usize > self.visible_row_count() / 3 {
            self.show_rows(&rows, 0.2, false);
        }
    }

    // MARK: The result

    /// Both sides compared with the result as it reads now.
    pub fn place_changes(&mut self, changes: Changes) {
        self.lay_out_again(|doc| doc.place_changes(changes));
    }

    /// What was decided about conflicts of the text on screen, as one step to take back, with the caret at the topmost.
    pub fn apply_decision(&mut self, decision: Decision) {
        if self.editor.is_none() || self.merge().is_none() {
            return;
        }
        let caret = TextPosition::new(decision.row, 0);
        let changes_text = !decision.edits.is_empty();
        let before = self.edit_selection().unwrap_or(Selection::caret(caret));
        self.perform_edit(decision.row, |e, d| {
            let merge = d.three_way.as_ref().map(|three| three.merge().clone()).unwrap_or_default();
            let outcomes = if changes_text {
                e.replace_many(d, &decision.edits, before, Selection::caret(caret))
            } else {
                // The lines are what was there, or stay out: only what the file has between its markers may be another now.
                e.decided(merge, before);
                Vec::new()
            };
            d.restore_merge(decision.merge);
            if let Some(ends_line) = decision.ends_line {
                e.set_final_newline(ends_line);
            }
            outcomes
        });
        self.set_caret(caret);
        self.goal_x = None;
        self.reveal_pending |= changes_text;
        self.actions.push(CanvasAction::Edited);
    }

    // MARK: The incoming version's text

    /// What is typed goes nowhere, and what is copied is from the incoming version: it was clicked last.
    pub fn reads_incoming(&self) -> bool {
        self.three.is_active
    }

    /// What is selected in the incoming version while the keyboard is there, and its document.
    pub(super) fn incoming_selection(&self) -> Option<(TextSel, &DiffDocument)> {
        let canvas = self.three.incoming.as_deref().filter(|_| self.three.is_active)?;
        Some((canvas.selection?, self.doc.as_ref()?.incoming.as_deref()?))
    }

    /// Keys while it is: those of a viewer. What was done to the result can still be taken back.
    pub(super) fn handle_incoming_key(&mut self, key: Key, mods: Modifiers, clipboard: &mut dyn Clipboard) -> bool {
        match EditCommand::from_key(key, mods) {
            Some(EditCommand::Undo) => self.undo(),
            Some(EditCommand::Redo) => self.redo(),
            _ => {
                let selected = self.three.incoming.as_deref_mut().and_then(|c| c.selection.as_mut()).filter(|s| !s.is_empty());
                let Some(selection) = selected.filter(|_| key == Key::Escape && mods.none()) else {
                    return self.handle_viewing_key(key, mods, clipboard);
                };
                // Esc drops the selection first, as in the result.
                *selection = TextSel::caret(selection.pane, selection.head);
            }
        }
        true
    }

    pub(super) fn select_all_incoming(&mut self) {
        self.with_incoming(|canvas| canvas.select_all());
    }

    /// Where the words searched for are in it. Enter steps through those in the result alone.
    pub fn set_incoming_highlights(&mut self, by_line: HashMap<usize, Vec<Range<usize>>>) {
        if let Some(canvas) = &mut self.three.incoming {
            canvas.matches_by_line = [HashMap::new(), by_line];
        }
    }

    /// The lines of it that have some.
    #[cfg(test)]
    pub fn incoming_highlights(&self) -> Vec<usize> {
        let canvas = self.three.incoming.as_deref();
        let mut lines: Vec<usize> = canvas.map_or_else(Vec::new, |c| c.matches_by_line[1].keys().copied().collect());
        lines.sort_unstable();
        lines
    }

    pub(super) fn forget_incoming_matches(&mut self) {
        self.set_incoming_highlights(HashMap::new());
    }

    // MARK: Lines of the file

    /// Where a line of either pane is in the file, from 1, and at which column: the file has git's markers and both sides' lines
    /// where the result still has a conflict. None but in three panes.
    pub(super) fn place_in_file(&self, side: Side, line: usize) -> Option<(usize, usize)> {
        let (doc, (three, _)) = (self.doc.as_ref()?, self.merge()?);
        let row = match side {
            _ if self.is_result(side) => line,
            Side::Left => doc.right_line(line, Side::Left),
            Side::Right => doc.left_line(line),
        };
        Some((three.merge().file_line(row) + 1, 1))
    }

    /// A line of the result that the file has as it is.
    pub(super) fn is_as_in_file(&self, side: Side, line: usize) -> bool {
        let Some((three, _)) = self.merge().filter(|_| self.is_result(side)) else { return false };
        !three.merge().conflicts.iter().any(|c| c.is_open() && c.rows.contains(&line))
    }

    /// The same for the caret in the incoming version.
    pub(super) fn incoming_place(&self) -> Option<(usize, usize)> {
        let ((selection, doc), (three, _)) = (self.incoming_selection()?, self.merge()?);
        Some((three.merge().file_line(doc.left_line(selection.head.row)) + 1, 1))
    }
}

/// How the three panes share the room, scroll together, and what a press in each of them does. The same cases as in
/// `ThreePaneCanvasTests.swift`.
#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::super::{InitialPosition, Mode};
    use super::*;
    use crate::core::diff::{self, EditInfo, TextBuffer};
    use crate::core::editor_session::EditorSession;
    use crate::core::three_way::{Merge, Versions};
    use crate::core::three_way_text;
    use crate::geom::Size;
    use crate::input::{Event, MouseButton};
    use crate::theme::Theme;
    use crate::ui::UiState;

    const OURS: ConflictSide = ConflictSide::Ours;
    const THEIRS: ConflictSide = ConflictSide::Theirs;
    /// How far a width may be off for being a whole one.
    const NEAR: f32 = 1.0;

    #[derive(Default)]
    struct Board(Option<String>);

    impl Clipboard for Board {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }

    /// Two conflicts, the first with more lines on the right, the second with none on the left, in a window never shown.
    struct Harness {
        canvas: CodeCanvas,
        state: UiState,
        theme: Theme,
        width: f32,
        board: Board,
        told: Vec<CanvasAction>,
    }

    fn id() -> Id {
        Id::new("three-panes")
    }

    impl Harness {
        fn new(width: f32, editable: bool) -> Option<Harness> {
            if !crate::core::git::is_available() {
                return None;
            }
            let base: Vec<String> = (0..60).map(|n| format!("line {n}")).collect();
            // From the bottom up, so that the rows are those of the ancestor.
            let changed = |second: &[&str], first: &[&str]| {
                let mut lines = base.clone();
                lines.splice(20..21, second.iter().map(|s| s.to_string()));
                lines.splice(4..5, first.iter().map(|s| s.to_string()));
                lines
            };
            let versions = Versions {
                base: Some(base.clone()),
                ours: changed(&[], &["four of ours"]),
                theirs: changed(&["twenty of theirs"], &["four of theirs", "four and a third", "four and two thirds"]),
            };
            let file = changed(
                &["<<<<<<< HEAD", "=======", "twenty of theirs", ">>>>>>> other"],
                &["<<<<<<< HEAD", "four of ours", "=======", "four of theirs", "four and a third", "four and two thirds", ">>>>>>> other"],
            );
            let near = std::env::temp_dir();
            let compare = |a: &[String], b: &[String]| {
                let text = |lines: &[String]| lines.iter().map(|l| format!("{l}\n")).collect::<String>().into_bytes();
                diff::compute_hunks(Some(&text(a)), Some(&text(b)), false, &near)
            };
            let opened = Merge::open(&file, None, &versions, &compare).unwrap();
            let changes = three_way_text::changes(&versions, &opened.lines, &opened.merge, &near).unwrap();
            let language = crate::core::syntax::detect("a.txt");
            let document = |left: Vec<String>, right: Vec<String>| DiffDocument::new(TextBuffer::new(left), TextBuffer::new(right), Vec::new(), language);
            let mut doc = document(versions.ours.clone(), opened.lines);
            doc.incoming = Some(Box::new(document(Vec::new(), versions.theirs.clone())));
            let names = ("HEAD".to_string(), "other".to_string());
            doc.three_way = Some(Box::new(ThreeWayText::new(Arc::new(versions), opened.merge, names, (true, true))));
            doc.editing = Some(EditInfo { fingerprint: Some([0; 32]), ..Default::default() });
            doc.place_changes(changes);

            let mut canvas = CodeCanvas::new();
            canvas.set_document(Some(doc), Mode::SideBySide, false);
            if editable {
                canvas.editor = EditorSession::new(canvas.document().unwrap(), std::path::PathBuf::from("/nowhere"), "a.txt".into(), false);
                assert!(canvas.editor.is_some());
            }
            let theme = Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
            let mut harness = Harness { canvas, state: UiState::default(), theme, width, board: Board::default(), told: Vec::new() };
            harness.frame(None);
            Some(harness)
        }

        fn frame(&mut self, event: Option<Event>) {
            if let Some(event) = &event {
                self.state.observe(event);
            }
            let size = Size::new(self.width, 500.0);
            let mut painter = crate::markdown::export::NoPainter;
            let mut ui = Ui::begin(&mut self.state, &mut painter, &crate::markdown::layout::tests::FakeBackend, &self.theme, event, size);
            ui.focus(id());
            self.canvas.handle_input(&mut ui, &mut self.board);
            let told = self.canvas.show(&mut ui, id(), Rect::new(0.0, 0.0, size.w, size.h), true);
            ui.finish();
            self.told.extend(told);
        }

        fn resize(&mut self, width: f32) {
            self.width = width;
            self.frame(None);
        }

        fn drag(&mut self, from: Point, to: Point, clicks: u8) {
            let (button, mods) = (MouseButton::Left, Modifiers::NONE);
            self.frame(Some(Event::MouseMove(from)));
            self.frame(Some(Event::MouseDown { pos: from, button, clicks, mods }));
            self.frame(Some(Event::MouseMove(to)));
            self.frame(Some(Event::MouseUp { pos: to, button, mods }));
            self.frame(None);
        }

        fn key(&mut self, key: Key, mods: Modifiers) {
            self.frame(Some(Event::Key { key, mods, repeat: false }));
        }

        /// The strips between the panes.
        fn strips(&self) -> [Rect; 2] {
            let (first, second) = self.canvas.borders_in(self.width).unwrap();
            [first, second].map(|x| Rect::new(x, 0.0, CONNECTOR, 500.0))
        }

        fn room(&self) -> f32 {
            self.width - RULER - CONNECTOR * 2.0
        }

        /// How wide the panes are, from left to right.
        fn widths(&self) -> [f32; 3] {
            let [first, second] = self.strips();
            [first.x, second.x - first.right(), self.width - RULER - second.right()]
        }

        /// The middle of a button.
        fn button(&self, conflict: usize, side: ConflictSide, takes: bool) -> Option<Point> {
            self.canvas.answer_button(conflict, side, takes).map(|r| r.center())
        }

        fn click(&mut self, conflict: usize, side: ConflictSide, takes: bool) -> Vec<(usize, ConflictSide, bool)> {
            self.told.clear();
            let at = self.button(conflict, side, takes).expect("a button");
            self.drag(at, at, 1);
            self.answers()
        }

        fn answers(&self) -> Vec<(usize, ConflictSide, bool)> {
            let answer = |action: &CanvasAction| match action {
                CanvasAction::AnswerConflict { index, side, take } => Some((*index, *side, *take)),
                _ => None,
            };
            self.told.iter().filter_map(answer).collect()
        }

        /// What was decided, as the viewer says it, and a frame that shows it.
        fn restore(&mut self, merge: &Merge) {
            self.canvas.document_mut().unwrap().restore_merge(merge.clone());
            self.frame(None);
        }

        fn scroll_to(&mut self, row: f64) {
            self.canvas.scroll_to_row_at(row, 0.0, false);
            self.frame(None);
        }

        fn even(&self) -> bool {
            self.widths().iter().all(|w| (w - self.room() / 3.0).abs() <= NEAR)
        }
    }

    #[test]
    fn the_panes_share_the_room_evenly() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        assert!(h.even(), "{:?}", h.widths());
        let incoming = h.canvas.three.incoming.as_ref().unwrap().bounds;
        assert_eq!(h.canvas.bounds.right(), incoming.x, "side by side, over no part of each other");
        assert_eq!(incoming.right(), h.width);
        // Wide or narrow, they keep to it.
        for width in [1500.0, 700.0, 300.0] {
            h.resize(width);
            assert!(h.even(), "{width} {:?}", h.widths());
        }
        h.canvas.set_document(None, Mode::SideBySide, false);
        h.frame(None);
        assert!(h.canvas.three.incoming.is_none() && h.canvas.borders_in(h.width).is_none());
        assert_eq!(h.canvas.bounds, Rect::new(0.0, 0.0, h.width, 500.0));
    }

    #[test]
    fn dragging_a_line_between_them() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        let (even, strips) = (h.widths(), h.strips());
        let near = |widths: [f32; 3], wanted: [f32; 3]| assert!(widths.iter().zip(wanted).all(|(a, b)| (a - b).abs() <= NEAR), "{widths:?} {wanted:?}");
        let middle = |strip: Rect| Point::new(strip.center().x, 300.0);
        h.drag(middle(strips[0]), Point::new(strips[0].center().x + 60.0, 300.0), 1);
        near(h.widths(), [even[0] + 60.0, even[1] - 60.0, even[2]]);
        h.drag(middle(strips[1]), Point::new(strips[1].center().x + 50.0, 300.0), 1);
        near(h.widths(), [even[0] + 60.0, even[1] - 10.0, even[2] - 50.0]);
        // As far as it goes, each keeps its line numbers and some text.
        for (strip, x) in [(0, -500.0), (0, 5000.0), (1, -500.0), (1, 5000.0)] {
            h.drag(middle(h.strips()[strip]), Point::new(x, 300.0), 1);
            let widths = h.widths();
            assert!(widths.iter().all(|w| *w > 100.0), "{strip} {x} {widths:?}");
            assert!((widths.iter().sum::<f32>() - h.room()).abs() <= NEAR);
        }
        // In less room, too.
        h.resize(600.0);
        assert!(h.widths().iter().all(|w| *w > 100.0), "{:?}", h.widths());
        assert!((h.widths().iter().sum::<f32>() - h.room()).abs() <= NEAR);
        h.drag(middle(h.strips()[1]), middle(h.strips()[1]), 2);
        assert!(h.even(), "a double click evens them out: {:?}", h.widths());
        assert!(!h.told.iter().any(|a| matches!(a, CanvasAction::DividerMoved(_))), "the line two sides have is another one");
        assert!(h.canvas.selection.is_none());
    }

    #[test]
    fn the_buttons_beside_a_conflict() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        let strips = h.strips();
        // Each on its strip; the one that takes the lines is next to the result.
        for conflict in 0..2 {
            let at = |side, takes| h.button(conflict, side, takes).expect("a button");
            assert!(at(OURS, false).x < at(OURS, true).x && at(THEIRS, true).x < at(THEIRS, false).x);
            assert!(strips[0].contains(at(OURS, false)) && strips[0].contains(at(OURS, true)), "{conflict}");
            assert!(strips[1].contains(at(THEIRS, false)) && strips[1].contains(at(THEIRS, true)), "{conflict}");
        }
        for (conflict, side, takes) in [(0, OURS, true), (1, THEIRS, false), (0, THEIRS, true), (1, OURS, false)] {
            assert_eq!(h.click(conflict, side, takes), [(conflict, side, takes)]);
        }
        // Each says what it does.
        let hint = |h: &Harness, side, takes| h.canvas.hint(side, AnswerButton { conflict: 0, takes });
        assert_eq!(hint(&h, OURS, true), l("Take these lines", "采用这一侧的内容"));
        assert_eq!(hint(&h, THEIRS, false), l("Leave these lines out", "不要这一侧的内容"));
        // Let go elsewhere it does nothing, and it drags no line and selects no text.
        h.told.clear();
        let (at, widths) = (h.button(0, THEIRS, true).unwrap(), h.widths());
        h.drag(at, Point::new(at.x - 100.0, at.y + 80.0), 1);
        assert_eq!(h.answers(), []);
        assert_eq!(h.widths(), widths);
        assert!(h.canvas.selection.is_none() && h.canvas.three.incoming.as_ref().unwrap().selection.is_none());

        // Once a side is in the result, or out of it, its buttons are gone.
        let opened = h.canvas.merge().unwrap().0.merge().clone();
        let mut merge = opened.clone();
        merge.take(0, OURS, 1);
        h.restore(&merge);
        assert_eq!(hint(&h, THEIRS, true), l("Add these lines below the other side’s", "加到另一侧内容的下面"));
        merge = opened;
        merge.drop_side(0, OURS);
        merge.drop_side(1, THEIRS);
        h.restore(&merge);
        assert_eq!((h.button(0, OURS, true), h.button(0, OURS, false), h.button(1, THEIRS, true)), (None, None, None));
        assert!(h.button(0, THEIRS, true).is_some() && h.button(1, OURS, true).is_some());
    }

    /// They stay in sight for as long as their end of the ribbon does.
    #[test]
    fn the_buttons_stay_in_sight() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        // The right side of the first conflict has three lines, 4 to 6: the second of them at the top.
        h.scroll_to(5.0);
        let at = h.button(0, THEIRS, false).expect("still there");
        assert!(at.y > 0.0 && at.y < 2.0 * h.canvas.lh(), "{at:?}");
        h.scroll_to(12.0);
        assert_eq!(h.button(0, THEIRS, false), None);
        assert!(h.button(1, THEIRS, false).is_some());
    }

    #[test]
    fn no_buttons_in_a_result_that_cannot_be_typed_in() {
        let Some(h) = Harness::new(1002.0, false) else { return };
        assert_eq!((h.button(0, OURS, true), h.button(0, THEIRS, true)), (None, None));
    }

    /// What is typed goes into the result, unless text of the incoming version was clicked last.
    #[test]
    fn the_keyboard_stays_with_the_result() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        for side in [OURS, THEIRS] {
            h.click(0, side, true);
            assert!(!h.canvas.reads_incoming(), "{side:?}");
        }
        let (second, text) = (Point::new(h.strips()[1].center().x, 300.0), Point::new(h.strips()[1].right() + 70.0, 300.0));
        h.drag(second, Point::new(second.x + 20.0, 300.0), 1);
        assert!(!h.canvas.reads_incoming(), "a line dragged");
        // In the incoming version until something is done to the result.
        h.drag(text, text, 1);
        assert!(h.canvas.reads_incoming());
        h.click(0, THEIRS, true);
        assert!(h.canvas.reads_incoming());
        h.canvas.set_caret(TextPosition::new(4, 0));
        assert!(!h.canvas.reads_incoming());
        // A press on a button ends a composition, too.
        h.frame(Some(Event::Preedit { text: "ni".into(), caret: Some(2) }));
        assert!(h.canvas.has_composition());
        h.click(1, THEIRS, true);
        assert!(!h.canvas.has_composition());
        assert_eq!(h.canvas.document().unwrap().right.lines()[4], "niline 4");
    }

    /// The incoming version is a canvas of its own; to the user it is a pane like the others.
    #[test]
    fn selecting_in_each_pane() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        let (line, strips) = (h.canvas.lh(), h.strips());
        // Two lines, from the start of the row on.
        let select = |h: &mut Harness, row: usize, x: f32| {
            let y = (row as f32 + 0.5) * line;
            h.drag(Point::new(x, y), Point::new(x, y + 2.0 * line), 1);
        };
        let (left, middle, right) = (12.0, strips[0].right() + 70.0, strips[1].right() + 70.0);
        select(&mut h, 1, right);
        assert!(h.canvas.reads_incoming());
        assert_eq!(h.canvas.selected_text().as_deref(), Some("line 1\nline 2\n"));
        // What is copied is from there, and what is typed goes nowhere.
        h.key(Key::Char('c'), Modifiers::CTRL);
        assert_eq!(h.board.0.as_deref(), Some("line 1\nline 2\n"));
        let text = |h: &Harness| h.canvas.document().unwrap().right.lines()[..12].join("|");
        let before = text(&h);
        h.frame(Some(Event::Text("x".into())));
        h.key(Key::Enter, Modifiers::NONE);
        h.key(Key::Char('x'), Modifiers::CTRL);
        h.key(Key::Char('v'), Modifiers::CTRL);
        assert_eq!(text(&h), before);
        // Esc drops the selection, and only then leaves.
        h.told.clear();
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.canvas.selected_text().is_none() && !h.told.iter().any(|a| matches!(a, CanvasAction::Exit)));
        h.key(Key::Escape, Modifiers::NONE);
        assert!(h.told.iter().any(|a| matches!(a, CanvasAction::Exit)));

        select(&mut h, 1, right);
        select(&mut h, 2, left);
        assert!(!h.canvas.reads_incoming());
        assert_eq!(h.canvas.selection.map(|s| s.pane), Some(Side::Left));
        assert!(h.canvas.three.incoming.as_ref().unwrap().selection.is_none(), "one pane has something selected");
        select(&mut h, 1, right);
        assert!(h.canvas.selection.is_none());
        // The caret stays in the result, whatever is selected beside it; and there the keyboard is after a click in it.
        h.canvas.place_caret(9, 2);
        select(&mut h, 1, right);
        assert_eq!(h.canvas.edit_selection().map(|s| s.head), Some(TextPosition::new(9, 2)));
        assert!(h.canvas.reads_incoming());
        select(&mut h, 8, middle);
        assert!(!h.canvas.reads_incoming());
        // Of a selection there, that is all that is left.
        let there = h.canvas.edit_selection().unwrap();
        assert_ne!(there.anchor, there.head);
        select(&mut h, 1, right);
        assert_eq!(h.canvas.edit_selection().map(|s| (s.anchor, s.head)), Some((there.head, there.head)));
        select(&mut h, 8, middle);
        h.key(Key::Backspace, Modifiers::NONE);
        assert_ne!(text(&h), before);
        // Undone from the incoming version as well.
        select(&mut h, 1, right);
        h.key(Key::Char('z'), Modifiers::CTRL);
        assert_eq!(text(&h), before);
        // Ctrl+A selects all of the text that has the keyboard.
        select(&mut h, 1, right);
        h.key(Key::Char('a'), Modifiers::CTRL);
        assert_eq!(h.canvas.selected_text().map(|t| t.lines().count()), Some(62));
        // Away with the pane goes its keyboard.
        let mut doc = h.canvas.take_document().unwrap();
        (doc.three_way, doc.incoming) = (None, None);
        h.canvas.set_document(Some(doc), Mode::SideBySide, true);
        assert!(!h.canvas.reads_incoming());
    }

    /// The same row of the result is beside the same place on either side, wherever they are scrolled to; and sideways they
    /// move together.
    #[test]
    fn they_scroll_together() {
        let Some(mut h) = Harness::new(500.0, true) else { return };
        for step in 0..70 {
            let row = f64::from(step) * 0.4;
            h.canvas.origin.y = 0.0;
            h.scroll_to(row);
            let doc = h.canvas.document().unwrap();
            let incoming = doc.incoming.as_ref().unwrap();
            assert!((doc.pane_positions(row).1 - incoming.pane_positions(row).0).abs() < 1e-9, "{row}");
            assert_eq!(h.canvas.three.incoming.as_ref().unwrap().origin, h.canvas.origin);
        }
        // Turned over any of them, the wheel moves all.
        let from = h.canvas.scroll_origin();
        for x in [20.0, 200.0, 460.0] {
            let pos = Point::new(x, 250.0);
            h.frame(Some(Event::MouseMove(pos)));
            let y = h.canvas.scroll_origin().y;
            h.frame(Some(Event::Wheel { pos, delta: Point::new(0.0, 36.0), mods: Modifiers::NONE }));
            assert!(h.canvas.scroll_origin().y > y, "{x}");
        }
        assert!(h.canvas.scroll_origin().y > from.y + 100.0);
        assert!(h.canvas.max_x() > 0.0 && h.canvas.has_sideways_bar());
        h.canvas.scroll_by(40.0, 0.0);
        h.frame(None);
        assert_eq!(h.canvas.three.incoming.as_ref().unwrap().origin.x, 40.0);
        assert!(!h.canvas.three.incoming.as_ref().unwrap().has_sideways_bar(), "one bar for all of them");
        // Dragged out of one of them at the bottom, a selection takes all along.
        let y = h.canvas.scroll_origin().y;
        let x = h.strips()[1].right() + 60.0;
        h.drag(Point::new(x, 300.0), Point::new(x, 530.0), 1);
        assert!(h.canvas.scroll_origin().y > y);
        let incoming = h.canvas.three.incoming.as_ref().unwrap();
        assert!(incoming.origin == h.canvas.origin && incoming.selection.is_some_and(|s| !s.is_empty()));
    }

    /// What is typed in the result shows on both sides at once, before git has compared them again.
    #[test]
    fn typing_moves_both_sides_along() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        h.canvas.place_caret(0, 0);
        h.canvas.paste(&mut Board(Some("one\ntwo\n".into())));
        h.frame(None);
        let doc = h.canvas.document().unwrap();
        assert_eq!(doc.right.lines()[..3], ["one", "two", "line 0"]);
        let rows: Vec<_> = doc.three_way.as_ref().unwrap().merge().conflicts.iter().map(|c| c.rows.clone()).collect();
        assert_eq!(rows, [6..7, 22..23]);
        let incoming = doc.incoming.as_ref().unwrap();
        let (last, beside) = (doc.segments().last().unwrap(), incoming.segments().last().unwrap());
        assert_eq!((last.right_start + last.right_count, beside.left_start + beside.left_count), (62, 62));
        assert!(h.button(0, OURS, true).is_some() && h.button(0, THEIRS, true).is_some());
    }

    /// It opens at the first conflict that is open, or reached from the file after it at the last, with the caret there.
    #[test]
    fn it_opens_at_a_conflict() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        for (last, row) in [(false, 4), (true, 20)] {
            h.canvas.position_when_laid_out(InitialPosition::Change { last });
            h.frame(None);
            assert_eq!(h.canvas.edit_selection().map(|s| s.head), Some(TextPosition::new(row, 0)));
        }
        assert!(h.canvas.scroll_origin().y > 0.0 && h.button(1, OURS, true).is_some());
    }

    /// Settings of the two-sided view leave it alone, and are there again after it.
    #[test]
    fn no_folds_no_wrapping_no_minimap() {
        let Some(mut h) = Harness::new(1002.0, true) else { return };
        h.canvas.set_wraps_lines(true);
        h.canvas.set_folds_unchanged(true);
        h.canvas.set_shows_minimap(true);
        h.canvas.set_mode(Mode::Unified);
        h.frame(None);
        let settings = |c: &CodeCanvas| (c.wraps_lines(), c.folds_unchanged(), c.minimap_rect().is_some(), c.mode());
        assert_eq!(settings(&h.canvas), (false, false, false, Mode::SideBySide));
        assert_eq!(h.canvas.folds(), Vec::<Range<usize>>::new());
        let mut doc = h.canvas.take_document().unwrap();
        let merge = (doc.three_way.take(), doc.incoming.take());
        h.canvas.set_document(Some(doc), Mode::Unified, false);
        h.frame(None);
        assert_eq!(settings(&h.canvas), (true, true, true, Mode::Unified));
        let mut doc = h.canvas.take_document().unwrap();
        (doc.three_way, doc.incoming) = merge;
        h.canvas.set_document(Some(doc), Mode::Unified, false);
        h.frame(None);
        assert_eq!(settings(&h.canvas), (false, false, false, Mode::SideBySide));
    }
}
