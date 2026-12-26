//! The code canvas: a diff side by side or unified, or a plain file.
//!
//! Each frame draws the rows in view: change bands, word highlights, search hits and the selection under the
//! text, line numbers in the gutters, the curved connectors between the panes, the overview ruler, and the
//! buttons on each change. Laid-out lines come from the toolkit's layout cache, so a frame that only scrolls
//! lays out just the rows that came into view.
//!
//! Side by side, the panes are not padded to equal height: each pane's offset is derived from one virtual scroll
//! position, which is what lets unchanged code stay level across the divider while the curved connectors join
//! the changes.
//!
//! With soft wrapping on, a long line breaks into as many visual rows as it needs (see `wrap`), and every place
//! that turns a row into a height goes through `row_y` and `row_at`.

mod edit;
mod fold;
mod minimap;
pub mod overscroll;
mod three_panes;
mod wrap;

use std::borrow::Cow;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::core::annotations::{AnnotationEntry, LineAnnotations};
use crate::core::code_blocks::{self, BlockKey, CodeBlock};
use crate::core::diff::{Content, DiffDocument, HunkKind, RowKind, Side};
use crate::core::editor_session::EditorSession;
use crate::core::lang::l;
use crate::core::remote::{ConflictBlock, ConflictChoice, ConflictSide};
use crate::core::script::{self, Place};
use crate::core::syntax::TokenKind;
use crate::core::text_editing::{self, TextPosition};
use crate::geom::{Color, Point, Rect, Size};
use crate::icons::Icon;
use crate::input::{Event, MouseButton};
use crate::paint::{ColorRun, CursorIcon, Font, Overflow, TextLayout, TextRequest, TextStyle, VectorPath, Weight};
use crate::theme::{CanvasColors, Theme};
use crate::ui::{Align, Id, Ui};
use three_panes::{Border, ThreePanes};
use wrap::{Breaks, Measure, Measured, WrapLayout};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    SideBySide,
    Unified,
    Single,
}

/// The editing caret's shape (#128): a bar between two characters, or a block or an underline on the character after
/// the caret.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CaretStyle {
    #[default]
    Bar,
    Block,
    Underline,
}

/// Where the caret is drawn, on screen: its rectangle, and for a block the character it covers (the bytes of the
/// line, and where to draw them), which it shows in the background's colour.
#[derive(Clone, Debug, PartialEq)]
struct CaretShape {
    rect: Rect,
    glyph: Option<(Range<usize>, Point)>,
}

/// A selection in the rows of one pane. Columns are byte offsets in the row's text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextSel {
    pub pane: Side,
    pub anchor: TextPosition,
    pub head: TextPosition,
}

impl TextSel {
    pub fn caret(pane: Side, at: TextPosition) -> Self {
        TextSel { pane, anchor: at, head: at }
    }

    pub fn lower(&self) -> TextPosition {
        self.anchor.min(self.head)
    }

    pub fn upper(&self) -> TextPosition {
        self.anchor.max(self.head)
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    pub side: Side,
    pub line: usize,
    pub range: Range<usize>,
}

/// What of a local change goes into the next commit, for the ticks on its changes.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct CommitTicks {
    /// The file is ticked in the Changes list.
    pub included: bool,
    /// Lines of HEAD's side, and of the working tree's, that stay out of the commit.
    pub removed: HashSet<usize>,
    pub added: HashSet<usize>,
}

impl CommitTicks {
    pub fn is_excluded(&self, side: Side, line: usize) -> bool {
        !self.included || if side == Side::Left { self.removed.contains(&line) } else { self.added.contains(&line) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inclusion {
    Off,
    On,
    Mixed,
}

/// What the canvas asks of whoever shows it.
#[derive(Clone, Debug)]
pub enum CanvasAction {
    /// Escape with nothing to drop: back to the list the file was picked from.
    Exit,
    RevertHunk(usize),
    ToggleCommitHunk(usize),
    ResolveConflict(usize, ConflictChoice),
    /// A button of a file in three panes (#178) was clicked: `side`'s lines of conflict `index` go into the result (`take`),
    /// or stay out of it.
    AnswerConflict { index: usize, side: ConflictSide, take: bool },
    OpenAnnotation(AnnotationEntry),
    /// The right button went down: a context menu for what is under `at` (window coordinates).
    ContextMenu { at: Point, hunk: Option<usize> },
    /// A right-click on the Annotate column (#119), at a line of the right side (None below the last line).
    AnnotationMenu { at: Point, line: Option<usize> },
    /// The text was changed here (typed, pasted, undone…).
    Edited,
    /// What an input method was composing was given up: the text is as it was before.
    CompositionDropped,
    /// ▶ beside the first line of a script was clicked (#121).
    Run,
    /// Scrolled by hand, so keyboard navigation continues from what is on screen.
    UserScrolled,
    /// The wheel turned on past an end long enough (PR #50): to the next (1) or previous (-1) file.
    PullFile(i32),
    /// Ctrl+wheel: a step bigger or smaller.
    Zoom(i32),
    /// The line between the sides was dragged to this share of the room both have, or double-clicked back to the
    /// middle (None).
    DividerMoved(Option<f32>),
}

/// The code font's metrics, rounded the way rows are laid out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CodeFont {
    pub font: Font,
    pub line_height: f32,
    pub baseline: f32,
    pub char_width: f32,
}

impl CodeFont {
    pub fn new(ui: &Ui, font: Font) -> Self {
        let m = ui.backend.metrics(font);
        let line_height = (font.size * 1.5).round();
        let baseline = ((line_height - (m.ascent + m.descent)) / 2.0 + m.ascent).round();
        CodeFont { font, line_height, baseline, char_width: m.char_width.max(1.0) }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    None,
    Ruler,
    /// The minimap's block, taken at this height with the code scrolled this far.
    Minimap { y: f32, origin: f32 },
    Select,
    HScroll { grab: f32 },
    /// The line between the sides, grabbed this far right of where the left side ends.
    Divider { grab: f32 },
    Revert(usize),
    Tick(usize),
    Conflict(usize, ConflictChoice),
    Run,
}

#[derive(Clone, Copy, Debug)]
struct Animation {
    from: f32,
    to: f32,
    start: Instant,
}

/// Where the first view of a newly loaded document goes, once the canvas has a size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum InitialPosition {
    /// A 1-based line of the new side.
    Line(usize),
    /// The first change (or the last, stepping back from the next file); the top when there is none.
    Change { last: bool },
    /// Keep the scroll position.
    Keep,
    /// Where it was scrolled to when it was left: a tab coming back (#120).
    Origin(Point),
}

#[derive(Clone, Copy, Debug)]
struct Scroll {
    /// Content y shown at the top of each pane.
    left: f32,
    right: f32,
    x: f32,
    /// The clamped virtual offset.
    y: f32,
}

pub const RULER: f32 = 12.0;
pub const CONNECTOR: f32 = 44.0;
const TEXT_INSET: f32 = 10.0;
/// Room in each gutter for the fold arrows (#114), between the line numbers and the code.
const ARROW_ROOM: f32 = 10.0;
/// More room in the right side's gutter for ▶, between its numbers and its fold arrows, in a script (#121).
const RUN_ROOM: f32 = 12.0;
const MAX_DISPLAY_BYTES: usize = 6000;
/// Height of the strip along the bottom the sideways thumb moves in: as thick as the ruler, so both thumbs are the
/// same size to look at and to grab (#89).
const HSCROLL: f32 = RULER;

pub struct CodeCanvas {
    doc: Option<DiffDocument>,
    requested_mode: Mode,
    pub editor: Option<EditorSession>,
    /// The other side's session, when both can be typed into (two texts compared with each other, #135); `editor` is
    /// the one of the side with the caret.
    other_editor: Option<EditorSession>,
    /// Where the caret or the selection was in the other side, in its lines.
    other_selection: crate::core::editor_session::Selection,
    /// Said in a side of two texts while it has nothing in it.
    pub placeholder: Option<String>,
    /// The scroll origin: x, and the virtual y.
    origin: Point,
    animation: Option<Animation>,
    pub selection: Option<TextSel>,
    /// Where the right button last went down, as `editor_location` gives it, for "Open in…" in its menu.
    pub context_location: Option<(usize, usize)>,
    pub focused_hunk: Option<usize>,
    /// A line to tint: the target of Go to Line, say.
    pub focus_line: Option<(Side, usize)>,
    /// Every change gets a button that puts it back the way the left side has it.
    pub shows_revert_buttons: bool,
    /// The file of the working tree on the right side and where it would run, when it may be run from here (#121).
    runnable: Option<(String, Place)>,
    /// ▶ shows beside the first line: the file is a script, by its name or by its `#!` line as it reads now.
    shows_run: bool,
    hovered_run: bool,
    /// Turning the wheel on past an end moves to the next or previous file (PR #50); off, the wheel just stops there.
    pulls_into_files: bool,
    /// The files beyond the top and the bottom, named by whoever shows the canvas as a turn of the wheel reaches an end.
    pub neighbour_files: (Option<String>, Option<String>),
    overscroll: overscroll::OverscrollStep,
    overscroll_hint: Option<overscroll::Hint>,
    /// What the overscroll's time counts from.
    clock: Instant,
    /// Every change gets a tick for the next commit; lines that stay out are pale.
    commit_ticks: Option<CommitTicks>,
    tick_cache: Option<Vec<Inclusion>>,
    /// Conflicts git left in the right side (a file being merged), each with buttons that resolve it.
    pub conflicts: Vec<ConflictBlock>,
    /// Who last changed each line of the right side, in a column before its line numbers.
    annotations: Option<LineAnnotations>,
    pub matches: Vec<SearchMatch>,
    pub current_match: Option<usize>,
    matches_by_line: [HashMap<usize, Vec<Range<usize>>>; 2],
    hunk_rows: Vec<usize>,
    /// Where vertical caret moves try to stay.
    goal_x: Option<f32>,
    /// The last whole line copied with no selection, so pasting it goes in as a line.
    line_clipboard: Option<String>,
    /// Counts edits of the right side, so work started before one can tell it is out of date.
    pub edit_count: u64,
    /// Counts the documents shown, so that another view of the text (rendered Markdown) can tell it was replaced.
    pub document_count: u64,
    pending: Option<InitialPosition>,
    /// A line of the right side to put at the top once laid out, and how far into it the top is.
    pending_top: Option<(usize, f32)>,
    pending_line_reveal: Option<usize>,
    /// The caret moved or the text changed: scroll it into view on the next frame.
    reveal_pending: bool,
    // From the last frame.
    bounds: Rect,
    font: Option<CodeFont>,
    colors: Option<CanvasColors>,
    drag: Drag,
    hovered_revert: Option<usize>,
    hovered_tick: Option<usize>,
    hovered_conflict: Option<(usize, ConflictChoice)>,
    hovered_annotation: Option<usize>,
    revert_hits: Vec<(Rect, usize)>,
    tick_hits: Vec<(Rect, usize)>,
    conflict_hits: Vec<(Rect, usize, ConflictChoice)>,
    /// The commit of the annotated line under the mouse, and where its card goes (window coordinates).
    pub annotation_hover: Option<(AnnotationEntry, Point)>,
    blink_from: Instant,
    actions: Vec<CanvasAction>,
    /// Set when an input method's composition was ended here; the shell tells the input method.
    pub ime_cancel: bool,
    /// Long lines are to break into as many rows as they need to fit the pane, with nothing scrolling sideways. Not in three
    /// panes (#178), which have no folds and no minimap either, whatever is set.
    wants_wrapping: bool,
    wrap: WrapLayout,
    /// How far a printable ASCII character of the code font goes, as laid out, for breaking lines.
    wrap_cell: f32,
    /// A row to scroll to once the wrapping is up to date: the row as it is without wrapping, where in the viewport
    /// it goes, and whether to animate.
    pending_scroll: Option<(f64, f32, bool)>,
    /// A line of the side being edited to keep where it was on screen once the wrapping is up to date (after an edit).
    wrap_anchor: Option<(usize, f32)>,
    /// How much of the room the two sides share the left one takes, side by side.
    split: f32,
    /// The editing caret's shape (#128).
    caret_style: CaretStyle,
    /// The file in miniature beside the ruler (#126).
    shows_minimap: bool,
    minimap: minimap::Minimap,
    /// Unchanged code more than `fold_context` lines from a change is to be folded away behind a bar that unfolds it (#22).
    wants_folds: bool,
    fold_context: usize,
    /// Lines of the right side unfolded by hand; they stay unfolded while the file is shown.
    fold_expansions: Vec<Range<usize>>,
    /// The fold whose bar is under the mouse.
    hovered_fold: Option<usize>,
    /// Blocks of code folded by hand (#114), by the side and the line they start on there; they stay folded while
    /// the file is shown.
    folded_blocks: HashSet<BlockKey>,
    /// Each side's blocks of code, found once for its text as it is.
    block_cache: [OnceCell<Vec<CodeBlock>>; 2],
    /// The pane whose gutter the mouse is over, which shows the arrow of every block in it.
    gutter_hover: Option<Side>,
    /// The fold arrow under the mouse: its pane and row.
    hovered_arrow: Option<(Side, usize)>,
    /// What a file in conflict in three panes needs (#178).
    three: ThreePanes,
}

impl Default for CodeCanvas {
    fn default() -> Self {
        Self::new()
    }
}

impl CodeCanvas {
    pub fn new() -> Self {
        CodeCanvas {
            doc: None,
            requested_mode: Mode::SideBySide,
            editor: None,
            other_editor: None,
            other_selection: Default::default(),
            placeholder: None,
            origin: Point::default(),
            animation: None,
            selection: None,
            context_location: None,
            focused_hunk: None,
            focus_line: None,
            shows_revert_buttons: false,
            runnable: None,
            shows_run: false,
            hovered_run: false,
            pulls_into_files: false,
            neighbour_files: (None, None),
            overscroll: overscroll::OverscrollStep::default(),
            overscroll_hint: None,
            clock: Instant::now(),
            commit_ticks: None,
            tick_cache: None,
            conflicts: Vec::new(),
            annotations: None,
            matches: Vec::new(),
            current_match: None,
            matches_by_line: [HashMap::new(), HashMap::new()],
            hunk_rows: Vec::new(),
            goal_x: None,
            line_clipboard: None,
            edit_count: 0,
            document_count: 0,
            pending: None,
            pending_top: None,
            pending_line_reveal: None,
            reveal_pending: false,
            bounds: Rect::ZERO,
            font: None,
            colors: None,
            drag: Drag::None,
            hovered_revert: None,
            hovered_tick: None,
            hovered_conflict: None,
            hovered_annotation: None,
            revert_hits: Vec::new(),
            tick_hits: Vec::new(),
            conflict_hits: Vec::new(),
            annotation_hover: None,
            blink_from: Instant::now(),
            caret_style: CaretStyle::Bar,
            actions: Vec::new(),
            ime_cancel: false,
            wants_wrapping: false,
            wrap: WrapLayout::default(),
            wrap_cell: 7.2,
            pending_scroll: None,
            wrap_anchor: None,
            split: 0.5,
            shows_minimap: false,
            minimap: minimap::Minimap::default(),
            wants_folds: false,
            fold_context: 3,
            fold_expansions: Vec::new(),
            hovered_fold: None,
            folded_blocks: HashSet::new(),
            block_cache: Default::default(),
            gutter_hover: None,
            hovered_arrow: None,
            three: ThreePanes::default(),
        }
    }

    // MARK: Configuration

    pub fn document(&self) -> Option<&DiffDocument> {
        self.doc.as_ref()
    }

    pub fn document_mut(&mut self) -> Option<&mut DiffDocument> {
        self.doc.as_mut()
    }

    pub fn is_text(&self) -> bool {
        self.doc.as_ref().is_some_and(|d| matches!(d.content, Content::Text))
    }

    pub fn mode(&self) -> Mode {
        match &self.doc {
            Some(d) if d.is_plain_file => Mode::Single,
            Some(d) if d.three_way.is_some() => Mode::SideBySide,
            Some(_) => self.requested_mode,
            None => Mode::Single,
        }
    }

    /// Replaces the document. `keep_scroll` keeps the viewport where it was (a live reload).
    pub fn set_document(&mut self, doc: Option<DiffDocument>, mode: Mode, keep_scroll: bool) {
        self.doc = doc;
        self.update_panes();
        self.overscroll.reset_hold();
        self.overscroll_hint = None;
        self.document_count += 1;
        // The same file again keeps what was unfolded, and folded, by hand.
        if !keep_scroll || self.merge().is_some() {
            self.fold_expansions.clear();
            self.folded_blocks.clear();
        }
        self.block_cache = Default::default();
        self.hovered_fold = None;
        self.hovered_arrow = None;
        self.hovered_run = false;
        self.update_run();
        // Lines measured for wrapping are kept while the new text still has them (a reload, the next commit).
        if !self.wrap.measured.is_empty() {
            match &self.doc {
                Some(d) => {
                    let shown: HashSet<Cow<str>> = d.left.lines().iter().chain(d.right.lines()).map(|l| display_text(l)).collect();
                    self.wrap.measured.retain(|text| shown.contains(text));
                }
                None => self.wrap.measured.clear(),
            }
        }
        self.wrap.invalidate();
        self.pending_scroll = None;
        if !keep_scroll {
            self.pending_top = None;
        }
        self.wrap_anchor = None;
        self.editor = None;
        self.other_editor = None;
        self.annotations = None;
        self.requested_mode = mode;
        self.selection = None;
        self.focused_hunk = None;
        self.focus_line = None;
        self.matches.clear();
        self.matches_by_line = [HashMap::new(), HashMap::new()];
        self.current_match = None;
        self.animation = None;
        self.annotation_hover = None;
        self.drag = Drag::None;
        self.tick_cache = None;
        self.rebuild_hunk_rows();
        if keep_scroll {
            self.pending = Some(InitialPosition::Keep);
        } else {
            self.origin = Point::default();
        }
    }

    /// Takes the document out (to hand it to a session that edits it, say).
    pub fn take_document(&mut self) -> Option<DiffDocument> {
        self.editor = None;
        self.other_editor = None;
        let doc = self.doc.take();
        self.update_panes();
        doc
    }

    pub fn set_mode(&mut self, mode: Mode) {
        if mode == self.requested_mode {
            return;
        }
        // The caret stays on its line; rows mean different things in the two layouts.
        let caret = self.edit_selection();
        self.requested_mode = mode;
        self.selection = None;
        self.wrap.needs_layout = true;
        self.rebuild_hunk_rows();
        if let Some(c) = caret {
            self.selection = Some(TextSel { pane: Side::Right, anchor: self.row_position(c.anchor), head: self.row_position(c.head) });
        }
        self.clamp_scroll();
    }

    pub fn set_commit_ticks(&mut self, ticks: Option<CommitTicks>) {
        if ticks != self.commit_ticks {
            self.commit_ticks = ticks;
            self.tick_cache = None;
        }
    }

    pub fn annotations(&self) -> Option<&LineAnnotations> {
        self.annotations.as_ref()
    }

    pub fn set_annotations(&mut self, annotations: Option<LineAnnotations>) {
        self.annotations = annotations;
        self.hovered_annotation = None;
        self.annotation_hover = None;
    }

    /// All occurrences on each side, and the ones Enter steps through.
    pub fn set_highlights(&mut self, by_side: [HashMap<usize, Vec<Range<usize>>>; 2], navigation: Vec<SearchMatch>, current: Option<usize>) {
        self.matches = navigation;
        self.current_match = current;
        self.matches_by_line = by_side;
    }

    pub fn set_current_match(&mut self, index: Option<usize>) {
        self.current_match = index;
    }

    /// Where the view goes once laid out: a line, the first change, or where it was.
    pub fn position_when_laid_out(&mut self, position: InitialPosition) {
        self.pending = Some(position);
    }

    fn rebuild_hunk_rows(&mut self) {
        self.tick_cache = None;
        let Some(doc) = &self.doc else {
            self.hunk_rows.clear();
            return;
        };
        let mut rows = vec![0usize; doc.hunks().len()];
        match self.mode() {
            Mode::SideBySide => {
                for s in doc.segments() {
                    if let Some(h) = s.hunk {
                        if h < rows.len() {
                            rows[h] = s.virtual_start;
                        }
                    }
                }
            }
            Mode::Unified => {
                let mut seen: i64 = -1;
                for (index, row) in doc.unified_rows().iter().enumerate() {
                    if let Some(h) = row.hunk {
                        if h as i64 > seen {
                            seen = h as i64;
                            if (h as usize) < rows.len() {
                                rows[h as usize] = index;
                            }
                        }
                    }
                }
            }
            Mode::Single => rows.clear(),
        }
        self.hunk_rows = rows;
    }

    // MARK: Geometry

    pub fn font(&self) -> CodeFont {
        self.font.unwrap_or(CodeFont { font: Font::mono(12.0), line_height: 18.0, baseline: 13.0, char_width: 7.2 })
    }

    fn lh(&self) -> f32 {
        self.font().line_height
    }

    fn bottom_padding(&self) -> f32 {
        self.lh() * 3.0
    }

    pub fn row_count(&self) -> usize {
        let Some(doc) = &self.doc else { return 0 };
        if !matches!(doc.content, Content::Text) {
            return 0;
        }
        match self.mode() {
            Mode::SideBySide => doc.virtual_line_count(),
            Mode::Unified => doc.unified_rows().len(),
            Mode::Single => doc.right.len(),
        }
    }

    pub fn hunk_row(&self, index: usize) -> usize {
        self.hunk_rows.get(index).copied().unwrap_or(0)
    }

    /// The row (in the current mode's scroll space) that shows `line` of `side`.
    pub fn row_for_line(&self, line: usize, side: Side) -> usize {
        let Some(doc) = &self.doc else { return 0 };
        match self.mode() {
            Mode::SideBySide => doc.virtual_position(line, side) as usize,
            Mode::Unified => doc.unified_row_of_line(line, side),
            Mode::Single => line,
        }
    }

    fn digits(n: usize) -> usize {
        n.max(1).to_string().len().max(3)
    }

    pub fn gutter_digits(&self) -> usize {
        match (&self.doc, self.merge()) {
            // The result's numbers are in the canvas beside it.
            (Some(d), Some((_, ConflictSide::Theirs))) => Self::digits(d.right.len()),
            (Some(d), _) => Self::digits(d.left.last_number().max(d.right.last_number())),
            (None, _) => 3,
        }
    }

    /// The room the line numbers take in a gutter.
    fn numbers_width(&self) -> f32 {
        if self.doc.is_none() {
            return 40.0;
        }
        self.width_of_digits(self.gutter_digits())
    }

    fn width_of_digits(&self, digits: usize) -> f32 {
        (digits as f32 * self.font().char_width).ceil() + 20.0
    }

    fn gutter_width(&self) -> f32 {
        self.numbers_width() + ARROW_ROOM
    }

    /// Where a pane's fold arrows are centred across, relative to the canvas: between its numbers and its code (the
    /// left side's code runs right up to its gutter, so its arrows keep further from it).
    fn arrow_x(&self, pane: Side) -> f32 {
        if self.mode() == Mode::SideBySide && pane == Side::Left {
            self.text_rect(Side::Left).right() + 8.0
        } else {
            self.text_rect(Side::Right).x - 7.0
        }
    }

    /// How much of the room the two sides share the left one takes, side by side (the user drags the strip with the
    /// connectors between them).
    pub fn split(&self) -> f32 {
        self.split
    }

    pub fn set_split(&mut self, split: f32) {
        let split = split.clamp(0.05, 0.95);
        if split != self.split {
            self.split = split;
            // The narrower side may now scroll less far sideways; the wrapping follows the widths by itself.
            self.clamp_scroll();
        }
    }

    /// What is kept at the right edge, beside the code: the ruler, and the minimap when it shows.
    fn edge(&self) -> f32 {
        self.edge_in(self.bounds.w)
    }

    fn edge_in(&self, width: f32) -> f32 {
        if self.has_ruler() {
            RULER + self.minimap_width_in(width)
        } else {
            0.0
        }
    }

    /// Each side keeps room for its line numbers and a few characters.
    fn pane_width(&self) -> f32 {
        self.pane_width_in(self.bounds.w)
    }

    /// Where the left side ends in a canvas `width` wide, side by side: the titles above the sides follow it.
    pub fn pane_width_in(&self, width: f32) -> f32 {
        if let Some((_, side)) = self.merge() {
            return if side == ConflictSide::Ours { self.three.first_width } else { 0.0 };
        }
        let room = (width - self.edge_in(width) - CONNECTOR).max(0.0);
        let least = (room / 2.0).floor().min(self.gutter_width() + 80.0);
        (room * self.split).max(least).min(room - least).floor()
    }

    /// The strip with the connectors between the sides, which drags the line between them (relative to the canvas);
    /// None unless side by side.
    fn divider_rect(&self) -> Option<Rect> {
        (self.mode() == Mode::SideBySide && self.is_text()).then(|| Rect::new(self.pane_width(), 0.0, CONNECTOR, self.bounds.h))
    }

    /// The share of the room that puts the line between the sides at `x` (where the left side ends).
    fn split_ending_left_at(&self, x: f32) -> f32 {
        let room = self.bounds.w - self.edge() - CONNECTOR;
        if room <= 0.0 {
            0.5
        } else {
            (x / room).clamp(0.05, 0.95)
        }
    }

    fn annotation_width(&self) -> f32 {
        match (&self.annotations, &self.doc) {
            (Some(a), Some(_)) => (a.columns as f32 * self.font().char_width).ceil() + 16.0,
            _ => 0.0,
        }
    }

    /// Where the Annotate column starts, relative to the canvas.
    fn annotation_x(&self) -> f32 {
        if self.mode() == Mode::SideBySide {
            self.pane_width() + CONNECTOR
        } else {
            0.0
        }
    }

    fn unified_number_width(&self) -> f32 {
        self.numbers_width() - 6.0
    }

    fn unified_gutter_width(&self) -> f32 {
        self.unified_number_width() * 2.0 + 18.0 + ARROW_ROOM + 2.0
    }

    /// The text area of a pane, relative to the canvas.
    fn text_rect(&self, pane: Side) -> Rect {
        let run = if self.shows_run { RUN_ROOM } else { 0.0 };
        let (w, h, g, a) = (self.bounds.w, self.bounds.h, self.gutter_width(), self.annotation_width() + run);
        let edge = self.edge();
        match self.mode() {
            Mode::SideBySide => {
                let half = self.pane_width();
                if pane == Side::Left {
                    Rect::new(0.0, 0.0, (half - g).max(0.0), h)
                } else {
                    let x = half + CONNECTOR + a + g;
                    Rect::new(x, 0.0, (w - edge - x).max(0.0), h)
                }
            }
            Mode::Unified => {
                let x = a + self.unified_gutter_width();
                Rect::new(x, 0.0, (w - edge - x).max(0.0), h)
            }
            Mode::Single => Rect::new(a + g, 0.0, (w - edge - a - g).max(0.0), h),
        }
    }

    /// A pane including its gutter, relative to the canvas.
    fn band_rect(&self, pane: Side) -> Rect {
        let (w, h, edge) = (self.bounds.w, self.bounds.h, self.edge());
        if self.mode() != Mode::SideBySide {
            return Rect::new(0.0, 0.0, (w - edge).max(0.0), h);
        }
        let half = self.pane_width();
        if pane == Side::Left {
            Rect::new(0.0, 0.0, half, h)
        } else {
            Rect::new(half + CONNECTOR, 0.0, (w - edge - half - CONNECTOR).max(0.0), h)
        }
    }

    /// How far the text can scroll sideways.
    fn max_x(&self) -> f32 {
        let Some(doc) = &self.doc else { return 0.0 };
        // Wrapped lines fit the width: nothing to scroll sideways to.
        if !matches!(doc.content, Content::Text) || self.wraps_lines() {
            return 0.0;
        }
        if let Some(max_x) = self.shared_max_x() {
            return max_x;
        }
        let (columns, available) = match self.mode() {
            Mode::SideBySide => {
                let (incoming, room) = self.incoming_columns();
                let columns = doc.left.max_columns().max(doc.right.max_columns()).max(incoming);
                (columns, self.text_rect(Side::Left).w.min(self.text_rect(Side::Right).w).min(room))
            }
            Mode::Unified => (doc.left.max_columns().max(doc.right.max_columns()), self.text_rect(Side::Right).w),
            Mode::Single => (doc.right.max_columns(), self.text_rect(Side::Right).w),
        };
        let content = columns.min(4000) as f32 * self.font().char_width + TEXT_INSET + 48.0;
        (content - available).max(0.0)
    }

    fn max_y(&self) -> f32 {
        (self.scroll_units() as f32 * self.lh() + self.bottom_padding() - self.bounds.h).max(0.0)
    }

    fn clamp_scroll(&mut self) {
        self.origin.x = self.origin.x.clamp(0.0, self.max_x());
        self.origin.y = self.origin.y.clamp(0.0, self.max_y());
    }

    /// Resolves the scroll offset into per-pane offsets.
    ///
    /// Side by side: an anchor line slides from the top of the viewport (at the start of the file) to the
    /// bottom (at the end). Both panes are placed so the lines at the anchor's virtual position sit at the
    /// anchor, which keeps unchanged code level across the divider while each pane starts and ends flush.
    fn resolve(&self) -> Scroll {
        let h = self.bounds.h;
        let lh = self.lh();
        let pad = self.bottom_padding();
        let max_scroll = self.max_y();
        let y = self.origin.y.clamp(0.0, max_scroll);
        let x = self.origin.x.clamp(0.0, self.max_x()).round();
        let doc = match &self.doc {
            Some(d) if self.mode() == Mode::SideBySide => d,
            _ => return Scroll { left: y.round(), right: y.round(), x, y },
        };
        let k = if max_scroll > 0.0 { y / max_scroll } else { 0.0 };
        let anchor = k * (h - pad).max(0.0);
        let at = ((y + anchor) / lh) as f64;
        let (pl, pr) = match self.wrapping() {
            Some(w) => w.pane_positions(doc, at),
            None => doc.pane_positions(at),
        };
        let top = |position: f64, count: usize| {
            let limit = (count as f32 * lh + pad - h).max(0.0);
            (position as f32 * lh - anchor).clamp(0.0, limit).round()
        };
        Scroll { left: top(pl, self.pane_units(Side::Left)), right: top(pr, self.pane_units(Side::Right)), x, y }
    }

    /// The buffer line a row of a pane shows.
    fn source(&self, pane: Side, row: usize) -> Option<(Side, usize)> {
        let doc = self.doc.as_ref()?;
        match self.mode() {
            Mode::SideBySide => (row < doc.buffer(pane).len()).then_some((pane, row)),
            Mode::Unified => {
                let r = doc.unified_rows().get(row)?;
                if r.kind == RowKind::Removed {
                    Some((Side::Left, r.left? as usize))
                } else {
                    Some((Side::Right, r.right? as usize))
                }
            }
            Mode::Single => (row < doc.right.len()).then_some((Side::Right, row)),
        }
    }

    fn pane_row_count(&self, pane: Side) -> usize {
        let Some(doc) = &self.doc else { return 0 };
        match self.mode() {
            Mode::SideBySide => doc.buffer(pane).len(),
            Mode::Unified => doc.unified_rows().len(),
            Mode::Single => doc.right.len(),
        }
    }

    /// The first hunk that ends at or after `line` on `side`.
    fn first_hunk(doc: &DiffDocument, side: Side, line: usize) -> usize {
        let hunks = doc.hunks();
        let (mut lo, mut hi) = (0, hunks.len());
        while lo < hi {
            let mid = (lo + hi) / 2;
            let h = &hunks[mid];
            let end = if side == Side::Left { h.left_start + h.left_count } else { h.right_start + h.right_count };
            if end < line {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        lo
    }

    /// The row at the top of the viewport, as `row_for_line` counts rows.
    pub fn top_row(&self) -> usize {
        self.row_in_view(0.0)
    }

    /// The row (as `row_for_line` counts rows) `fraction` of the way down the viewport.
    pub fn row_in_view(&self, fraction: f32) -> usize {
        let y = self.origin.y + self.bounds.h * fraction;
        match (self.wrapping(), &self.doc) {
            (Some(w), Some(doc)) => w.row_for_unit(doc, (y / self.lh()) as f64) as usize,
            _ => (y / self.lh()).max(0.0) as usize,
        }
    }

    /// Whether `row` (as `row_for_line` counts rows) is in view with at least `above` line heights over it and
    /// `below` under it.
    pub fn shows_row(&self, row: usize, above: usize, below: usize) -> bool {
        let lh = self.lh();
        let y = self.scroll_y_for_row(row as f64) - self.origin.y;
        y >= above as f32 * lh && y <= self.bounds.h - below as f32 * lh
    }

    pub fn visible_row_count(&self) -> usize {
        (self.bounds.h / self.lh()).max(1.0) as usize
    }

    pub fn visible_line_count(&self) -> usize {
        self.visible_row_count()
    }

    // MARK: Scrolling

    pub fn scroll_y(&self) -> f32 {
        self.origin.y
    }

    /// Where the viewport is: kept by a tab when it is left (#120).
    pub fn scroll_origin(&self) -> Point {
        self.origin
    }

    pub fn scroll_by(&mut self, dx: f32, dy: f32) {
        self.animation = None;
        self.origin.x = (self.origin.x + dx).clamp(0.0, self.max_x());
        self.origin.y = (self.origin.y + dy).clamp(0.0, self.max_y());
    }

    /// Whether turning the wheel on past an end moves to the next or previous file (PR #50). A pull in progress ends
    /// with the change.
    pub fn set_pulls_into_files(&mut self, on: bool) {
        if on != self.pulls_into_files {
            self.pulls_into_files = on;
            self.overscroll = overscroll::OverscrollStep::default();
            self.overscroll_hint = None;
        }
    }

    /// Whether the next turn of the wheel would push at an end: the one who shows the canvas then names the files
    /// beyond them, in `neighbour_files`.
    pub fn wheel_may_pull(&self) -> bool {
        self.pulls_into_files && (self.origin.y <= 0.5 || self.origin.y >= self.max_y() - 0.5)
    }

    fn now(&self) -> f64 {
        self.clock.elapsed().as_secs_f64()
    }

    /// A turn of the wheel, seen by the pull past an end first; whether it goes on to scroll.
    fn overscroll_wheel(&mut self, delta: Point) -> bool {
        if !self.pulls_into_files {
            return true;
        }
        let (at_top, at_bottom) = (self.origin.y <= 0.5, self.origin.y >= self.max_y() - 0.5);
        let (before, after) = self.neighbour_files.clone();
        let outcome = self.overscroll.wheel(delta.x, delta.y, at_top, at_bottom, self.now(), |edge| match edge {
            overscroll::Edge::Top => before,
            overscroll::Edge::Bottom => after,
        });
        let forward = outcome.forward;
        self.apply_overscroll(outcome);
        forward
    }

    fn apply_overscroll(&mut self, outcome: overscroll::Outcome) {
        self.overscroll_hint = outcome.hint;
        if let Some(edge) = outcome.trigger {
            self.overscroll_hint = None;
            self.actions.push(CanvasAction::PullFile(edge.delta()));
        }
    }

    pub fn scroll_to_y(&mut self, target: f32, animated: bool) {
        let to = target.clamp(0.0, self.max_y());
        if !animated || (to - self.origin.y).abs() <= 1.0 {
            self.animation = None;
            self.origin.y = to;
            return;
        }
        // A short ease-out; long jumps start close by so they still feel instant.
        let from = if (to - self.origin.y).abs() > 2400.0 { to - 2400.0f32.copysign(to - self.origin.y) } else { self.origin.y };
        self.animation = Some(Animation { from, to, start: Instant::now() });
    }

    /// The line of the right side at the top of the view, and how far into it the top is (0 up to 1), for the
    /// rendered view beside this one to follow (#42). A row of removed lines stands for the next line still there.
    pub fn top_line_position(&self) -> (usize, f32) {
        let Some(doc) = self.doc.as_ref().filter(|d| !d.right.is_empty()) else { return (0, 0.0) };
        let scroll = self.resolve();
        let count = self.pane_row_count(Side::Right);
        let mut row = (self.row_at(Side::Right, scroll.right).max(0) as usize).min(count.saturating_sub(1));
        let height = (self.row_y(Side::Right, row + 1) - self.row_y(Side::Right, row)).max(1.0);
        let mut fraction = (scroll.right - self.row_y(Side::Right, row)) / height;
        while row + 1 < count && self.source(Side::Right, row).is_some_and(|(side, _)| side != Side::Right) {
            row += 1;
            fraction = 0.0;
        }
        match self.source(Side::Right, row) {
            Some((Side::Right, line)) => (line, fraction.clamp(0.0, 0.999)),
            _ => (doc.right.len() - 1, 0.0),
        }
    }

    /// Scrolls so that a line of the right side is at the top of the view, `fraction` of its height above the top.
    pub fn scroll_to_line_top(&mut self, line: usize, fraction: f32) {
        let row = self.row_for_line(line, Side::Right);
        let (top, next) = (self.scroll_y_for_row(row as f64), self.scroll_y_for_row(row as f64 + 1.0));
        self.scroll_to_y(top + (next - top).max(0.0) * fraction, false);
    }

    /// The same, once the canvas is next laid out: for one that was not on screen, whose rows may be out of date.
    pub fn scroll_to_line_top_later(&mut self, line: usize, fraction: f32) {
        self.pending_top = Some((line, fraction));
    }

    /// Scrolls so `row` (as `row_for_line` counts rows) sits `fraction` of the way down the viewport.
    pub fn scroll_to_row(&mut self, row: usize, fraction: f32, animated: bool) {
        self.scroll_to_row_at(row as f64, fraction, animated);
    }

    fn scroll_to_row_at(&mut self, row: f64, fraction: f32, animated: bool) {
        if (self.wraps_lines() || self.folding()) && self.is_text() && !self.wrap_is_current() {
            // Where the row is depends on wrapping or folding that is not up to date yet: the next frame scrolls there.
            self.pending_scroll = Some((row, fraction, animated));
            return;
        }
        self.pending_scroll = None;
        self.scroll_to_y(self.scroll_y_for_row(row) - self.bounds.h * fraction, animated);
    }

    /// Where a row (as `row_for_line` counts rows) is in the scroll space.
    fn scroll_y_for_row(&self, row: f64) -> f32 {
        match (self.wrapping(), &self.doc) {
            (Some(w), Some(doc)) => w.unit_for_row(doc, row) as f32 * self.lh(),
            _ => row as f32 * self.lh(),
        }
    }

    fn step_animation(&mut self, ui: &mut Ui) {
        let Some(a) = self.animation else { return };
        let t = (a.start.elapsed().as_secs_f32() / 0.16).min(1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        self.origin.y = (a.from + (a.to - a.from) * eased).clamp(0.0, self.max_y());
        if t >= 1.0 {
            self.animation = None;
        } else {
            ui.request_repaint();
        }
    }

    // MARK: Wrapping

    pub fn wraps_lines(&self) -> bool {
        self.wants_wrapping && self.merge().is_none()
    }

    /// Turns soft wrapping on or off. The line being looked at stays in view while the rows around it change height.
    pub fn set_wraps_lines(&mut self, on: bool) {
        if on == self.wants_wrapping {
            return;
        }
        let anchor = self.line_in_view();
        self.wants_wrapping = on;
        self.wrap.reset();
        if self.merge().is_some() {
            return;
        }
        self.goal_x = None;
        if on {
            self.origin.x = 0.0;
        }
        if let Some((side, line)) = anchor {
            let row = self.row_for_line(line, side);
            self.scroll_to_row(row, 0.3, false);
        }
    }

    // MARK: Caret

    pub fn caret_style(&self) -> CaretStyle {
        self.caret_style
    }

    /// The editing caret's shape (#128): drawn so from the next frame, solid at first as after a move.
    pub fn set_caret_style(&mut self, style: CaretStyle) {
        if style != self.caret_style {
            self.caret_style = style;
            self.blink_from = Instant::now();
        }
    }

    /// Where the caret at `column` of `line`, in the side being edited, is drawn, the line's first row starting at `top` and its
    /// text at `x0` (the inset included). A bar 2 wide just before the character; a block over the character, as wide
    /// as it is laid out (a wide one takes two cells), or one cell where there is none (at the end of the line, and
    /// for a tab, whose room may be wide); an underline under that cell.
    fn caret_shape(&self, ui: &mut Ui, line: usize, column: usize, x0: f32, top: f32) -> CaretShape {
        let lh = self.lh();
        let side = self.edit_side();
        let (x, sub) = self.wrapped_point(ui, side, line, column);
        let y = top + sub as f32 * lh;
        if self.caret_style == CaretStyle::Bar {
            return CaretShape { rect: Rect::new((x0 + x - 1.0).round(), y, 2.0, lh), glyph: None };
        }
        let text = self.line_text(side, line);
        let column = column.min(text.len());
        let next = text_editing::character_boundary(text, column, true);
        let glyph = (next > column && !text[column..next].starts_with('\t')).then_some(column..next);
        // As far as the character goes in its row, as laid out: a wide character's two cells, the last of a wrapped
        // row's included.
        let end = match (&glyph, self.wrapped_line(side, line)) {
            (None, _) => x,
            (Some(_), None) => self.x_of(ui, side, line, next),
            (Some(_), Some(w)) => {
                let span = w.span(side, line, sub);
                let layout = self.part_layout(ui, side, line, span.clone());
                layout.caret(next.min(span.end).saturating_sub(span.start)).x + self.row_indent(side, line, sub)
            }
        };
        let width = if end > x { end - x } else { self.font().char_width };
        let (left, right) = ((x0 + x).round(), (x0 + x + width).round());
        let rect = match self.caret_style {
            CaretStyle::Underline => Rect::new(left, y + lh - 2.0, right - left, 2.0),
            _ => Rect::new(left, y, right - left, lh),
        };
        let glyph = if self.caret_style == CaretStyle::Block { glyph.map(|g| (g, Point::new(x0 + x, y))) } else { None };
        CaretShape { rect, glyph }
    }

    // MARK: Folding

    pub fn folds_unchanged(&self) -> bool {
        self.wants_folds && self.merge().is_none()
    }

    /// Folds unchanged code away, or shows it all again. The line being looked at stays in view.
    pub fn set_folds_unchanged(&mut self, on: bool) {
        if on == self.wants_folds {
            return;
        }
        let anchor = self.line_in_view();
        self.wants_folds = on;
        self.fold_expansions.clear();
        self.folds_changed();
        if self.merge().is_some() {
            return;
        }
        if let Some((side, line)) = anchor {
            let row = self.row_for_line(line, side);
            self.scroll_to_row(row, 0.3, false);
        }
    }

    /// How many unchanged lines stay in view on each side of a change when unchanged code is folded.
    pub fn set_fold_context(&mut self, context: usize) {
        if context != self.fold_context {
            self.fold_context = context;
            self.folds_changed();
        }
    }

    fn folds_changed(&mut self) {
        self.hovered_fold = None;
        self.wrap.needs_layout = true;
    }

    /// Whether anything may be folded: unchanged code (#22), or blocks of code folded by hand (#114).
    fn folding(&self) -> bool {
        self.folds_unchanged() || !self.folded_blocks.is_empty()
    }

    /// The folds now in effect, as the lines of the right side each holds.
    pub fn folds(&self) -> Vec<Range<usize>> {
        self.wrapping().map(|w| w.folds().iter().map(|f| f.lines.clone()).collect()).unwrap_or_default()
    }

    /// Unfolds a fold, for as long as the file is shown: all of it but blocks folded inside what it holds.
    pub fn unfold(&mut self, index: usize) {
        let Some(fold) = self.wrapping().and_then(|w| w.folds().get(index)).cloned() else { return };
        let parts = (!fold.parts.is_empty()).then(|| fold.outer_parts());
        self.open(parts, &fold);
        self.folds_changed();
    }

    /// Unfolds whatever fold holds a line of a side, so that it can be shown; true if there was one. Scrolling to
    /// it waits for the next frame, which lays the rows out again.
    pub fn unfold_line(&mut self, line: usize, side: Side) -> bool {
        let Some(doc) = &self.doc else { return false };
        let (pane, row) = match self.mode() {
            Mode::SideBySide => (side, line),
            Mode::Unified => (Side::Right, doc.unified_row_of_line(line, side)),
            Mode::Single => (Side::Right, line),
        };
        if !self.wrapping().is_some_and(|w| w.is_folded(pane, row)) {
            return false;
        }
        self.reveal(row, pane);
        true
    }

    /// Unfolds what hides the start of a change, to go to it (F7): a block of code folded around it.
    pub fn unfold_hunk(&mut self, index: usize) {
        let Some(hunk) = self.doc.as_ref().and_then(|d| d.hunks().get(index)).cloned() else { return };
        let folded = |canvas: &Self, pane: Side, row: usize| canvas.wrapping().is_some_and(|w| w.is_folded(pane, row));
        match self.mode() {
            Mode::SideBySide => {
                if hunk.left_count > 0 && folded(self, Side::Left, hunk.left_start) {
                    self.reveal(hunk.left_start, Side::Left);
                }
                if hunk.right_count > 0 && folded(self, Side::Right, hunk.right_start) {
                    self.reveal(hunk.right_start, Side::Right);
                }
            }
            Mode::Unified => {
                let row = self.hunk_row(index);
                if folded(self, Side::Right, row) {
                    self.reveal(row, Side::Right);
                }
            }
            Mode::Single => {}
        }
    }

    /// Opens what folds a row away: the parts of its fold that hold it, so that blocks folded around it open and the
    /// rest stays folded.
    fn reveal(&mut self, row: usize, pane: Side) {
        let p = if self.mode() == Mode::SideBySide { pane as usize } else { 1 };
        let mut folds = self.wanted_folds();
        // Joined folds can leave the row in a gap between their parts on one side: then the whole fold opens.
        while let Some(fold) = folds.iter().find(|f| f.rows[p].contains(&row)).cloned() {
            let holding: Vec<fold::Part> = fold.parts.iter().filter(|part| part.rows[p].contains(&row)).cloned().collect();
            let parts = match (fold.parts.is_empty(), holding.is_empty()) {
                (true, _) => None,
                (false, true) => Some(fold.parts.clone()),
                (false, false) => Some(holding),
            };
            if !self.open(parts, &fold) {
                break;
            }
            folds = self.wanted_folds();
        }
        self.folds_changed();
    }

    /// Opens parts of a fold: blocks unfold, unchanged code joins what was unfolded by hand. None: the fold, which is
    /// unchanged code alone. False if that changed nothing.
    fn open(&mut self, parts: Option<Vec<fold::Part>>, fold: &fold::Fold) -> bool {
        let Some(parts) = parts else {
            self.fold_expansions.push(fold.lines.clone());
            return true;
        };
        let mut opened = false;
        for part in parts {
            match part.block {
                Some(block) => opened |= self.folded_blocks.remove(&block),
                None => {
                    self.fold_expansions.push(part.lines);
                    opened = true;
                }
            }
        }
        opened
    }

    /// The folds wanted now: unchanged code (#22) and blocks folded by hand (#114), joined where they overlap.
    fn wanted_folds(&self) -> Vec<fold::Fold> {
        let Some(doc) = self.doc.as_ref() else { return Vec::new() };
        let mode = self.mode();
        let unchanged = if self.folds_unchanged() { fold::folds(doc, mode, self.fold_context, &self.fold_expansions) } else { Vec::new() };
        if self.folded_blocks.is_empty() {
            return unchanged;
        }
        let blocks = fold::block_parts(doc, mode, &self.folded_blocks, |side| self.code_blocks(side));
        fold::merged(unchanged, blocks, doc, mode)
    }

    // MARK: Folding code (#114)

    /// A side's blocks of code, found once for its text as it is.
    fn code_blocks(&self, side: Side) -> &[CodeBlock] {
        // Where only some of the lines are here (#206), a block's end may be among the others.
        match self.doc.as_ref().filter(|d| matches!(d.content, Content::Text) && d.three_way.is_none() && d.buffer(side).numbers().is_none()) {
            Some(doc) => self.block_cache[side as usize].get_or_init(|| code_blocks::find(doc.buffer(side).lines())),
            None => &[],
        }
    }

    /// The blocks of code a row of a pane starts: the block of the line it shows, and in the unified view, for a line
    /// both sides have, the left side's too (folded side by side, say). The first is the one its arrow folds.
    fn block_keys(&self, pane: Side, row: usize) -> Vec<BlockKey> {
        let Some(doc) = self.doc.as_ref() else { return Vec::new() };
        let mut keys = Vec::new();
        let mut add = |side: Side, line: Option<u32>| {
            if let Some(line) = line.map(|l| l as usize) {
                if code_blocks::starting_at(self.code_blocks(side), line).is_some() {
                    keys.push(BlockKey { side, header: line });
                }
            }
        };
        match self.mode() {
            Mode::SideBySide => add(pane, u32::try_from(row).ok()),
            Mode::Single => add(Side::Right, u32::try_from(row).ok()),
            Mode::Unified => {
                let Some(r) = doc.unified_rows().get(row).copied() else { return Vec::new() };
                match r.kind {
                    RowKind::Removed => add(Side::Left, r.left),
                    RowKind::Added => add(Side::Right, r.right),
                    RowKind::Context => {
                        add(Side::Right, r.right);
                        add(Side::Left, r.left);
                    }
                }
            }
        }
        keys
    }

    /// Whether blocks of code can fold here: the document is text.
    pub fn can_fold_code(&self) -> bool {
        self.is_text() && self.merge().is_none()
    }

    /// Folds the block a row starts, or unfolds it when it is folded.
    pub fn toggle_block(&mut self, pane: Side, row: usize) {
        let keys = self.block_keys(pane, row);
        let Some(&first) = keys.first() else { return };
        if keys.iter().any(|k| self.folded_blocks.contains(k)) {
            for key in &keys {
                self.folded_blocks.remove(key);
            }
            self.folds_changed();
        } else if self.hidden_by_blocks(pane, row) {
            self.reveal(row + 1, pane);
        } else {
            self.fold_blocks(&[first]);
        }
    }

    /// Whether the code under a row folds away with a block folded beside it (side by side, the other side's) while
    /// the row's own block is open: its arrow shows it folded all the same, and opens what hides it.
    fn hidden_by_blocks(&self, pane: Side, row: usize) -> bool {
        self.wrapping().is_some_and(|w| w.fold(pane, row + 1).is_some_and(|i| w.folds()[i].holds_blocks()))
    }

    /// Folds blocks of code. A caret they would hide goes to the end of the line before the fold, as the IDE's does
    /// (first, or laying the folds out would open them again around it).
    fn fold_blocks(&mut self, keys: &[BlockKey]) {
        if keys.iter().all(|k| self.folded_blocks.contains(k)) {
            return;
        }
        // What is being typed goes in first: it may change the text, and with it the blocks.
        self.commit_composition();
        self.folded_blocks.extend(keys.iter().copied());
        if let Some(sel) = self.selection {
            let p = if self.mode() == Mode::SideBySide { sel.pane as usize } else { 1 };
            if let Some(rows) = self.wanted_folds().iter().find(|f| f.rows[p].contains(&sel.head.row)).map(|f| f.rows[p].clone()) {
                if let Some(e) = self.editor.as_mut() {
                    e.close_group();
                }
                self.goal_x = None;
                self.selection = if let Some(row) = rows.start.checked_sub(1) {
                    Some(TextSel::caret(sel.pane, TextPosition::new(row, self.row_text(sel.pane, row).len())))
                } else if rows.end < self.pane_row_count(sel.pane) {
                    Some(TextSel::caret(sel.pane, TextPosition::new(rows.end, 0)))
                } else {
                    None
                };
                self.blink_from = Instant::now();
            }
        }
        self.folds_changed();
    }

    /// Folds the innermost block around the caret that is still open (Ctrl+-); again, the one around that.
    pub fn fold_block_at_caret(&mut self) {
        let Some(sel) = self.selection else { return };
        let Some((side, line)) = self.source(sel.pane, sel.head.row) else { return };
        let Some(header) = code_blocks::innermost(self.code_blocks(side), line, |b| !self.folded_blocks.contains(&BlockKey { side, header: b.header }))
            .map(|b| b.header)
        else {
            return;
        };
        self.fold_blocks(&[BlockKey { side, header }]);
    }

    /// Unfolds the block that starts on the caret's line (Ctrl+=), or else the fold right after that line.
    pub fn unfold_block_at_caret(&mut self) {
        let Some(sel) = self.selection else { return };
        let keys: Vec<BlockKey> = self.block_keys(sel.pane, sel.head.row).into_iter().filter(|k| self.folded_blocks.contains(k)).collect();
        if !keys.is_empty() {
            for key in &keys {
                self.folded_blocks.remove(key);
            }
            self.folds_changed();
        } else if let Some(index) = self.wrapping().and_then(|w| w.fold_bar(sel.pane, sel.head.row + 1)) {
            self.unfold(index);
        }
    }

    /// Folds every block of code (Ctrl+Shift+-), on both sides of a comparison. The line being looked at stays in view.
    pub fn fold_all_blocks(&mut self) {
        let anchor = self.line_in_view();
        let sides: &[Side] = if self.mode() == Mode::Single { &[Side::Right] } else { &[Side::Left, Side::Right] };
        let keys: Vec<BlockKey> = sides.iter().flat_map(|&side| self.code_blocks(side).iter().map(move |b| BlockKey { side, header: b.header })).collect();
        self.fold_blocks(&keys);
        self.keep_in_view(anchor);
    }

    /// Unfolds every block of code folded by hand (Ctrl+Shift+=); unchanged code folded away stays folded.
    pub fn unfold_all_blocks(&mut self) {
        if !self.folded_blocks.is_empty() {
            let anchor = self.line_in_view();
            self.folded_blocks.clear();
            self.folds_changed();
            self.keep_in_view(anchor);
        }
    }

    /// Scrolls back to a line `line_in_view` gave, once the rows are laid out again.
    fn keep_in_view(&mut self, anchor: Option<(Side, usize)>) {
        if let Some((side, line)) = anchor {
            let row = self.row_for_line(line, side);
            self.scroll_to_row(row, 0.3, false);
        }
    }

    /// The blocks of code folded by hand, as (side, 0-based first line), in order (for the debug hooks and tests).
    pub fn folded_blocks(&self) -> Vec<(Side, usize)> {
        let mut keys: Vec<(Side, usize)> = self.folded_blocks.iter().map(|k| (k.side, k.header)).collect();
        keys.sort_by_key(|&(side, header)| (side as usize, header));
        keys
    }

    /// The kinds of change the folds' bars are coloured with, in order (for the debug hooks and tests).
    pub fn fold_changes(&self) -> Vec<Option<HunkKind>> {
        self.wrapping().map(|w| w.folds().iter().map(|f| f.change).collect()).unwrap_or_default()
    }

    /// The line of the side being edited `delta` lines up or down from `line`, passing over folded lines; like
    /// `line + delta` (it may be past either end) when nothing is folded. A fold that runs to either end of the
    /// file stops it at the last line before.
    pub(crate) fn line_stepping(&self, line: usize, delta: isize) -> isize {
        let Some(w) = self.wrapping().filter(|w| !w.folds().is_empty()) else { return line as isize + delta };
        let side = self.edit_side();
        let last = self.doc.as_ref().map_or(0, |d| d.buffer(side).len()) as isize - 1;
        // The folded lines that hold a line: side by side a pane's rows are its side's lines.
        let folded_around = |line: usize| match side {
            Side::Left => w.fold(side, line).map(|i| w.fold_rows(i, side)),
            Side::Right => w.fold_of_right_line(line).map(|i| w.folds()[i].lines.clone()),
        };
        let (mut line, mut steps) = (line as isize, delta);
        while steps != 0 {
            let step = steps.signum();
            let mut next = line + step;
            if let Some(folded) = usize::try_from(next).ok().and_then(folded_around) {
                next = if step > 0 { folded.end as isize } else { folded.start as isize - 1 };
                if next < 0 || next > last {
                    return line;
                }
            }
            line = next;
            steps -= step;
            if line < 0 || line > last {
                return line + steps;
            }
        }
        line
    }

    /// The rows of `rows` that show a line of their own, passing over folded ones.
    fn shown_rows(&self, pane: Side, rows: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        let w = self.wrapping().filter(|w| !w.folds().is_empty());
        let mut row = rows.start;
        std::iter::from_fn(move || {
            while row < rows.end {
                if let Some((w, f)) = w.and_then(|w| w.fold(pane, row).map(|f| (w, f))) {
                    row = w.fold_rows(f, pane).end;
                    continue;
                }
                row += 1;
                return Some(row - 1);
            }
            None
        })
    }

    /// The fold whose bar is under a point (relative to the canvas), if one is.
    fn fold_hit(&self, p: Point) -> Option<usize> {
        let w = self.wrapping().filter(|w| !w.folds().is_empty())?;
        if p.x < 0.0 || p.x >= self.bounds.w - self.edge() || self.divider_rect().is_some_and(|d| d.contains(p)) {
            return None;
        }
        if self.max_x() > 0.0 && p.y >= self.bounds.h - HSCROLL {
            return None;
        }
        let pane = self.pane_at(p);
        let scroll = self.resolve();
        let row = self.row_at(pane, p.y + if pane == Side::Left { scroll.left } else { scroll.right });
        w.fold_bar(pane, usize::try_from(row).ok()?)
    }

    /// The fold arrow under a point (relative to the canvas), if there is one there: its pane and row.
    fn arrow_hit(&self, p: Point) -> Option<(Side, usize)> {
        if !self.is_text() || p.y < 0.0 || p.y >= self.bounds.h || p.x < 0.0 || p.x >= self.bounds.w - self.edge() {
            return None;
        }
        if self.max_x() > 0.0 && p.y >= self.bounds.h - HSCROLL {
            return None;
        }
        let pane = self.pane_at(p);
        // The arrow's column, from the code to nearly the numbers.
        let x = self.arrow_x(pane);
        let reach = if self.mode() == Mode::SideBySide && pane == Side::Left { x - 6.0..x + 8.0 } else { x - 8.0..x + 6.0 };
        if !reach.contains(&p.x) {
            return None;
        }
        let scroll = self.resolve();
        let top = if pane == Side::Left { scroll.left } else { scroll.right };
        let row = usize::try_from(self.row_at(pane, p.y + top)).ok()?;
        if row >= self.pane_row_count(pane) || self.wrapping().is_some_and(|w| w.is_folded(pane, row)) {
            return None;
        }
        // A wrapped line's arrow is on its first row.
        if p.y + top >= self.row_y(pane, row) + self.lh() {
            return None;
        }
        (!self.block_keys(pane, row).is_empty()).then_some((pane, row))
    }

    /// Which file of the working tree is on the right side and may be run from here (#121), and where it would run; None
    /// for any other.
    pub fn set_runnable(&mut self, file: Option<(String, Place)>) {
        if file != self.runnable {
            self.runnable = file;
            self.update_run();
        }
    }

    /// Whether ▶ shows, asked again when the file or its first line changes. The text moves over to make room for it.
    fn update_run(&mut self) {
        self.shows_run = self.is_text()
            && self.runnable.as_ref().is_some_and(|(path, place)| {
                let first = self.doc.as_ref().and_then(|d| d.right.lines().first());
                script::is_script(path, first.map_or("", |l| l), *place)
            });
    }

    /// Where ▶ is, relative to the canvas: between the first line's number and where its fold arrow would be. None while
    /// that line is folded away or there is no ▶.
    pub fn run_rect(&self) -> Option<Rect> {
        if !self.shows_run {
            return None;
        }
        let row = self.edit_row(0);
        if self.wrapping().is_some_and(|w| w.is_folded(Side::Right, row)) {
            return None;
        }
        let y = self.row_y(Side::Right, row) - self.resolve().right;
        Some(Rect::new(self.text_rect(Side::Right).x - 31.0, y, 16.0, self.lh()))
    }

    fn run_hit(&self, p: Point) -> bool {
        p.y >= 0.0 && p.y < self.bounds.h && p.x >= 0.0 && p.x < self.bounds.w - self.edge() && self.run_rect().is_some_and(|r| r.contains(p))
    }

    /// ▶, over the square that lights up under the pointer.
    fn draw_run(&self, ui: &mut Ui, c: &CanvasColors) {
        let Some(at) = self.run_rect().filter(|r| r.bottom() > 0.0 && r.y < self.bounds.h) else { return };
        let (x, y) = ((self.bounds.x + at.x + 8.0).round(), self.bounds.y + at.y + at.h / 2.0);
        if self.hovered_run {
            let side = at.h.min(16.0);
            ui.round(Rect::new(x - side / 2.0, y - side / 2.0, side, side), 4.0, c.text.with_alpha(0.14));
        }
        let r = 4.0;
        let mut mark = VectorPath::new();
        mark.move_to(x - r + 1.0, y - r - 0.5);
        mark.line_to(x + r, y);
        mark.line_to(x - r + 1.0, y + r + 0.5);
        mark.close();
        ui.painter.fill_path(&mark, crate::paint::Placement { offset: Point::default(), scale: 1.0 }, c.added_mark);
    }

    /// Where the arrow is for the block that starts on a line of a side, relative to the canvas, while that line is in
    /// view (for the debug hooks and tests).
    pub fn arrow_point(&self, line: usize, side: Side) -> Option<Point> {
        let doc = self.doc.as_ref()?;
        let (pane, row) = match self.mode() {
            Mode::SideBySide => (side, line),
            Mode::Unified => (Side::Right, doc.unified_row_of_line(line, side)),
            Mode::Single => (Side::Right, line),
        };
        if self.block_keys(pane, row).is_empty() || self.wrapping().is_some_and(|w| w.is_folded(pane, row)) {
            return None;
        }
        let scroll = self.resolve();
        let y = self.row_y(pane, row) - if pane == Side::Left { scroll.left } else { scroll.right } + self.lh() / 2.0;
        (0.0..self.bounds.h).contains(&y).then(|| Point::new(self.arrow_x(pane), y))
    }

    /// The pane whose gutter (its numbers, the Annotate column, the fold arrows) a point is over.
    fn gutter_pane(&self, p: Point) -> Option<Side> {
        if !self.is_text() || p.y < 0.0 || p.y >= self.bounds.h {
            return None;
        }
        let pane = self.pane_at(p);
        let (band, text) = (self.band_rect(pane), self.text_rect(pane));
        let inside = if self.mode() == Mode::SideBySide && pane == Side::Left { p.x >= text.right() && p.x < band.right() } else { p.x >= band.x && p.x < text.x };
        inside.then_some(pane)
    }

    /// Where a fold's bar is, relative to the canvas, if it is in view (for the debug hooks and tests).
    pub fn fold_bar_rect(&self, index: usize, side: Side) -> Option<Rect> {
        let w = self.wrapping().filter(|w| index < w.folds().len())?;
        let pane = if self.mode() == Mode::SideBySide { side } else { Side::Right };
        let scroll = self.resolve();
        let y = self.row_y(pane, w.fold_rows(index, pane).start) - if pane == Side::Left { scroll.left } else { scroll.right };
        let band = self.band_rect(pane);
        let r = Rect::new(band.x, y, band.w, self.lh());
        (r.bottom() > 0.0 && r.y < self.bounds.h).then_some(r)
    }

    /// The line being looked at: the caret's while it is on screen, else the one 30% down the view.
    fn line_in_view(&self) -> Option<(Side, usize)> {
        let doc = self.doc.as_ref()?;
        if !matches!(doc.content, Content::Text) || self.bounds.h <= 1.0 {
            return None;
        }
        let scroll = self.resolve();
        if let Some(sel) = self.selection {
            let top = if sel.pane == Side::Left { scroll.left } else { scroll.right };
            let y = self.row_y(sel.pane, sel.head.row) - top;
            if (0.0..self.bounds.h).contains(&y) {
                if let Some(src) = self.source(sel.pane, sel.head.row) {
                    return Some(src);
                }
            }
        }
        let last = self.pane_row_count(Side::Right).checked_sub(1)?;
        let row = self.row_at(Side::Right, scroll.right + self.bounds.h * 0.3).max(0) as usize;
        self.source(Side::Right, row.min(last))
    }

    /// The wrapping, when lines wrap. Between a change and the next frame it may be out of date; it stands in until
    /// `refresh_wrap` brings it up to date.
    fn wrapping(&self) -> Option<&WrapLayout> {
        let on = self.wraps_lines() || (self.folding() && !self.wrap.folds().is_empty());
        (on && self.wrap.built && self.is_text()).then_some(&self.wrap)
    }

    /// The wrapping, when a line of a side takes more than one row.
    fn wrapped_line(&self, side: Side, line: usize) -> Option<&WrapLayout> {
        self.wrapping().filter(|w| w.rows(side, line) > 1)
    }

    /// How far a side's text may run before it breaks, in the current mode.
    fn wrap_width(&self, side: Side) -> f32 {
        let mode = self.mode();
        let pane = if mode == Mode::SideBySide { side } else { Side::Right };
        let cw = self.font().char_width;
        // Over the code, the buttons at the right edge would cover the ends of the rows.
        let buttons = match mode {
            Mode::SideBySide => 0.0,
            _ if !self.conflicts.is_empty() => 260.0,
            Mode::Unified if self.shows_revert_buttons || self.commit_ticks.is_some() => self.revert_size() + self.tick_size() + 26.0,
            _ => 0.0,
        };
        (self.text_rect(pane).w - TEXT_INSET - cw - buttons).floor().max(cw * 8.0)
    }

    /// Whether the wrapping matches the text, the mode and the room there is.
    fn wrap_is_current(&self) -> bool {
        let w = &self.wrap;
        let Some(doc) = &self.doc else { return true };
        if !self.wraps_lines() {
            return w.built && !w.needs_layout;
        }
        w.built
            && !w.needs_layout
            && w.dirty == [None, None]
            && [Side::Left, Side::Right]
                .into_iter()
                .all(|s| w.widths[s as usize] == self.wrap_width(s) && w.breaks[s as usize].len() == doc.buffer(s).len())
    }

    /// Brings the wrapping up to date at the start of a frame: breaks the lines whose text or room changed, then
    /// lays the rows out again. Most frames find nothing to do.
    fn refresh_wrap(&mut self, ui: &mut Ui) {
        let font = self.font();
        let wraps = self.wraps_lines();
        if !(wraps || self.folding()) || !self.is_text() {
            return;
        }
        if wraps && self.text_rect(Side::Right).w < font.char_width * 12.0 {
            // Not shown yet (or too narrow to be worth it): wait for room.
            return;
        }
        if self.folding() && self.wrap.built && !self.wrap.needs_layout {
            // A fold never hides where the selection ends (the caret, a line jumped to, a search hit).
            if let Some(sel) = self.selection.filter(|sel| self.wrap.fold(sel.pane, sel.head.row).is_some()) {
                self.reveal(sel.head.row, sel.pane);
            }
        }
        let cell = self.wrap_cell;
        let widths = [self.wrap_width(Side::Left), self.wrap_width(Side::Right)];
        let Some(doc) = self.doc.as_ref() else { return };
        let wrap = &mut self.wrap;
        let mut changed = false;
        for side in [Side::Left, Side::Right].into_iter().filter(|_| wraps) {
            let s = side as usize;
            let count = doc.buffer(side).len();
            if widths[s] != wrap.widths[s] || wrap.breaks[s].len() != count {
                let breaks: Vec<Breaks> = (0..count).map(|line| line_breaks(doc, &mut wrap.measured, ui, font, cell, side, line, widths[s])).collect();
                wrap.widths[s] = widths[s];
                wrap.dirty[s] = None;
                // A pane resized by a point usually breaks no line differently.
                if breaks != wrap.breaks[s] {
                    wrap.breaks[s] = breaks;
                    changed = true;
                }
            } else if let Some(lines) = wrap.dirty[s].take() {
                for line in lines.start..lines.end.min(count) {
                    let breaks = line_breaks(doc, &mut wrap.measured, ui, font, cell, side, line, widths[s]);
                    if breaks != wrap.breaks[s][line] {
                        wrap.breaks[s][line] = breaks;
                        changed = true;
                    }
                }
            }
        }
        if changed || wrap.needs_layout {
            self.lay_out_rows();
        }
    }

    /// Lays the rows out again from the breaks and the folds (see `refresh_wrap`).
    fn lay_out_rows(&mut self) {
        let mode = self.mode();
        let lh = self.lh();
        // When only the room changed (the window was resized), what is at the top of the view stays there.
        let anchor = match self.doc.as_ref() {
            Some(doc) => (self.wrap.built && !self.wrap.needs_layout).then(|| self.wrap.row_for_unit(doc, (self.origin.y / lh) as f64)),
            None => return,
        };
        let mut folds = self.wanted_folds();
        // Folding never hides where the selection ends: what folds it away stays open.
        if let Some(sel) = self.selection {
            let p = if mode == Mode::SideBySide { sel.pane as usize } else { 1 };
            while let Some(fold) = folds.iter().find(|f| f.rows[p].contains(&sel.head.row)).cloned() {
                let holding: Vec<fold::Part> = fold.parts.iter().filter(|part| part.rows[p].contains(&sel.head.row)).cloned().collect();
                let parts = match (fold.parts.is_empty(), holding.is_empty()) {
                    (true, _) => None,
                    (false, true) => Some(fold.parts.clone()),
                    (false, false) => Some(holding),
                };
                if !self.open(parts, &fold) {
                    break;
                }
                folds = self.wanted_folds();
            }
        }
        let Some(doc) = self.doc.as_ref() else { return };
        let wrap = &mut self.wrap;
        wrap.build(doc, mode, folds);
        if let Some(row) = anchor {
            self.origin.y = wrap.unit_for_row(doc, row) as f32 * lh;
        }
        self.clamp_scroll();
        if let Some((line, before)) = self.wrap_anchor.take() {
            self.keep_line_at(line, before);
        }
    }

    /// The content y at the top of a pane.
    fn pane_scroll(&self, pane: Side) -> f32 {
        let scroll = self.resolve();
        if pane == Side::Left { scroll.left } else { scroll.right }
    }

    /// How far below the top of the view a line of the side being edited is.
    fn edit_line_y(&self, line: usize) -> f32 {
        let side = self.edit_side();
        self.row_y(side, self.edit_row(line)) - self.pane_scroll(side)
    }

    /// Scrolls so `line` of the side being edited is `before` from the top of the view again, where it was before an
    /// edit moved the rows around it.
    fn keep_line_at(&mut self, line: usize, before: f32) {
        for _ in 0..4 {
            let after = self.edit_line_y(line);
            if (after - before).abs() < 0.5 {
                break;
            }
            self.scroll_by(0.0, after - before);
        }
    }

    /// How far a printable ASCII character of the code font goes, as the backend lays a run of them out (what lines
    /// of plain ASCII are broken by).
    fn measure_cell(ui: &mut Ui, font: CodeFont) -> f32 {
        let sample: String = (0x20u8..0x7F).map(char::from).collect();
        let request = TextRequest { text: Arc::from(sample.as_str()), style: TextStyle::new(font.font), runs: Vec::new(), bold_ranges: Vec::new() };
        let w = ui.backend.layout(&request).caret(sample.len()).x / sample.len() as f32;
        if w.is_finite() && w > 0.0 {
            w
        } else {
            font.char_width
        }
    }

    /// Top of a pane's row, from the top of the pane's content.
    fn row_y(&self, pane: Side, row: usize) -> f32 {
        match self.wrapping() {
            Some(w) => w.top(pane, row) as f32 * self.lh(),
            None => row as f32 * self.lh(),
        }
    }

    /// The pane's row at a height in its content; like `floor(y / line height)`, it may be past either end.
    fn row_at(&self, pane: Side, y: f32) -> isize {
        let unit = (y / self.lh()).floor() as isize;
        match self.wrapping() {
            Some(w) => w.row_at_unit(pane, unit),
            None => unit,
        }
    }

    /// Height of a pane's content, in line heights.
    fn pane_units(&self, pane: Side) -> usize {
        self.wrapping().map_or_else(|| self.pane_row_count(pane), |w| w.pane_total(pane))
    }

    /// Height of the scroll space, in line heights.
    fn scroll_units(&self) -> usize {
        self.wrapping().map_or_else(|| self.row_count(), |w| w.total)
    }

    /// How far visual row `sub` of a line is indented: the rows after the first, as far as the line is.
    fn row_indent(&self, side: Side, line: usize, sub: usize) -> f32 {
        if sub == 0 {
            return 0.0;
        }
        wrap::indent_of(self.line_text(side, line), self.wrap.widths[side as usize].max(0.0), self.font().char_width)
    }

    /// Where column `column` of a line is drawn: how far from the start of the text (the inset not included), and
    /// on which of the line's visual rows.
    fn wrapped_point(&self, ui: &mut Ui, side: Side, line: usize, column: usize) -> (f32, usize) {
        let Some(w) = self.wrapped_line(side, line) else { return (self.x_of(ui, side, line, column), 0) };
        let sub = w.sub(side, line, column);
        let span = w.span(side, line, sub);
        let layout = self.part_layout(ui, side, line, span.clone());
        (layout.caret(column.saturating_sub(span.start)).x + self.row_indent(side, line, sub), sub)
    }

    /// The column of a line under `x` (from the start of the text, the inset not included) on visual row `sub`.
    fn column_in_row(&self, ui: &mut Ui, side: Side, line: usize, sub: usize, x: f32) -> usize {
        let Some(w) = self.wrapped_line(side, line) else { return self.column_at(ui, side, line, x) };
        let sub = sub.min(w.rows(side, line) - 1);
        let span = w.span(side, line, sub);
        let layout = self.part_layout(ui, side, line, span.clone());
        let x = (x - self.row_indent(side, line, sub)).max(0.0);
        let text = self.line_text(side, line);
        let mut column = span.start + layout.hit_test(Point::new(x, layout.baseline()));
        if span.end != usize::MAX && column >= span.end {
            // Past the end of a row that goes on below: the column at the break would show at the start of the next.
            column = text_editing::character_boundary(text, span.end, false).max(span.start);
        }
        column.min(text.len())
    }

    /// Rectangles over `range` of a line whose row starts at `y`, with the text starting at `x0` (the inset not
    /// included): one, or with wrapping one on each visual row the range reaches.
    fn range_rects(&self, ui: &mut Ui, side: Side, line: usize, range: Range<usize>, y: f32, x0: f32) -> Vec<Rect> {
        let lh = self.lh();
        let Some(w) = self.wrapped_line(side, line) else {
            let layout = self.line_layout(ui, side, line);
            let a = layout.caret(range.start).x;
            let b = layout.caret(range.end).x;
            return vec![Rect::new(x0 + TEXT_INSET + a, y + 1.0, (b - a).max(1.0), lh - 2.0)];
        };
        if range.start >= range.end {
            let (x, sub) = self.wrapped_point(ui, side, line, range.start);
            return vec![Rect::new(x0 + TEXT_INSET + x, y + sub as f32 * lh + 1.0, 1.0, lh - 2.0)];
        }
        let mut rects = Vec::new();
        for sub in 0..w.rows(side, line) {
            let span = w.span(side, line, sub);
            let (a, b) = (range.start.max(span.start), range.end.min(span.end));
            if a >= b {
                continue;
            }
            let layout = self.part_layout(ui, side, line, span.clone());
            let x = x0 + TEXT_INSET + self.row_indent(side, line, sub);
            let (xa, xb) = (layout.caret(a - span.start).x, layout.caret(b - span.start).x);
            rects.push(Rect::new(x + xa, y + sub as f32 * lh + 1.0, (xb - xa).max(1.0), lh - 2.0));
        }
        rects
    }

    /// The selected part of a line whose row starts at `y`, from column `from` to `to` (None: on through the line
    /// break), with the text starting at `x0`: a rectangle on each visual row it covers.
    #[allow(clippy::too_many_arguments)]
    fn selection_rects(&self, ui: &mut Ui, side: Side, line: usize, from: usize, to: Option<usize>, y: f32, x0: f32) -> Vec<Rect> {
        let lh = self.lh();
        let cw = self.font().char_width;
        let Some(w) = self.wrapped_line(side, line) else {
            let layout = self.line_layout(ui, side, line);
            let a = if from > 0 { layout.caret(from).x } else { 0.0 };
            // One cell past the end stands for the line break.
            let b = to.map_or(layout.size().w + cw, |to| layout.caret(to).x).max(a);
            return vec![Rect::new(x0 + TEXT_INSET + a, y, b - a, lh)];
        };
        let count = w.rows(side, line);
        let mut rects = Vec::new();
        for sub in 0..count {
            let span = w.span(side, line, sub);
            let last = sub == count - 1;
            let a = from.max(span.start);
            // Starts on a later row, or ended at the very start of this one.
            if !last && a >= span.end {
                continue;
            }
            if to.is_some_and(|to| sub > 0 && to <= span.start) {
                break;
            }
            let layout = self.part_layout(ui, side, line, span.clone());
            let xa = layout.caret(a - span.start).x;
            let xb = match to {
                Some(to) if to <= span.end => layout.caret(to - span.start).x,
                _ if last => layout.size().w + cw,
                _ => layout.caret(span.end - span.start).x,
            }
            .max(xa);
            let x = x0 + TEXT_INSET + self.row_indent(side, line, sub);
            rects.push(Rect::new(x + xa, y + sub as f32 * lh, xb - xa, lh));
        }
        rects
    }

    // MARK: Text

    /// A row's text laid out, coloured by its syntax.
    fn line_layout(&self, ui: &mut Ui, side: Side, line: usize) -> Rc<dyn TextLayout> {
        self.part_layout(ui, side, line, 0..usize::MAX)
    }

    /// Bytes `span` of what is drawn of a line, laid out on their own and coloured by its syntax: a visual row of a
    /// wrapped line (each row is laid out alone, so its tab stops count from its start).
    fn part_layout(&self, ui: &mut Ui, side: Side, line: usize, span: Range<usize>) -> Rc<dyn TextLayout> {
        let font = self.font();
        let mut style = TextStyle::new(font.font);
        style.tab_width = 4;
        let Some(buffer) = self.doc.as_ref().map(|d| d.buffer(side)) else {
            return ui.layout(TextRequest { text: Arc::from(""), style, runs: Vec::new(), bold_ranges: Vec::new() });
        };
        let Some(text) = buffer.lines().get(line) else {
            return ui.layout(TextRequest { text: Arc::from(""), style, runs: Vec::new(), bold_ranges: Vec::new() });
        };
        let shown = display_text(text);
        let start = text_editing::floor_boundary(&shown, span.start.min(shown.len()));
        let end = text_editing::floor_boundary(&shown, span.end.min(shown.len())).max(start);
        let mut runs = Vec::new();
        if let Some(c) = self.colors.as_ref() {
            // Tokens come in order along the line: a row of a long line looks at its own and no others.
            let tokens = buffer.spans_at(line);
            let first = tokens.partition_point(|t| (t.start + t.length) as usize <= start);
            for token in &tokens[first..] {
                if token.start as usize >= end {
                    break;
                }
                if token.kind == TokenKind::Plain {
                    continue;
                }
                let a = (token.start as usize).max(start);
                let b = (token.start as usize + token.length as usize).min(end);
                if a < b {
                    runs.push(ColorRun { range: (a - start) as u32..(b - start) as u32, color: c.token(token.kind) });
                }
            }
        }
        ui.layout(TextRequest { text: Arc::from(&shown[start..end]), style, runs, bold_ranges: Vec::new() })
    }

    /// Distance of a column from the start of a line, as laid out.
    fn x_of(&self, ui: &mut Ui, side: Side, line: usize, column: usize) -> f32 {
        let layout = self.line_layout(ui, side, line);
        layout.caret(column).x
    }

    /// The column nearest a distance from the start of a line.
    fn column_at(&self, ui: &mut Ui, side: Side, line: usize, x: f32) -> usize {
        let layout = self.line_layout(ui, side, line);
        let len = self.doc.as_ref().and_then(|d| d.buffer(side).lines().get(line)).map_or(0, |t| t.len());
        layout.hit_test(Point::new(x, layout.baseline())).min(len)
    }

    fn line_text(&self, side: Side, line: usize) -> &str {
        self.doc.as_ref().and_then(|d| d.buffer(side).lines().get(line)).map_or("", |s| s.as_str())
    }

    fn row_text(&self, pane: Side, row: usize) -> &str {
        match self.source(pane, row) {
            Some((side, line)) => self.line_text(side, line),
            None => "",
        }
    }

    // MARK: Editing support

    /// The selection as positions of the lines being edited, when it is somewhere that can be edited.
    pub fn edit_selection(&self) -> Option<crate::core::editor_session::Selection> {
        self.editor.as_ref()?;
        let sel = self.selection?;
        if self.mode() == Mode::SideBySide && sel.pane != self.edit_side() {
            return None;
        }
        Some(crate::core::editor_session::Selection { anchor: self.line_position(sel.anchor), head: self.line_position(sel.head) })
    }

    /// A row of the pane being edited (the right one, but for two texts) as a position in its side's lines. In the
    /// unified view a removed row stands for the start of the next line that is still there.
    pub fn line_position(&self, p: TextPosition) -> TextPosition {
        let Some(doc) = &self.doc else { return TextPosition::new(0, 0) };
        let lines = doc.buffer(self.edit_side()).lines();
        if lines.is_empty() {
            return TextPosition::new(0, 0);
        }
        if self.mode() != Mode::Unified {
            return text_editing::clamp(p, lines);
        }
        let rows = doc.unified_rows();
        if rows.is_empty() {
            return TextPosition::new(0, 0);
        }
        let mut row = p.row.min(rows.len() - 1);
        if let Some(r) = rows[row].right {
            return text_editing::clamp(TextPosition::new(r as usize, p.column), lines);
        }
        while row < rows.len() && rows[row].right.is_none() {
            row += 1;
        }
        if row < rows.len() {
            return TextPosition::new(rows[row].right.unwrap() as usize, 0);
        }
        let last = lines.len() - 1;
        TextPosition::new(last, lines[last].len())
    }

    /// A position in the side being edited as a row of its pane.
    pub fn row_position(&self, p: TextPosition) -> TextPosition {
        TextPosition::new(self.edit_row(p.row), p.column)
    }

    pub fn edit_row(&self, line: usize) -> usize {
        match (&self.doc, self.mode()) {
            (Some(doc), Mode::Unified) => doc.unified_row_of_line(line, Side::Right),
            _ => line,
        }
    }

    // MARK: Hunks under the mouse

    /// The change shown at `p` (relative to the canvas), if there is one there.
    fn hunk_at(&self, p: Point) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        if !matches!(doc.content, Content::Text) || p.x >= self.bounds.w - self.edge() || doc.three_way.is_some() {
            return None;
        }
        if let Some(h) = self.revert_hit(p).or(self.tick_hit(p)) {
            return Some(h);
        }
        let side = self.pane_at(p);
        let scroll = self.resolve();
        let top = if side == Side::Left { scroll.left } else { scroll.right };
        let row = self.row_at(side, p.y + top);
        if row < 0 || row as usize >= self.pane_row_count(side) {
            return None;
        }
        let row = row as usize;
        match self.mode() {
            Mode::Unified => doc.unified_rows()[row].hunk.map(|h| h as usize),
            Mode::SideBySide => {
                let index = Self::first_hunk(doc, side, row);
                let hunk = doc.hunks().get(index)?;
                let (start, count) = if side == Side::Left { (hunk.left_start, hunk.left_count) } else { (hunk.right_start, hunk.right_count) };
                (row >= start && row < start + count).then_some(index)
            }
            Mode::Single => None,
        }
    }

    /// The side of two texts under a place in the window, for a file dropped there; `None` outside them.
    pub fn text_side_at(&self, at: Point) -> Option<Side> {
        (self.other_editor.is_some() && self.bounds.contains(at)).then(|| self.pane_at(Point::new(at.x - self.bounds.x, at.y - self.bounds.y)))
    }

    /// Where a side's text and its line numbers are, in the window.
    pub fn side_rect(&self, side: Side) -> Rect {
        self.band_rect(side).offset(self.bounds.x, self.bounds.y)
    }

    fn pane_at(&self, p: Point) -> Side {
        if self.mode() != Mode::SideBySide || self.shows_incoming() {
            return Side::Right;
        }
        if p.x < self.pane_width() + CONNECTOR / 2.0 {
            Side::Left
        } else {
            Side::Right
        }
    }

    fn revert_hit(&self, p: Point) -> Option<usize> {
        self.revert_hits.iter().find(|(r, _)| r.inset(-3.0).contains(p)).map(|(_, h)| *h)
    }

    fn tick_hit(&self, p: Point) -> Option<usize> {
        self.tick_hits.iter().find(|(r, _)| r.inset(-3.0).contains(p)).map(|(_, h)| *h)
    }

    fn conflict_hit(&self, p: Point) -> Option<(usize, ConflictChoice)> {
        self.conflict_hits.iter().find(|(r, _, _)| r.inset(-2.0).contains(p)).map(|(_, b, c)| (*b, *c))
    }

    /// The right side's line a row of the right pane shows.
    fn right_line(&self, row: usize) -> Option<usize> {
        let doc = self.doc.as_ref()?;
        match self.mode() {
            Mode::SideBySide | Mode::Single => (row < doc.right.len()).then_some(row),
            Mode::Unified => doc.unified_rows().get(row)?.right.map(|r| r as usize),
        }
    }

    /// The line whose Annotate label is under `p`, when it has a commit.
    fn annotated_line(&self, p: Point) -> Option<usize> {
        let width = self.annotation_width();
        let x0 = self.annotation_x();
        let annotations = self.annotations.as_ref()?;
        if width <= 0.0 || p.x < x0 || p.x >= x0 + width {
            return None;
        }
        let row = self.row_at(Side::Right, p.y + self.resolve().right);
        if row < 0 {
            return None;
        }
        let line = self.right_line(row as usize)?;
        annotations.index_at_line(line).map(|_| line)
    }

    /// The pane position under `p` (relative to the canvas).
    fn position_at(&self, ui: &mut Ui, p: Point, pane: Side) -> Option<TextPosition> {
        let count = self.pane_row_count(pane);
        if count == 0 {
            return None;
        }
        let scroll = self.resolve();
        let top = if pane == Side::Left { scroll.left } else { scroll.right };
        let y = p.y + top;
        let raw = self.row_at(pane, y);
        if raw < 0 {
            return Some(TextPosition::new(0, 0));
        }
        let row = (raw as usize).min(count - 1);
        if let Some(index) = self.wrapping().and_then(|w| w.fold_bar(pane, row)) {
            // On a fold's bar (a selection dragged across it): the start of the line after the fold, or the end of the
            // one before it, so that the selection takes in what is folded without unfolding it.
            let folded = self.wrap.fold_rows(index, pane);
            if folded.end < count {
                return Some(TextPosition::new(folded.end, 0));
            }
            let before = folded.start.checked_sub(1)?;
            return Some(TextPosition::new(before, self.row_text(pane, before).len()));
        }
        let (side, line) = self.source(pane, row)?;
        if raw as usize >= count {
            return Some(TextPosition::new(row, self.line_text(side, line).len()));
        }
        let x = p.x - (self.text_rect(pane).x + TEXT_INSET - scroll.x);
        // Which of the line's visual rows the point is on.
        let sub = self.wrapping().map_or(0, |w| ((y / self.lh()).floor() as isize - w.top(pane, row) as isize).max(0) as usize);
        Some(TextPosition::new(row, self.column_in_row(ui, side, line, sub, x)))
    }

    // MARK: Ticks

    fn tick_states(&mut self) -> Vec<Inclusion> {
        let Some(doc) = &self.doc else { return Vec::new() };
        if let Some(c) = &self.tick_cache {
            if c.len() == doc.hunks().len() {
                return c.clone();
            }
        }
        let Some(ticks) = &self.commit_ticks else { return Vec::new() };
        let count = |range: Range<usize>, lines: &HashSet<usize>| -> usize {
            if range.len() < lines.len() {
                range.filter(|l| lines.contains(l)).count()
            } else {
                lines.iter().filter(|&&l| range.contains(&l)).count()
            }
        };
        let states: Vec<Inclusion> = doc
            .hunks()
            .iter()
            .map(|h| {
                if !ticks.included {
                    return Inclusion::Off;
                }
                let left = h.left_start..h.left_start + h.left_count;
                let right = h.right_start..h.right_start + h.right_count;
                let total = left.len() + right.len();
                let out = count(left, &ticks.removed) + count(right, &ticks.added);
                if out == 0 {
                    Inclusion::On
                } else if out == total {
                    Inclusion::Off
                } else {
                    Inclusion::Mixed
                }
            })
            .collect();
        self.tick_cache = Some(states.clone());
        states
    }

    fn revert_size(&self) -> f32 {
        (self.lh() - 2.0).round().clamp(13.0, 18.0)
    }

    fn tick_size(&self) -> f32 {
        (self.lh() - 4.0).round().clamp(12.0, 15.0)
    }

    /// Lays out the buttons on each visible change: in the ribbon between the panes, or at the right edge in the
    /// unified view; with ticks, each change's tick too.
    fn layout_buttons(&mut self, ui: &mut Ui, scroll: &Scroll) {
        self.revert_hits.clear();
        self.tick_hits.clear();
        self.conflict_hits.clear();
        if self.merge().is_some() {
            self.layout_answers(scroll);
            return;
        }
        let mode = self.mode();
        let reverts = self.shows_revert_buttons;
        let ticks = self.commit_ticks.is_some();
        let states = if ticks { self.tick_states() } else { Vec::new() };
        let lh = self.lh();
        let h = self.bounds.h;
        if let Some(doc) = &self.doc {
            if (reverts || ticks) && matches!(mode, Mode::SideBySide | Mode::Unified) && !doc.hunks().is_empty() {
                let (size, boxs) = (self.revert_size(), self.tick_size());
                let pw = self.pane_width();
                let (x, tick_x) = if mode == Mode::SideBySide {
                    (
                        if reverts && ticks { pw + CONNECTOR - size - 4.0 } else { pw + (CONNECTOR - size) / 2.0 },
                        if reverts && ticks { pw + 4.0 } else { pw + (CONNECTOR - boxs) / 2.0 },
                    )
                } else {
                    let x = self.bounds.w - self.edge() - size - 10.0;
                    (x, if reverts { x - boxs - 6.0 } else { self.bounds.w - self.edge() - boxs - 10.0 })
                };
                let (x, tick_x) = (x.round(), tick_x.round());
                let mut index = if mode == Mode::SideBySide {
                    Self::first_hunk(doc, Side::Left, self.row_at(Side::Left, scroll.left).max(0) as usize)
                        .min(Self::first_hunk(doc, Side::Right, self.row_at(Side::Right, scroll.right).max(0) as usize))
                } else {
                    let top_row = self.row_at(Side::Right, scroll.right).max(0) as usize;
                    let (mut lo, mut hi) = (0, doc.hunks().len());
                    while lo < hi {
                        let mid = (lo + hi) / 2;
                        let hk = &doc.hunks()[mid];
                        if self.hunk_row(mid) + hk.left_count + hk.right_count < top_row {
                            lo = mid + 1;
                        } else {
                            hi = mid;
                        }
                    }
                    lo
                };
                while index < doc.hunks().len() {
                    // A change folded away has no buttons until its fold opens.
                    if self.is_folded_away(index) {
                        index += 1;
                        continue;
                    }
                    let hunk = &doc.hunks()[index];
                    let (bottom, rest);
                    if mode == Mode::SideBySide {
                        let l0 = self.row_y(Side::Left, hunk.left_start) - scroll.left;
                        let r0 = self.row_y(Side::Right, hunk.right_start) - scroll.right;
                        if l0.min(r0) > h {
                            break;
                        }
                        bottom = (self.row_y(Side::Left, hunk.left_end()) - scroll.left).max(self.row_y(Side::Right, hunk.right_end()) - scroll.right);
                        let left = l0 + if hunk.left_count > 0 { lh / 2.0 } else { 0.0 };
                        let right = r0 + if hunk.right_count > 0 { lh / 2.0 } else { 0.0 };
                        rest = (left + right) / 2.0 - size / 2.0;
                    } else {
                        let top = self.row_y(Side::Right, self.hunk_row(index)) - scroll.right;
                        if top > h {
                            break;
                        }
                        bottom = self.row_y(Side::Right, self.hunk_row(index) + hunk.left_count + hunk.right_count) - scroll.right;
                        rest = top + (lh - size) / 2.0;
                    }
                    // A change taller than the viewport keeps its buttons in sight while any of it is.
                    let y = rest.max(3.0f32.min(bottom - size - 3.0)).round();
                    if bottom >= 0.0 && ticks && index < states.len() {
                        self.tick_hits.push((Rect::new(tick_x, (y + (size - boxs) / 2.0).round(), boxs, boxs), index));
                    }
                    if bottom >= 0.0 && reverts {
                        self.revert_hits.push((Rect::new(x, y, size, size), index));
                    }
                    index += 1;
                }
            }
            // Three buttons on each conflict's `<<<<<<<` line, at the right edge.
            if !self.conflicts.is_empty() && (mode != Mode::Single || doc.is_plain_file) {
                let font = Font::ui((self.font().font.size - 1.0).clamp(10.0, 13.0)).weight(Weight::Semibold);
                let right = self.bounds.w - self.edge() - 10.0;
                for (index, block) in self.conflicts.iter().enumerate() {
                    let row = if mode == Mode::Unified { doc.unified_row_of_line(block.start, Side::Right) } else { block.start };
                    let top = self.row_y(Side::Right, row) - scroll.right;
                    if top <= -lh || top >= h {
                        continue;
                    }
                    let mut x = right;
                    for (choice, title) in Self::conflict_choices().into_iter().rev() {
                        let text_w = ui.text_width(&title, font);
                        let pill = Size::new((text_w + 14.0).ceil(), (lh - 2.0).min(font.size * 1.3 + 4.0).ceil());
                        x -= pill.w;
                        self.conflict_hits.push((Rect::new(x.round(), (top + (lh - pill.h) / 2.0).round(), pill.w, pill.h), index, choice));
                        x -= 6.0;
                    }
                }
            }
        }
        if self.hovered_revert.is_some_and(|h| !self.revert_hits.iter().any(|(_, i)| *i == h)) {
            self.hovered_revert = None;
        }
        if self.hovered_tick.is_some_and(|h| !self.tick_hits.iter().any(|(_, i)| *i == h)) {
            self.hovered_tick = None;
        }
    }

    fn conflict_choices() -> [(ConflictChoice, String); 3] {
        [
            (ConflictChoice::Ours, l("Keep HEAD", "保留 HEAD")),
            (ConflictChoice::Theirs, l("Take Incoming", "采用传入")),
            (ConflictChoice::Both, l("Both", "两者都要")),
        ]
    }

    // MARK: The frame

    /// Draws the canvas in `rect` and handles the mouse over it. Returns what it asks of its owner.
    pub fn show(&mut self, ui: &mut Ui, id: Id, rect: Rect, focused: bool) -> Vec<CanvasAction> {
        let theme = ui.theme;
        self.colors = Some(theme.canvas.clone());
        let font = CodeFont::new(ui, theme.code_font());
        if self.font != Some(font) {
            self.font = Some(font);
            // Another face or size: every line breaks somewhere else.
            self.wrap_cell = Self::measure_cell(ui, font);
            self.wrap.reset();
        }
        // In three panes the incoming version has a canvas of its own at the right end, and this one the rest.
        let whole = rect;
        let rect = self.place_panes(whole);
        let resized = self.bounds.size() != rect.size();
        self.bounds = rect;
        if resized {
            self.clamp_scroll();
        }
        self.refresh_wrap(ui);
        if let Some(position) = self.pending.take() {
            if rect.h > 1.0 {
                self.apply_initial_position(ui, position);
            } else {
                self.pending = Some(position);
            }
        }
        if let Some((row, fraction, animated)) = self.pending_scroll.take() {
            self.scroll_to_row_at(row, fraction, animated);
        }
        if let Some((line, fraction)) = self.pending_top.take() {
            self.scroll_to_line_top(line, fraction);
        }
        self.step_animation(ui);
        if !focused && self.has_composition() {
            // Whatever an input method was composing goes in as typed, rather than being lost.
            self.commit_composition();
        }
        if std::mem::take(&mut self.reveal_pending) {
            self.reveal_caret(ui);
        }

        // The wheel; Ctrl+wheel zooms.
        if let Some(delta) = ui.scroll_target(id.with("scroll"), whole) {
            if ui.mods().ctrl {
                if delta.y.abs() > 0.5 {
                    self.actions.push(CanvasAction::Zoom(if delta.y < 0.0 { 1 } else { -1 }));
                }
            } else if self.overscroll_wheel(delta) {
                self.scroll_by(delta.x, delta.y);
                self.actions.push(CanvasAction::UserScrolled);
                if self.hovered_annotation.is_some() {
                    self.hovered_annotation = None;
                    self.annotation_hover = None;
                }
            }
        }

        let scroll = self.resolve();
        self.layout_buttons(ui, &scroll);
        let r = ui.interact(id, rect);
        self.handle_mouse(ui, id, &r, focused);
        self.handle_panes(ui, id, focused);
        let scroll = self.resolve();

        if self.overscroll.is_active() {
            let outcome = self.overscroll.tick(self.now());
            self.apply_overscroll(outcome);
        }
        if self.overscroll.is_active() || self.overscroll_hint.is_some() {
            // Resting wheels send nothing: the time moves the bar on.
            ui.repaint_after(Duration::from_millis(16));
        }

        let colors = theme.canvas.clone();
        ui.clipped(whole, |ui| {
            ui.fill(whole, colors.background);
            self.draw(ui, &scroll, &colors, focused && !self.three.is_active);
            self.draw_incoming(ui, &colors);
            if let Some(hint) = &self.overscroll_hint {
                overscroll_bar(ui, whole, hint);
            }
        });
        if std::mem::take(&mut self.ime_cancel) {
            ui.st.ime_reset = true;
        }
        std::mem::take(&mut self.actions)
    }

    fn apply_initial_position(&mut self, ui: &mut Ui, position: InitialPosition) {
        self.clamp_scroll();
        match position {
            InitialPosition::Keep => {
                if let Some(line) = self.pending_line_reveal.take() {
                    self.reveal_line(ui, line);
                }
            }
            InitialPosition::Line(line) => self.reveal_line(ui, line),
            InitialPosition::Origin(origin) => {
                self.origin = origin;
                self.clamp_scroll();
            }
            InitialPosition::Change { last } if self.merge().is_some() => self.start_at_a_stop(last),
            InitialPosition::Change { last } => {
                let Some(doc) = &self.doc else { return };
                if !doc.hunks().is_empty() && matches!(doc.content, Content::Text) && !doc.is_plain_file {
                    let index = if last { doc.hunks().len() - 1 } else { 0 };
                    let line = doc.hunks()[index].right_start;
                    self.focused_hunk = Some(index);
                    // Ready to type where the change is.
                    self.place_caret(line, 0);
                    let row = self.hunk_row(index);
                    if row > self.visible_row_count() / 3 {
                        self.scroll_to_row(row, 0.2, false);
                    }
                } else if self.edit_selection().is_none() {
                    self.place_caret(0, 0);
                }
            }
        }
    }

    /// Scrolls to a 1-based line of the new side and tints it.
    pub fn reveal_line(&mut self, _ui: &mut Ui, line: usize) {
        let Some(doc) = &self.doc else { return };
        // Of two texts, the one with the caret.
        let side = self.edit_side();
        let count = doc.buffer(side).len();
        if !matches!(doc.content, Content::Text) || count == 0 {
            return;
        }
        let index = line.saturating_sub(1).min(count - 1);
        self.place_caret(index, 0);
        self.focus_line = Some((side, index));
        let row = self.row_for_line(index, side);
        self.scroll_to_row(row, 0.35, false);
    }

    /// Reveals a line once the canvas has a size (when it may not have one yet).
    pub fn reveal_line_later(&mut self, line: usize) {
        self.pending_line_reveal = Some(line);
        if self.pending.is_none() {
            self.pending = Some(InitialPosition::Keep);
        }
    }

    pub fn focus_hunk(&mut self, index: usize, animated: bool) {
        self.focused_hunk = Some(index);
        // A change folded away inside a block of code comes out of its fold, caret or not.
        self.unfold_hunk(index);
        let left = self.edit_side() == Side::Left;
        if let Some(line) = self.doc.as_ref().and_then(|d| d.hunks().get(index)).map(|h| if left { h.left_start } else { h.right_start }) {
            self.place_caret(line, 0);
        }
        self.scroll_to_row(self.hunk_row(index), 0.25, animated);
    }

    fn handle_mouse(&mut self, ui: &mut Ui, id: Id, r: &crate::ui::Response, focused: bool) {
        let origin = self.bounds.origin();
        let local = |p: Point| Point::new(p.x - origin.x, p.y - origin.y);
        let mouse = local(ui.mouse());

        // Hover.
        if r.hovered && self.drag == Drag::None {
            let line = self.annotated_line(mouse);
            if line != self.hovered_annotation {
                self.hovered_annotation = line;
                self.annotation_hover = line.and_then(|l| {
                    let entry = self.annotations.as_ref()?.entry_at_line(l)?.clone();
                    let row = self.edit_row(l);
                    let at = Point::new(
                        origin.x + self.annotation_x() + self.annotation_width(),
                        origin.y + self.row_y(Side::Right, row) - self.resolve().right,
                    );
                    Some((entry, at))
                });
            }
            self.hovered_revert = self.revert_hit(mouse);
            self.hovered_tick = self.tick_hit(mouse);
            self.hovered_conflict = self.conflict_hit(mouse);
            let nothing_else = self.hovered_revert.is_none() && self.hovered_tick.is_none() && self.hovered_conflict.is_none();
            self.gutter_hover = self.gutter_pane(mouse);
            self.hovered_arrow = if nothing_else { self.arrow_hit(mouse) } else { None };
            self.hovered_run = nothing_else && self.run_hit(mouse);
            self.hovered_fold = if nothing_else && self.hovered_arrow.is_none() { self.fold_hit(mouse) } else { None };
            let in_annotations = self.annotation_width() > 0.0
                && mouse.x >= self.annotation_x()
                && mouse.x < self.annotation_x() + self.annotation_width();
            let over_ruler = mouse.x >= self.bounds.w - self.edge();
            let over_hscroll = self.has_sideways_bar() && mouse.y >= self.bounds.h - HSCROLL;
            if self.hovered_revert.is_some()
                || self.hovered_tick.is_some()
                || self.hovered_conflict.is_some()
                || line.is_some()
                || self.hovered_fold.is_some()
                || self.hovered_arrow.is_some()
                || self.hovered_run
            {
                ui.set_cursor(CursorIcon::Hand);
            } else if !over_hscroll && self.divider_rect().is_some_and(|d| d.contains(mouse)) {
                ui.set_cursor(CursorIcon::ResizeHorizontal);
            } else if in_annotations || over_ruler || over_hscroll {
                ui.set_cursor(CursorIcon::Arrow);
            } else if self.is_text() {
                ui.set_cursor(CursorIcon::Text);
            }
        } else if !r.hovered && self.drag == Drag::None {
            self.hovered_revert = None;
            self.hovered_tick = None;
            self.hovered_conflict = None;
            self.hovered_fold = None;
            self.gutter_hover = None;
            self.hovered_arrow = None;
            self.hovered_run = false;
            if self.hovered_annotation.is_some() {
                self.hovered_annotation = None;
                self.annotation_hover = None;
            }
        }

        if r.secondary {
            ui.focus(id);
            let aw = self.annotation_width();
            if aw > 0.0 && self.annotations.is_some() && mouse.x >= self.annotation_x() && mouse.x < self.annotation_x() + aw {
                // The Annotate column has a menu of its own (#119), in place of the commit's card.
                let row = self.row_at(Side::Right, mouse.y + self.resolve().right);
                let line = if row < 0 { None } else { self.right_line(row as usize) };
                self.annotation_hover = None;
                self.hovered_annotation = None;
                self.actions.push(CanvasAction::AnnotationMenu { at: ui.mouse(), line });
                ui.consume();
                return;
            }
            let hunk = self.hunk_at(mouse);
            let pane = self.pane_at(mouse);
            if self.other_editor.is_some() && pane != self.edit_side() {
                // The menu's Paste goes to the text it was opened on.
                self.take_side(pane);
                if let Some(at) = self.position_at(ui, mouse, pane) {
                    self.selection = Some(TextSel::caret(pane, at));
                }
            }
            self.context_location = self.position_at(ui, mouse, pane).and_then(|at| self.editor_place(pane, at));
            self.actions.push(CanvasAction::ContextMenu { at: ui.mouse(), hunk });
            ui.consume();
            return;
        }

        if r.pressed {
            ui.focus(id);
            // A click ends whatever an input method was composing.
            self.commit_composition();
            if let Some(e) = self.editor.as_mut() {
                e.close_group();
            }
            self.goal_x = None;
            self.blink_from = Instant::now();
            if self.has_ruler() && mouse.x >= self.bounds.w - RULER {
                self.drag = Drag::Ruler;
                self.scroll_ruler(mouse.y);
                return;
            }
            if self.minimap_rect().is_some_and(|m| m.contains(mouse)) {
                self.press_minimap(mouse.y);
                return;
            }
            if self.has_sideways_bar() && mouse.y >= self.bounds.h - HSCROLL {
                let (thumb, _) = self.hscroll_thumb();
                let grab = if thumb.contains(Point::new(mouse.x, mouse.y)) { mouse.x - thumb.x } else { thumb.w / 2.0 };
                self.drag = Drag::HScroll { grab };
                self.drag_hscroll(mouse.x);
                return;
            }
            if let Some(h) = self.tick_hit(mouse) {
                self.drag = Drag::Tick(h);
                return;
            }
            if let Some(h) = self.revert_hit(mouse) {
                self.drag = Drag::Revert(h);
                return;
            }
            if let Some((b, c)) = self.conflict_hit(mouse) {
                self.drag = Drag::Conflict(b, c);
                return;
            }
            if let Some(divider) = self.divider_rect().filter(|d| d.contains(mouse)) {
                // The strip between the sides moves the line between them; a double click puts it back in the middle.
                let three_panes = self.merge().is_some();
                if self.other_editor.is_none() && !three_panes {
                    self.selection = None;
                }
                if r.double_clicked && three_panes {
                    self.three.border = Some(Border::Even);
                } else if r.double_clicked {
                    self.set_split(0.5);
                    self.actions.push(CanvasAction::DividerMoved(None));
                } else {
                    self.drag = Drag::Divider { grab: mouse.x - divider.x };
                }
                return;
            }
            if self.run_hit(mouse) {
                self.drag = Drag::Run;
                return;
            }
            if let Some((pane, row)) = self.arrow_hit(mouse) {
                // An arrow beside the line numbers folds its block of code, or unfolds it (#114).
                self.toggle_block(pane, row);
                return;
            }
            if let Some(fold) = self.fold_hit(mouse) {
                // A fold's bar unfolds it.
                self.unfold(fold);
                return;
            }
            let aw = self.annotation_width();
            if aw > 0.0 && mouse.x >= self.annotation_x() && mouse.x < self.annotation_x() + aw {
                // A click on a line with a commit shows that commit; the column never selects text.
                if let Some(entry) = self.annotated_line(mouse).and_then(|l| self.annotations.as_ref()?.entry_at_line(l).cloned()) {
                    self.annotation_hover = None;
                    self.hovered_annotation = None;
                    self.actions.push(CanvasAction::OpenAnnotation(entry));
                }
                return;
            }
            let side = self.pane_at(mouse);
            self.take_keyboard();
            self.take_side(side);
            let Some(pos) = self.position_at(ui, mouse, side) else {
                self.selection = None;
                return;
            };
            if r.triple_clicked {
                let len = self.row_text(side, pos.row).len();
                self.selection = Some(TextSel { pane: side, anchor: TextPosition::new(pos.row, 0), head: TextPosition::new(pos.row, len) });
            } else if r.double_clicked {
                let range = word_range(self.row_text(side, pos.row), pos.column);
                self.selection = Some(TextSel {
                    pane: side,
                    anchor: TextPosition::new(pos.row, range.start),
                    head: TextPosition::new(pos.row, range.end),
                });
            } else {
                match self.selection {
                    Some(current) if r.mods.shift && current.pane == side => {
                        self.selection = Some(TextSel { pane: side, anchor: current.anchor, head: pos })
                    }
                    _ => self.selection = Some(TextSel::caret(side, pos)),
                }
                self.drag = Drag::Select;
            }
            return;
        }

        if r.dragging {
            match self.drag {
                Drag::Ruler => self.scroll_ruler(mouse.y),
                Drag::Minimap { .. } => self.drag_minimap(mouse.y),
                Drag::HScroll { .. } => self.drag_hscroll(mouse.x),
                Drag::Divider { grab } => {
                    if self.merge().is_some() {
                        self.three.border = Some(Border::To(mouse.x - grab));
                    } else {
                        self.set_split(self.split_ending_left_at(mouse.x - grab));
                    }
                    ui.set_cursor(CursorIcon::ResizeHorizontal);
                }
                Drag::Select => {
                    if let Some(current) = self.selection {
                        if mouse.y < 0.0 {
                            self.scroll_by(0.0, mouse.y.max(-60.0));
                            ui.repaint_after(Duration::from_millis(16));
                        } else if mouse.y > self.bounds.h {
                            self.scroll_by(0.0, (mouse.y - self.bounds.h).min(60.0));
                            ui.repaint_after(Duration::from_millis(16));
                        }
                        if let Some(pos) = self.position_at(ui, mouse, current.pane) {
                            self.selection = Some(TextSel { pane: current.pane, anchor: current.anchor, head: pos });
                        }
                    }
                }
                _ => {}
            }
        }

        if let Some(Event::MouseUp { button: MouseButton::Left, pos, .. }) = &ui.event {
            if self.drag == Drag::None || ui.is_consumed() {
                return;
            }
            let at = local(*pos);
            let drag = std::mem::replace(&mut self.drag, Drag::None);
            match drag {
                // How three panes share the room is kept only as long as the window.
                Drag::Divider { .. } if self.merge().is_some() => {}
                Drag::Divider { .. } => self.actions.push(CanvasAction::DividerMoved(Some(self.split))),
                Drag::Tick(h) => {
                    if self.tick_hit(at) == Some(h) {
                        self.actions.push(CanvasAction::ToggleCommitHunk(h));
                    }
                }
                Drag::Revert(h) => {
                    // Like any button: it fires only if the mouse is still on it when released.
                    if self.revert_hit(at) == Some(h) {
                        self.actions.push(CanvasAction::RevertHunk(h));
                    }
                }
                Drag::Conflict(b, c) => {
                    if self.conflict_hit(at) == Some((b, c)) {
                        self.actions.push(CanvasAction::ResolveConflict(b, c));
                    }
                }
                Drag::Run => {
                    if self.run_hit(at) {
                        self.actions.push(CanvasAction::Run);
                    }
                }
                Drag::Select => {
                    if let Some(current) = self.selection {
                        if self.editor.is_some() && (self.mode() != Mode::SideBySide || current.pane == self.edit_side()) {
                            // In editable text an empty selection is the caret; in the unified view a click on a
                            // removed line lands on the line that follows it.
                            if self.mode() == Mode::Unified && current.is_empty() {
                                let caret = self.row_position(self.line_position(current.head));
                                self.selection = Some(TextSel::caret(Side::Right, caret));
                            }
                        } else if current.is_empty() && !focused {
                            self.selection = None;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn ruler_scale(&self) -> f32 {
        let total = self.scroll_units() as f32 + self.bottom_padding() / self.lh();
        self.lh().min(self.bounds.h / total.max(1.0))
    }

    fn scroll_ruler(&mut self, y: f32) {
        let row = y / self.ruler_scale().max(0.0001);
        self.scroll_to_y(row * self.lh() - self.bounds.h / 2.0, false);
        self.actions.push(CanvasAction::UserScrolled);
    }

    /// The horizontal scrollbar's thumb and track, relative to the canvas.
    fn hscroll_thumb(&self) -> (Rect, Rect) {
        let track = Rect::new(0.0, self.bounds.h - HSCROLL, self.bounds.w - self.edge(), HSCROLL);
        let max = self.max_x();
        let view = self.text_rect(Side::Right).w.max(1.0);
        let total = view + max;
        let w = (track.w * view / total).max(24.0).min(track.w);
        let x = if max > 0.0 { (track.w - w) * (self.origin.x / max) } else { 0.0 };
        (Rect::new(x, track.y + 1.0, w, HSCROLL - 2.0), track)
    }

    fn drag_hscroll(&mut self, x: f32) {
        let Drag::HScroll { grab } = self.drag else { return };
        let (thumb, track) = self.hscroll_thumb();
        let span = (track.w - thumb.w).max(1.0);
        self.origin.x = (((x - grab) / span) * self.max_x()).clamp(0.0, self.max_x());
    }

    // MARK: Drawing

    fn draw(&mut self, ui: &mut Ui, scroll: &Scroll, c: &CanvasColors, focused: bool) {
        let Some(doc) = &self.doc else { return };
        if !matches!(doc.content, Content::Text) || self.bounds.w <= 1.0 || self.bounds.h <= 1.0 {
            return;
        }
        let mode = self.mode();
        for pane in [Side::Left, Side::Right] {
            // The result, left of the incoming version, is drawn by the canvas beside this one.
            if pane == Side::Left && (mode != Mode::SideBySide || self.shows_incoming()) {
                continue;
            }
            let top = if pane == Side::Left { scroll.left } else { scroll.right };
            self.draw_pane(ui, pane, top, scroll.x, c, focused);
        }
        if mode == Mode::SideBySide {
            self.draw_connectors(ui, scroll, c);
        }
        if self.has_ruler() {
            self.draw_minimap(ui, scroll, c);
            self.draw_ruler(ui, scroll, c);
        }
        self.draw_buttons(ui, c);
        self.draw_answers(ui, c);
        if self.has_sideways_bar() {
            let (thumb, _) = self.hscroll_thumb();
            let o = self.bounds.origin();
            let hot = matches!(self.drag, Drag::HScroll { .. })
                || (ui.mouse().y >= o.y + self.bounds.h - HSCROLL * 2.0 && self.bounds.contains(ui.mouse()));
            if ui.theme.strong_scrollbars {
                // Full height, like the ruler's prominent thumb.
                let thumb = Rect::new(thumb.x, thumb.y - 1.0, thumb.w, thumb.h + 2.0);
                ui.round(thumb.offset(o.x, o.y), 1.0, Theme::strong_thumb(c.ruler_thumb, hot));
            } else {
                ui.round(thumb.offset(o.x, o.y), 3.0, c.ruler_thumb.with_alpha((c.ruler_thumb.a * if hot { 2.2 } else { 1.4 }).min(1.0)));
            }
        }
    }

    fn visible_rows(&self, pane: Side, top: f32, count: usize) -> Option<Range<usize>> {
        if count == 0 {
            return None;
        }
        let first = (self.row_at(pane, top).max(0) as usize).min(count - 1);
        let last = (self.row_at(pane, top + self.bounds.h).max(first as isize) as usize).min(count - 1);
        Some(first..last + 1)
    }

    fn draw_pane(&self, ui: &mut Ui, pane: Side, top: f32, sx: f32, c: &CanvasColors, focused: bool) {
        let Some(doc) = &self.doc else { return };
        let o = self.bounds.origin();
        let band = self.band_rect(pane).offset(o.x, o.y);
        let text = self.text_rect(pane).offset(o.x, o.y);
        let lh = self.lh();
        let count = self.pane_row_count(pane);
        let Some(rows) = self.visible_rows(pane, top, count) else { return };
        let mode = self.mode();
        let y_of = |row: usize| band.y + self.row_y(pane, row) - top;
        let ticks = self.commit_ticks.as_ref();
        ui.push_clip(band);

        // Change bands, the marks of changes with no lines on this side, lines left out of the commit, the focus bar.
        let mut words: Vec<(Rect, Color)> = Vec::new();
        let hidden_row = |row: usize| self.wrapping().is_some_and(|w| w.is_folded(pane, row));
        match mode {
            Mode::SideBySide if self.is_result(pane) => self.draw_bands(ui, &rows, top, band, c),
            Mode::SideBySide => {
                let mut index = Self::first_hunk(doc, pane, rows.start);
                while index < doc.hunks().len() {
                    let hunk = &doc.hunks()[index];
                    let (start, n) = if pane == Side::Left { (hunk.left_start, hunk.left_count) } else { (hunk.right_start, hunk.right_count) };
                    if start > rows.end {
                        break;
                    }
                    let shown = self.change_colors(index, c);
                    if n == 0 {
                        if !self.hides_boundary(pane, start) {
                            ui.fill(Rect::new(band.x, y_of(start) - 1.0, band.w, 2.0), shown.mark);
                        }
                    } else {
                        let a = start.max(rows.start);
                        let b = (start + n).min(rows.end);
                        if a < b {
                            let r = Rect::new(band.x, y_of(a), band.w, y_of(b) - y_of(a));
                            // Folded rows show nothing of their own: a fold's bar stands in for them, in the colour of a
                            // change it hides.
                            for run in self.shown_runs(pane, a..b) {
                                ui.fill(Rect::new(band.x, y_of(run.start), band.w, y_of(run.end) - y_of(run.start)), shown.line);
                                if let Some(t) = ticks {
                                    self.fill_excluded(ui, t, pane, run.clone(), (pane, run.start, top), band, c);
                                }
                            }
                            if self.focused_hunk == Some(index) {
                                let x = if pane == Side::Left { band.right() - 2.5 } else { band.x };
                                words.push((Rect::new(x, r.y, 2.5, r.h), shown.mark));
                            }
                            let inline = if pane == Side::Left { &hunk.left_inline } else { &hunk.right_inline };
                            for line in a..b.min(start + inline.len()) {
                                if ticks.is_some_and(|t| t.is_excluded(pane, line)) || hidden_row(line) {
                                    continue;
                                }
                                for range in &inline[line - start] {
                                    for r in self.range_rects(ui, pane, line, range.start as usize..range.end as usize, y_of(line), text.x - sx) {
                                        words.push((r, shown.word));
                                    }
                                }
                            }
                        }
                    }
                    index += 1;
                }
            }
            Mode::Unified => {
                let data = doc.unified_rows();
                let end = rows.end.min(data.len());
                let mut row = rows.start;
                while row < end {
                    let first = data[row];
                    if first.kind == RowKind::Context {
                        row += 1;
                        continue;
                    }
                    let mut next = row + 1;
                    while next < end && data[next].kind == first.kind && data[next].hunk == first.hunk {
                        next += 1;
                    }
                    let added = first.kind == RowKind::Added;
                    let r = Rect::new(band.x, y_of(row), band.w, y_of(next) - y_of(row));
                    for run in self.shown_runs(pane, row..next) {
                        ui.fill(Rect::new(band.x, y_of(run.start), band.w, y_of(run.end) - y_of(run.start)), if added { c.added } else { c.removed_line });
                        if let Some(t) = ticks {
                            let side = if added { Side::Right } else { Side::Left };
                            let first_line = if added { data[run.start].right } else { data[run.start].left }.unwrap_or(0) as usize;
                            self.fill_excluded(ui, t, side, first_line..first_line + run.len(), (pane, run.start, top), band, c);
                        }
                    }
                    if first.hunk.is_some_and(|h| Some(h as usize) == self.focused_hunk) {
                        words.push((Rect::new(band.x, r.y, 2.5, r.h), if added { c.added_mark } else { c.removed_mark }));
                    }
                    if let Some(hunk) = first.hunk.and_then(|h| doc.hunks().get(h as usize)) {
                        for (i, item) in data.iter().enumerate().take(next).skip(row) {
                            if hidden_row(i) {
                                continue;
                            }
                            let (side, line, start, inline) = if added {
                                let line = item.right.unwrap_or(0) as usize;
                                (Side::Right, line, hunk.right_start, &hunk.right_inline)
                            } else {
                                let line = item.left.unwrap_or(0) as usize;
                                (Side::Left, line, hunk.left_start, &hunk.left_inline)
                            };
                            let Some(offset) = line.checked_sub(start) else { continue };
                            if offset >= inline.len() || ticks.is_some_and(|t| t.is_excluded(side, line)) {
                                continue;
                            }
                            for range in &inline[offset] {
                                for r in self.range_rects(ui, side, line, range.start as usize..range.end as usize, y_of(i), text.x - sx) {
                                    words.push((r, if added { c.added_word } else { c.removed_word }));
                                }
                            }
                        }
                    }
                    row = next;
                }
            }
            Mode::Single => {}
        }

        // The bars standing in for folded code: unchanged code, or blocks folded by hand (#114), those in the colour of
        // a change they hide.
        let mut bars: Vec<(usize, usize, bool)> = Vec::new();
        if let Some(w) = self.wrapping() {
            for (index, fold) in w.folds().iter().enumerate() {
                let folded_rows = w.fold_rows(index, pane);
                if folded_rows.is_empty() || folded_rows.start < rows.start {
                    continue;
                }
                if folded_rows.start >= rows.end {
                    break;
                }
                let bar = Rect::new(band.x, y_of(folded_rows.start), band.w, lh);
                if let Some(kind) = fold.change {
                    ui.fill(bar, c.line(kind));
                }
                if self.hovered_fold == Some(index) {
                    ui.fill(bar, c.text.with_alpha(0.12));
                } else if fold.change.is_none() {
                    ui.fill(bar, c.text.with_alpha(0.06));
                }
                let blocks = fold.holds_blocks();
                bars.push((folded_rows.start, if blocks { folded_rows.len() } else { fold.lines.len() }, blocks));
            }
        }
        let folded = |row: usize| self.wrapping().is_some_and(|w| w.is_folded(pane, row));

        // The focus line's tint.
        let focus_row = self.focus_line.and_then(|(side, line)| match mode {
            Mode::SideBySide => (side == pane).then_some(line),
            Mode::Unified => Some(doc.unified_row_of_line(line, side)),
            Mode::Single => (side == Side::Right).then_some(line),
        });
        if let Some(fr) = focus_row.filter(|&r| !folded(r)) {
            ui.fill(Rect::new(text.x, y_of(fr), text.w, y_of(fr + 1) - y_of(fr)), c.focus_line);
        }

        // Gutter: annotations, line numbers, unified signs, fold arrows.
        self.draw_gutter(ui, pane, &rows, top, band, c);
        self.draw_arrows(ui, pane, &rows, top, band, c);
        if pane == Side::Right {
            self.draw_run(ui, c);
        }

        // Focus bars over the gutter edge.
        for (r, color) in words.iter().filter(|(r, _)| r.w == 2.5 && r.h >= lh - 0.5 && (r.x == band.x || r.x == band.right() - 2.5)) {
            ui.fill(*r, *color);
        }
        ui.pop_clip();

        // The text area: word highlights, search hits, the selection, the glyphs, the caret.
        ui.push_clip(text);
        for (r, color) in &words {
            if !(r.w == 2.5 && (r.x == band.x || r.x == band.right() - 2.5)) {
                ui.round(*r, 2.5, *color);
            }
        }
        if !self.matches_by_line[0].is_empty() || !self.matches_by_line[1].is_empty() {
            let active = self.current_match.and_then(|i| self.matches.get(i));
            for row in self.shown_rows(pane, rows.clone()) {
                let Some((side, line)) = self.source(pane, row) else { continue };
                let Some(ranges) = self.matches_by_line[side as usize].get(&line) else { continue };
                for range in ranges {
                    for r in self.range_rects(ui, side, line, range.clone(), y_of(row), text.x - sx) {
                        ui.round(r, 2.5, c.search_match);
                    }
                }
                if let Some(m) = active.filter(|m| m.side == side && m.line == line) {
                    for r in self.range_rects(ui, side, line, m.range.clone(), y_of(row), text.x - sx) {
                        ui.round(r, 2.5, c.search_current);
                    }
                }
            }
        }
        if let Some(sel) = self.selection.filter(|s| !s.is_empty() && (mode != Mode::SideBySide || s.pane == pane)) {
            let (lower, upper) = (sel.lower(), sel.upper());
            let first = lower.row.max(rows.start);
            let last = upper.row.min(rows.end.saturating_sub(1));
            for row in self.shown_rows(pane, first..last + 1) {
                if first > last {
                    break;
                }
                let Some((side, line)) = self.source(pane, row) else { continue };
                let from = if row == lower.row { lower.column } else { 0 };
                let to = (row == upper.row).then_some(upper.column);
                for r in self.selection_rects(ui, side, line, from, to, y_of(row), text.x - sx) {
                    ui.fill(r, c.selection);
                }
            }
        }
        let baseline = self.font().baseline;
        for (row, count, blocks) in bars {
            // A fold's bar says how much it holds.
            let label = match (blocks, count) {
                (false, _) => l("⋯  {} unchanged lines", "⋯  {} 行未变更"),
                (true, 1) => l("⋯  {} line", "⋯  {} 行"),
                (true, _) => l("⋯  {} lines", "⋯  {} 行"),
            }
            .replace("{}", &count.to_string());
            let layout = ui.text_layout(&label, TextStyle::new(self.font().font));
            ui.painter.text(layout.as_ref(), Point::new(text.x - sx + TEXT_INSET, y_of(row) + baseline - layout.baseline()), c.gutter_text_strong);
        }
        for row in self.shown_rows(pane, rows.clone()) {
            let Some((side, line)) = self.source(pane, row) else { continue };
            if let Some(w) = self.wrapped_line(side, line) {
                // Each visual row of a wrapped line is laid out on its own.
                for sub in 0..w.rows(side, line) {
                    let y = y_of(row) + sub as f32 * lh;
                    if y + lh < band.y || y > band.bottom() {
                        continue;
                    }
                    let layout = self.part_layout(ui, side, line, w.span(side, line, sub));
                    let x = text.x - sx + TEXT_INSET + self.row_indent(side, line, sub);
                    ui.painter.text(layout.as_ref(), Point::new(x, y + baseline - layout.baseline()), c.text);
                }
                continue;
            }
            let layout = self.line_layout(ui, side, line);
            let origin = Point::new(text.x - sx + TEXT_INSET, y_of(row) + baseline - layout.baseline());
            if origin.x + layout.size().w >= text.x {
                ui.painter.text(layout.as_ref(), origin, c.text);
            }
        }
        // What an empty side of two texts is for.
        if let Some(words) = self.placeholder.as_ref().filter(|_| self.other_editor.is_some() && doc.buffer(pane).is_blank()) {
            let mut style = TextStyle::new(self.font().font);
            style.max_width = Some((text.w - TEXT_INSET * 2.0).max(1.0));
            let layout = ui.layout(TextRequest { text: Arc::from(words.as_str()), style, runs: Vec::new(), bold_ranges: Vec::new() });
            ui.painter.text(layout.as_ref(), Point::new(text.x + TEXT_INSET, y_of(0) + baseline - layout.baseline()), c.text.alpha(0.42));
        }
        // The caret, while the keyboard is here and the text can be edited; it blinks once it rests.
        if focused && pane == self.edit_side() {
            if let (Some(_), Some(sel)) = (&self.editor, self.selection) {
                if (mode != Mode::SideBySide || sel.pane == pane) && rows.contains(&sel.head.row) {
                    if let Some((_, line)) = self.source(pane, sel.head.row).filter(|(side, _)| *side == pane) {
                        let (x, sub) = self.wrapped_point(ui, pane, line, sel.head.column);
                        let y = y_of(sel.head.row) + sub as f32 * lh;
                        let elapsed = self.blink_from.elapsed().as_millis() as u64;
                        let on = elapsed < 550 || ((elapsed - 550) / 530) % 2 == 1;
                        if on {
                            let shape = self.caret_shape(ui, line, sel.head.column, text.x - sx + TEXT_INSET, y_of(sel.head.row));
                            ui.fill(shape.rect, c.text);
                            // A block shows the character it covers inverted, as it is drawn in the line.
                            if let Some((bytes, at)) = shape.glyph {
                                let mut style = TextStyle::new(self.font().font);
                                style.tab_width = 4;
                                let request = TextRequest { text: Arc::from(&self.line_text(pane, line)[bytes]), style, runs: Vec::new(), bold_ranges: Vec::new() };
                                let layout = ui.layout(request);
                                ui.push_clip(shape.rect);
                                ui.painter.text(layout.as_ref(), Point::new(at.x, at.y + baseline - layout.baseline()), c.background);
                                ui.pop_clip();
                            }
                        }
                        let wait = if elapsed < 550 { 550 - elapsed } else { 530 - (elapsed - 550) % 530 };
                        ui.repaint_after(Duration::from_millis(wait.max(1)));
                        // Where the input method puts its windows.
                        ui.st.ime_area = Some(Rect::new(text.x - sx + TEXT_INSET + x, y, 2.0, lh));
                    }
                }
            }
            // What an input method is still composing is underlined in place.
            if let Some((row_line, range)) = self.editor.as_ref().and_then(|e| e.marked().cloned()) {
                let row = self.edit_row(row_line);
                if rows.contains(&row) {
                    for r in self.range_rects(ui, pane, row_line, range, y_of(row), text.x - sx) {
                        ui.fill(Rect::new(r.x, r.bottom() - 1.5, r.w, 1.5), c.text);
                    }
                }
            }
        }
        ui.pop_clip();
    }

    /// The arrows beside the line numbers (#114): on the first line of every folded block, pointing at its bar, and on
    /// every block's while the mouse is over the pane's gutter.
    fn draw_arrows(&self, ui: &mut Ui, pane: Side, rows: &Range<usize>, top: f32, band: Rect, c: &CanvasColors) {
        let shows_open = self.gutter_hover == Some(pane);
        if !shows_open && self.folded_blocks.is_empty() {
            return;
        }
        let (lh, r) = (self.lh(), 3.5);
        let x = (self.bounds.x + self.arrow_x(pane)).round();
        let at = crate::paint::Placement { offset: Point::default(), scale: 1.0 };
        for row in self.shown_rows(pane, rows.clone()) {
            let keys = self.block_keys(pane, row);
            if keys.is_empty() {
                continue;
            }
            let folded = keys.iter().any(|k| self.folded_blocks.contains(k)) || self.hidden_by_blocks(pane, row);
            if !folded && !shows_open {
                continue;
            }
            let y = band.y + self.row_y(pane, row) - top + lh / 2.0;
            let color = if self.hovered_arrow == Some((pane, row)) {
                c.text
            } else if folded {
                c.gutter_text_strong
            } else {
                c.gutter_text
            };
            let mut path = VectorPath::new();
            if folded {
                // ›: there is more, folded away below.
                path.move_to(x - r / 2.0, y - r);
                path.line_to(x + r / 2.0, y);
                path.line_to(x - r / 2.0, y + r);
            } else {
                path.move_to(x - r, y - r / 2.0);
                path.line_to(x, y + r / 2.0);
                path.line_to(x + r, y - r / 2.0);
            }
            ui.painter.stroke_path(&path, at, 1.5, color);
        }
    }

    /// The runs of `rows` a pane shows lines of: all of them, less those folded away (bars and all).
    fn shown_runs(&self, pane: Side, rows: Range<usize>) -> Vec<Range<usize>> {
        let Some(w) = self.wrapping().filter(|w| !w.folds().is_empty()) else { return vec![rows] };
        let mut runs = Vec::new();
        let mut row = rows.start;
        while row < rows.end {
            if let Some(f) = w.fold(pane, row) {
                row = w.fold_rows(f, pane).end;
                continue;
            }
            let mut end = row + 1;
            while end < rows.end && !w.is_folded(pane, end) {
                end += 1;
            }
            runs.push(row..end);
            row = end;
        }
        runs
    }

    /// Whether the edge above a row is folded away: inside a fold, below its first row.
    fn hides_boundary(&self, pane: Side, row: usize) -> bool {
        self.wrapping().is_some_and(|w| w.fold(pane, row).is_some_and(|f| w.fold_rows(f, pane).start < row))
    }

    /// Whether all of a change is folded away, on both sides of a comparison (inside a folded block of code, #114).
    fn is_folded_away(&self, index: usize) -> bool {
        let (Some(w), Some(doc)) = (self.wrapping().filter(|w| !w.folds().is_empty()), self.doc.as_ref()) else { return false };
        let Some(hunk) = doc.hunks().get(index) else { return false };
        let hidden = |pane: Side, start: usize, count: usize| {
            if count == 0 {
                return self.hides_boundary(pane, start);
            }
            w.fold(pane, start).is_some_and(|f| w.fold_rows(f, pane).contains(&(start + count - 1)))
        };
        match self.mode() {
            Mode::SideBySide => hidden(Side::Left, hunk.left_start, hunk.left_count) && hidden(Side::Right, hunk.right_start, hunk.right_count),
            Mode::Unified => hidden(Side::Right, self.hunk_row(index), hunk.left_count + hunk.right_count),
            Mode::Single => false,
        }
    }

    /// Pales the lines of `lines` that stay out of the commit; `at` is the pane they show in, the row the first is
    /// on and the pane's scroll offset.
    #[allow(clippy::too_many_arguments)]
    fn fill_excluded(&self, ui: &mut Ui, t: &CommitTicks, side: Side, lines: Range<usize>, at: (Side, usize, f32), band: Rect, c: &CanvasColors) {
        let color = c.background.with_alpha(0.62);
        let start_line = lines.start;
        let (pane, row, top) = at;
        let y = |line: usize| band.y + self.row_y(pane, row + line - start_line) - top;
        let mut add = |run: Range<usize>| {
            ui.fill(Rect::new(band.x, y(run.start), band.w, y(run.end) - y(run.start)), color);
        };
        if !t.included {
            add(lines);
            return;
        }
        let out = if side == Side::Left { &t.removed } else { &t.added };
        if out.is_empty() {
            return;
        }
        let mut start = None;
        for line in lines.clone() {
            if out.contains(&line) {
                start.get_or_insert(line);
            } else if let Some(s) = start.take() {
                add(s..line);
            }
        }
        if let Some(s) = start {
            add(s..lines.end);
        }
    }

    fn draw_gutter(&self, ui: &mut Ui, pane: Side, rows: &Range<usize>, top: f32, band: Rect, c: &CanvasColors) {
        let Some(doc) = &self.doc else { return };
        let font = self.font();
        let mode = self.mode();
        let gutter_x = match mode {
            Mode::SideBySide if pane == Side::Left => band.x + self.pane_width() - self.gutter_width(),
            _ => band.x,
        };
        let shift = if pane == Side::Right { self.annotation_width() } else { 0.0 };
        let number = |ui: &mut Ui, n: usize, right_edge: f32, y: f32| {
            let layout = ui.text_layout(&n.to_string(), TextStyle::new(font.font));
            let origin = Point::new(right_edge - layout.size().w, y + font.baseline - layout.baseline());
            ui.painter.text(layout.as_ref(), origin, c.gutter_text);
        };
        // Annotate: a bar by every line with a commit, darker the newer, and date and author on each run's first line.
        if shift > 0.0 {
            if let Some(a) = &self.annotations {
                for row in self.shown_rows(pane, rows.clone()) {
                    let Some(line) = self.right_line(row) else { continue };
                    let Some(index) = a.index_at_line(line) else { continue };
                    let entry = &a.entries[index as usize];
                    let y = band.y + self.row_y(pane, row) - top;
                    let height = self.row_y(pane, row + 1) - self.row_y(pane, row);
                    let first = a.is_run_start(line);
                    let off = if first { 1.0 } else { 0.0 };
                    ui.fill(Rect::new(gutter_x + 4.0, y + off, 3.0, height - off), c.accent.with_alpha(0.18 + 0.72 * entry.recency as f32));
                    if first {
                        let color = if entry.recency >= 0.75 { c.gutter_text_strong } else { c.gutter_text };
                        let layout = ui.text_layout(&entry.label, TextStyle::new(font.font));
                        ui.painter.text(layout.as_ref(), Point::new(gutter_x + 12.0, y + font.baseline - layout.baseline()), color);
                    }
                }
            }
        }
        if mode == Mode::Unified {
            let nw = self.unified_number_width();
            let data = doc.unified_rows();
            for row in self.shown_rows(pane, rows.clone()) {
                let r = data[row];
                // A line's number goes on its first visual row.
                let y = band.y + self.row_y(pane, row) - top;
                if let Some(left) = r.left.and_then(|line| doc.left.number(line as usize)) {
                    number(ui, left, gutter_x + shift + nw - 4.0, y);
                }
                if let Some(right) = r.right.and_then(|line| doc.right.number(line as usize)) {
                    number(ui, right, gutter_x + shift + nw * 2.0 - 4.0, y);
                }
                if r.kind != RowKind::Context {
                    let added = r.kind == RowKind::Added;
                    let layout = ui.text_layout(if added { "+" } else { "−" }, TextStyle::new(font.font));
                    let color = if added { c.added_mark } else { c.removed_mark };
                    ui.painter.text(layout.as_ref(), Point::new(gutter_x + shift + nw * 2.0 + 4.0, y + font.baseline - layout.baseline()), color);
                }
            }
        } else {
            // Line numbers hug the divider on both sides; the fold arrows go between them and the code.
            let right_edge = if mode == Mode::SideBySide && pane == Side::Left {
                gutter_x + self.gutter_width() - 10.0
            } else {
                gutter_x + shift + self.numbers_width() - 10.0
            };
            let buffer = doc.buffer(if mode == Mode::Single { Side::Right } else { pane });
            for row in self.shown_rows(pane, rows.clone()) {
                if let Some(line) = buffer.number(row) {
                    number(ui, line, right_edge, band.y + self.row_y(pane, row) - top);
                }
            }
        }
    }

    /// The curved ribbons joining each change across the divider.
    fn draw_connectors(&self, ui: &mut Ui, scroll: &Scroll, c: &CanvasColors) {
        let Some(doc) = &self.doc else { return };
        let h = self.bounds.h;
        let x0 = self.bounds.x + self.pane_width();
        let y0 = self.bounds.y;
        let x1 = CONNECTOR;
        let bend = CONNECTOR * 0.5;
        let first_left = self.row_at(Side::Left, scroll.left).max(0) as usize;
        let first_right = self.row_at(Side::Right, scroll.right).max(0) as usize;
        let mut index = Self::first_hunk(doc, Side::Left, first_left).min(Self::first_hunk(doc, Side::Right, first_right));
        // One path for the ribbons of a colour.
        let mut fills: Vec<(Color, VectorPath)> = Vec::new();
        let mut outline: Option<(VectorPath, Color)> = None;
        let p = |x: f32, y: f32| Point::new(x0 + x, y0 + y);
        while index < doc.hunks().len() {
            // A change folded away on both sides shows as the colour of its fold's bars, with nothing between them.
            if self.is_folded_away(index) {
                index += 1;
                continue;
            }
            let hunk = &doc.hunks()[index];
            let mut l0 = self.row_y(Side::Left, hunk.left_start) - scroll.left;
            let mut l1 = self.row_y(Side::Left, hunk.left_end()) - scroll.left;
            let mut r0 = self.row_y(Side::Right, hunk.right_start) - scroll.right;
            let mut r1 = self.row_y(Side::Right, hunk.right_end()) - scroll.right;
            if l0.min(r0) > h {
                break;
            }
            if l1.max(r1) >= 0.0 {
                if hunk.left_count == 0 {
                    l0 -= 1.0;
                    l1 += 1.0;
                }
                if hunk.right_count == 0 {
                    r0 -= 1.0;
                    r1 += 1.0;
                }
                // Ends far outside the viewport are pulled in; the curve looks the same where it shows.
                l0 = l0.max(-h);
                r0 = r0.max(-h);
                l1 = l1.min(2.0 * h);
                r1 = r1.min(2.0 * h);
                let shown = self.change_colors(index, c);
                let k = fills.iter().position(|(color, _)| *color == shown.line).unwrap_or_else(|| {
                    fills.push((shown.line, VectorPath::new()));
                    fills.len() - 1
                });
                let path = &mut fills[k].1;
                let start = p(0.0, l0);
                path.move_to(start.x, start.y);
                path.cubic_to(p(bend, l0), p(x1 - bend, r0), p(x1, r0));
                let e = p(x1, r1);
                path.line_to(e.x, e.y);
                path.cubic_to(p(x1 - bend, r1), p(bend, l1), p(0.0, l1));
                path.close();
                if self.focused_hunk == Some(index) {
                    // Only the two curved edges: a closed outline reads as a box on one-line changes.
                    let mut edges = VectorPath::new();
                    edges.move_to(start.x, start.y);
                    edges.cubic_to(p(bend, l0), p(x1 - bend, r0), p(x1, r0));
                    edges.move_to(e.x, e.y);
                    edges.cubic_to(p(x1 - bend, r1), p(bend, l1), p(0.0, l1));
                    outline = Some((edges, shown.mark));
                }
            }
            index += 1;
        }
        let at = crate::paint::Placement { offset: Point::default(), scale: 1.0 };
        ui.push_clip(Rect::new(x0, y0, CONNECTOR, h));
        for (color, path) in &fills {
            ui.painter.fill_path(path, at, *color);
        }
        if let Some((edges, color)) = outline {
            ui.painter.stroke_path(&edges, at, 1.0, color);
        }
        ui.pop_clip();
    }

    /// Every change in the file at a glance, and where the viewport is.
    fn draw_ruler(&self, ui: &mut Ui, scroll: &Scroll, c: &CanvasColors) {
        if self.row_count() == 0 {
            return;
        }
        let total = self.scroll_units();
        let lh = self.lh();
        let h = self.bounds.h;
        let scale = self.ruler_scale();
        let x = self.bounds.right() - RULER;
        let y0 = self.bounds.y;
        let scrollable = total as f32 * lh + self.bottom_padding() > h;
        // Prominent (Settings → Scroll bars): the block over the whole width and the change marks, strong enough to
        // find at a glance, as VS Code draws its scroll bar.
        let strong = ui.theme.strong_scrollbars;
        if scrollable && !strong {
            let thumb = Rect::new(x + 1.0, y0 + scroll.y / lh * scale, RULER - 2.0, (h / lh * scale).max(12.0));
            ui.round(thumb, 3.0, c.ruler_thumb);
        }
        self.draw_ruler_marks(ui, x, y0, scale, c);
        if scrollable && strong {
            let thumb = Rect::new(x, y0 + scroll.y / lh * scale, RULER, (h / lh * scale).max(20.0));
            let hot = matches!(self.drag, Drag::Ruler) || (ui.mouse().x >= x && self.bounds.contains(ui.mouse()));
            ui.round(thumb, 1.0, Theme::strong_thumb(c.ruler_thumb, hot));
        }
    }

    fn draw_ruler_marks(&self, ui: &mut Ui, x: f32, y0: f32, scale: f32, c: &CanvasColors) {
        let Some(doc) = &self.doc else { return };
        if self.merge().is_some() {
            return self.draw_marks_of_bands(ui, x, y0, scale, c);
        }
        let unified = self.mode() == Mode::Unified;
        let wrap = self.wrapping();
        for (index, hunk) in doc.hunks().iter().enumerate() {
            let Some(&row) = self.hunk_rows.get(index) else { break };
            let (start, span) = match wrap {
                Some(w) => w.hunk_units(doc, index, row),
                None => (row, if unified { hunk.left_count + hunk.right_count } else { hunk.left_count.max(hunk.right_count) }),
            };
            ui.fill(Rect::new(x + 3.0, y0 + start as f32 * scale, RULER - 6.0, (span as f32 * scale).max(2.0)), c.mark(hunk.kind()));
        }
    }

    fn draw_buttons(&mut self, ui: &mut Ui, c: &CanvasColors) {
        let o = self.bounds.origin();
        let side_by_side = self.mode() == Mode::SideBySide;
        let states = if self.commit_ticks.is_some() { self.tick_states() } else { Vec::new() };
        for (rect, index) in self.tick_hits.clone() {
            let r = rect.offset(o.x, o.y);
            let hot = self.hovered_tick == Some(index);
            let state = states.get(index).copied().unwrap_or(Inclusion::Off);
            draw_tick(ui, r, state, hot, c);
        }
        for (rect, index) in self.revert_hits.clone() {
            let r = rect.offset(o.x, o.y);
            let hot = self.hovered_revert == Some(index);
            if hot {
                ui.round(r, 4.0, c.accent);
            } else if !side_by_side {
                // Over code the button needs a ground of its own; in the ribbon it does not.
                ui.round(r, 4.0, c.background);
                ui.painter.stroke_round_rect(r.inset(0.5), 4.0, 1.0, c.separator);
            }
            let s = (r.w * 0.72).round();
            ui.icon(Icon::ArrowUndo, r.centered(Size::new(s, s)), if hot { c.on_accent } else { c.gutter_text_strong });
        }
        let font = Font::ui((self.font().font.size - 1.0).clamp(10.0, 13.0)).weight(Weight::Semibold);
        for (rect, block, choice) in self.conflict_hits.clone() {
            let r = rect.offset(o.x, o.y);
            let hot = self.hovered_conflict == Some((block, choice));
            let prominent = choice != ConflictChoice::Both;
            let radius = r.h / 2.0;
            ui.round(r, radius, if hot { c.accent } else { c.background });
            if !hot {
                ui.painter.stroke_round_rect(r.inset(0.5), radius, 1.0, if prominent { c.accent.with_alpha(0.7) } else { c.separator });
            }
            let title = Self::conflict_choices().into_iter().find(|(ch, _)| *ch == choice).map(|(_, t)| t).unwrap_or_default();
            let ink = if hot {
                c.on_accent
            } else if prominent {
                c.accent
            } else {
                c.gutter_text_strong
            };
            ui.label_with(r, &title, font, ink, Align::Center, Overflow::Clip);
        }
    }

    // MARK: Text out

    pub fn selected_text(&self) -> Option<String> {
        let incoming = self.incoming_selection();
        let sel = incoming.map_or(self.selection, |(sel, _)| Some(sel)).filter(|s| !s.is_empty())?;
        let (lower, upper) = (sel.lower(), sel.upper());
        let mut parts = Vec::new();
        for row in lower.row..=upper.row {
            let text = match incoming {
                Some((_, doc)) => doc.right.lines().get(row).map_or("", |l| l.as_str()),
                None => self.row_text(sel.pane, row),
            };
            let start = if row == lower.row { text_editing::floor_boundary(text, lower.column.min(text.len())) } else { 0 };
            let end = if row == upper.row { text_editing::floor_boundary(text, upper.column.min(text.len())) } else { text.len() };
            parts.push(text[start..end.max(start)].to_string());
        }
        Some(parts.join("\n"))
    }

    /// The 1-based line of the selection's start (or the top visible line) on the new side.
    pub fn current_line_number(&self) -> usize {
        if let Some((sel, doc)) = self.incoming_selection() {
            // The line of the result beside it.
            return doc.left_line(sel.lower().row) + 1;
        }
        let number = |(side, line): (Side, usize)| self.doc.as_ref().and_then(|doc| doc.buffer(side).number(line)).unwrap_or(1);
        if let Some(sel) = self.selection {
            if let Some(place) = self.source(sel.pane, sel.lower().row) {
                return number(place);
            }
        }
        let scroll = self.resolve();
        let row = self.row_at(Side::Right, scroll.right + self.bounds.h * 0.3).max(0) as usize;
        let count = self.pane_row_count(Side::Right);
        self.source(Side::Right, row.min(count.saturating_sub(1))).map_or(1, number)
    }

    /// Where an editor should open the working-tree file (1-based line and column): the caret's place; for a line
    /// of the left side, the line that stands for it now; with no caret, the line in view.
    pub fn editor_location(&self) -> (usize, usize) {
        if let Some(place) = self.incoming_place() {
            return place;
        }
        if let Some(place) = self.selection.and_then(|sel| self.editor_place(sel.pane, sel.head)) {
            return place;
        }
        let scroll = self.resolve();
        let row = self.row_at(Side::Right, scroll.right + self.bounds.h * 0.3).max(0) as usize;
        let count = self.pane_row_count(Side::Right);
        self.editor_place(Side::Right, TextPosition::new(row.min(count.saturating_sub(1)), 0)).unwrap_or((1, 1))
    }

    fn editor_place(&self, pane: Side, at: TextPosition) -> Option<(usize, usize)> {
        let doc = self.doc.as_ref()?;
        if !matches!(doc.content, Content::Text) {
            return None;
        }
        let (side, line) = self.source(pane, at.row)?;
        if self.merge().is_some_and(|_| !self.is_as_in_file(side, line)) {
            return self.place_in_file(side, line);
        }
        if side == Side::Left {
            return Some((doc.right_line(line, Side::Left) + 1, 1));
        }
        // Editors count characters, not bytes.
        let text = self.line_text(side, line);
        let column = text.get(..at.column.min(text.len())).map_or(0, |t| t.chars().count());
        Some((self.place_in_file(side, line).map_or(line + 1, |(line, _)| line), column + 1))
    }

    /// The 1-based line at the caret, or in view, as the file itself counts its lines: in three panes (#178) it has git's
    /// markers where the result still has a conflict.
    pub fn current_file_line(&self) -> usize {
        if self.merge().is_some() {
            self.editor_location().0
        } else {
            self.current_line_number()
        }
    }

    /// The lines the selection covers on one side (0-based), or the caret's line.
    pub fn selected_lines(&self) -> Option<(Side, Range<usize>)> {
        let doc = self.doc.as_ref()?;
        if !matches!(doc.content, Content::Text) || self.three.is_active {
            return None;
        }
        let sel = self.selection?;
        let mut upper = sel.upper().row;
        // A selection that ends at the very start of a line does not take that line.
        if upper > sel.lower().row && sel.upper().column == 0 {
            upper -= 1;
        }
        match self.mode() {
            Mode::SideBySide | Mode::Single => {
                let side = if self.mode() == Mode::Single { Side::Right } else { sel.pane };
                let count = doc.buffer(side).len();
                if count == 0 {
                    return None;
                }
                Some((side, sel.lower().row.min(count - 1)..upper.min(count - 1) + 1))
            }
            Mode::Unified => {
                let rows = doc.unified_rows();
                if rows.is_empty() {
                    return None;
                }
                let mut right: Option<(usize, usize)> = None;
                let mut left: Option<(usize, usize)> = None;
                for r in &rows[sel.lower().row.min(rows.len() - 1)..=upper.min(rows.len() - 1)] {
                    if let Some(line) = r.right {
                        let line = line as usize;
                        right = Some(right.map_or((line, line), |(a, b)| (a.min(line), b.max(line))));
                    } else if let Some(line) = r.left {
                        let line = line as usize;
                        left = Some(left.map_or((line, line), |(a, b)| (a.min(line), b.max(line))));
                    }
                }
                if let Some((a, b)) = right {
                    return Some((Side::Right, a..b + 1));
                }
                left.map(|(a, b)| (Side::Left, a..b + 1))
            }
        }
    }

    /// Every line the selection covers, each with its side, or the caret's line.
    pub fn selected_source_lines(&self) -> Vec<(Side, usize)> {
        let Some(sel) = self.selection else { return Vec::new() };
        let mut upper = sel.upper().row;
        if upper > sel.lower().row && sel.upper().column == 0 {
            upper -= 1;
        }
        (sel.lower().row..=upper).filter_map(|r| self.source(sel.pane, r)).collect()
    }

    /// The 1-based line numbers the selection covers, when it touches real lines.
    pub fn selected_line_range(&self) -> Option<(usize, usize)> {
        if let Some((sel, _)) = self.incoming_selection() {
            return (!sel.is_empty()).then(|| (sel.lower().row + 1, sel.upper().row + 1));
        }
        let sel = self.selection.filter(|s| !s.is_empty())?;
        let mut first = None;
        let mut last = None;
        for row in sel.lower().row..=sel.upper().row {
            if let Some((side, line)) = self.source(sel.pane, row) {
                // The result's lines as the file has them, with git's markers for a conflict still open (#178).
                let line = if self.is_result(side) { self.place_in_file(side, line).map_or(line + 1, |(line, _)| line) } else { line + 1 };
                first.get_or_insert(line);
                last = Some(line);
            }
        }
        Some((first?, last?))
    }

    /// The change the mouse is over, for a context menu built from code.
    pub fn hunk_at_window_point(&self, p: Point) -> Option<usize> {
        self.hunk_at(Point::new(p.x - self.bounds.x, p.y - self.bounds.y))
    }

    /// The change the caret is in, if it is in one (#115).
    pub fn caret_hunk(&self) -> Option<usize> {
        let (doc, sel) = (self.doc.as_ref()?, self.selection?);
        if !matches!(doc.content, Content::Text) || doc.three_way.is_some() {
            return None;
        }
        let (side, line) = self.source(sel.pane, sel.head.row)?;
        doc.hunks().iter().position(|h| {
            let (start, count) = if side == Side::Left { (h.left_start, h.left_count) } else { (h.right_start, h.right_count) };
            line >= start && line < start + count
        })
    }

    pub fn bounds(&self) -> Rect {
        self.bounds
    }
}

/// The word around a column, or the one character there.
fn word_range(text: &str, column: usize) -> Range<usize> {
    if text.is_empty() {
        return 0..0;
    }
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || !c.is_ascii();
    let pivot = text_editing::floor_boundary(text, column.min(text.len().saturating_sub(1)));
    let ch = text[pivot..].chars().next().unwrap_or(' ');
    if !is_word(ch) {
        return pivot..pivot + ch.len_utf8();
    }
    let mut start = pivot;
    for (i, c) in text[..pivot].char_indices().rev() {
        if !is_word(c) {
            break;
        }
        start = i;
    }
    let mut end = pivot + ch.len_utf8();
    for (i, c) in text[end..].char_indices() {
        if !is_word(c) {
            break;
        }
        end = pivot + ch.len_utf8() + i + c.len_utf8();
    }
    start..end
}

/// What is drawn of a line: all of it, unless it is too long to lay out quickly.
fn display_text(text: &str) -> Cow<'_, str> {
    if text.len() > MAX_DISPLAY_BYTES {
        let cut = text_editing::floor_boundary(text, MAX_DISPLAY_BYTES / 2);
        Cow::Owned(format!("{} …", &text[..cut]))
    } else {
        Cow::Borrowed(text)
    }
}

/// Where a line of a side breaks at `width`; None when it fits on one row. Lines of printable ASCII are broken by
/// `cell`, the advance of each of their characters; any other is laid out once (and kept in `measured`).
#[allow(clippy::too_many_arguments)]
fn line_breaks(doc: &DiffDocument, measured: &mut Measured, ui: &mut Ui, font: CodeFont, cell: f32, side: Side, line: usize, width: f32) -> Breaks {
    let text = doc.buffer(side).lines()[line].as_str();
    // Most lines plainly fit and need no layout. Characters outside ASCII count double (triple past the Basic
    // Multilingual Plane), which no fallback font's glyphs outgrow.
    let mut columns = 0usize;
    for b in text.bytes() {
        match b {
            b'\t' => columns += 4 - columns % 4,
            0..=0x7F => columns += 1,
            0xF0..=0xFF => columns += 3,
            0xC0..=0xEF => columns += 2,
            _ => {}
        }
    }
    if columns as f32 * cell.max(font.char_width) <= width - font.char_width * 2.0 {
        return None;
    }
    let shown = display_text(text);
    let indent = wrap::indent_of(&shown, width, font.char_width);
    let interval = font.char_width * 4.0;
    if shown.bytes().all(|b| b == b'\t' || (0x20..0x7F).contains(&b)) {
        return wrap::ascii_breaks(shown.as_bytes(), width, indent, cell, interval);
    }
    let measure = match measured.get(&shown) {
        Some(m) => m,
        None => {
            let m = measure_line(ui, font, &shown);
            measured.insert(&shown, m.clone());
            m
        }
    };
    wrap::measured_breaks(&shown, &measure, width, indent, interval)
}

/// Lays a line out once and reads where each of its characters starts.
fn measure_line(ui: &mut Ui, font: CodeFont, text: &str) -> Measure {
    let mut style = TextStyle::new(font.font);
    style.tab_width = 4;
    // Straight from the backend: the layout is read here and dropped, not kept for drawing.
    let layout = ui.backend.layout(&TextRequest { text: Arc::from(text), style, runs: Vec::new(), bold_ranges: Vec::new() });
    layout.clusters(text).into_iter().map(|(byte, x)| (byte as u32, x)).collect::<Vec<_>>().into()
}

/// The commit tick, drawn like the ones in the Changes list.
fn draw_tick(ui: &mut Ui, r: Rect, state: Inclusion, hot: bool, c: &CanvasColors) {
    let b = r.inset(0.75);
    if state == Inclusion::Off {
        ui.round(b, 3.5, c.background);
        ui.painter.stroke_round_rect(b, 3.5, 1.3, if hot { c.accent } else { c.gutter_text_strong });
        return;
    }
    ui.round(b, 3.5, if hot { c.accent.with_alpha(0.82) } else { c.accent });
    let s = r.w;
    let w = (s * 0.13).max(1.6);
    let p = |x: f32, y: f32| Point::new(r.x + s * x, r.y + s * y);
    if state == Inclusion::On {
        ui.painter.line(p(0.28, 0.49), p(0.44, 0.65), w, c.on_accent);
        ui.painter.line(p(0.44, 0.65), p(0.73, 0.34), w, c.on_accent);
    } else {
        ui.painter.line(p(0.3, 0.5), p(0.7, 0.5), w, c.on_accent);
    }
}

/// The strip at an end of the diff naming the file a pull past it leads to (PR #50): it comes out from the end and
/// fills with the deeper colour as the end is held.
fn overscroll_bar(ui: &mut Ui, rect: Rect, hint: &overscroll::Hint) {
    let t = ui.theme;
    let height = (hint.shown * t.s(34.0)).min(rect.h);
    if height < 0.5 {
        return;
    }
    let top = hint.edge == overscroll::Edge::Top;
    let bar = Rect::new(rect.x, if top { rect.y } else { rect.bottom() - height }, rect.w, height);
    let fade = hint.opacity.clamp(0.0, 1.0);
    // Opaque under the tint, so the name reads over the code.
    ui.fill(bar, t.panel.alpha(fade));
    ui.fill(bar, t.accent.alpha(0.25 * fade));
    let filled = bar.h * hint.progress;
    let fill = Rect::new(bar.x, if top { bar.y } else { bar.bottom() - filled }, bar.w, filled);
    // Over the lighter colour this much more makes up the deeper one (0.5).
    ui.fill(fill, t.accent.alpha((0.25 / 0.75) * fade));
    let text = format!("{}  {}", if top { "↑" } else { "↓" }, hint.neighbour);
    let font = t.font_w(11.5, Weight::Medium);
    ui.label_with(bar.inset_xy(t.s(16.0), 0.0), &text, font, t.text.alpha(hint.shown * fade), Align::Center, Overflow::EllipsisMiddle);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::{Hunk, TextBuffer};

    #[test]
    fn words() {
        assert_eq!(word_range("let foo_bar = 1;", 6), 4..11);
        assert_eq!(word_range("let foo_bar = 1;", 12), 12..13);
        assert_eq!(word_range("变量名 = 1", 3), 0..9);
        assert_eq!(word_range("", 0), 0..0);
    }

    fn side_by_side() -> CodeCanvas {
        let left = TextBuffer::new((0..20).map(|i| format!("old {i}")).collect());
        let right = TextBuffer::new((0..21).map(|i| format!("new {i}")).collect());
        let hunk = Hunk { left_start: 4, left_count: 1, right_start: 4, right_count: 2, left_inline: Vec::new(), right_inline: Vec::new() };
        let doc = DiffDocument::new(left, right, vec![hunk], crate::core::syntax::detect("a.txt"));
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(doc), Mode::SideBySide, false);
        canvas.bounds = Rect::new(0.0, 0.0, 1056.0, 400.0);
        canvas
    }

    /// The line between the sides of the side-by-side view (#31) sits where the share asks, each side keeping room
    /// for its numbers and a few characters; only side by side is there one.
    #[test]
    fn the_line_between_the_sides_follows_its_share() {
        let mut canvas = side_by_side();
        let room = 1056.0 - RULER - CONNECTOR;
        assert_eq!(canvas.divider_rect(), Some(Rect::new((room / 2.0).floor(), 0.0, CONNECTOR, 400.0)));
        canvas.set_split(0.3);
        assert_eq!(canvas.divider_rect().unwrap().x, (room * 0.3).floor());
        let at = canvas.split_ending_left_at(500.0);
        canvas.set_split(at);
        assert_eq!(canvas.divider_rect().unwrap().x, 500.0);
        canvas.set_split(0.0);
        let least = canvas.gutter_width() + 80.0;
        assert!(canvas.divider_rect().unwrap().x >= least);
        canvas.set_split(1.0);
        assert!(canvas.divider_rect().unwrap().x <= room - least);
        canvas.set_mode(Mode::Unified);
        assert_eq!(canvas.divider_rect(), None);
    }

    /// ▶ beside a script's first line (#121): only in a file that may be run, where nothing else of the gutter is.
    #[test]
    fn a_script_has_its_mark_between_the_first_number_and_the_arrow() {
        let left = TextBuffer::new(vec!["import sys".into(), "print(1)".into()]);
        let right = TextBuffer::new(vec!["def main():".into(), "    a = 1".into(), "    print(a)".into(), "".into(), "main()".into()]);
        let doc = DiffDocument::new(left, right, vec![Hunk::lines(0, 2, 0, 5)], crate::core::syntax::detect("main.py"));
        let mut canvas = CodeCanvas::new();
        canvas.bounds = Rect::new(0.0, 0.0, 1056.0, 400.0);
        canvas.set_document(Some(doc), Mode::SideBySide, false);
        let x = canvas.text_rect(Side::Right).x;
        let left = canvas.text_rect(Side::Left);
        assert_eq!(canvas.run_rect(), None, "an old revision, say");
        canvas.set_runnable(Some(("notes.txt".into(), Place::Unix)));
        assert_eq!(canvas.run_rect(), None, "no script");
        canvas.set_runnable(Some(("src/main.py".into(), Place::Unix)));
        for mode in [Mode::SideBySide, Mode::Unified] {
            canvas.set_mode(mode);
            let mark = canvas.run_rect().expect("▶");
            let center = Point::new(mark.x + mark.w / 2.0, mark.y + mark.h / 2.0);
            assert!(canvas.run_hit(center) && canvas.arrow_hit(center).is_none() && canvas.divider_rect().is_none_or(|d| !d.contains(center)));
            let arrow = canvas.arrow_point(0, Side::Right).expect("main()'s arrow");
            assert!(!canvas.run_hit(arrow) && canvas.arrow_hit(arrow).is_some());
            assert!(!canvas.run_hit(Point::new(center.x, center.y + canvas.lh())), "only beside the first line");
            assert!(mark.y == if mode == Mode::Unified { 2.0 * canvas.lh() } else { 0.0 }, "beside the new side's first line");
            assert_eq!(canvas.gutter_pane(center), Some(Side::Right));
        }
        canvas.set_mode(Mode::SideBySide);
        assert_eq!(canvas.text_rect(Side::Right).x, x + RUN_ROOM, "the code makes room");
        assert_eq!(canvas.text_rect(Side::Left), left);
        // A file that is a script by its first line only, as that line reads.
        canvas.set_runnable(Some(("run".into(), Place::Unix)));
        assert_eq!(canvas.run_rect(), None);
        canvas.set_document(Some(DiffDocument::new(TextBuffer::new(vec![]), TextBuffer::new(vec!["#!/bin/sh".into()]), vec![], crate::core::syntax::detect("run"))), Mode::Unified, false);
        assert!(canvas.run_rect().is_some());
        canvas.set_document(None, Mode::Unified, false);
        assert_eq!(canvas.run_rect(), None);
    }

    /// Records the rectangles filled and the text drawn, with their colours.
    #[derive(Default)]
    struct Recorder {
        rects: Vec<(Rect, Color)>,
        texts: Vec<(Point, Color)>,
    }

    impl crate::paint::Painter for Recorder {
        fn scale(&self) -> f32 {
            2.0
        }
        fn fill_rect(&mut self, r: Rect, color: Color) {
            self.rects.push((r, color));
        }
        fn fill_round_rect(&mut self, _: Rect, _: f32, _: Color) {}
        fn stroke_rect(&mut self, _: Rect, _: f32, _: Color) {}
        fn stroke_round_rect(&mut self, _: Rect, _: f32, _: f32, _: Color) {}
        fn line(&mut self, _: Point, _: Point, _: f32, _: Color) {}
        fn dashed_line(&mut self, _: Point, _: Point, _: f32, _: f32, _: Color) {}
        fn fill_path(&mut self, _: &VectorPath, _: crate::paint::Placement, _: Color) {}
        fn stroke_path(&mut self, _: &VectorPath, _: crate::paint::Placement, _: f32, _: Color) {}
        fn fill_ellipse(&mut self, _: Point, _: f32, _: f32, _: Color) {}
        fn stroke_ellipse(&mut self, _: Point, _: f32, _: f32, _: f32, _: Color) {}
        fn text(&mut self, _: &dyn TextLayout, origin: Point, color: Color) {
            self.texts.push((origin, color));
        }
        fn image(&mut self, _: &crate::paint::ImageSource, _: Rect) {}
        fn shadow(&mut self, _: Rect, _: f32, _: f32, _: Color) {}
        fn push_clip(&mut self, _: Rect) {}
        fn pop_clip(&mut self) {}
    }

    /// A file that can be edited: a line with a wide character and a tab in it, and an empty one.
    fn caret_canvas() -> CodeCanvas {
        let lines = vec!["a中\tb".to_string(), String::new()];
        let mut doc = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new(lines), Vec::new(), crate::core::syntax::detect("a.txt"));
        doc.is_plain_file = true;
        doc.editing = Some(crate::core::diff::EditInfo { fingerprint: Some([0; 32]), ..Default::default() });
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(doc), Mode::Single, false);
        canvas.bounds = Rect::new(0.0, 0.0, 800.0, 400.0);
        canvas.editor = EditorSession::new(canvas.document().unwrap(), std::path::PathBuf::from("/nowhere"), "a.txt".into(), false);
        assert!(canvas.editor.is_some());
        canvas
    }

    /// The editing caret's shapes (#128). The bar, as it always was; a block over the character after the caret, as
    /// wide as it is laid out (a wide one two cells), with that character to show; one cell on a tab, at the end of
    /// the line and on an empty one; an underline along the bottom of that cell. (The fake text is 6 to a character, 12
    /// to a wide one; a cell is the font's 7.2.)
    #[test]
    fn the_caret_is_a_bar_a_block_or_an_underline() {
        let theme = Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
        let mut st = crate::ui::UiState::default();
        let mut painter = Recorder::default();
        let mut ui = Ui::begin(&mut st, &mut painter, &crate::markdown::layout::tests::FakeBackend, &theme, None, Size::new(800.0, 400.0));
        let mut canvas = caret_canvas();
        let lh = canvas.lh();
        assert_eq!(lh, 18.0);
        let mut shape = |canvas: &CodeCanvas, line: usize, column: usize| canvas.caret_shape(&mut ui, line, column, 100.0, 40.0);
        assert_eq!(canvas.caret_style(), CaretStyle::Bar);
        assert_eq!(shape(&canvas, 0, 1), CaretShape { rect: Rect::new(105.0, 40.0, 2.0, lh), glyph: None });
        assert_eq!(shape(&canvas, 0, 0), CaretShape { rect: Rect::new(99.0, 40.0, 2.0, lh), glyph: None });

        canvas.set_caret_style(CaretStyle::Block);
        let block = |x: f32, w: f32, glyph: Option<Range<usize>>| CaretShape {
            rect: Rect::new(x, 40.0, w, lh),
            glyph: glyph.map(|g| (g, Point::new(x, 40.0))),
        };
        assert_eq!(shape(&canvas, 0, 0), block(100.0, 6.0, Some(0..1)));
        assert_eq!(shape(&canvas, 0, 1), block(106.0, 12.0, Some(1..4)), "the wide character's two cells");
        assert_eq!(shape(&canvas, 0, 4), block(118.0, 7.0, None), "a tab: one cell, nothing to show");
        assert_eq!(shape(&canvas, 0, 5), block(124.0, 6.0, Some(5..6)));
        assert_eq!(shape(&canvas, 0, 6), block(130.0, 7.0, None), "the end of the line");
        assert_eq!(shape(&canvas, 1, 0), block(100.0, 7.0, None), "an empty line");

        canvas.set_caret_style(CaretStyle::Underline);
        let under = |x: f32, w: f32| CaretShape { rect: Rect::new(x, 40.0 + lh - 2.0, w, 2.0), glyph: None };
        assert_eq!(shape(&canvas, 0, 1), under(106.0, 12.0));
        assert_eq!(shape(&canvas, 0, 6), under(130.0, 7.0));
        assert_eq!(shape(&canvas, 1, 0), under(100.0, 7.0));
        ui.finish();
    }

    /// As the canvas draws it: the block in the text's colour, the character under it drawn again in the background's
    /// (#128); the bar alone, as before.
    #[test]
    fn a_block_caret_shows_its_character_inverted() {
        let theme = Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
        let c = theme.canvas.clone();
        let draw = |style: CaretStyle, column: usize| {
            let mut canvas = caret_canvas();
            canvas.set_caret_style(style);
            canvas.set_selection(TextPosition::new(0, column), TextPosition::new(0, column));
            let mut st = crate::ui::UiState::default();
            let mut painter = Recorder::default();
            let id = Id::new("canvas");
            st.focus = Some(id);
            let mut ui = Ui::begin(&mut st, &mut painter, &crate::markdown::layout::tests::FakeBackend, &theme, None, Size::new(800.0, 400.0));
            canvas.show(&mut ui, id, Rect::new(0.0, 0.0, 800.0, 400.0), true);
            ui.finish();
            painter
        };
        let bar = draw(CaretStyle::Bar, 1);
        let carets: Vec<Rect> = bar.rects.iter().filter(|(r, color)| *color == c.text && r.w == 2.0).map(|(r, _)| *r).collect();
        assert_eq!(carets.len(), 1, "{:?}", bar.rects);
        assert!(bar.texts.iter().all(|(_, color)| *color != c.background));

        let block = draw(CaretStyle::Block, 1);
        // The face drawn in here is the theme's, 13: a character 6.5 wide, a wide one 13.
        let carets: Vec<Rect> = block.rects.iter().filter(|(r, color)| *color == c.text && r.w == 13.0).map(|(r, _)| *r).collect();
        assert_eq!(carets.len(), 1, "{:?}", block.rects);
        let inverted: Vec<Point> = block.texts.iter().filter(|(_, color)| *color == c.background).map(|(p, _)| *p).collect();
        assert_eq!(inverted.len(), 1, "the wide character, drawn again");
        let line = block.texts.iter().find(|(_, color)| *color == c.text).expect("the line").0;
        assert_eq!(inverted[0], Point::new(line.x + 6.5, line.y), "where it is in the line, after the a");
        assert!((inverted[0].x - carets[0].x).abs() <= 0.5, "the block rounded to a whole point");
        assert_eq!(carets[0].x - carets_bar_x(&bar, &c), 1.0, "the block starts where the bar is centred");
    }

    fn carets_bar_x(p: &Recorder, c: &CanvasColors) -> f32 {
        p.rects.iter().find(|(r, color)| *color == c.text && r.w == 2.0).map_or(f32::NAN, |(r, _)| r.x)
    }

    /// Folding unchanged code (#22): the canvas folds, passes over folds with the caret, and unfolds them.
    #[test]
    fn unchanged_code_folds_and_unfolds() {
        let lines = |n: usize, side: &str| TextBuffer::new((0..n).map(|i| format!("{side} {i}")).collect());
        let doc = || DiffDocument::new(lines(100, "old"), lines(101, "new"), vec![Hunk::lines(40, 1, 40, 2)], crate::core::syntax::detect("a.txt"));
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(doc()), Mode::SideBySide, false);
        canvas.bounds = Rect::new(0.0, 0.0, 900.0, 400.0);
        let full = canvas.scroll_units();

        canvas.set_folds_unchanged(true);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![0..37, 45..101]);
        assert_eq!(canvas.scroll_units(), 10);
        assert!(full > 100);
        // Up and down pass over a fold, and stop short of one that runs to the end of the file.
        assert_eq!(canvas.line_stepping(37, -1), 37);
        assert_eq!(canvas.line_stepping(44, 1), 44);
        assert_eq!(canvas.line_stepping(38, 2), 40);
        assert_eq!(canvas.fold_hit(Point::new(600.0, 5.0)), Some(0));
        assert_eq!(canvas.fold_hit(Point::new(600.0, 30.0)), None);

        canvas.unfold(1);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![0..37]);
        // A selection that ends in a fold opens it.
        canvas.selection = Some(TextSel::caret(Side::Right, TextPosition::new(3, 0)));
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());

        // The same file again keeps what was unfolded; another file starts folded.
        canvas.set_document(Some(doc()), Mode::SideBySide, true);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
        canvas.set_document(Some(doc()), Mode::SideBySide, false);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![0..37, 45..101]);
        canvas.set_mode(Mode::Unified);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![0..37, 45..101]);
        canvas.set_folds_unchanged(false);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
    }

    // Folding code by its structure (#114), with the same texts as the Mac's CodeBlockTests.

    fn kotlin(lines: &[&str], plain: bool) -> DiffDocument {
        let right = TextBuffer::new(lines.iter().map(|l| l.to_string()).collect());
        let doc = DiffDocument::new(TextBuffer::new(Vec::new()), right, vec![], crate::core::syntax::detect("Cart.kt"));
        if plain {
            doc.plain_file()
        } else {
            doc
        }
    }

    /// Blocks fold at the caret, all at once and by their arrows, open around a caret or a line looked for, and stay
    /// folded while the file does.
    #[test]
    fn blocks_of_a_file_fold_and_unfold() {
        let lines = [
            "class Cart {",
            "    fun total(): Int {",
            "        var sum = 0",
            "        for (item in items) {",
            "            sum += item.price",
            "        }",
            "        return sum",
            "    }",
            "}",
        ];
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(kotlin(&lines, true)), Mode::SideBySide, false);
        canvas.bounds = Rect::new(0.0, 0.0, 900.0, 400.0);
        let full = canvas.scroll_units();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new(), "nothing folds by itself");

        // The caret inside `total`: Ctrl+- folds it and the caret goes to the end of its first line.
        canvas.selection = Some(TextSel::caret(Side::Right, TextPosition::new(4, 2)));
        canvas.fold_block_at_caret();
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![2..7]);
        assert_eq!(canvas.selection.map(|s| s.head), Some(TextPosition::new(1, 22)));
        assert!(canvas.scroll_units() < full);
        assert_eq!(canvas.line_stepping(1, 1), 7, "down passes over the fold");
        // Again: the class around it.
        canvas.fold_block_at_caret();
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![1..8]);
        assert_eq!(canvas.selection.map(|s| s.head), Some(TextPosition::new(0, 12)));
        // Ctrl+= on the class's line unfolds the class; `total` is still folded inside.
        canvas.unfold_block_at_caret();
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![2..7]);

        // A caret put inside a fold, or a line looked for, opens it.
        canvas.selection = Some(TextSel::caret(Side::Right, TextPosition::new(3, 0)));
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
        canvas.fold_all_blocks();
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![1..8]);
        assert_eq!(canvas.selection.map(|s| s.head), Some(TextPosition::new(0, 12)), "out of what folded");
        assert!(canvas.unfold_line(4, Side::Right));
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new(), "the blocks around the line open, and so it shows");
        canvas.fold_all_blocks();
        canvas.unfold_all_blocks();
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
        assert_eq!(canvas.scroll_units(), full);

        // A click on the arrow beside a line number folds its block, and another unfolds it.
        canvas.selection = None;
        let at = canvas.arrow_point(1, Side::Right).expect("an arrow for `total`");
        assert_eq!(canvas.arrow_hit(at), Some((Side::Right, 1)));
        assert_eq!(canvas.arrow_hit(Point::new(at.x + 40.0, at.y)), None, "the code is not the arrow");
        canvas.toggle_block(Side::Right, 1);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![2..7]);
        assert_eq!(canvas.arrow_hit(Point::new(at.x, at.y + canvas.lh())), None, "the bar below has none");
        canvas.toggle_block(Side::Right, 1);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
        assert_eq!(canvas.arrow_point(2, Side::Right), None, "a line that starts no block has no arrow");

        // The same file again keeps its folds; another file starts with nothing folded.
        canvas.toggle_block(Side::Right, 1);
        canvas.set_document(Some(kotlin(&lines, true)), Mode::SideBySide, true);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![2..7]);
        canvas.set_document(Some(kotlin(&lines, true)), Mode::SideBySide, false);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
    }

    /// Side by side, a block folds both sides together and keeps them level; a change inside colours its bar, and
    /// going to the change opens it.
    #[test]
    fn blocks_of_a_comparison_fold() {
        let old = ["fun total(): Int {", "    var sum = 0", "    for (item in items) {", "        sum += item.price", "    }", "    return sum", "}", "fun count() = items.size"];
        let new = [
            "fun total(): Int {",
            "    var sum = 0",
            "    for (item in items) {",
            "        sum += item.price * item.quantity",
            "        log(sum)",
            "    }",
            "    return sum",
            "}",
            "fun count() = items.size",
        ];
        let buffer = |lines: &[&str]| TextBuffer::new(lines.iter().map(|l| l.to_string()).collect());
        let doc = DiffDocument::new(buffer(&old), buffer(&new), vec![Hunk::lines(3, 1, 3, 2)], crate::core::syntax::detect("Cart.kt"));
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(doc), Mode::SideBySide, false);
        canvas.bounds = Rect::new(0.0, 0.0, 900.0, 400.0);
        canvas.toggle_block(Side::Right, 0);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![1..7]);
        assert_eq!(canvas.wrapping().map(|w| (w.fold_rows(0, Side::Left), w.fold_rows(0, Side::Right))), Some((1..6, 1..7)));
        assert_eq!(canvas.fold_changes(), vec![Some(HunkKind::Modified)]);
        assert!(canvas.is_folded_away(0), "the change is out of sight on both sides: no ribbon, no buttons");
        // The old side's `total` went with it: its arrow shows it folded, and a click opens the fold.
        assert!(canvas.hidden_by_blocks(Side::Left, 0));
        assert!(!canvas.hidden_by_blocks(Side::Left, 6), "the closing line after the bar has nothing folded under it");
        canvas.toggle_block(Side::Left, 0);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
        assert_eq!(canvas.folded_blocks(), Vec::new());
        canvas.toggle_block(Side::Right, 0);
        canvas.lay_out_rows();
        // Going to the change (F7) opens it.
        canvas.focus_hunk(0, false);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
        assert!(!canvas.is_folded_away(0));
        // In the unified view, a fold takes in the old side's lines inside the block as well.
        canvas.set_mode(Mode::Unified);
        canvas.toggle_block(Side::Right, 0);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![1..7]);
        assert_eq!(canvas.wrapping().map(|w| w.fold_rows(0, Side::Right)), Some(1..8));
        canvas.unfold_all_blocks();
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), Vec::<Range<usize>>::new());
    }

    struct Board(Option<String>);

    impl crate::text_field::Clipboard for Board {
        fn get(&mut self) -> Option<String> {
            self.0.clone()
        }
        fn set(&mut self, text: &str) {
            self.0 = Some(text.to_string());
        }
    }

    /// Two texts compared (#135): the side pressed takes the typing, each keeps its caret and its own undo.
    #[test]
    fn both_sides_of_two_texts_are_edited() {
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(crate::core::text_comparison::document()), Mode::SideBySide, false);
        canvas.bounds = Rect::new(0.0, 0.0, 900.0, 400.0);
        assert!(!canvas.edits_both_sides() && canvas.text_side_at(Point::new(10.0, 10.0)).is_none());
        canvas.edit_both_sides();
        let sides = |c: &CodeCanvas| c.document().map(|d| (d.left.lines().join("|"), d.right.lines().join("|"))).unwrap();
        assert_eq!(canvas.edit_side(), Side::Left);
        canvas.paste(&mut Board(Some("one\ntwo".into())));
        canvas.take_side(Side::Right);
        canvas.commit_text("uno");
        assert_eq!(sides(&canvas), ("one|two".into(), "uno".into()));
        // Back on the left, its caret is where it was, and only its own typing is taken back.
        canvas.take_side(Side::Left);
        assert_eq!(canvas.edit_selection().unwrap().head, TextPosition::new(1, 3));
        canvas.commit_text("!");
        assert_eq!(sides(&canvas), ("one|two!".into(), "uno".into()));
        canvas.undo();
        canvas.undo();
        assert_eq!((sides(&canvas), canvas.can_undo()), ((String::new(), "uno".into()), false));
        canvas.redo();
        // An input method composes on the left as well, and what it composed stays when the side is left.
        assert!(canvas.compose("ni", None) && canvas.has_composition());
        canvas.take_side(Side::Right);
        assert_eq!((sides(&canvas).0.as_str(), canvas.has_composition()), ("one|twoni", false));
        // Swapped, the text typed into takes its caret and history along.
        canvas.swap_sides();
        assert_eq!((sides(&canvas), canvas.edit_side()), (("uno".into(), "one|twoni".into()), Side::Left));
        canvas.replace_side(Side::Right, "new\ntext");
        assert_eq!(sides(&canvas).1, "new|text");
        canvas.undo();
        assert_eq!(sides(&canvas).1, "one|twoni");
        let at = |x: f32| canvas.text_side_at(Point::new(x, 100.0));
        assert_eq!((at(20.0), at(800.0), canvas.text_side_at(Point::new(20.0, 900.0))), (Some(Side::Left), Some(Side::Right), None));
    }

    /// A folded block moves with the lines typed above it.
    #[test]
    fn folded_blocks_follow_edits() {
        let lines = ["fun a() {", "    one()", "    two()", "}", "fun b() {", "    three()", "    four()", "}"];
        let mut doc = kotlin(&lines, true);
        doc.editing = Some(crate::core::diff::EditInfo { fingerprint: Some([0; 32]), ..Default::default() });
        let editor = EditorSession::new(&doc, std::env::temp_dir(), "a.kt".into(), false);
        let mut canvas = CodeCanvas::new();
        canvas.set_document(Some(doc), Mode::SideBySide, false);
        canvas.editor = editor;
        canvas.bounds = Rect::new(0.0, 0.0, 900.0, 400.0);
        canvas.toggle_block(Side::Right, 4);
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![5..7]);
        canvas.place_caret(0, 0);
        canvas.paste(&mut Board(Some("// note\n".into())));
        canvas.lay_out_rows();
        assert_eq!(canvas.folds(), vec![6..8]);
        assert_eq!(canvas.folded_blocks(), vec![(Side::Right, 5)]);
    }
}
