//! The diff model: both sides' text, the hunks between them, the scroll layout that keeps the two panes level,
//! word-level highlights, and loading a document for a file.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use crate::codex_records::Turn;
use crate::folder_comparison;
use crate::git::{self, ChangeKind, EMPTY_TREE, INDEX_REV};
use crate::lang::l;
use crate::patched_file::{self, LEFT_OUT};
use crate::remote::ConflictBase;
use crate::submodule;
use crate::syntax::{self, LanguageSpec, State, SyntaxSpan, TokenKind};
use crate::text_codec::{self, LineBreak, TextFormat};
use crate::text_editing::{self, LineEdit, Replacement, TextPosition};
use crate::three_way_text::{self, ThreeWayText};
use crate::util::byte_size_string;

// MARK: - Text buffer

/// One side of a comparison (or the whole of a plain file).
#[derive(Clone, Debug, Default)]
pub struct TextBuffer {
    lines: Vec<String>,
    pub spans: Vec<Vec<SyntaxSpan>>,
    /// The lexer state at the start of each line and after the last, for buffers that can be edited:
    /// an edit then re-colours only the lines it affects.
    pub states: Option<Vec<State>>,
    /// Widest line, in approximate monospace columns. Drives the horizontal scroll extent.
    /// Grows as lines are edited wider; never shrinks until the file is read again.
    max_columns: usize,
    /// The number of each line in the file, where only some of its lines are here (#206); 0 for one that stands for those left
    /// out. Never edited.
    numbers: Option<Vec<usize>>,
}

impl TextBuffer {
    pub fn new(lines: Vec<String>) -> Self {
        let mut widest = 0;
        for line in &lines {
            // cannot beat the current maximum even if all tabs
            if line.len() * 4 > widest {
                widest = widest.max(Self::columns(line));
            }
        }
        TextBuffer { lines, spans: Vec::new(), states: None, max_columns: widest, numbers: None }
    }

    /// Some of a file's lines, each with its number there.
    fn numbered(lines: Vec<String>, numbers: Vec<usize>) -> Self {
        TextBuffer { numbers: Some(numbers), ..TextBuffer::new(lines) }
    }

    /// The numbers of the lines, where only some of the file's are here.
    pub fn numbers(&self) -> Option<&[usize]> {
        self.numbers.as_deref()
    }

    /// The number to show by a line, counted from 1.
    pub fn number(&self, line: usize) -> Option<usize> {
        match &self.numbers {
            Some(numbers) => numbers.get(line).copied().filter(|number| *number > 0),
            None => Some(line + 1),
        }
    }

    /// The line with that number, or the last one before it.
    pub fn line_numbered(&self, number: usize) -> usize {
        match &self.numbers {
            Some(numbers) => numbers.iter().rposition(|n| (1..=number).contains(n)).unwrap_or(0),
            None => number.saturating_sub(1).min(self.lines.len().saturating_sub(1)),
        }
    }

    /// The largest number shown.
    pub fn last_number(&self) -> usize {
        self.numbers.as_ref().map_or(self.lines.len(), |numbers| numbers.iter().copied().max().unwrap_or(0))
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Nothing is written in it: no lines, or the one empty line of a text being typed.
    pub fn is_blank(&self) -> bool {
        self.lines.len() <= 1 && self.lines.first().is_none_or(|l| l.is_empty())
    }

    pub fn max_columns(&self) -> usize {
        self.max_columns
    }

    /// Stands in for a text that is drawn from elsewhere (#178): as many lines, with nothing in them.
    pub(crate) fn stand_in(&mut self, count: usize) {
        self.lines.resize(count, String::new());
    }

    /// Approximate monospace columns: tabs to the next stop of four, wide (CJK) characters as two.
    pub fn columns(line: &str) -> usize {
        let mut cols = 0;
        for b in line.bytes() {
            if b == b'\t' {
                cols += 4 - cols % 4;
            } else if b & 0xC0 != 0x80 {
                cols += if b >= 0xE0 { 2 } else { 1 };
            }
        }
        cols
    }

    pub fn spans_at(&self, line: usize) -> &[SyntaxSpan] {
        self.spans.get(line).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Replaces text; see `text_editing::replace`. Colours are the caller's to bring up to date.
    pub fn replace(&mut self, from: TextPosition, to: TextPosition, text: &str) -> Replacement {
        let count = self.lines.len();
        let result = text_editing::replace(&mut self.lines, from, to, text);
        let raw = result.raw;
        // With every line replaced, none of the old ones is the widest any more.
        if raw.removed == count {
            self.max_columns = 0;
        }
        for row in raw.start..raw.start + raw.inserted {
            self.max_columns = self.max_columns.max(Self::columns(&self.lines[row]));
        }
        if count > 0 && self.spans.len() == count {
            self.spans.splice(raw.start..raw.start + raw.removed, std::iter::repeat_n(Vec::new(), raw.inserted));
        } else {
            self.spans.clear();
        }
        match &mut self.states {
            Some(states) if count > 0 && states.len() == count + 1 => {
                // The states going into the first rewritten line, and into the line after them, are kept.
                states.splice(
                    raw.start + 1..raw.start + raw.removed,
                    std::iter::repeat_n(State::default(), raw.inserted - 1),
                );
            }
            _ => self.states = None,
        }
        result
    }

    /// Re-colours after an edit, as far as the lexer state says it must. Returns the lines recoloured.
    pub fn rehighlight(&mut self, language: &LanguageSpec, first: usize, count: usize) -> Range<usize> {
        if self.spans.len() != self.lines.len() {
            self.spans.resize(self.lines.len(), Vec::new());
        }
        match &mut self.states {
            Some(states) => syntax::rehighlight(&self.lines, language, first, count, &mut self.spans, states),
            None => first..first,
        }
    }
}

// MARK: - Hunks and layout

/// What it takes to edit the right side of a document and write it back.
#[derive(Clone, Debug, Default)]
pub struct EditInfo {
    pub format: TextFormat,
    pub crlf: Option<Vec<bool>>,
    /// Fingerprint of the bytes the right side was read from.
    pub fingerprint: Option<[u8; 32]>,
    /// For a file on another computer (#13): what `cksum` prints for those bytes, which writing there checks first.
    pub checksum: Option<String>,
    /// The left side's bytes, to diff against as the text changes; None when there is no left side.
    pub base: Option<Vec<u8>>,
    /// Why the right side stays read-only, when it does.
    pub read_only_reason: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkKind {
    Added,
    Deleted,
    Modified,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hunk {
    pub left_start: usize,
    pub left_count: usize,
    pub right_start: usize,
    pub right_count: usize,
    /// Changed byte ranges per line of the hunk, for word-level highlighting.
    pub left_inline: Vec<Vec<Range<u32>>>,
    pub right_inline: Vec<Vec<Range<u32>>>,
}

impl Hunk {
    pub fn lines(left_start: usize, left_count: usize, right_start: usize, right_count: usize) -> Self {
        Hunk { left_start, left_count, right_start, right_count, left_inline: Vec::new(), right_inline: Vec::new() }
    }

    pub fn kind(&self) -> HunkKind {
        if self.left_count == 0 {
            HunkKind::Added
        } else if self.right_count == 0 {
            HunkKind::Deleted
        } else {
            HunkKind::Modified
        }
    }

    pub fn left_end(&self) -> usize {
        self.left_start + self.left_count
    }

    pub fn right_end(&self) -> usize {
        self.right_start + self.right_count
    }

    /// The same change with its sides exchanged.
    pub fn mirrored(&self) -> Hunk {
        Hunk {
            left_start: self.right_start,
            left_count: self.right_count,
            right_start: self.left_start,
            right_count: self.left_count,
            left_inline: self.right_inline.clone(),
            right_inline: self.left_inline.clone(),
        }
    }
}

/// A run of lines that scrolls as a unit. Unchanged runs have equal counts on both sides;
/// a hunk occupies `max(left_count, right_count)` virtual lines so the shorter side scrolls
/// proportionally slower and the two panes stay aligned without padding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub virtual_start: usize,
    /// How many virtual lines it takes up: as many as the longer side has. With a third text beside these two (#178) that
    /// one's count, too.
    pub span: usize,
    pub left_start: usize,
    pub left_count: usize,
    pub right_start: usize,
    pub right_count: usize,
    /// None for unchanged runs.
    pub hunk: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    Context,
    Removed,
    Added,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnifiedRow {
    pub kind: RowKind,
    pub left: Option<u32>,
    pub right: Option<u32>,
    pub hunk: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }
}

#[derive(Clone, Debug)]
pub enum Content {
    Text,
    Image { old: Option<Vec<u8>>, new: Option<Vec<u8>> },
    Message { title: String, detail: String },
}

/// What `git diff` tells of a side of a comparison besides its lines (#115).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SideFile {
    /// There is a file on this side: a new file has none on the left, a deleted one none on the right.
    pub exists: bool,
    /// Its last line ends with a line break.
    pub final_newline: bool,
    /// How its lines end; None when it has no line break.
    pub line_break: Option<LineBreak>,
}

impl SideFile {
    /// For the bytes a side was read from; None when there is no file there.
    pub fn of(data: Option<&[u8]>) -> Self {
        SideFile {
            exists: data.is_some(),
            final_newline: data.is_some_and(text_codec::ends_with_newline),
            line_break: data.filter(|d| !is_utf16(d)).and_then(LineBreak::of),
        }
    }
}

#[derive(Debug)]
pub struct DiffDocument {
    pub left: TextBuffer,
    pub right: TextBuffer,
    hunks: Vec<Hunk>,
    segments: Vec<Segment>,
    virtual_line_count: usize,
    pub language: &'static LanguageSpec,
    pub content: Content,
    /// True for a plain file view (no comparison).
    pub is_plain_file: bool,
    pub left_title: String,
    pub right_title: String,
    pub note: Option<String>,
    pub load_milliseconds: f64,
    /// Set when the right side is a file in the working tree: how to write it back, or why it cannot be.
    pub editing: Option<EditInfo>,
    /// No file, but the commit a submodule is at (`submodule`): nothing to edit, roll back line by line or annotate.
    pub is_submodule: bool,
    /// Git or the disk failed at it, so there is only a message: worth asking for again (#172).
    pub is_unread: bool,
    /// A file in conflict shown in three panes (#178): what goes for all three texts, and the third, with the result on its
    /// left. Both are there, or neither.
    pub three_way: Option<Box<ThreeWayText>>,
    pub incoming: Option<Box<DiffDocument>>,
    /// The files the two sides of a comparison were read from, as "Copy This Change" names them (#115).
    pub left_file: SideFile,
    pub right_file: SideFile,
    unified_cache: std::cell::OnceCell<Vec<UnifiedRow>>,
}

impl DiffDocument {
    pub fn new(left: TextBuffer, right: TextBuffer, hunks: Vec<Hunk>, language: &'static LanguageSpec) -> Self {
        let (hunks, segments, virtual_line_count) = Self::layout(hunks, left.len(), right.len());
        DiffDocument {
            left,
            right,
            hunks,
            segments,
            virtual_line_count,
            language,
            content: Content::Text,
            is_plain_file: false,
            left_title: String::new(),
            right_title: String::new(),
            note: None,
            load_milliseconds: 0.0,
            editing: None,
            is_submodule: false,
            is_unread: false,
            three_way: None,
            incoming: None,
            left_file: SideFile::default(),
            right_file: SideFile::default(),
            unified_cache: std::cell::OnceCell::new(),
        }
    }

    pub fn with_content(mut self, content: Content) -> Self {
        self.content = content;
        self
    }

    pub fn plain_file(mut self) -> Self {
        self.is_plain_file = true;
        self
    }

    pub fn message(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self::new(TextBuffer::default(), TextBuffer::default(), Vec::new(), &syntax::PLAIN)
            .with_content(Content::Message { title: title.into(), detail: detail.into() })
    }

    pub fn hunks(&self) -> &[Hunk] {
        &self.hunks
    }

    pub fn segments(&self) -> &[Segment] {
        &self.segments
    }

    pub fn virtual_line_count(&self) -> usize {
        self.virtual_line_count
    }

    pub fn additions(&self) -> usize {
        self.hunks.iter().map(|h| h.right_count).sum()
    }

    pub fn deletions(&self) -> usize {
        self.hunks.iter().map(|h| h.left_count).sum()
    }

    /// The titles over the two sides, with how their lines end where that is a change of its own: the text of the lines
    /// is what is compared, so nothing else shows it. In the working tree CRLF is mostly git's doing (`core.autocrlf`,
    /// `.gitattributes`): `counted`, how many lines git says were added and removed, tells whether it is.
    pub fn titles(&self, counted: impl FnOnce() -> Option<(usize, usize)>) -> (String, String) {
        let titles = (self.left_title.clone(), self.right_title.clone());
        let (Some(old), Some(new)) = (self.left_file.line_break, self.right_file.line_break) else { return titles };
        let is_change = || {
            let is_mixed = old == LineBreak::Mixed || new == LineBreak::Mixed;
            counted().is_some_and(|counted| self.counts_line_endings(counted, is_mixed))
        };
        if old == new || (self.editing.is_some() && !is_change()) {
            return titles;
        }
        (format!("{} · {}", titles.0, old.name()), format!("{} · {}", titles.1, new.name()))
    }

    /// Whether git, which says how many lines were added and removed, takes lines for changed that only end otherwise.
    fn counts_line_endings(&self, (added, removed): (usize, usize), is_mixed: bool) -> bool {
        let same = self.left.len().saturating_sub(self.deletions());
        if same * 2 < self.left.len().min(self.right.len()) {
            // Written anew: that counts whole too, though a blank line of it may be the same as before.
            return false;
        }
        if is_mixed {
            return added > self.additions() && removed > self.deletions();
        }
        // Every line of the old version that has a line break is gone then, whatever was typed since git counted.
        removed + usize::from(!self.left_file.final_newline) >= self.left.len()
    }

    pub fn buffer(&self, side: Side) -> &TextBuffer {
        match side {
            Side::Left => &self.left,
            Side::Right => &self.right,
        }
    }

    pub fn buffer_mut(&mut self, side: Side) -> &mut TextBuffer {
        match side {
            Side::Left => &mut self.left,
            Side::Right => &mut self.right,
        }
    }

    /// Colours a side as `language`, keeping what editing it needs to colour it on; plain text has no colours.
    pub fn colour(&mut self, side: Side, language: &'static LanguageSpec) {
        let buffer = self.buffer_mut(side);
        if std::ptr::eq(language, &*syntax::PLAIN) {
            buffer.spans = Vec::new();
            buffer.states = None;
        } else {
            let (spans, states) = syntax::highlight_tracking(&buffer.lines, language);
            buffer.spans = spans;
            buffer.states = Some(states);
        }
    }

    /// One side has no text at all.
    pub fn has_blank_side(&self) -> bool {
        self.left.is_blank() || self.right.is_blank()
    }

    /// Exchanges the two sides, their titles and their changes with them.
    pub fn swap_sides(&mut self) {
        std::mem::swap(&mut self.left, &mut self.right);
        std::mem::swap(&mut self.left_title, &mut self.right_title);
        std::mem::swap(&mut self.left_file, &mut self.right_file);
        let hunks = self.hunks.iter().map(Hunk::mirrored).collect();
        self.set_hunks(hunks);
    }

    /// New hunks for the same two sides, e.g. after the right side was edited.
    pub fn set_hunks(&mut self, hunks: Vec<Hunk>) {
        let (hunks, segments, count) = Self::layout(hunks, self.left.len(), self.right.len());
        self.hunks = hunks;
        self.segments = segments;
        self.virtual_line_count = count;
        self.unified_cache = std::cell::OnceCell::new();
    }

    /// New hunks laid out along with a third text (#178): `segments` cover both sides from the first line to the last.
    pub(crate) fn set_laid_out(&mut self, hunks: Vec<Hunk>, segments: Vec<Segment>) {
        self.virtual_line_count = segments.last().map_or(0, |s| s.virtual_start + s.span);
        self.hunks = hunks;
        self.segments = segments;
        self.unified_cache = std::cell::OnceCell::new();
    }

    /// The right side was edited: the changes move along until the real ones come back.
    pub fn follow_edit(&mut self, change: LineEdit, is_composed: bool) {
        if self.three_way.is_some() {
            self.follow_merge(change, is_composed);
        } else {
            self.set_hunks(text_editing::adjust(&self.hunks, change));
        }
    }

    fn layout(hunks: Vec<Hunk>, left_count: usize, right_count: usize) -> (Vec<Hunk>, Vec<Segment>, usize) {
        // Clamp defensively: the file may have changed between reading it and diffing it.
        let mut clean: Vec<Hunk> = Vec::with_capacity(hunks.len());
        let (mut lpos, mut rpos) = (0usize, 0usize);
        for mut h in hunks {
            h.left_start = h.left_start.max(lpos).min(left_count);
            h.right_start = h.right_start.max(rpos).min(right_count);
            h.left_count = h.left_count.min(left_count - h.left_start);
            h.right_count = h.right_count.min(right_count - h.right_start);
            if h.left_count == 0 && h.right_count == 0 {
                continue;
            }
            lpos = h.left_end();
            rpos = h.right_end();
            clean.push(h);
        }

        let mut segs = Vec::with_capacity(clean.len() * 2 + 1);
        let mut v = 0;
        lpos = 0;
        rpos = 0;
        for (index, h) in clean.iter().enumerate() {
            let gap_l = h.left_start - lpos;
            let gap_r = h.right_start - rpos;
            if gap_l > 0 || gap_r > 0 {
                segs.push(Segment {
                    virtual_start: v,
                    span: gap_l.max(gap_r),
                    left_start: lpos,
                    left_count: gap_l,
                    right_start: rpos,
                    right_count: gap_r,
                    hunk: None,
                });
                v += gap_l.max(gap_r);
            }
            segs.push(Segment {
                virtual_start: v,
                span: h.left_count.max(h.right_count),
                left_start: h.left_start,
                left_count: h.left_count,
                right_start: h.right_start,
                right_count: h.right_count,
                hunk: Some(index),
            });
            v += h.left_count.max(h.right_count);
            lpos = h.left_end();
            rpos = h.right_end();
        }
        let tail_l = left_count - lpos;
        let tail_r = right_count - rpos;
        if tail_l > 0 || tail_r > 0 {
            segs.push(Segment {
                virtual_start: v,
                span: tail_l.max(tail_r),
                left_start: lpos,
                left_count: tail_l,
                right_start: rpos,
                right_count: tail_r,
                hunk: None,
            });
            v += tail_l.max(tail_r);
        }
        (clean, segs, v)
    }

    // MARK: Scroll mapping

    fn segment_index(&self, v: f64) -> Option<usize> {
        if self.segments.is_empty() {
            return None;
        }
        let (mut lo, mut hi) = (0, self.segments.len() - 1);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.segments[mid].virtual_start as f64 <= v {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        Some(lo)
    }

    /// Fractional line positions on each side for a virtual line position.
    pub fn pane_positions(&self, v: f64) -> (f64, f64) {
        let Some(idx) = self.segment_index(v) else { return (0.0, 0.0) };
        let s = &self.segments[idx];
        let span = s.span as f64;
        let t = if span > 0.0 { ((v - s.virtual_start as f64) / span).clamp(0.0, 1.0) } else { 0.0 };
        (s.left_start as f64 + t * s.left_count as f64, s.right_start as f64 + t * s.right_count as f64)
    }

    /// The virtual line position at which `line` of `side` sits.
    pub fn virtual_position(&self, line: usize, side: Side) -> f64 {
        if self.segments.is_empty() {
            return 0.0;
        }
        let start_of = |s: &Segment| if side == Side::Left { s.left_start } else { s.right_start };
        let (mut lo, mut hi) = (0, self.segments.len() - 1);
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if start_of(&self.segments[mid]) <= line {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        let s = &self.segments[lo];
        let start = start_of(s);
        let count = if side == Side::Left { s.left_count } else { s.right_count };
        if count == 0 {
            return s.virtual_start as f64;
        }
        let t = (line.saturating_sub(start) as f64 / count as f64).min(1.0);
        s.virtual_start as f64 + t * s.span as f64
    }

    /// The line of the right side (0-based) that stands for `line` of `side`: the same line where both sides
    /// agree; inside a change, the line at the same offset into it, or the line after it when it was all removed.
    pub fn right_line(&self, line: usize, side: Side) -> usize {
        let last = self.right.len().saturating_sub(1);
        if side == Side::Right {
            return line.min(last);
        }
        let Some(s) = self.segments.iter().rev().find(|s| s.left_count > 0 && s.left_start <= line) else { return 0 };
        if s.right_count == 0 {
            return s.right_start.min(last);
        }
        (s.right_start + (line - s.left_start).min(s.right_count - 1)).min(last)
    }

    /// The other way: the line of the left side that stands for `line` of the right one.
    pub fn left_line(&self, line: usize) -> usize {
        let last = self.left.len().saturating_sub(1);
        let Some(s) = self.segments.iter().rev().find(|s| s.right_count > 0 && s.right_start <= line) else { return 0 };
        if s.left_count == 0 {
            return s.left_start.min(last);
        }
        (s.left_start + (line - s.right_start).min(s.left_count - 1)).min(last)
    }

    /// The virtual line at which `rows` of a side start; for none, where the lines the other side has there begin.
    pub fn virtual_start_of_rows(&self, rows: &Range<usize>, side: Side) -> f64 {
        if rows.is_empty() {
            let of = |s: &Segment| if side == Side::Left { (s.left_start, s.left_count) } else { (s.right_start, s.right_count) };
            // Of the steps that begin at a line, one with nothing on this side is the first.
            let first = self.segments.partition_point(|s| of(s).0 < rows.start);
            if let Some(s) = self.segments.get(first).filter(|s| of(s) == (rows.start, 0)) {
                return s.virtual_start as f64;
            }
        }
        self.virtual_position(rows.start, side)
    }

    pub fn virtual_start_of_hunk(&self, index: usize) -> usize {
        self.segments.iter().find(|s| s.hunk == Some(index)).map(|s| s.virtual_start).unwrap_or(0)
    }

    // MARK: Unified rows

    pub fn unified_rows(&self) -> &[UnifiedRow] {
        self.unified_cache.get_or_init(|| self.build_unified_rows())
    }

    fn build_unified_rows(&self) -> Vec<UnifiedRow> {
        let mut rows = Vec::with_capacity(self.virtual_line_count + self.hunks.len() * 4);
        for s in &self.segments {
            match s.hunk {
                None => {
                    for k in 0..s.left_count.min(s.right_count) {
                        rows.push(UnifiedRow {
                            kind: RowKind::Context,
                            left: Some((s.left_start + k) as u32),
                            right: Some((s.right_start + k) as u32),
                            hunk: None,
                        });
                    }
                    // Only an empty file's one blank line has no partner on the left; it still needs a row to type on.
                    for k in s.left_count..s.left_count.max(s.right_count) {
                        rows.push(UnifiedRow {
                            kind: RowKind::Context,
                            left: None,
                            right: Some((s.right_start + k) as u32),
                            hunk: None,
                        });
                    }
                }
                Some(h) => {
                    for k in 0..s.left_count {
                        rows.push(UnifiedRow {
                            kind: RowKind::Removed,
                            left: Some((s.left_start + k) as u32),
                            right: None,
                            hunk: Some(h as u32),
                        });
                    }
                    for k in 0..s.right_count {
                        rows.push(UnifiedRow {
                            kind: RowKind::Added,
                            left: None,
                            right: Some((s.right_start + k) as u32),
                            hunk: Some(h as u32),
                        });
                    }
                }
            }
        }
        rows
    }

    /// First unified row belonging to a hunk.
    pub fn unified_row_of_hunk(&self, index: usize) -> usize {
        self.unified_rows().iter().position(|r| r.hunk == Some(index as u32)).unwrap_or(0)
    }

    /// The unified row showing `line` of `side`, or the closest row before it.
    pub fn unified_row_of_line(&self, line: usize, side: Side) -> usize {
        let rows = self.unified_rows();
        let target = line as u32;
        let value = |r: &UnifiedRow| if side == Side::Left { r.left } else { r.right };
        // Rows are sorted by line on each side; rows without a line on this side are skipped over.
        let (mut lo, mut hi) = (0isize, rows.len() as isize - 1);
        let mut best = 0usize;
        while lo <= hi {
            let mid = (lo + hi) / 2;
            let mut probe = mid;
            while probe <= hi && value(&rows[probe as usize]).is_none() {
                probe += 1;
            }
            if probe > hi {
                hi = mid - 1;
                continue;
            }
            let v = value(&rows[probe as usize]).unwrap_or(0);
            if v == target {
                return probe as usize;
            }
            if v < target {
                best = probe as usize;
                lo = probe + 1;
            } else {
                hi = mid - 1;
            }
        }
        best
    }
}

// MARK: - Hunk parsing

/// Extracts hunks from unified diff output produced with `-U0`. Also says whether git called the files binary.
pub fn parse_hunks(data: &[u8]) -> (Vec<Hunk>, bool) {
    let mut hunks = Vec::new();
    let mut binary = false;
    let n = data.len();
    let mut i = 0;
    while i < n {
        let end = data[i..].iter().position(|&b| b == b'\n').map(|p| i + p).unwrap_or(n);
        let line = &data[i..end];
        if line.len() > 4 && line.starts_with(b"@@ -") {
            let mut p = 4;
            let number = |p: &mut usize| -> usize {
                let mut value = 0usize;
                while *p < line.len() && line[*p].is_ascii_digit() {
                    value = value * 10 + (line[*p] - b'0') as usize;
                    *p += 1;
                }
                value
            };
            let a = number(&mut p);
            let mut b = 1;
            if p < line.len() && line[p] == b',' {
                p += 1;
                b = number(&mut p);
            }
            while p < line.len() && line[p] != b'+' {
                p += 1;
            }
            p += 1;
            let c = number(&mut p);
            let mut d = 1;
            if p < line.len() && line[p] == b',' {
                p += 1;
                d = number(&mut p);
            }
            // With zero lines on a side, git reports the line *after which* the change sits.
            hunks.push(Hunk::lines(
                if b == 0 { a } else { a.saturating_sub(1) },
                b,
                if d == 0 { c } else { c.saturating_sub(1) },
                d,
            ));
        } else if line.len() > 12 && line.starts_with(b"Bina") {
            binary = true;
        }
        i = end + 1;
    }
    (hunks, binary)
}

// MARK: - Word-level diff

#[derive(Clone, Copy)]
struct Token {
    line: u32,
    /// Byte offset in the line; None for the break between two lines.
    start: Option<u32>,
    length: u32,
    /// Characters, which is what similarity counts (a CJK character is three bytes but one character).
    chars: u32,
    hash: u64,
    is_space: bool,
}

const MAX_INLINE_TOKENS: usize = 3000;
const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

fn tokenize<S: AsRef<str>>(lines: &[S]) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    for (line_index, line) in lines.iter().enumerate() {
        let line = line.as_ref();
        if line_index > 0 {
            tokens.push(Token {
                line: (line_index - 1) as u32,
                start: None,
                length: 0,
                chars: 0,
                hash: 0x9E37_79B9_7F4A_7C15,
                is_space: true,
            });
        }
        let mut start = 0usize;
        let mut hash = FNV_OFFSET;
        let mut cls: i8 = -1; // 0 word, 1 space
        let flush = |tokens: &mut Vec<Token>, cls: &mut i8, hash: &mut u64, start: usize, end: usize| {
            if *cls >= 0 && end > start {
                tokens.push(Token {
                    line: line_index as u32,
                    start: Some(start as u32),
                    length: (end - start) as u32,
                    chars: line[start..end].chars().count() as u32,
                    hash: *hash ^ (end - start) as u64,
                    is_space: *cls == 1,
                });
            }
            *cls = -1;
            *hash = FNV_OFFSET;
        };
        for (i, ch) in line.char_indices() {
            let u = ch as u32;
            let c: i8 = if ch == ' ' || ch == '\t' {
                1
            } else if ch.is_ascii_alphanumeric() || ch == '_' || (0x80..0x2E80).contains(&u) {
                0
            } else if u >= 0x10000 {
                3 // outside the BMP (emoji): starts a token that following word characters join
            } else {
                2 // punctuation and CJK: one token per character
            };
            match c {
                2 => {
                    flush(&mut tokens, &mut cls, &mut hash, start, i);
                    start = i;
                    hash = (FNV_OFFSET ^ u as u64).wrapping_mul(FNV_PRIME);
                    cls = 0;
                    flush(&mut tokens, &mut cls, &mut hash, start, i + ch.len_utf8());
                }
                3 => {
                    flush(&mut tokens, &mut cls, &mut hash, start, i);
                    start = i;
                    hash = (FNV_OFFSET ^ u as u64).wrapping_mul(FNV_PRIME);
                    cls = 0;
                }
                _ => {
                    if c != cls {
                        flush(&mut tokens, &mut cls, &mut hash, start, i);
                        start = i;
                        cls = c;
                    }
                    hash = (hash ^ u as u64).wrapping_mul(FNV_PRIME);
                }
            }
        }
        flush(&mut tokens, &mut cls, &mut hash, start, line.len());
        if tokens.len() > MAX_INLINE_TOKENS {
            return None;
        }
    }
    Some(tokens)
}

pub type InlineRanges = Vec<Vec<Range<u32>>>;

/// How much of two lines' text must be the same (twice what they share, over all they have) for one to be the other
/// edited. Below it, what lines up between them is chance — `this`, `.`, `(`, `)`, `;` — and words lit up between
/// unrelated lines only confuse (#49).
const LEAST_SIMILARITY: f64 = 0.4;

/// Per-line changed byte ranges for both sides of a modified hunk, or None when the two sides share
/// nothing worth aligning (whole-line colouring says enough).
///
/// Words are compared only between a line and its counterpart, the line on the other side that is the same line
/// edited. The whole block's alignment finds the candidates; each pair is then aligned on its own, so a match that
/// strayed to another line does not show up as a change, and kept only when the two lines are similar enough. A line
/// with no counterpart keeps its whole-line colouring alone.
/// Whitespace put in or taken out within a line is marked too (#86), unless whitespace is being ignored.
pub fn inline_diff<S: AsRef<str>>(old: &[S], new: &[S], ignore_whitespace: bool) -> Option<(InlineRanges, InlineRanges)> {
    let a = tokenize(old)?;
    let b = tokenize(new)?;
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let ha: Vec<u64> = a.iter().map(|t| t.hash).collect();
    let hb: Vec<u64> = b.iter().map(|t| t.hash).collect();
    let (block_a, block_b) = myers_matches(&ha, &hb, 600)?;

    let by_line = |tokens: &[Token], count: usize| -> Vec<Vec<usize>> {
        let mut lines = vec![Vec::new(); count];
        for (i, t) in tokens.iter().enumerate() {
            if t.start.is_some() {
                lines[t.line as usize].push(i);
            }
        }
        lines
    };
    let lines_a = by_line(&a, old.len());
    let lines_b = by_line(&b, new.len());
    let visible = |tokens: &[Token], indices: &[usize]| -> u32 {
        indices.iter().filter(|&&i| !tokens[i].is_space).map(|&i| tokens[i].chars).sum()
    };

    let mut matched_a = vec![false; a.len()];
    let mut matched_b = vec![false; b.len()];
    let mut common = false;
    for (la, lb) in counterparts(&a, &block_a, &b, &block_b) {
        let (ia, ib) = (&lines_a[la], &lines_b[lb]);
        let ha: Vec<u64> = ia.iter().map(|&i| a[i].hash).collect();
        let hb: Vec<u64> = ib.iter().map(|&j| b[j].hash).collect();
        let Some((ma, mb)) = myers_matches(&ha, &hb, 600) else { continue };
        let shared: u32 = ia.iter().zip(&ma).filter(|(&i, &m)| m && !a[i].is_space).map(|(&i, _)| a[i].chars).sum();
        if shared == 0 || f64::from(2 * shared) < LEAST_SIMILARITY * f64::from(visible(&a, ia) + visible(&b, ib)) {
            continue;
        }
        for (&i, &m) in ia.iter().zip(&ma) {
            matched_a[i] |= m;
        }
        for (&j, &m) in ib.iter().zip(&mb) {
            matched_b[j] |= m;
        }
        common = true;
    }
    if !common {
        return None;
    }

    fn ranges(tokens: &[Token], matched: &[bool], line_count: usize, ignore_whitespace: bool) -> InlineRanges {
        let mut result: InlineRanges = vec![Vec::new(); line_count];
        // Extent of each line's visible text, to spot lines that changed from end to end.
        let mut extents: Vec<Option<Range<u32>>> = vec![None; line_count];
        let mut open: Option<(usize, u32, u32)> = None;
        let close = |open: &mut Option<(usize, u32, u32)>, result: &mut InlineRanges| {
            if let Some((line, s, e)) = open.take() {
                result[line].push(s..e);
            }
        };
        for (i, t) in tokens.iter().enumerate() {
            let Some(start) = t.start else {
                close(&mut open, &mut result); // line break
                continue;
            };
            let line = t.line as usize;
            let end = start + t.length;
            if t.is_space {
                // Whitespace put in or taken out after a line's first word is a change of its own (#86): a space
                // added before a bracket shows. Indentation never starts a range (re-indented code would otherwise
                // light up as solid blocks), and a space both sides keep is bridged, so the changed words on either
                // side of it merge.
                if matched[i] || ignore_whitespace || extents[line].is_none() {
                    continue;
                }
            } else {
                let lower = extents[line].as_ref().map(|r| r.start).unwrap_or(start);
                extents[line] = Some(lower..end);
            }
            if !matched[i] {
                match open {
                    Some((ol, os, _)) if ol == line => open = Some((line, os, end)),
                    _ => {
                        close(&mut open, &mut result);
                        open = Some((line, start, end));
                    }
                }
            } else {
                close(&mut open, &mut result);
            }
        }
        close(&mut open, &mut result);
        // A line that differs in its entirety gains nothing from a second, darker highlight
        // on top of its band; keeping those lines plain makes the partial edits stand out.
        for line in 0..line_count {
            let whole = match (result[line].as_slice(), &extents[line]) {
                ([r], Some(e)) => r.start <= e.start && r.end >= e.end,
                _ => false,
            };
            if whole {
                result[line].clear();
            }
        }
        result
    }
    Some((ranges(&a, &matched_a, old.len(), ignore_whitespace), ranges(&b, &matched_b, new.len(), ignore_whitespace)))
}

/// Pairs of lines (old, new) that are each other's counterpart: in the block's alignment, the line on the other side
/// each shares the most text with, when each is the other's. Ties go to the earlier line.
fn counterparts(a: &[Token], matched_a: &[bool], b: &[Token], matched_b: &[bool]) -> Vec<(usize, usize)> {
    // The k-th matched token of one side is the k-th of the other.
    let mut shared: HashMap<(usize, usize), u32> = HashMap::new();
    let mut matched_in_b = (0..b.len()).filter(|&j| matched_b[j]);
    for i in (0..a.len()).filter(|&i| matched_a[i]) {
        let Some(j) = matched_in_b.next() else { break };
        if a[i].start.is_some() && !a[i].is_space && b[j].start.is_some() {
            *shared.entry((a[i].line as usize, b[j].line as usize)).or_default() += a[i].chars;
        }
    }
    let mut best_a: HashMap<usize, (usize, u32)> = HashMap::new();
    let mut best_b: HashMap<usize, (usize, u32)> = HashMap::new();
    for (&(la, lb), &n) in &shared {
        let better = |best: Option<&(usize, u32)>, line: usize| match best {
            Some(&(l, s)) => n > s || (n == s && line < l),
            None => true,
        };
        if better(best_a.get(&la), lb) {
            best_a.insert(la, (lb, n));
        }
        if better(best_b.get(&lb), la) {
            best_b.insert(lb, (la, n));
        }
    }
    let mut pairs: Vec<(usize, usize)> =
        best_a.iter().filter(|(&la, &(lb, _))| best_b.get(&lb).map(|&(l, _)| l) == Some(la)).map(|(&la, &(lb, _))| (la, lb)).collect();
    pairs.sort_unstable();
    pairs
}

/// Myers' O(ND) diff: flags which elements of `a` and `b` belong to the longest common subsequence.
/// Returns None when more than `max_edits` edits would be needed.
pub fn myers_matches<T: PartialEq>(a: &[T], b: &[T], max_edits: usize) -> Option<(Vec<bool>, Vec<bool>)> {
    let mut matched_a = vec![false; a.len()];
    let mut matched_b = vec![false; b.len()];

    // Trim the common prefix and suffix; real edits are usually a small middle.
    let mut prefix = 0;
    while prefix < a.len() && prefix < b.len() && a[prefix] == b[prefix] {
        matched_a[prefix] = true;
        matched_b[prefix] = true;
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < a.len() - prefix && suffix < b.len() - prefix && a[a.len() - 1 - suffix] == b[b.len() - 1 - suffix]
    {
        matched_a[a.len() - 1 - suffix] = true;
        matched_b[b.len() - 1 - suffix] = true;
        suffix += 1;
    }
    let n = (a.len() - prefix - suffix) as isize;
    let m = (b.len() - prefix - suffix) as isize;
    if n == 0 || m == 0 {
        return Some((matched_a, matched_b));
    }

    let limit = ((n + m) as usize).min(max_edits) as isize;
    let offset = limit + 1;
    let mut v = vec![0isize; (2 * limit + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut solved_at: isize = -1;
    let at = |k: isize| (offset + k) as usize;

    'outer: for d in 0..=limit {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let mut x = if k == -d || (k != d && v[at(k - 1)] < v[at(k + 1)]) { v[at(k + 1)] } else { v[at(k - 1)] + 1 };
            let mut y = x - k;
            while x < n && y < m && a[prefix + x as usize] == b[prefix + y as usize] {
                x += 1;
                y += 1;
            }
            v[at(k)] = x;
            if x >= n && y >= m {
                solved_at = d;
                break 'outer;
            }
            k += 2;
        }
    }
    if solved_at < 0 {
        return None;
    }

    let (mut x, mut y) = (n, m);
    let mut d = solved_at;
    while d >= 0 {
        let snapshot = &trace[d as usize];
        let k = x - y;
        let prev_k = if k == -d || (k != d && snapshot[at(k - 1)] < snapshot[at(k + 1)]) { k + 1 } else { k - 1 };
        let prev_x = if d == 0 { 0 } else { snapshot[at(prev_k)] };
        let prev_y = if d == 0 { 0 } else { prev_x - prev_k };
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            matched_a[prefix + x as usize] = true;
            matched_b[prefix + y as usize] = true;
        }
        x = prev_x;
        y = prev_y;
        d -= 1;
    }
    Some((matched_a, matched_b))
}

// MARK: - Loading

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    /// `base` (normally HEAD; the index for an unstaged change, #35) against the working tree.
    Worktree { base: String },
    /// `base` (HEAD) against what the index has: a staged change (#35). Neither side is the working tree.
    Staged { base: String },
    /// A commit against its first parent (None for a root commit).
    Commit { hash: String, parent: Option<String> },
    /// A plain file from the working tree, no comparison.
    File,
    /// A file as commit `hash` has it, on its own as a plain file shows (#119); never edited.
    Revision { hash: String },
    /// The file of that path in the folder `left` against the one in `root` (#146), both as they are on disk; never
    /// edited.
    Folders { left: PathBuf },
    /// What one of Codex's turns did to the file (#206), as far as its record tells; never edited.
    Turn(Arc<Turn>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffRequest {
    pub root: PathBuf,
    pub path: String,
    pub old_path: Option<String>,
    pub kind: Option<ChangeKind>,
    pub source: Source,
    pub ignore_whitespace: bool,
    /// The index's blob of the file when a side is the index (#35): a request for the same file asks again when only
    /// the index changed.
    pub index_version: Option<String>,
}

impl DiffRequest {
    /// A local change as the Changes list has it: the working tree against HEAD, or against the index in the
    /// staging-area mode; not against another commit.
    pub fn is_against_head(&self) -> bool {
        matches!(&self.source, Source::Worktree { base } if base == "HEAD" || base == EMPTY_TREE || base == INDEX_REV)
    }

    /// A staged change (#35): HEAD against the index.
    pub fn is_staged(&self) -> bool {
        matches!(self.source, Source::Staged { .. })
    }

    pub fn full_path(&self) -> PathBuf {
        join_repo_path(&self.root, &self.path)
    }
}

/// `root` joined with a repository-relative path that uses forward slashes.
pub fn join_repo_path(root: &Path, path: &str) -> PathBuf {
    let mut out = root.to_path_buf();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        out.push(part);
    }
    out
}

pub const MAX_TEXT_BYTES: usize = 12 * 1024 * 1024;
pub const IMAGE_EXTENSIONS: &[&str] =
    &["png", "jpg", "jpeg", "gif", "webp", "bmp", "tiff", "tif", "heic", "ico", "icns", "pdf"];

static SCRATCH: LazyLock<PathBuf> = LazyLock::new(|| {
    let dir = std::env::temp_dir().join(format!("diffcode-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    dir
});

/// A directory of this process's own, removed when the app quits.
pub fn scratch_directory() -> &'static Path {
    &SCRATCH
}

pub fn cleanup() {
    let _ = std::fs::remove_dir_all(&*SCRATCH);
}

/// A name no other file in the scratch directory has.
pub fn unique_name() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    format!("{:x}-{:x}", t, n)
}

pub fn is_utf16(data: &[u8]) -> bool {
    data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF])
}

/// Loads the document for a request. Blocking: call it on a worker thread.
pub fn load(request: &DiffRequest) -> DiffDocument {
    load_in_panes(request, false)
}

/// `load`; with `three_panes`, a file in conflict as three texts beside each other (#178), HEAD's version, the result and the
/// incoming one. Where there are no three, or the file cannot be typed in, it comes as two, as it does without.
pub fn load_in_panes(request: &DiffRequest, three_panes: bool) -> DiffDocument {
    let started = Instant::now();
    let mut doc = build(request, three_panes);
    doc.load_milliseconds = started.elapsed().as_secs_f64() * 1000.0;
    doc
}

/// What a side has; None when it has no file.
pub(crate) type SideData = Option<Vec<u8>>;
/// The same, or why it could not be read.
pub(crate) type ReadResult<T> = std::result::Result<T, String>;

pub(crate) fn read_version(rev: &str, path: &str, root: &Path) -> ReadResult<SideData> {
    git::read_blob(rev, path, root).map_err(|e| e.message())
}

/// Reads both sides at once. A side that could not be read never counts as one without a file (#172).
fn read_sides(old: impl FnOnce() -> ReadResult<SideData> + Send, new: impl FnOnce() -> ReadResult<SideData>) -> ReadResult<(SideData, SideData)> {
    let (old, new) = std::thread::scope(|s| {
        let old = s.spawn(old);
        let new = new();
        (old.join().unwrap_or_else(|_| Err(String::new())), new)
    });
    Ok((old?, new?))
}

/// In place of a diff one side of which could not be read, for `why`.
fn unread(why: &str) -> DiffDocument {
    let detail = format!("{}\n{why}", l("DiffCode tries again by itself.", "稍后会自动重试。"));
    let mut doc = DiffDocument::message(l("Could not read the file", "读取文件失败"), detail.trim_end());
    doc.is_unread = true;
    doc
}

pub(crate) fn is_image(path: &str) -> bool {
    IMAGE_EXTENSIONS.contains(&crate::util::extension(path).as_str())
}

fn build(request: &DiffRequest, three_panes: bool) -> DiffDocument {
    let root = &request.root;
    let language = syntax::detect(&request.path);

    let old_data: SideData;
    let new_data: SideData;
    let left_title: String;
    let right_title: String;

    match &request.source {
        Source::File => {
            let full = request.full_path();
            let data = match crate::host::read_or_explain(&full) {
                Ok(Some(data)) => data,
                Ok(None) => {
                    if let Some(commit) = submodule::sides(request).and_then(|sides| sides.1) {
                        return submodule_alone(&commit, request, String::new());
                    }
                    return DiffDocument::message(l("File not found", "文件不存在"), request.path.clone());
                }
                Err(why) => return unread(&why),
            };
            if is_image(&request.path) {
                return DiffDocument::new(TextBuffer::default(), TextBuffer::default(), Vec::new(), &syntax::PLAIN)
                    .with_content(Content::Image { old: None, new: Some(data) })
                    .plain_file();
            }
            if text_codec::looks_binary(&data) {
                return DiffDocument::message(l("Binary file", "二进制文件"), byte_size_string(data.len() as u64));
            }
            if data.len() > MAX_TEXT_BYTES {
                return DiffDocument::message(
                    l("File too large to display", "文件过大，无法显示"),
                    byte_size_string(data.len() as u64),
                );
            }
            let (buffer, editing) = make_worktree_side(&data, language, &full, None);
            let mut doc = DiffDocument::new(TextBuffer::default(), buffer, Vec::new(), language).plain_file();
            doc.editing = Some(editing);
            return doc;
        }
        Source::Revision { hash } => {
            let short: String = hash.chars().take(7).collect();
            let data = match read_version(hash, &request.path, root) {
                Ok(Some(data)) => data,
                Ok(None) => {
                    if let Some(commit) = submodule::sides(request).and_then(|sides| sides.1) {
                        return submodule_alone(&commit, request, short);
                    }
                    return DiffDocument::message(
                        l("Not in this commit", "这次提交里没有这个文件"),
                        format!("{} @ {short}", request.path),
                    );
                }
                Err(why) => return unread(&why),
            };
            if is_image(&request.path) {
                return DiffDocument::new(TextBuffer::default(), TextBuffer::default(), Vec::new(), &syntax::PLAIN)
                    .with_content(Content::Image { old: None, new: Some(data) })
                    .plain_file();
            }
            if text_codec::looks_binary(&data) {
                return DiffDocument::message(l("Binary file", "二进制文件"), byte_size_string(data.len() as u64));
            }
            if data.len() > MAX_TEXT_BYTES {
                return DiffDocument::message(
                    l("File too large to display", "文件过大，无法显示"),
                    byte_size_string(data.len() as u64),
                );
            }
            let mut doc =
                DiffDocument::new(TextBuffer::default(), make_buffer(Some(&data), language), Vec::new(), language).plain_file();
            doc.right_title = short;
            return doc;
        }
        Source::Worktree { base } => {
            if three_panes {
                match three_way_text::load(request, language) {
                    Ok(Some(doc)) => return doc,
                    Ok(None) => {}
                    Err(why) => return unread(&why),
                }
            }
            let has_old = !matches!(request.kind, Some(ChangeKind::Added) | Some(ChangeKind::Untracked));
            let has_new = request.kind != Some(ChangeKind::Deleted);
            let old_path = request.old_path.as_deref().unwrap_or(&request.path);
            (old_data, new_data) = match read_sides(
                || if has_old { read_version(base, old_path, root) } else { Ok(None) },
                || if has_new { crate::host::read_or_explain(&request.full_path()) } else { Ok(None) },
            ) {
                Ok(sides) => sides,
                Err(why) => return unread(&why),
            };
            // A commit compared with is named by its short hash, as in a commit's own diff.
            left_title = if base == EMPTY_TREE {
                l("Empty", "空")
            } else if base == INDEX_REV {
                l("Staged", "暂存区")
            } else if base == ConflictBase::Base.rev() {
                l("Base (common ancestor)", "共同祖先")
            } else if base == ConflictBase::Incoming.rev() {
                l("Incoming", "传入的版本")
            } else if base.len() == 40 && base.bytes().all(|b| b.is_ascii_hexdigit()) {
                base[..7].to_string()
            } else {
                base.clone()
            };
            right_title = if request.kind == Some(ChangeKind::Conflicted) {
                l("Result (Working Tree)", "合并结果（工作区）")
            } else {
                l("Working Tree", "工作区")
            };
        }
        Source::Staged { base } => {
            let has_old = request.kind != Some(ChangeKind::Added) && base != EMPTY_TREE;
            let has_new = request.kind != Some(ChangeKind::Deleted);
            let old_path = request.old_path.as_deref().unwrap_or(&request.path);
            (old_data, new_data) = match read_sides(
                || if has_old { read_version(base, old_path, root) } else { Ok(None) },
                || if has_new { read_version(INDEX_REV, &request.path, root) } else { Ok(None) },
            ) {
                Ok(sides) => sides,
                Err(why) => return unread(&why),
            };
            left_title = if base == EMPTY_TREE { l("Empty", "空") } else { base.clone() };
            right_title = l("Staged", "暂存区");
        }
        Source::Commit { hash, parent } => {
            let has_old = request.kind != Some(ChangeKind::Added) && parent.is_some();
            let has_new = request.kind != Some(ChangeKind::Deleted);
            let old_path = request.old_path.as_deref().unwrap_or(&request.path);
            (old_data, new_data) = match read_sides(
                || match (has_old, parent) {
                    (true, Some(p)) => read_version(p, old_path, root),
                    _ => Ok(None),
                },
                || if has_new { read_version(hash, &request.path, root) } else { Ok(None) },
            ) {
                Ok(sides) => sides,
                Err(why) => return unread(&why),
            };
            left_title = parent.as_ref().map(|p| p.chars().take(7).collect()).unwrap_or_else(|| l("Empty", "空"));
            right_title = hash.chars().take(7).collect();
        }
        Source::Folders { left } => {
            let read = |folder: &Path, there: bool| if there { folder_comparison::read_or_link(folder, &request.path) } else { None };
            let (on_left, on_right) = (request.kind != Some(ChangeKind::Added), request.kind != Some(ChangeKind::Deleted));
            old_data = read(left, on_left);
            new_data = read(root, on_right);
            let names = folder_comparison::names(left, root);
            let missing = || l("Not in this folder", "这个文件夹里没有");
            left_title = if on_left { names.0 } else { missing() };
            right_title = if on_right { names.1 } else { missing() };
        }
        Source::Turn(turn) => return of_turn(turn, language, request.ignore_whitespace),
    }

    let finish = |mut doc: DiffDocument| {
        doc.left_title = left_title.clone();
        doc.right_title = right_title.clone();
        doc
    };

    let is_submodule = old_data.is_none() && new_data.is_none();
    let (old_data, new_data) = if is_submodule {
        // The slash is how git lists a folder it does not look into: a repository in it that is no submodule.
        if request.path.ends_with('/') {
            return finish(DiffDocument::message(
                l("A repository of its own", "独立的仓库"),
                l(
                    "This folder is a git repository. What changes in it is not part of this one.",
                    "这个文件夹本身是一个 git 仓库，里面的改动不算在当前仓库里。",
                ),
            ));
        }
        let Some(sides) = submodule::sides(request) else {
            return finish(DiffDocument::message(
                l("Nothing to show", "没有可显示的内容"),
                l("The file does not exist on either side.", "文件在两侧都不存在。"),
            ));
        };
        sides
    } else {
        (old_data, new_data)
    };
    let language = if is_submodule { &syntax::PLAIN } else { language };
    if is_image(&request.path) && !is_submodule {
        return finish(
            DiffDocument::new(TextBuffer::default(), TextBuffer::default(), Vec::new(), &syntax::PLAIN)
                .with_content(Content::Image { old: old_data, new: new_data }),
        );
    }
    let binary = |d: &Option<Vec<u8>>| d.as_deref().map(text_codec::looks_binary).unwrap_or(false);
    if binary(&old_data) || binary(&new_data) {
        let sizes: Vec<String> =
            [&old_data, &new_data].iter().filter_map(|d| d.as_ref().map(|d| byte_size_string(d.len() as u64))).collect();
        return finish(DiffDocument::message(l("Binary file changed", "二进制文件有变化"), sizes.join(" → ")));
    }
    let largest = old_data.as_ref().map_or(0, Vec::len).max(new_data.as_ref().map_or(0, Vec::len));
    if largest > MAX_TEXT_BYTES {
        return finish(DiffDocument::message(
            l("File too large to diff", "文件过大，无法比较"),
            byte_size_string(largest as u64),
        ));
    }

    // Decode and highlight both sides in parallel. The working tree side is read so that it can be edited.
    let is_file = matches!(request.source, Source::Worktree { .. }) && new_data.is_some() && !is_submodule;
    let worktree_path = is_file.then(|| request.full_path());
    let (left, (right, editing), raw_hunks) = std::thread::scope(|s| {
        let left = s.spawn(|| make_buffer(old_data.as_deref(), language));
        let hunks = s.spawn(|| compute_hunks(old_data.as_deref(), new_data.as_deref(), request.ignore_whitespace, &request.root));
        let right = match (&new_data, &worktree_path) {
            (Some(data), Some(path)) => {
                let (b, e) = make_worktree_side(data, language, path, old_data.clone());
                (b, Some(e))
            }
            _ => (make_buffer(new_data.as_deref(), language), None),
        };
        (left.join().unwrap_or_default(), right, hunks.join().unwrap_or(None))
    });

    let mut hunks = if old_data.is_none() {
        // A new file: every line is added. An empty one has nothing to show, though it has a line to type on.
        if new_data.as_ref().is_none_or(|d| d.is_empty()) {
            Vec::new()
        } else {
            vec![Hunk::lines(0, 0, 0, right.len())]
        }
    } else if new_data.is_none() {
        if left.is_empty() {
            Vec::new()
        } else {
            vec![Hunk::lines(0, left.len(), 0, 0)]
        }
    } else if let Some(computed) = raw_hunks {
        computed
    } else {
        let mut doc = DiffDocument::message(l("Could not compute diff", "无法计算差异"), request.path.clone());
        doc.is_unread = true;
        return finish(doc);
    };
    add_inline_highlights(&mut hunks, left.lines(), right.lines(), request.ignore_whitespace);

    let note = note(&hunks, old_data.as_deref(), new_data.as_deref(), request.ignore_whitespace);
    let mut doc = DiffDocument::new(left, right, hunks, language);
    doc.editing = editing;
    if is_submodule {
        mark_submodule(&mut doc, request);
    }
    doc.note = note;
    doc.left_file = SideFile::of(old_data.as_deref());
    doc.right_file = SideFile::of(new_data.as_deref());
    finish(doc)
}

/// What a turn of Codex's changed (#206): the lines its patches name, each with its number in the file.
fn of_turn(turn: &Turn, language: &'static LanguageSpec, ignore_whitespace: bool) -> DiffDocument {
    let made = if ignore_whitespace { turn.comparison.ignoring_whitespace() } else { turn.comparison.clone() };
    if made.is_empty() {
        let detail = if turn.is_new { l("The turn made an empty file.", "这一轮新建了一个空文件。") } else { String::new() };
        return DiffDocument::message(l("No lines changed", "没有改动任何行"), detail);
    }
    let buffer = |side: patched_file::Side| {
        let mut buffer = TextBuffer::numbered(side.lines, side.numbers);
        // Each stretch by itself: whether a comment or a string goes on from the lines left out is not known.
        let is_left_out = |line: &usize| buffer.number(*line).is_none();
        let (mut spans, mut start) = (Vec::with_capacity(buffer.len()), 0);
        for end in (0..buffer.len()).filter(is_left_out).chain([buffer.len()]) {
            let coloured = syntax::highlight(&buffer.lines[start..end], language);
            spans.extend(coloured);
            spans.resize(end, Vec::new());
            if end < buffer.len() {
                spans.push(vec![SyntaxSpan { start: 0, length: LEFT_OUT.len() as u32, kind: TokenKind::Comment }]);
            }
            start = end + 1;
        }
        buffer.spans = spans;
        buffer
    };
    let (left, right, mut hunks) = (buffer(made.left), buffer(made.right), made.hunks);
    add_inline_highlights(&mut hunks, left.lines(), right.lines(), ignore_whitespace);
    let is_unchanged = hunks.is_empty();
    let mut doc = DiffDocument::new(left, right, hunks, language);
    (doc.left_title, doc.right_title) = (l("Before this turn", "这一轮之前"), l("After this turn", "这一轮之后"));
    // How a file ends the records do not tell; as most have it.
    doc.left_file = SideFile { exists: !turn.is_new, final_newline: true, ..SideFile::default() };
    doc.right_file = SideFile { exists: !turn.is_gone, final_newline: true, ..SideFile::default() };
    if is_unchanged {
        doc.note = Some(if turn.comparison.hunks.is_empty() {
            l("Changed, and put back as it was", "改过，又改回了原样")
        } else {
            l("Only whitespace differs", "仅空白字符不同")
        });
    }
    doc
}

/// A submodule on its own, as a plain file shows: the commit it is at, or was at in the commit `title` names.
fn submodule_alone(commit: &[u8], request: &DiffRequest, title: String) -> DiffDocument {
    let buffer = make_buffer(Some(commit), &syntax::PLAIN);
    let mut doc = DiffDocument::new(TextBuffer::default(), buffer, Vec::new(), &syntax::PLAIN).plain_file();
    doc.right_title = title;
    mark_submodule(&mut doc, request);
    doc
}

/// Where a file could be typed in, a submodule says why it cannot.
fn mark_submodule(doc: &mut DiffDocument, request: &DiffRequest) {
    doc.is_submodule = true;
    if !matches!(request.source, Source::Worktree { .. } | Source::File) || doc.right.lines().is_empty() {
        return;
    }
    let reason = l("The commit a submodule is at · read-only", "子模块所在的提交 · 只读");
    doc.editing = Some(EditInfo { read_only_reason: Some(reason), ..EditInfo::default() });
}

/// Word-level highlights for the changed lines of each modified hunk (left alone above 200 lines a side).
pub fn add_inline_highlights(hunks: &mut [Hunk], left: &[String], right: &[String], ignore_whitespace: bool) {
    for h in hunks.iter_mut() {
        if h.kind() != HunkKind::Modified
            || h.left_count > 200
            || h.right_count > 200
            || h.left_end() > left.len()
            || h.right_end() > right.len()
        {
            continue;
        }
        if let Some((old, new)) = inline_diff(&left[h.left_start..h.left_end()], &right[h.right_start..h.right_end()], ignore_whitespace) {
            h.left_inline = old;
            h.right_inline = new;
        }
    }
}

/// Said over a diff with no differences in it, when both sides exist. The lines can be the same while the bytes are
/// not: line endings git converts (`core.autocrlf`, on by default in Git for Windows), or the same text in another
/// encoding.
pub fn note(hunks: &[Hunk], old: Option<&[u8]>, new: Option<&[u8]>, ignore_whitespace: bool) -> Option<String> {
    let (Some(old), Some(new)) = (old, new) else { return None };
    if !hunks.is_empty() {
        return None;
    }
    Some(if old == new {
        l("Contents are identical", "内容完全相同")
    } else if ignore_whitespace {
        l("Only whitespace differs", "仅空白字符不同")
    } else {
        only_bytes_differ()
    })
}

/// Of two files whose lines are the same and whose bytes are not.
pub fn only_bytes_differ() -> String {
    l("Only line endings or encoding differ", "仅换行符或编码不同")
}

/// Whether this process may write the file (permissions, read-only attribute).
pub fn is_writable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else { return false };
        unsafe { libc::access(c.as_ptr(), libc::W_OK) == 0 }
    }
    #[cfg(not(unix))]
    {
        std::fs::metadata(path).map(|m| !m.permissions().readonly()).unwrap_or(false)
    }
}

/// The working tree side of a document: decoded so that it can be written back where that is possible,
/// and highlighted keeping the lexer states that editing needs. Otherwise read as any other side, with the reason.
pub(crate) fn make_worktree_side(
    data: &[u8],
    language: &'static LanguageSpec,
    path: &Path,
    base: Option<Vec<u8>>,
) -> (TextBuffer, EditInfo) {
    let mut info = EditInfo::default();
    // On another computer (#13) asked there; the file is written there in place, as here.
    let remote = crate::ssh::is_remote(path);
    let there = if remote { crate::host::info(path) } else { None };
    let is_link = match &there {
        Some(i) => i.kind == crate::host::Kind::Link,
        None => !remote && std::fs::symlink_metadata(path).map(|m| m.file_type().is_symlink()).unwrap_or(false),
    };
    let writable = if remote { there.as_ref().is_some_and(|i| i.writable) } else { is_writable(path) };
    if remote && there.is_none() {
        info.read_only_reason = Some(l("Could not be checked over SSH · read-only", "无法通过 SSH 检查这个文件 · 只读"));
    } else if is_link {
        info.read_only_reason = Some(l("A symbolic link · read-only", "符号链接 · 只读"));
    } else if !writable {
        info.read_only_reason = Some(l("No permission to write it · read-only", "没有写入权限 · 只读"));
    } else if data.len() > text_editing::MAX_EDITABLE_BYTES {
        info.read_only_reason = Some(l("Larger than 4 MB · read-only", "文件超过 4 MB · 只读"));
    } else if let Some(text) = text_codec::decode_for_editing(data) {
        if text.lines.iter().any(|l| l.len() > text_editing::MAX_LINE_BYTES) {
            info.read_only_reason = Some(l("Has lines too long to edit · read-only", "有过长的行 · 只读"));
        } else {
            info.format = text.format;
            info.crlf = text.crlf;
            info.fingerprint = Some(text_codec::fingerprint(data));
            if remote {
                info.checksum = Some(text_codec::posix_checksum(data));
            }
            info.base = base;
            let (spans, states) = syntax::highlight_tracking(&text.lines, language);
            let mut buffer = TextBuffer::new(text.lines);
            buffer.spans = spans;
            buffer.states = Some(states);
            return (buffer, info);
        }
    } else {
        info.read_only_reason =
            Some(l("Its encoding cannot be written back exactly · read-only", "编码无法原样写回 · 只读"));
    }
    (make_buffer(Some(data), language), info)
}

pub(crate) fn make_buffer(data: Option<&[u8]>, language: &'static LanguageSpec) -> TextBuffer {
    let Some(data) = data else { return TextBuffer::default() };
    let mut buffer = TextBuffer::new(text_codec::split_lines(&text_codec::decode(data)));
    if data.len() <= 4 * 1024 * 1024 {
        buffer.spans = syntax::highlight(buffer.lines(), language);
    }
    buffer
}

/// Line-level hunks via `git diff --no-index` on the exact text being displayed, so the
/// hunks always agree with the text on screen regardless of filters, renames or repo state.
/// Lines are the same when their text is: how they end shows nowhere, and the repository's own rules, which may have
/// git turn CRLF into LF, do not reach the scratch files (with them unheeded, every line showed as changed).
/// `near` is the folder the texts come from: with no git on this computer, a repository inside WSL has its distro's
/// git compare them (#112). None when git could not compare them.
pub fn compute_hunks(old: Option<&[u8]>, new: Option<&[u8]>, ignore_whitespace: bool, near: &Path) -> Option<Vec<Hunk>> {
    compute_hunks_with(old, new, ignore_whitespace, near, &[])
}

/// The folder `git diff --no-index` runs in, on the scratch files in `scratch`: that one, with this computer's git.
/// Without it, for texts from a repository inside WSL (`near`), the same folder as that distro reaches it
/// (`/mnt/c/…`), so the distro's git compares them (#112). Measured on a Windows PC, that takes as long as copying
/// the files into the distro would: the 0.1 s wsl.exe takes to start, more than Git for Windows takes.
fn scratch_git_folder(scratch: &Path, near: Option<crate::wsl::Location>, local_git: bool) -> PathBuf {
    if local_git {
        return scratch.to_path_buf();
    }
    near.and_then(|at| at.reached_from_inside(&scratch.to_string_lossy())).unwrap_or_else(|| scratch.to_path_buf())
}

/// The scratch folder by its long name (TEMP may give `C:\Users\ADMINI~1\…`, which the distro need not know).
fn scratch_long_name() -> &'static Path {
    static LONG: LazyLock<PathBuf> = LazyLock::new(|| {
        let scratch = scratch_directory();
        let _ = std::fs::create_dir_all(scratch);
        let long = std::fs::canonicalize(scratch).ok();
        let drive = long.as_ref().and_then(|p| p.to_str()?.strip_prefix(r"\\?\").filter(|p| !p.starts_with(r"UNC\")).map(PathBuf::from));
        drive.unwrap_or_else(|| scratch.to_path_buf())
    });
    &LONG
}

/// `compute_hunks` with `env` added to git's environment (tests give it settings of their own).
fn compute_hunks_with(
    old: Option<&[u8]>,
    new: Option<&[u8]>,
    ignore_whitespace: bool,
    near: &Path,
    env: &[(&str, &str)],
) -> Option<Vec<Hunk>> {
    let (Some(old), Some(new)) = (old, new) else { return Some(Vec::new()) };
    if old == new {
        return Some(Vec::new());
    }
    // Git takes UTF-16 for binary (it is full of zero bytes). As UTF-8 the lines are the same lines.
    let converted;
    let (old, new) = if is_utf16(old) || is_utf16(new) {
        converted = (text_codec::decode(old).into_bytes(), text_codec::decode(new).into_bytes());
        if converted.0 == converted.1 {
            return Some(Vec::new());
        }
        (converted.0.as_slice(), converted.1.as_slice())
    } else {
        (old, new)
    };
    let (old, new) = (&*text_codec::with_plain_line_breaks(old), &*text_codec::with_plain_line_breaks(new));
    if old == new {
        return Some(Vec::new());
    }
    let scratch = scratch_directory();
    let id = unique_name();
    let a = format!("{id}.a");
    let b = format!("{id}.b");
    let (pa, pb) = (scratch.join(&a), scratch.join(&b));
    struct Cleanup(PathBuf, PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_file(&self.1);
        }
    }
    let _cleanup = Cleanup(pa.clone(), pb.clone());
    std::fs::create_dir_all(scratch).ok()?;
    std::fs::write(&pa, old).ok()?;
    std::fs::write(&pb, new).ok()?;
    // DiffCode shows these files as text. The user's own gitattributes still apply to them: without `--text` a rule
    // such as `*.a binary` (in common templates) has git call them binary, and a textconv driver would compare
    // something else than what is shown.
    // Patience goes by the lines both versions have once. Histogram takes a line for rare that is so in the old one
    // alone, and matched added code with old code it only looks like (#173); git's default matches brackets and blank
    // lines across paragraphs more often, and `minimal` takes seconds for some large files.
    let mut args: Vec<String> = [
        "diff",
        "--no-index",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--text",
        "-U0",
        "--diff-algorithm=patience",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    if ignore_whitespace {
        args.push("-w".into());
    }
    args.push(a);
    args.push(b);
    // Only a repository inside WSL looks for Git for Windows: the others run it as they always did.
    let wsl = crate::wsl::location(near);
    let local_git = wsl.is_none() || git::is_available();
    let folder = scratch_git_folder(if local_git { scratch } else { scratch_long_name() }, wsl, local_git);
    let mut command = git::cmd(&folder, args).ok(&[0, 1]);
    for (key, value) in env {
        command = command.env(key, *value);
    }
    let output = command.run().ok()?;
    let (hunks, binary) = parse_hunks(&output);
    // Files git did not compare line by line are not files without differences.
    (!binary).then_some(hunks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn buf(lines: &[&str]) -> TextBuffer {
        TextBuffer::new(lines.iter().map(|s| s.to_string()).collect())
    }

    // MARK: A turn of Codex's (#206)

    fn turn(patches: &[&str]) -> Turn {
        let mut file = patched_file::PatchedFile::default();
        for patch in patches {
            assert!(file.apply(patch), "{patch}");
        }
        Turn { id: "t".into(), prompt: "Do it".into(), date: 0, comparison: file.comparison(), is_new: false, is_gone: false, folder: None }
    }

    fn load_turn(turn: Turn, ignore_whitespace: bool) -> (DiffDocument, DiffRequest) {
        let request = DiffRequest {
            root: PathBuf::from("/nowhere"),
            path: "src/a.kt".into(),
            old_path: None,
            kind: Some(ChangeKind::Modified),
            source: Source::Turn(Arc::new(turn)),
            ignore_whitespace,
            index_version: None,
        };
        (load(&request), request)
    }

    #[test]
    fn a_turn_shows_the_lines_it_names_with_their_numbers() {
        let turn = turn(&["@@ -10,2 +10,3 @@\n fun a() {\n-    old(1)\n+    old(2)\n+    newer()\n@@ -120,1 +121,2 @@\n }\n+/* open\n"]);
        let (doc, request) = load_turn(turn, false);
        assert_eq!(doc.left.lines(), ["fun a() {", "    old(1)", "⋯", "}"]);
        assert_eq!((0..4).map(|line| doc.left.number(line)).collect::<Vec<_>>(), [Some(10), Some(11), None, Some(120)]);
        assert_eq!((0..7).map(|line| doc.right.number(line)).collect::<Vec<_>>(), [Some(10), Some(11), Some(12), None, Some(121), Some(122), None]);
        assert_eq!(doc.right.last_number(), 122, "the gutter has room for it");
        assert_eq!([1, 11, 60, 122, 999].map(|number| doc.right.line_numbered(number)), [0, 1, 2, 5, 5], "the one asked for, or the last before it");
        assert_eq!([0, 2, 9].map(|number| TextBuffer::new(vec![String::new(); 3]).line_numbered(number)), [0, 1, 2]);
        assert_eq!(doc.right.spans.len(), doc.right.len(), "a colour for each line, the ones that stand for others too");
        assert_eq!(doc.right.spans[3], [SyntaxSpan { start: 0, length: 3, kind: TokenKind::Comment }]);
        assert_eq!(doc.right.spans[0][0].kind, TokenKind::Keyword);
        assert!(doc.editing.is_none() && doc.note.is_none());
        assert_eq!(doc.hunks()[0].right_inline.len(), 2, "words that changed are marked");

        // Copied as git would write it, by the numbers of the file.
        let copied = |index| doc.change_text(index, &request, None).unwrap();
        assert_eq!(copied(0), "--- a/src/a.kt\n+++ b/src/a.kt\n@@ -11 +11,2 @@\n-    old(1)\n+    old(2)\n+    newer()\n");
        assert_eq!(copied(1), "--- a/src/a.kt\n+++ b/src/a.kt\n@@ -120,0 +122 @@\n+/* open\n");
    }

    /// A comment that begins in one part says nothing of the next, between which there are lines nobody knows.
    #[test]
    fn each_part_of_a_turn_is_coloured_by_itself() {
        let (doc, _) = load_turn(turn(&["@@ -1,1 +1,2 @@\n+/* open\n a\n@@ -50,1 +51,1 @@\n-val b = 1\n+val b = 2\n"]), false);
        assert_eq!(doc.right.lines().last().unwrap(), "val b = 2");
        assert_eq!(doc.right.spans.last().unwrap()[0].kind, TokenKind::Keyword);
        assert_eq!(doc.right.spans[1][0].kind, TokenKind::Comment);
    }

    #[test]
    fn what_there_is_to_say_of_a_turn_without_a_change() {
        let (same, _) = load_turn(turn(&["@@ -3 +3 @@\n-a\n+b\n", "@@ -3 +3 @@\n-b\n+a\n"]), false);
        assert_eq!(same.note, Some(l("Changed, and put back as it was", "改过，又改回了原样")));
        let (spaces, _) = load_turn(turn(&["@@ -3 +3 @@\n-a\n+ a\n"]), true);
        assert_eq!(spaces.note, Some(l("Only whitespace differs", "仅空白字符不同")));
        let (shown, _) = load_turn(turn(&["@@ -3 +3 @@\n-a\n+ a\n"]), false);
        assert_eq!((shown.note.clone(), shown.hunks().len()), (None, 1));
        let mut file = patched_file::PatchedFile::default();
        assert!(file.write(""));
        let (empty, _) = load_turn(Turn { comparison: file.comparison(), is_new: true, ..turn(&[]) }, false);
        assert!(matches!(empty.content, Content::Message { .. }), "nothing to compare");
    }

    #[test]
    fn a_plain_file_counts_its_lines() {
        let buffer = buf(&["a", "b"]);
        assert_eq!((buffer.number(0), buffer.number(1), buffer.last_number()), (Some(1), Some(2), 2));
        assert_eq!(TextBuffer::default().last_number(), 0);
    }

    #[test]
    fn parses_zero_context_hunks() {
        let out = b"diff --git a/x b/x\n@@ -3 +3 @@ x\n-a\n+b\n@@ -10,0 +11,2 @@\n+c\n+d\n@@ -20,2 +22,0 @@\n";
        let (hunks, binary) = parse_hunks(out);
        assert!(!binary);
        assert_eq!(hunks, vec![Hunk::lines(2, 1, 2, 1), Hunk::lines(10, 0, 10, 2), Hunk::lines(19, 2, 22, 0)]);
        assert!(parse_hunks(b"Binary files a and b differ\n").1);
    }

    #[test]
    fn layout_and_scroll_mapping() {
        let left = buf(&["a", "b", "c", "d"]);
        let right = buf(&["a", "x", "y", "z", "c", "d"]);
        let doc = DiffDocument::new(left, right, vec![Hunk::lines(1, 1, 1, 3)], &syntax::PLAIN);
        assert_eq!(doc.virtual_line_count(), 6);
        assert_eq!(doc.segments().len(), 3);
        assert_eq!(doc.pane_positions(2.5), (1.0 + 1.5 / 3.0, 2.5));
        assert_eq!(doc.virtual_position(2, Side::Left), 4.0);
        assert_eq!(doc.virtual_position(3, Side::Right), 3.0);
        let rows = doc.unified_rows();
        assert_eq!(rows.len(), 7);
        assert_eq!(rows[1].kind, RowKind::Removed);
        assert_eq!(doc.unified_row_of_line(4, Side::Right), 5);
        assert_eq!(doc.unified_row_of_hunk(0), 1);
    }

    #[test]
    fn lines_of_the_left_side_find_their_place_on_the_right() {
        // Ten old lines; two of them become three, and two more are inserted further down.
        let left = TextBuffer::new((0..10).map(|i| format!("L{i}")).collect());
        let right = TextBuffer::new((0..13).map(|i| format!("R{i}")).collect());
        let doc = DiffDocument::new(left, right, vec![Hunk::lines(2, 2, 2, 3), Hunk::lines(7, 0, 8, 2)], &syntax::PLAIN);
        let map = |lines: &[usize]| lines.iter().map(|&l| doc.right_line(l, Side::Left)).collect::<Vec<_>>();
        // Unchanged lines map one to one, before and after the changes; inside a change, the same offset.
        assert_eq!(map(&[0, 1, 4, 6, 7, 9]), vec![0, 1, 5, 7, 10, 12]);
        assert_eq!(map(&[2, 3]), vec![2, 3]);
        // The right side is already there; past the end is the last line.
        assert_eq!(doc.right_line(5, Side::Right), 5);
        assert_eq!(doc.right_line(99, Side::Right), 12);
        assert_eq!(doc.right_line(99, Side::Left), 12);

        // Removed lines go to the line after them.
        let removed = DiffDocument::new(buf(&["a", "b", "c", "d", "e"]), buf(&["a", "d", "e"]), vec![Hunk::lines(1, 2, 1, 0)], &syntax::PLAIN);
        assert_eq!((0..5).map(|l| removed.right_line(l, Side::Left)).collect::<Vec<_>>(), vec![0, 1, 1, 1, 2]);
        // A file that is all new has nothing on the left to come from.
        let added = DiffDocument::new(buf(&[]), buf(&["x", "y"]), vec![Hunk::lines(0, 0, 0, 2)], &syntax::PLAIN);
        assert_eq!(added.right_line(0, Side::Left), 0);
    }

    #[test]
    fn layout_clamps_hunks_past_the_end() {
        let doc = DiffDocument::new(buf(&["a"]), buf(&["a", "b"]), vec![Hunk::lines(1, 0, 1, 5)], &syntax::PLAIN);
        assert_eq!(doc.hunks(), &[Hunk::lines(1, 0, 1, 1)]);
    }

    #[test]
    fn a_space_put_in_within_a_line_is_highlighted() {
        // #86: a space before a bracket is the line's only change, and it shows; the next line's 123 does too.
        let old = ["    \"@/*\": [\"./src/*\"],", "    \"#/*\": [\"./types/*\"]"];
        let new = ["    \"@/*\": [\"./src/*\" ],", "    \"#/*\": [\"./types/*\"]123"];
        let (a, b) = inline_diff(&old, &new, false).unwrap();
        assert_eq!(a, vec![vec![], vec![]]);
        assert_eq!(b, vec![vec![21..22], vec![24..27]]);
        let (a, b) = inline_diff(&["let a = 1"], &["let a  = 1"], false).unwrap();
        assert_eq!((a, b), (vec![vec![5..6]], vec![vec![5..7]]));
        let (_, b) = inline_diff(&["let a = 1"], &["let a = 1  "], false).unwrap();
        assert_eq!(b, vec![vec![9..11]], "spaces added at the end");
        let (_, b) = inline_diff(&["foo(bar)"], &["        foo(bar)"], false).unwrap();
        assert_eq!(b, vec![Vec::<std::ops::Range<u32>>::new()], "indentation is not marked");
        let (_, b) = inline_diff(&["call(a)"], &["call(a )"], true).unwrap();
        assert_eq!(b, vec![Vec::<std::ops::Range<u32>>::new()], "nor anything while whitespace is ignored");
    }

    #[test]
    fn inline_ranges_are_bytes() {
        let old = ["let name = \"旧的\";"];
        let new = ["let title = \"新的\";"];
        let (a, b) = inline_diff(&old, &new, false).unwrap();
        let pick = |s: &str, r: &Range<u32>| s[r.start as usize..r.end as usize].to_string();
        assert_eq!(a[0].iter().map(|r| pick(old[0], r)).collect::<Vec<_>>(), vec!["name", "旧"]);
        assert_eq!(b[0].iter().map(|r| pick(new[0], r)).collect::<Vec<_>>(), vec!["title", "新"]);
    }

    #[test]
    fn whole_line_changes_have_no_inline_ranges() {
        let (a, _) = inline_diff(&["foo(1)", "same"], &["bar baz", "same"], false).unwrap_or_default();
        assert!(a.iter().all(|l| l.is_empty()));
    }

    /// Two lines replaced by thirteen others: `this`, `.`, `(`, `)` and `;` lined up across lines that have nothing to
    /// do with each other, and lit up words in three of them (#49). Only whole-line colouring belongs here.
    #[test]
    fn unrelated_lines_in_one_block_get_no_word_highlights() {
        let old = ["      this.getInitPatientCondition();", "      this.getInitForm();"];
        let new = [
            "      console.log(\"onLoad ====>\");",
            "      // 进入页面清空上次填写的病情数据，默认未确诊",
            "      uni.removeStorageSync(\"IGNqueryFormData\");",
            "      uni.removeStorageSync(\"IGNqueryOnlineFileList\");",
            "      uni.removeStorageSync(\"allergicHistory\");",
            "      uni.removeStorageSync(\"otherDiagnosisObj\");",
            "      this.param = {};",
            "      this.diagnosedFlag = 0;",
            "      this.allergyResultHas = false;",
            "      this.allergyResultNames = [];",
            "      this.pastResultHas = false;",
            "      this.pastResultPreset = [];",
            "      this.pastResultOther = \"\";",
        ];
        if let Some((a, b)) = inline_diff(&old, &new, false) {
            assert!(a.iter().chain(&b).all(|l| l.is_empty()), "{a:?} {b:?}");
        }
        assert!(inline_diff(&["this.getInitForm();"], &["this.param = {};"], false).is_none());
    }

    #[test]
    fn an_edited_line_among_new_ones_keeps_its_highlight() {
        let old = ["    this.getInitForm();"];
        let new = ["    console.log(\"onLoad\");", "    this.getInitForm(true);", "    uni.clear();"];
        let (a, b) = inline_diff(&old, &new, false).unwrap();
        assert_eq!(a, vec![Vec::<Range<u32>>::new()]);
        assert_eq!(b, vec![vec![], vec![21..25], vec![]]);
    }

    #[test]
    fn myers_finds_lcs() {
        let (a, b) = myers_matches(&[1, 2, 3, 4, 5], &[1, 3, 4, 6, 5], 100).unwrap();
        assert_eq!(a, vec![true, false, true, true, true]);
        assert_eq!(b, vec![true, true, true, false, true]);
        assert!(myers_matches(&[1, 2, 3], &[4, 5, 6], 2).is_none());
    }

    #[test]
    fn buffer_replace_keeps_colours_aligned() {
        let lines: Vec<String> = ["val a = 1", "val b = 2"].iter().map(|s| s.to_string()).collect();
        let (spans, states) = syntax::highlight_tracking(&lines, &syntax::KOTLIN);
        let mut b = TextBuffer::new(lines);
        b.spans = spans;
        b.states = Some(states);
        let r = b.replace(TextPosition::new(0, 9), TextPosition::new(0, 9), "\n/* c");
        assert_eq!(b.len(), 3);
        assert_eq!(b.spans.len(), 3);
        assert_eq!(b.states.as_ref().unwrap().len(), 4);
        let range = b.rehighlight(&syntax::KOTLIN, r.raw.start, r.raw.inserted);
        assert_eq!(range, 0..3);
        assert_eq!(b.spans_at(2)[0].kind, syntax::TokenKind::Comment);
    }

    /// Without Git for Windows, texts from a repository inside WSL are compared by its distro's git, in the scratch
    /// folder as the distro reaches it (#112); with it, or for other folders, git runs in the scratch folder as before.
    #[test]
    fn without_git_here_a_wsl_repositorys_distro_compares_its_texts() {
        let scratch = Path::new(r"C:\Users\me\AppData\Local\Temp\diffcode-7");
        let wsl = || crate::wsl::parse(r"\\wsl.localhost\Ubuntu\home\me\app");
        let folder = scratch_git_folder(scratch, wsl(), false);
        assert_eq!(folder, PathBuf::from(r"\\wsl.localhost\Ubuntu\mnt\c\Users\me\AppData\Local\Temp\diffcode-7"));
        assert_eq!(scratch_git_folder(scratch, wsl(), true), scratch);
        assert_eq!(scratch_git_folder(scratch, None, false), scratch);
        // A scratch folder the distro cannot reach stays where it is (git then fails, as it would have).
        assert_eq!(scratch_git_folder(Path::new(r"\\server\temp"), wsl(), false), Path::new(r"\\server\temp"));
    }

    #[test]
    fn computes_hunks_with_git() {
        if !git::is_available() {
            return;
        }
        let hunks = compute_hunks(Some(b"a\nb\nc\n"), Some(b"a\nB\nc\nd\n"), false, Path::new(".")).unwrap();
        assert_eq!(hunks, vec![Hunk::lines(1, 1, 1, 1), Hunk::lines(3, 0, 3, 1)]);
    }

    /// Issue #4: the user's own gitattributes apply to the scratch files git compares. One that called them binary
    /// left no hunks, shown as "Contents are identical".
    #[test]
    fn the_users_gitattributes_do_not_hide_changes() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let settings = |name: &str, attributes: &str, config: &str| {
            let attributes_file = dir.path().join(format!("{name}.attributes"));
            let config_file = dir.path().join(format!("{name}.config"));
            std::fs::write(&attributes_file, attributes).unwrap();
            // Forward slashes: a backslash starts an escape in git's settings files.
            let path = attributes_file.to_string_lossy().replace('\\', "/");
            std::fs::write(&config_file, format!("[core]\n\tattributesFile = {path}\n{config}")).unwrap();
            config_file.to_string_lossy().into_owned()
        };
        let (old, new) = (&b"fdsf\n"[..], &b"fdsf1111\ndfxxs\n"[..]);
        let expected = Some(vec![Hunk::lines(0, 1, 0, 2)]);

        let binary = settings("binary", "*.a binary\n", "");
        assert_eq!(compute_hunks_with(Some(old), Some(new), false, Path::new("."), &[("GIT_CONFIG_GLOBAL", &binary)]), expected);

        // A textconv driver that turns everything into nothing would make any two files the same.
        let textconv = settings("textconv", "* diff=nothing\n", "[diff \"nothing\"]\n\ttextconv = true\n");
        assert_eq!(compute_hunks_with(Some(old), Some(new), false, Path::new("."), &[("GIT_CONFIG_GLOBAL", &textconv)]), expected);
    }

    /// Added code often repeats lines that the old version has once, as a check for an error. The old code after it was
    /// taken for changed into the new one, and shown again below as added (#173). The same cases as in the Mac app's
    /// `LineMatchingTests`.
    #[test]
    fn added_code_is_not_taken_for_the_code_after_it() {
        if !git::is_available() {
            return;
        }
        let old_loop = "int show(int argc)
{
	if (argc == 3)
	{
		for (i = 1; i <= COUNT; ++i)
		{
			ret = part_get(i, FALSE);
			if (ret != 0)
				return ret;
			if (part.type != 0)
				print(i, part.start);
		}
		return 0;
	}
}
";
        let checked = "int show(int argc)
{
	check = argc == 4;
	if (check || argc == 3)
	{
		if (check)
		{
			ret = part_check();
			if (ret != 0)
				return ret;
			print(\"checked\");
		}
		for (i = 1; i <= COUNT; ++i)
		{
			ret = part_get(i, check);
			if (ret != 0)
				return ret;
			if (part.type == 0)
				continue;
			print(i, part.start);
		}
		return 0;
	}
}
";
        let address = "url := address(host)
if ref != \"\" {
	url += \"?ref=\" + ref
}
return url
";
        let parsed = "url, err := address(host)
if err != nil {
	return nil, err
}
if ref != \"\" {
	url.Set(\"ref\", ref)
}
return url, nil
";
        for ignore_whitespace in [false, true] {
            let changes = |old: &str, new: &str| compute_hunks(Some(old.as_bytes()), Some(new.as_bytes()), ignore_whitespace, Path::new("."));
            // The added block is one change, before the loop. Without its indentation, the last line of the loop is the same.
            let end = if ignore_whitespace { Hunk::lines(9, 1, 17, 2) } else { Hunk::lines(9, 2, 17, 3) };
            let expected = vec![Hunk::lines(2, 1, 2, 2), Hunk::lines(4, 0, 5, 7), Hunk::lines(6, 1, 14, 1), end];
            assert_eq!(changes(old_loop, checked), Some(expected), "{ignore_whitespace}");
            let expected = vec![Hunk::lines(0, 1, 0, 4), Hunk::lines(2, 1, 5, 1), Hunk::lines(4, 1, 7, 1)];
            assert_eq!(changes(address, parsed), Some(expected), "{ignore_whitespace}");
        }
    }

    /// How lines end is not compared, whatever git is set to: a repository's own rules (`.gitattributes`, a
    /// `core.autocrlf` of its own) do not reach the scratch files, and then every line of a file with CRLF in the working
    /// tree and LF in git showed as changed. The same cases as in the Mac app's `LineEndingTests`.
    #[test]
    fn how_lines_end_is_no_change_of_them() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let utf16 = |text: &str| [0xFF, 0xFE].into_iter().chain(text.encode_utf16().flat_map(u16::to_le_bytes)).collect::<Vec<u8>>();
        let wide = utf16("one\r\nTWO\r\nthree\r\n");
        let second = vec![Hunk::lines(1, 1, 1, 1)];
        let cases: [(&[u8], &[u8], Vec<Hunk>); 8] = [
            (b"one\ntwo\nthree\n", b"one\r\nTWO\r\nthree\r\n", second.clone()),
            (b"one\r\ntwo\r\nthree\r\n", b"one\nTWO\nthree\n", second.clone()),
            (b"one\ntwo\nthree\n", &wide, second.clone()),
            (b"one\ntwo\nthree\n", b"one\r\nTWO\nthree\n", second.clone()),
            (b"one\ntwo\n", b"one\r\ntwo\r\n", vec![]),
            (b"one\ntwo", b"one\r\ntwo", vec![]),
            // A last line that got its line break is a change, and so is a return within a line.
            (b"one\ntwo", b"one\r\ntwo\r\n", second.clone()),
            (b"one\ntwo\n", b"one\r\nt\rwo\r\n", second),
        ];
        for setting in ["false", "true", "input"] {
            let config = dir.path().join(setting);
            std::fs::write(&config, format!("[core]\n\tautocrlf = {setting}\n")).unwrap();
            let env = [("GIT_CONFIG_GLOBAL", config.to_str().unwrap()), ("GIT_CONFIG_NOSYSTEM", "1")];
            for (old, new, expected) in &cases {
                let found = compute_hunks_with(Some(old), Some(new), false, Path::new("."), &env);
                assert_eq!(found.as_ref(), Some(expected), "autocrlf={setting} {:?} {:?}", String::from_utf8_lossy(old), String::from_utf8_lossy(new));
            }
        }
    }

    /// Where the endings are a change of their own, the titles name them.
    #[test]
    fn titles_name_line_endings_that_changed() {
        if !git::is_available() {
            return;
        }
        let doc = |old: &[u8], new: &[u8], is_worktree: bool| {
            let side = |d: &[u8]| TextBuffer::new(text_codec::split_lines(&text_codec::decode(d)));
            let hunks = compute_hunks(Some(old), Some(new), false, Path::new(".")).unwrap();
            let mut doc = DiffDocument::new(side(old), side(new), hunks, &syntax::PLAIN);
            (doc.left_title, doc.right_title) = ("HEAD".into(), "now".into());
            (doc.left_file, doc.right_file) = (SideFile::of(Some(old)), SideFile::of(Some(new)));
            doc.editing = is_worktree.then(EditInfo::default);
            doc
        };
        let (lf, crlf) = (&b"one\ntwo\nthree\n"[..], &b"one\r\nTWO\r\nthree\r\n"[..]);
        let plain = ("HEAD".to_string(), "now".to_string());
        let named = ("HEAD · LF".to_string(), "now · CRLF".to_string());
        // Two versions git keeps: they differ as they are.
        assert_eq!(doc(lf, crlf, false).titles(|| unreachable!()), named);
        assert_eq!(doc(lf, b"one\nTWO\nthree\n", false).titles(|| unreachable!()), plain);
        // The working tree: git counts one line when it turns CRLF into LF itself, and all of them when it does not.
        assert_eq!(doc(lf, crlf, true).titles(|| Some((1, 1))), plain);
        assert_eq!(doc(lf, crlf, true).titles(|| None), plain);
        assert_eq!(doc(lf, crlf, true).titles(|| Some((3, 3))), named);
        // More than differ here, but not all: a count from before the last change was taken back.
        assert_eq!(doc(lf, crlf, true).titles(|| Some((2, 2))), plain);
        // Written anew: only its blank line is the same, and CRLF is git's doing.
        assert_eq!(doc(b"one\n\ntwo\nthree\n", b"1\r\n\r\n2\r\n3\r\n", true).titles(|| Some((4, 4))), plain);
        // A line typed since git counted.
        assert_eq!(doc(lf, b"one\r\nTWO\r\nthree\r\nfour\r\n", true).titles(|| Some((3, 3))), named);
        // A last line without a line break is the same to git.
        let (lf_open, crlf_open) = (&b"one\ntwo\nthree"[..], &b"one\r\nTWO\r\nthree"[..]);
        assert_eq!(doc(lf_open, crlf_open, true).titles(|| Some((2, 2))), named);
        assert_eq!(doc(lf_open, crlf_open, true).titles(|| Some((1, 1))), plain);
        // Only some lines end otherwise.
        let mixed = &b"one\r\ntwo\nthree\n"[..];
        assert_eq!(doc(lf, mixed, true).titles(|| Some((1, 1))), (named.0, format!("now · {}", LineBreak::Mixed.name())));
        assert_eq!(doc(lf, mixed, true).titles(|| Some((0, 0))), plain);
    }

    #[test]
    fn different_bytes_are_not_called_identical() {
        let identical = note(&[], Some(b"a\n"), Some(b"a\n"), false);
        let line_endings = note(&[], Some(b"a\n"), Some(b"a\r\n"), false);
        assert!(identical.is_some() && line_endings.is_some());
        assert_ne!(line_endings, identical);
        assert_eq!(note(&[Hunk::lines(0, 1, 0, 1)], Some(b"a\n"), Some(b"b\n"), false), None);
    }

    #[test]
    fn loads_a_worktree_diff() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let run = |args: &[&str]| git::cmd(root, args.iter().copied()).run().unwrap();
        run(&["init", "-q"]);
        run(&["config", "user.email", "t@example.com"]);
        run(&["config", "user.name", "t"]);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/Main.kt"), "fun main() {\n    println(1)\n}\n").unwrap();
        run(&["add", "."]);
        run(&["commit", "-q", "-m", "init"]);
        std::fs::write(root.join("src/Main.kt"), "fun main() {\n    println(2)\n}\n").unwrap();
        let doc = load(&DiffRequest {
            root: root.to_path_buf(),
            path: "src/Main.kt".into(),
            old_path: None,
            kind: Some(ChangeKind::Modified),
            source: Source::Worktree { base: "HEAD".into() },
            ignore_whitespace: false,
            index_version: None,
        });
        assert!(matches!(doc.content, Content::Text), "{:?}", doc.content);
        assert_eq!(doc.hunks().len(), 1);
        assert_eq!(doc.hunks()[0].left_start, 1);
        assert_eq!(doc.language.name, "Kotlin");
        let editing = doc.editing.as_ref().unwrap();
        assert!(editing.read_only_reason.is_none());
        assert!(editing.base.is_some());
        assert_eq!(doc.hunks()[0].right_inline[0], vec![12..13]);
    }
}
