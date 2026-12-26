//! Drives the diff/file viewer: loading documents, change navigation, in-file find, editing the file on screen
//! (writing it back, keeping its diff current, never losing typing to a file that changed underneath), conflicts,
//! and Annotate.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::jobs::Jobs;
use crate::canvas::{CanvasAction, CodeCanvas, InitialPosition, Mode, SearchMatch};
use crate::core::annotations::{AnnotationEntry, LineAnnotations};
use crate::core::diff::{self, Content, DiffDocument, DiffRequest, Hunk, Side, Source};
use crate::core::editor_session::{EditorSession, History, Selection, Unsaved};
use crate::core::git::ChangeKind;
use crate::core::history;
use crate::core::host::{Expectation, WriteOutcome};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::remote::{ConflictBlock, ConflictChoice, ConflictSide};
use crate::core::script::Place;
use crate::core::text_codec;
use crate::core::text_editing;
use crate::core::three_way_text::{self, Stop, ThreeWayText};
use crate::core::working_tree;
use crate::geom::Point;
use crate::markdown::view::{MarkdownView, PagePlace};
use crate::markdown::{is_markdown, link_as_written, link_target, LinkTarget, MarkdownMode};
use crate::text_field::TextField;

/// Idle time after the last keystroke before the text is written.
const SAVE_DELAY: Duration = Duration::from_millis(1000);
/// Idle time before the diff is worked out again (by git, on the exact bytes that would be written).
const DIFF_DELAY: Duration = Duration::from_millis(150);
const BLAME_DELAY: Duration = Duration::from_millis(350);
const HISTORY_LIMIT: usize = 8;
const CHANGED_BY_ANOTHER: (&str, &str) =
    ("Changed by another program · its version is loaded; Ctrl+Z brings yours back", "文件被其他程序改了，已载入新版本；Ctrl+Z 找回你的修改");

/// A heading of the Markdown file on screen, as the outline lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutlineEntry {
    pub line: usize,
    pub level: usize,
    pub title: String,
    pub anchor: String,
}

/// What the viewer asks of the app.
#[derive(Clone, Debug)]
pub enum ViewerEvent {
    Toast(String),
    /// Escape with nothing to drop: back to the list the file was picked from.
    Exit,
    /// Past the last change (or before the first): the next or previous file.
    StepFile(i32),
    /// The document on screen was replaced, cleared or edited (its changes are new), or its request changed.
    DocumentChanged,
    /// A file of this repository was written here.
    FileWritten(PathBuf),
    RevertHunk(usize),
    ToggleCommitHunk(usize),
    /// ▶ beside the first line of a script of this repository: the file, and that line as it reads now (#121).
    RunFile { root: PathBuf, path: String, first_line: String },
    OpenAnnotation(AnnotationEntry),
    ContextMenu { at: Point, hunk: Option<usize> },
    /// A right-click on the Annotate column (#119), at a line of the right side (None below the last line).
    AnnotationMenu { at: Point, line: Option<usize> },
    /// The rendered Markdown was right-clicked: where, and the link under the pointer, as written.
    MarkdownMenu { at: Point, link: Option<String> },
    FocusCanvas,
    /// A link of the Markdown on screen (#42): a web or mail address, for the system to open.
    OpenAddress(String),
    /// A link of the Markdown on screen to a file of its repository, by its path from the root.
    OpenRepositoryFile(String),
    /// The same in a file's own window, to any file of this computer.
    OpenLinkedFile(PathBuf),
    /// The text on screen was typed in (#120).
    Edited,
    /// Another file replaced this one, which was scrolled to the place (#120).
    Left(DiffRequest, ViewerPlace),
}

/// Where a file was scrolled to when it was left (#120).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewerPlace {
    /// The code view's, unless only the rendered view showed.
    pub origin: Option<Point>,
    /// The rendered view's, or where it would be: Markdown may show the other way when its tab comes back.
    pub page: Option<PagePlace>,
}

struct UnsavedText {
    key: String,
    name: String,
    unsaved: Unsaved,
    /// The file was left with them (and told so), rather than read again.
    announced: bool,
}

pub struct Viewer {
    pub canvas: CodeCanvas,
    pub jobs: Jobs<Viewer>,
    pub events: Vec<ViewerEvent>,
    pub request: Option<DiffRequest>,
    pub is_loading: bool,
    pub load_milliseconds: f64,
    pub conflict_count: usize,
    pub blame_milliseconds: f64,
    /// The code layout the settings ask for (side by side, or unified).
    pub unified: bool,
    /// A file in conflict is to show in three panes (#178), as the settings have it.
    pub three_pane_merge: bool,
    /// How wide the text has it; 0 until it is on screen.
    pub text_width: f32,
    /// How the Markdown file on screen is shown (#42); None for any other file.
    pub markdown_mode: Option<MarkdownMode>,
    /// The views the settings keep for Markdown: of a file, and of a comparison of one.
    pub markdown_views: (MarkdownMode, MarkdownMode),
    /// The Markdown on screen as it reads. It is made when a file is first shown that way and let go when the
    /// viewer shows its text alone or another file, so that files of other kinds pay nothing for it.
    pub markdown: Option<Box<MarkdownView>>,
    /// The file `markdown` was made for.
    markdown_file: Option<(PathBuf, String)>,
    /// Where the code view's top was when the rendered view beside it last followed it (or led it).
    markdown_top: Option<(usize, f32)>,
    /// The code view was sent somewhere for the rendered view's sake and has yet to get there: where it ends up
    /// (the end of the text may stop it short) is not something for the rendered view to follow.
    markdown_led: bool,
    /// Where the rendered view goes once it is made, when it is all that shows.
    page_place: Option<PagePlace>,

    pub find_visible: bool,
    pub find_field: TextField,
    pub find_count: usize,
    pub find_index: usize,
    /// Set when the find field should take the keyboard.
    pub find_focus_request: bool,

    load_generation: u64,
    pending_line: Option<usize>,
    /// Where the next document goes back to, rather than its first change: a tab coming back (#120).
    pending_place: Option<ViewerPlace>,
    pub land_on_last_hunk: bool,
    detached_from_focus: bool,
    pub(super) armed: Option<(i32, Instant)>,
    signature: Option<String>,
    base_stamp: Option<String>,
    /// The base the document on screen was loaded against.
    loaded_stamp: Option<String>,
    /// What the document on screen was loaded for: `request` is the next file's from the moment that is asked for.
    document_request: Option<DiffRequest>,
    is_merging: bool,

    // Editing.
    /// The text on screen has changes that are not in the file yet.
    pub is_dirty: bool,
    /// Why the working tree file on screen cannot be edited, when it cannot.
    pub read_only_reason: Option<String>,
    /// Moves on whenever the diff of the text being edited is recomputed.
    pub diff_revision: u64,
    save_at: Option<Instant>,
    /// When a file that could not be read is asked for again, and how often that was in vain (#172).
    unread_at: Option<Instant>,
    unread_tries: u32,
    pub(super) diff_at: Option<Instant>,
    pub(super) diff_generation: u64,
    /// Undo histories of files edited earlier, most recent last, so Ctrl+Z still works after coming back to one.
    histories: Vec<(String, History)>,
    /// Typing that could not be written when its file was left, kept until the file is opened again.
    unsaved_texts: Vec<UnsavedText>,
    /// The file changed on disk under typing in three panes (#178): it is read again, and the typing comes back over it as a
    /// step Ctrl+Z takes back, rather than being written first.
    keeps_typing: bool,
    /// Three panes, or two, were just asked for with the switch over this file, which is being read for it.
    panes_asked_for: Option<(String, bool)>,
    /// Writes to files on other computers (#13) sent and not yet all answered, by editing session.
    remote_writes: HashMap<u64, RemoteWrites>,
    /// Files whose writes there were answered no, since quitting started waiting for the answers.
    pub remote_writes_refused: Vec<String>,

    // Annotate.
    /// Every file opened shows who last changed each line, until it is turned off.
    pub annotating: bool,
    pub is_blaming: bool,
    blame_at: Option<Instant>,
    blame_generation: u64,
    /// Width of the last column shown, kept for the next file so its text does not move when its blame arrives.
    annotation_columns: Option<usize>,
    /// Two texts of the user's own are compared, and no file (#135).
    pub(super) texts: Option<super::text_comparison::Texts>,
    /// The file on screen has a window of its own, with no project (`file_window`): what git knows of it is not shown,
    /// and none of its scripts run.
    pub loose: bool,
}

impl Default for Viewer {
    fn default() -> Self {
        Viewer {
            canvas: CodeCanvas::new(),
            jobs: Jobs::default(),
            events: Vec::new(),
            request: None,
            is_loading: false,
            load_milliseconds: 0.0,
            conflict_count: 0,
            blame_milliseconds: 0.0,
            unified: false,
            three_pane_merge: true,
            text_width: 0.0,
            markdown_mode: None,
            markdown_views: (MarkdownMode::Rendered, MarkdownMode::Source),
            markdown: None,
            markdown_file: None,
            markdown_top: None,
            markdown_led: false,
            page_place: None,
            find_visible: false,
            find_field: TextField::new(),
            find_count: 0,
            find_index: 0,
            find_focus_request: false,
            load_generation: 0,
            pending_line: None,
            pending_place: None,
            land_on_last_hunk: false,
            detached_from_focus: false,
            armed: None,
            signature: None,
            base_stamp: None,
            loaded_stamp: None,
            document_request: None,
            is_merging: false,
            is_dirty: false,
            read_only_reason: None,
            diff_revision: 0,
            save_at: None,
            unread_at: None,
            unread_tries: 0,
            diff_at: None,
            diff_generation: 0,
            histories: Vec::new(),
            unsaved_texts: Vec::new(),
            keeps_typing: false,
            panes_asked_for: None,
            remote_writes: HashMap::new(),
            remote_writes_refused: Vec::new(),
            annotating: false,
            texts: None,
            loose: false,
            is_blaming: false,
            blame_at: None,
            blame_generation: 0,
            annotation_columns: None,
        }
    }
}

fn history_key(root: &Path, path: &str) -> String {
    format!("{}\u{0}{path}", root.display())
}

/// The key of the steps taken in a file while it showed in three panes (#178), which are none of its text in two.
fn steps_key(key: &str, three_way: bool) -> String {
    format!("{key}{}", if three_way { "\u{0}3" } else { "" })
}

/// One editing session's writes to a file on another computer (#13).
struct RemoteWrites {
    name: String,
    /// The number of the last write sent: its answer is the one that tells.
    latest: u64,
    on_their_way: usize,
    /// What the file is known to hold (as read, or as written and answered).
    confirmed: Option<[u8; 32]>,
}

fn toast(events: &mut Vec<ViewerEvent>, text: String) {
    events.push(ViewerEvent::Toast(text));
}

impl Viewer {
    pub fn document(&self) -> Option<&DiffDocument> {
        self.canvas.document()
    }

    fn mode(&self) -> Mode {
        if self.unified {
            Mode::Unified
        } else {
            Mode::SideBySide
        }
    }

    pub fn is_text_document(&self) -> bool {
        self.canvas.is_text()
    }

    /// How many differences the document on screen has to go through.
    pub fn hunk_count(&self) -> usize {
        self.document().map_or(0, |d| d.three_way.as_ref().map_or(d.hunks().len(), |three| three.bands().len()))
    }

    /// A file in conflict on screen in three panes (#178).
    pub fn three_way(&self) -> Option<&ThreeWayText> {
        self.document()?.three_way.as_deref()
    }

    pub fn focused_hunk(&self) -> Option<usize> {
        self.canvas.focused_hunk
    }

    pub fn editor(&self) -> Option<&EditorSession> {
        self.canvas.editor.as_ref()
    }

    pub fn can_edit(&self) -> bool {
        self.canvas.editor.is_some()
    }

    /// Change `index` of the diff on screen as `git diff -U0` writes it (#115), typing not yet written included:
    /// "Copy This Change". Any comparison: a local change, a staged one, a commit's, one with another branch.
    pub fn change_text(&self, index: usize) -> Option<String> {
        let (Some(request), Some(doc)) = (&self.request, self.document()) else { return None };
        if self.is_loading || doc.three_way.is_some() {
            return None;
        }
        // The editor is the document's own (a new document drops it); its last line break is the one typed.
        doc.change_text(index, request, self.editor().map(|e| e.format().final_newline))
    }

    /// True when single changes of the document can be put back: a local change with both sides present.
    /// Not a file in conflict: its conflicts have buttons of their own, which take a whole conflict at a time.
    pub fn can_revert_hunks(&self) -> bool {
        let (Some(request), Some(doc)) = (&self.request, self.document()) else { return false };
        if self.is_loading || !request.is_against_head() || !matches!(doc.content, Content::Text) || doc.is_plain_file || doc.hunks().is_empty() {
            return false;
        }
        if doc.is_submodule || self.shows_conflicts() {
            return false;
        }
        matches!(request.kind, Some(ChangeKind::Modified) | Some(ChangeKind::Renamed))
    }

    /// The file on the right side when ▶ may run it (#121), and where it would run: as the working tree has it, in a
    /// repository scripts run in. Not a deleted file, one as a commit or the index has it, or one open on its own.
    fn runnable(&self) -> Option<(String, Place)> {
        let request = self.request.as_ref().filter(|r| r.kind != Some(ChangeKind::Deleted) && !self.loose && self.three_way().is_none())?;
        let is_there = matches!(request.source, Source::Worktree { .. } | Source::File);
        (is_there && super::project_scripts::can_run(&request.root)).then(|| (request.path.clone(), Place::of(&request.root)))
    }

    /// Runs what finished in the background, and what is due. Returns when it next wants to run.
    pub fn tick(&mut self) -> Option<Instant> {
        Jobs::run(self, |v| &mut v.jobs);
        let now = Instant::now();
        if self.save_at.is_some_and(|t| t <= now) {
            self.save_at = None;
            if self.canvas.has_composition() {
                self.schedule_save();
            } else {
                self.save_edits();
            }
        }
        if self.diff_at.is_some_and(|t| t <= now) {
            self.diff_at = None;
            self.rediff();
        }
        if self.blame_at.is_some_and(|t| t <= now) {
            self.blame_at = None;
            self.load_annotations(false);
        }
        if self.unread_at.is_some_and(|t| t <= now) {
            self.unread_at = None;
            self.reload_if_stale(self.base_stamp.clone());
        }
        [self.save_at, self.diff_at, self.blame_at, self.unread_at].into_iter().flatten().min()
    }

    // MARK: Loading

    /// The line gone to once the file is read.
    #[cfg(test)]
    pub fn waiting_line(&self) -> Option<usize> {
        self.pending_line
    }

    /// Shows `request`. A request that is already on screen is left alone unless a line is given.
    pub fn open(&mut self, request: DiffRequest, line: Option<usize>, preserve_scroll: bool) {
        self.open_at(request, line, preserve_scroll, None);
    }

    /// `open`, scrolled back to `place`: where a tab's file was when it was left (#120).
    pub fn open_at(&mut self, request: DiffRequest, line: Option<usize>, preserve_scroll: bool, place: Option<ViewerPlace>) {
        if Some(&request) == self.request.as_ref() {
            // It could not be read (#172): asked for again, it is read again.
            if self.is_unread() {
                self.load(request, line, preserve_scroll);
                return;
            }
            if let Some(line) = line {
                if self.document().is_some() && !self.is_loading {
                    self.reveal(line);
                } else {
                    self.pending_line = Some(line);
                }
            }
            return;
        }
        self.loose = false;
        // Resolved, or in conflict again: three panes give way to two, or two to three (#178).
        let is_conflicted = |r: &DiffRequest| r.kind == Some(ChangeKind::Conflicted);
        let changes_panes = self.request.as_ref().is_some_and(is_conflicted) != is_conflicted(&request)
            && (self.three_way().is_some() || self.shows_three_panes(&request));
        let editing = !changes_panes && self.canvas.editor.as_ref().is_some_and(|e| e.has_edits());
        if let Some(current) = self.request.clone() {
            if editing && !self.is_loading && current.root == request.root && current.path == request.path {
                // The file being edited, asked for again because the typing changed its status: it left the list, or
                // came back. The text on screen is still right, and reloading it would only make it jump.
                if let (Source::Worktree { base: a }, Source::Worktree { base: b }) = (&current.source, &request.source) {
                    if a == b && current.old_path == request.old_path && current.ignore_whitespace == request.ignore_whitespace {
                        self.request = Some(request.clone());
                        self.document_request = Some(request.clone());
                        self.canvas.shows_revert_buttons = self.can_revert_hunks();
                        let runnable = self.runnable();
                        self.canvas.set_runnable(runnable);
                        self.events.push(ViewerEvent::DocumentChanged);
                    }
                }
                if current.source == Source::File || request.source == Source::File || self.request.as_ref() == Some(&request) {
                    if let Some(line) = line {
                        self.reveal(line);
                    }
                    let base = self.base_stamp.clone();
                    self.reload_if_stale(base);
                    return;
                }
            }
        }
        self.load_at(request, line, preserve_scroll, place.filter(|_| line.is_none() && !preserve_scroll));
    }

    /// Shows a file on its own: as a plain file, editable, with nothing of git's.
    pub fn open_loose(&mut self, request: DiffRequest) {
        self.set_base_stamp(None);
        self.open(request, None, false);
        self.loose = true;
    }

    pub fn reload(&mut self) {
        if let Some(request) = self.request.clone() {
            self.load(request, None, true);
        }
    }

    /// What was asked for could not be read (#172), and says so in the place of the file.
    fn is_unread(&self) -> bool {
        !self.is_loading && self.document().is_some_and(|d| d.is_unread)
    }

    pub fn base_stamp(&self) -> Option<&str> {
        self.base_stamp.as_deref()
    }

    pub fn set_base_stamp(&mut self, stamp: Option<String>) {
        self.base_stamp = stamp;
    }

    /// Whether a merge, rebase, cherry-pick or revert is going on in the project on screen.
    pub fn set_merging(&mut self, merging: bool) {
        if self.is_merging != merging {
            self.is_merging = merging;
            if !self.is_loading {
                self.refresh_conflicts();
            }
        }
    }

    /// Reloads when the file on disk (or the base revision) changed since it was loaded.
    ///
    /// While the file is being edited, a new date alone is not news (saving here changes it): only a change of what
    /// the file holds is. Then unsaved typing is never thrown away: the file's new text comes in as a step that
    /// Ctrl+Z takes back.
    pub fn reload_if_stale(&mut self, base: Option<String>) {
        let Some(request) = self.request.clone() else { return };
        if self.is_unread() {
            return self.load(request, None, false);
        }
        if self.is_loading || matches!(request.source, Source::Commit { .. } | Source::Revision { .. } | Source::Turn(_)) {
            return;
        }
        if self.document().is_some_and(|d| d.is_submodule) {
            return self.reload_submodule(request);
        }
        let current = signature(&request, base.as_deref());
        if Some(&current) == self.signature.as_ref() {
            return;
        }
        let Some(editor) = self.canvas.editor.as_ref() else {
            self.reload();
            return;
        };
        let base_moved = base != self.loaded_stamp;
        if crate::core::ssh::is_remote(&editor.root) {
            // Read there (#13). A write on its way is answered first, and its answer tells whether the file changed.
            if !self.remote_writes.is_empty() {
                return;
            }
            let (path, id, sent) = (editor.full_path(), editor.id, editor.remote_writes_sent());
            self.jobs.spawn(
                move || crate::core::host::read(&path),
                move |viewer: &mut Viewer, data: Option<Vec<u8>>| {
                    let same = viewer.canvas.editor.as_ref().is_some_and(|e| e.id == id && e.remote_writes_sent() == sent);
                    if same && viewer.request.as_ref() == Some(&request) && !viewer.is_loading && viewer.remote_writes.is_empty() {
                        viewer.compare_with_file(data, current, base_moved);
                    }
                },
            );
            return;
        }
        let data = read_file(&editor.full_path());
        self.compare_with_file(data, current, base_moved);
    }

    /// The commit a submodule is at (#170) shows in no date or size: git is asked again. What is on screen stays, with
    /// what is selected in it, while the answer is the same.
    fn reload_submodule(&mut self, request: DiffRequest) {
        self.jobs.spawn(
            move || {
                let fresh = diff::load(&request);
                (request, fresh)
            },
            |viewer: &mut Viewer, (request, fresh): (DiffRequest, DiffDocument)| {
                if viewer.is_loading || viewer.request.as_ref() != Some(&request) {
                    return;
                }
                let Some(shown) = viewer.document().filter(|d| d.is_submodule) else { return };
                if !fresh.is_unread && (!fresh.is_submodule || fresh.left.lines() != shown.left.lines() || fresh.right.lines() != shown.right.lines()) {
                    viewer.reload();
                }
            },
        );
    }

    /// `data`, just read from the file being edited (None when it is gone), against what was last read or written.
    fn compare_with_file(&mut self, data: Option<Vec<u8>>, current: String, base_moved: bool) {
        let Some(editor) = self.canvas.editor.as_ref() else { return };
        if let Some(data) = &data {
            if editor.matches_disk(data) {
                // The file holds what was read or written here.
                if base_moved {
                    // Committed, say: the same text against a new base. Typing is written first; the history comes along.
                    if self.save_edits() {
                        self.reload();
                    }
                } else {
                    self.signature = Some(current);
                }
                return;
            }
        }
        if !editor.is_dirty() && editor.marked().is_none() {
            self.reload();
            return;
        }
        let Some(data) = data else {
            self.signature = Some(current);
            toast(&mut self.events, l("The file was deleted · your changes are kept here, not written", "文件已被删除 · 修改还在这里，没有写入"));
            return;
        };
        self.take_disk_version(&data);
        self.signature = Some(current);
        if base_moved {
            self.reload();
        }
    }

    pub fn clear(&mut self) {
        self.save_edits();
        self.load_generation += 1;
        self.blame_generation += 1;
        self.canvas.annotation_hover = None;
        self.request = None;
        self.loose = false;
        self.end_editing();
        self.is_loading = false;
        self.canvas.set_runnable(None);
        self.document_request = None;
        self.canvas.set_document(None, self.mode(), false);
        self.canvas.shows_revert_buttons = false;
        self.canvas.conflicts.clear();
        self.conflict_count = 0;
        self.refresh_markdown();
        self.events.push(ViewerEvent::DocumentChanged);
    }

    /// The file on screen is read again without writing what was typed first: that comes back over it (see `keeps_typing`).
    fn reload_keeping_typing(&mut self) {
        let Some(request) = self.request.clone() else { return };
        self.keeps_typing = true;
        self.load(request, None, true);
    }

    fn load(&mut self, request: DiffRequest, line: Option<usize>, preserve_scroll: bool) {
        self.load_at(request, line, preserve_scroll, None);
    }

    fn load_at(&mut self, request: DiffRequest, line: Option<usize>, preserve_scroll: bool, place: Option<ViewerPlace>) {
        let three_panes = self.shows_three_panes(&request);
        // Leaving the text, or reading it again: what was typed goes to the file first.
        self.keeps_typing &= self.request.as_ref() == Some(&request);
        if !self.keeps_typing {
            self.save_edits();
        }
        if self.request.as_ref() != Some(&request) {
            // One left before it was read goes back to where it was going.
            let left_at = match self.pending_place {
                going if self.is_loading => going,
                _ => self.document().map(|_| self.place()),
            };
            if let Some((leaving, at)) = self.request.clone().zip(left_at) {
                self.events.push(ViewerEvent::Left(leaving, at));
            }
            self.pending_place = place;
        }
        let shows_it = !self.is_loading && self.request.as_ref() == Some(&request) && self.document().is_some_and(|d| !d.is_unread);
        if self.request.as_ref() != Some(&request) {
            self.unread_tries = 0;
        }
        self.unread_at = None;
        self.request = Some(request.clone());
        self.pending_line = line;
        self.load_generation += 1;
        let generation = self.load_generation;
        self.is_loading = true;
        let stamp = self.base_stamp.clone();
        self.jobs.spawn(
            move || {
                // Taken before the file is read: a tool may write it once more meanwhile, and that is news (#172).
                let signature = signature(&request, stamp.as_deref());
                let doc = diff::load_in_panes(&request, three_panes);
                (request, doc, signature, stamp)
            },
            move |viewer: &mut Viewer, (request, doc, signature, stamp): (DiffRequest, DiffDocument, String, Option<String>)| {
                if viewer.load_generation != generation || viewer.request.as_ref() != Some(&request) {
                    return;
                }
                if doc.is_unread {
                    viewer.ask_again_later();
                } else {
                    viewer.unread_tries = 0;
                }
                if doc.is_unread && shows_it {
                    // What is on screen stays there, and the next look at the file asks again (#172).
                    viewer.signature = None;
                    viewer.is_loading = false;
                    viewer.pending_line = None;
                    return;
                }
                viewer.signature = Some(signature);
                viewer.loaded_stamp = stamp;
                viewer.apply(doc, preserve_scroll);
            },
        );
    }

    /// Git or the disk may give the file a moment later, and until then nothing else need happen in the project (#172):
    /// asks again after a second, then after two, four, up to half a minute. What is on another computer is looked at
    /// every few seconds anyway.
    fn ask_again_later(&mut self) {
        if self.request.as_ref().is_some_and(|r| crate::core::ssh::is_remote(&r.root)) {
            return;
        }
        let pause = Duration::from_secs((1 << self.unread_tries.min(5)).min(30));
        self.unread_tries += 1;
        self.unread_at = Some(Instant::now() + pause);
    }

    fn apply(&mut self, doc: DiffDocument, preserve_scroll: bool) {
        // Typing that went on while this was loading.
        let mut caret = None;
        let reads_incoming = self.canvas.reads_incoming();
        if let (Some(previous), Some(request)) = (self.canvas.editor.as_ref(), self.request.clone()) {
            let same_file = previous.root == request.root && previous.path == request.path;
            if previous.is_dirty() && !self.keeps_typing {
                let saved = self.save_edits();
                if saved && same_file {
                    // What was just read is older than what is on screen: read it again.
                    let line = self.pending_line;
                    self.load(request, line, true);
                    return;
                }
            }
            if same_file && preserve_scroll {
                caret = self.canvas.edit_selection();
            }
        }
        self.end_editing();
        let is_shown = |key: &str| self.request.as_ref().is_some_and(|r| history_key(&r.root, &r.path) == key);
        let asked_for_three = self.panes_asked_for.take().is_some_and(|(key, three)| three && is_shown(&key));
        if self.brings_typing_back_in_two_panes(&doc) {
            if let Some(request) = self.request.clone() {
                let line = self.pending_line;
                return self.load(request, line, preserve_scroll);
            }
        }
        if asked_for_three && doc.three_way.is_none() && !doc.is_unread {
            toast(&mut self.events, l("This file cannot be shown in three panes", "这个文件没法用三栏显示"));
        }
        let previous_focus = self.canvas.focused_hunk;
        let hunks = doc.hunks().len();
        self.load_milliseconds = doc.load_milliseconds;
        self.is_loading = false;
        self.armed = None;
        self.document_request = self.request.clone();
        self.canvas.set_document(Some(doc), self.mode(), preserve_scroll);
        let runnable = self.runnable();
        self.canvas.set_runnable(runnable);
        self.canvas.shows_revert_buttons = self.can_revert_hunks();
        if !preserve_scroll {
            self.page_place = None;
        }
        self.refresh_markdown();
        self.begin_editing(caret);
        if reads_incoming && caret.is_some() {
            self.canvas.read_incoming();
        }
        self.keeps_typing = false;
        self.refresh_conflicts();
        self.canvas.annotation_hover = None;
        if self.annotating {
            self.load_annotations(false);
        }
        if preserve_scroll {
            if let Some(focus) = previous_focus.filter(|f| *f < hunks) {
                self.canvas.focused_hunk = Some(focus);
            }
            if let Some(line) = self.pending_line.take() {
                self.reveal(line);
            }
        } else {
            self.detached_from_focus = false;
            let last = std::mem::take(&mut self.land_on_last_hunk);
            match (self.pending_line.take(), self.pending_place.take()) {
                (Some(line), _) => {
                    let line = self.shown_line(line);
                    self.canvas.position_when_laid_out(InitialPosition::Line(line));
                    self.show_in_page(PagePlace::Line(line.saturating_sub(1)));
                    self.detached_from_focus = true;
                }
                (None, Some(place)) => self.go_back_to(place),
                (None, None) if self.markdown_mode == Some(MarkdownMode::Rendered) => self.start_page(last),
                (None, None) => self.canvas.position_when_laid_out(InitialPosition::Change { last }),
            }
        }
        if self.find_visible && !self.find_field.text.is_empty() {
            self.run_find(false);
        }
        self.events.push(ViewerEvent::DocumentChanged);
    }

    // MARK: Markdown (#42)

    /// Decides how the file on screen is shown, when a document arrives or leaves.
    fn refresh_markdown(&mut self) {
        self.markdown_mode = match (&self.request, self.canvas.document()) {
            // Only some of a file's lines (#206) are no page.
            (Some(request), Some(doc))
                if matches!(doc.content, Content::Text) && doc.three_way.is_none() && doc.right.numbers().is_none() && is_markdown(&request.path) =>
            {
                Some(if doc.is_plain_file { self.markdown_views.0 } else { self.markdown_views.1 })
            }
            _ => None,
        };
        // The same file read again keeps its rendered view, with its caret and where it was scrolled to.
        let file = self.request.as_ref().filter(|_| self.markdown_mode.is_some()).map(|r| (r.root.clone(), r.path.clone()));
        if file != self.markdown_file {
            self.markdown_file = file;
            self.markdown_top = None;
            self.markdown_led = false;
            self.markdown = None;
        }
    }

    /// Shows the Markdown file on screen another way. Returns whether it is a plain file (and not a comparison),
    /// for the settings, which keep a view for each; None when no Markdown is on screen.
    pub fn set_markdown_mode(&mut self, mode: MarkdownMode) -> Option<bool> {
        let current = self.markdown_mode?;
        let plain = self.canvas.document().is_some_and(|d| d.is_plain_file);
        if plain {
            self.markdown_views.0 = mode;
        } else {
            self.markdown_views.1 = mode;
        }
        if mode == current {
            return Some(plain);
        }
        // Where the reader was stays in view.
        let top = match (&self.markdown, current) {
            (Some(view), MarkdownMode::Rendered) => view.top_line_position(),
            _ => self.canvas.top_line_position(),
        };
        self.canvas.scroll_to_line_top_later(top.0, top.1);
        if let Some(view) = self.markdown.as_mut() {
            view.scroll_to_line(top.0, top.1);
        }
        self.markdown_top = Some(top);
        self.markdown_led = true;
        self.page_place = None;
    
        self.markdown_mode = Some(mode);
        Some(plain)
    }

    /// Makes the rendered view of the Markdown on screen if it is shown that way and there is none yet, and lets
    /// it go when it is not.
    pub fn prepare_markdown(&mut self, theme: &crate::theme::Theme) {
        if !self.markdown_mode.is_some_and(|mode| mode != MarkdownMode::Source) {
            self.markdown = None;
            return;
        }
        if self.markdown.is_some() {
            return;
        }
        let Some(request) = &self.request else { return };
        let mut view = Box::new(MarkdownView::new(theme));
        // Pictures are read from this computer; a repository on another one has none here.
        let local = !crate::core::ssh::is_remote(&request.root);
        let folder = request.root.join(&request.path).parent().map(Path::to_path_buf);
        view.reset(folder.filter(|_| local), local.then(|| request.root.clone()));
        // Shown in the place of the code, or beside it, it starts where the code was read.
        if let Some(place) = self.page_place.take().or(self.markdown_top.map(|(line, fraction)| PagePlace::Top(line, fraction))) {
            view.go_to(place);
        }
        self.markdown = Some(view);
    }

    /// The rendered view and the code view beside it scroll together: whichever moved, the other follows.
    /// Called between showing the one and the other.
    pub fn markdown_follows_canvas(&mut self) {
        if self.markdown_mode != Some(MarkdownMode::Split) {
            return;
        }
        let top = self.canvas.top_line_position();
        if std::mem::take(&mut self.markdown_led) {
            self.markdown_top = Some(top);
        } else if self.markdown_top != Some(top) {
            self.markdown_top = Some(top);
            if let Some(view) = self.markdown.as_mut() {
                view.scroll_to_line(top.0, top.1);
            }
        }
    }

    pub fn canvas_follows_markdown(&mut self) {
        let Some(view) = self.markdown.as_ref() else { return };
        let (line, fraction) = view.top_line_position();
        if self.markdown_mode == Some(MarkdownMode::Split) {
            self.canvas.scroll_to_line_top(line, fraction);
            // Where it got to, which is not always where it was sent (the end of the text stops it).
            self.markdown_top = Some(self.canvas.top_line_position());
        }
    }

    /// Brings the rendered view to a place when it is all that shows (beside the code view it follows that one): now, or as soon
    /// as it is made.
    fn show_in_page(&mut self, place: PagePlace) {
        if self.markdown_mode != Some(MarkdownMode::Rendered) {
            return;
        }
        match self.markdown.as_mut() {
            Some(view) => view.go_to(place),
            None => self.page_place = Some(place),
        }
    }

    /// When only the rendered view shows, a comparison starts at its first change (its `last`, stepping back from the next file),
    /// as the code view does, and F7 goes on from there. Any other file starts at its top.
    fn start_page(&mut self, last: bool) {
        let change = self.document().filter(|d| !d.is_plain_file).and_then(|d| {
            let index = if last { d.hunks().len().checked_sub(1)? } else { 0 };
            Some((index, d.hunks().get(index)?.right_start))
        });
        // The code view, should it show later, goes where the page is then, and to the same change with F7.
        self.canvas.position_when_laid_out(InitialPosition::Keep);
        self.canvas.focused_hunk = change.map(|(index, _)| index);
        self.canvas.place_caret(change.map_or(0, |(_, line)| line), 0);
        self.show_in_page(change.map_or(PagePlace::Top(0, 0.0), |(_, line)| PagePlace::Start(line)));
    }

    /// Where the file on screen is scrolled to.
    fn place(&self) -> ViewerPlace {
        if self.markdown_mode == Some(MarkdownMode::Rendered) {
            return ViewerPlace { origin: None, page: self.page_place.or_else(|| self.markdown.as_ref().map(|view| view.place())) };
        }
        let (line, fraction) = self.canvas.top_line_position();
        ViewerPlace { origin: Some(self.canvas.scroll_origin()), page: self.markdown_mode.map(|_| PagePlace::Top(line, fraction)) }
    }

    /// A tab comes back (#120), shown as it was or, by now, the other way: then at the same line.
    fn go_back_to(&mut self, place: ViewerPlace) {
        let rendered = self.markdown_mode == Some(MarkdownMode::Rendered);
        match (place.origin, place.page) {
            (_, Some(page)) if rendered => {
                self.canvas.position_when_laid_out(InitialPosition::Keep);
                self.show_in_page(page);
            }
            (Some(origin), _) => self.canvas.position_when_laid_out(InitialPosition::Origin(origin)),
            (None, Some(PagePlace::Top(line, fraction))) => {
                self.canvas.position_when_laid_out(InitialPosition::Keep);
                self.canvas.scroll_to_line_top_later(line, fraction);
            }
            (None, Some(PagePlace::Line(line) | PagePlace::Start(line))) => self.canvas.position_when_laid_out(InitialPosition::Line(line + 1)),
            (None, None) => self.canvas.position_when_laid_out(InitialPosition::Change { last: false }),
        }
    }

    /// A link of the Markdown on screen was clicked: the web opens in the browser, a file of the repository here,
    /// a heading of the same file by the anchor GitHub gives it.
    pub fn open_markdown_link(&mut self, link: &str) {
        let Some(request) = &self.request else { return };
        if let Some(fragment) = link.trim().strip_prefix('#') {
            let name = crate::markdown::pictures::percent_decoded(fragment).to_lowercase();
            let wanted = name.strip_prefix("user-content-").unwrap_or(&name).to_string();
            if let Some(line) = self.markdown_outline().0.iter().find(|entry| entry.anchor == wanted).map(|entry| entry.line) {
                self.go_to_heading(line);
            }
            return;
        }
        // In a window of its own, to any file of this computer: there is no project to stay in.
        match if self.loose { link_as_written(link) } else { link_target(&request.path, link) } {
            Some(LinkTarget::Address(address)) => self.events.push(ViewerEvent::OpenAddress(address)),
            Some(LinkTarget::File(path)) if self.loose => {
                let file = request.full_path();
                let from = match path.strip_prefix('/') {
                    Some(rooted) => request.root.join(rooted),
                    None => file.parent().unwrap_or(&request.root).join(&path),
                };
                self.events.push(ViewerEvent::OpenLinkedFile(super::launch::clean(&from)));
            }
            Some(LinkTarget::File(path)) => self.events.push(ViewerEvent::OpenRepositoryFile(path)),
            None => {}
        }
    }

    /// The commit whose pictures the rendered Markdown shows: the request's, for a commit's version (or a file at a
    /// commit, #119).
    pub fn picture_revision(&self) -> Option<crate::markdown::pictures::Revision> {
        let request = self.request.as_ref()?;
        match &request.source {
            Source::Commit { hash, .. } | Source::Revision { hash } => Some(crate::markdown::pictures::Revision {
                commit: hash.clone(),
                folder: request.path.rsplit_once('/').map_or(String::new(), |(folder, _)| folder.to_string()),
                repository: request.root.clone(),
            }),
            _ => None,
        }
    }

    /// The Markdown file on screen as it is now (what was typed and not saved included), to export (#42), with its
    /// folder (where an export is offered to go).
    pub fn markdown_export(&self, code_size: f32, code_family: Option<std::sync::Arc<str>>) -> Option<(crate::markdown::export::MarkdownExport, Option<PathBuf>)> {
        let mode = self.markdown_mode?;
        let request = self.request.as_ref()?;
        let text = match self.markdown.as_ref().filter(|_| mode != MarkdownMode::Source) {
            Some(view) => view.document().0.to_string(),
            None => self.document().filter(|d| matches!(d.content, Content::Text))?.right.lines().join("\n"),
        };
        let local = !crate::core::ssh::is_remote(&request.root);
        let folder = request.root.join(&request.path).parent().map(Path::to_path_buf).filter(|_| local);
        let name = request.path.rsplit('/').next().unwrap_or(&request.path).to_string();
        let export = crate::markdown::export::MarkdownExport::new(
            text,
            name,
            folder.clone(),
            local.then(|| request.root.clone()),
            self.picture_revision(),
            code_size,
            code_family,
        );
        Some((export, folder))
    }

    /// The rendered Markdown was right-clicked, on a link or not.
    pub fn markdown_menu(&mut self, at: Point, link: Option<String>) {
        self.events.push(ViewerEvent::MarkdownMenu { at, link });
    }

    /// The headings of the Markdown file on screen, and the index of the one the reader is in: the last one at or
    /// above the caret in the rendered view, or above the top of the code view.
    pub fn markdown_outline(&self) -> (Vec<OutlineEntry>, Option<usize>) {
        let Some(mode) = self.markdown_mode else { return (Vec::new(), None) };
        let page = self.markdown.as_ref().filter(|_| mode != MarkdownMode::Source);
        let joined;
        let read;
        let (text, doc) = match page {
            Some(view) => view.document(),
            None => {
                joined = self.document().map(|d| d.right.lines().join("\n")).unwrap_or_default();
                read = crate::core::markdown::MarkdownDocument::parse(&joined);
                (joined.as_str(), &read)
            }
        };
        let anchors = doc.heading_anchors(text);
        let entries: Vec<OutlineEntry> = doc
            .headings
            .iter()
            .zip(anchors)
            .map(|(heading, anchor)| OutlineEntry { line: heading.line, level: heading.level, title: doc.plain_text(heading.text.clone(), text), anchor })
            .collect();
        let here = match page {
            Some(view) if mode == MarkdownMode::Rendered => doc.line_index(view.selection().start),
            _ => self.canvas.top_line_position().0,
        };
        let current = entries.iter().rposition(|entry| entry.line <= here);
        (entries, current)
    }

    /// Goes to a heading: its line near the top of the page and of the code view, with the caret at its start.
    pub fn go_to_heading(&mut self, line: usize) {
        if !self.is_text_document() {
            return;
        }
        self.canvas.place_caret(line, 0);
        let row = self.canvas.row_for_line(line, Side::Right);
        self.canvas.scroll_to_row(row, 0.08, false);
        if let (Some(view), Some(MarkdownMode::Rendered)) = (self.markdown.as_mut(), self.markdown_mode) {
            view.show_line_near_top(line);
        }
        self.detached_from_focus = true;
    }

    // MARK: Navigation

    /// The number on screen of a line of the file: in three panes (#178) that one has git's markers for the conflicts still
    /// open. Both count from 1.
    fn shown_line(&self, line: usize) -> usize {
        self.three_way().map_or(line, |three| three.merge().row_of_file_line(line.saturating_sub(1)) + 1)
    }

    /// Scrolls to a 1-based line of the file on the new side and tints it.
    pub fn reveal(&mut self, line: usize) {
        self.reveal_shown(self.shown_line(line));
    }

    /// `reveal`, for a line by its number on screen.
    pub fn reveal_shown(&mut self, line: usize) {
        let Some(doc) = self.document().filter(|d| matches!(d.content, Content::Text)) else { return };
        let line = if doc.right.numbers().is_some() { doc.right.line_numbered(line) + 1 } else { line };
        self.canvas.reveal_line_later(line);
        self.show_in_page(PagePlace::Line(line.saturating_sub(1)));
        self.detached_from_focus = true;
    }

    pub fn step_difference(&mut self, delta: i32) {
        if self.three_way().is_some() {
            return self.step_conflict(delta);
        }
        let count = self.hunk_count();
        if count == 0 || !self.is_text_document() {
            self.step_file_with_confirmation(delta);
            return;
        }
        let target: i64 = match self.canvas.focused_hunk {
            Some(current) if !self.detached_from_focus => current as i64 + delta as i64,
            // Two texts just pasted are where the pasting left them: the differences are gone through from the start.
            None if self.texts.is_some() && !self.detached_from_focus => if delta > 0 { 0 } else { count as i64 - 1 },
            // After manual scrolling, continue from what is on screen rather than the old focus.
            _ if self.markdown_mode == Some(MarkdownMode::Rendered) && self.markdown.is_some() => {
                let (view, hunks) = (self.markdown.as_deref().expect("a page"), self.document().map_or(&[][..], |d| d.hunks()));
                let place = |hunk: &Hunk| view.place_in_view(hunk.right_start);
                if delta > 0 {
                    hunks.iter().position(|h| place(h) > 0.0).unwrap_or(count) as i64
                } else {
                    hunks.iter().rposition(|h| place(h) < 0.25).map_or(-1, |i| i as i64)
                }
            }
            _ if delta > 0 => {
                let top = self.canvas.top_row();
                (0..count).find(|&i| self.canvas.hunk_row(i) > top).unwrap_or(count) as i64
            }
            _ => {
                let limit = self.canvas.row_in_view(0.25);
                (0..count).rev().find(|&i| self.canvas.hunk_row(i) < limit).map_or(-1, |i| i as i64)
            }
        };
        if target < 0 || target >= count as i64 {
            self.step_file_with_confirmation(delta);
            return;
        }
        self.armed = None;
        self.focus(target as usize, true);
    }

    pub fn focus(&mut self, index: usize, animated: bool) {
        self.detached_from_focus = false;
        self.canvas.focus_hunk(index, animated);
        if let Some(line) = self.canvas.document().and_then(|d| d.hunks().get(index)).map(|h| h.right_start) {
            self.show_in_page(PagePlace::Line(line));
        }
    }

    /// F7 in three panes (#178): from the caret, or from what is in view after scrolling by hand, to the next conflict still
    /// open, and once none is, to the next change.
    fn step_conflict(&mut self, delta: i32) {
        let Some((doc, three)) = self.document().and_then(|d| Some((d, d.three_way.as_ref()?))) else { return };
        let stops = three.stops();
        // Where the caret goes for one: at the end of the text there may be no line for it.
        let last_row = doc.right.len().saturating_sub(1);
        let row = |stop: &Stop| stop.rows.start.min(last_row);
        let top = |stop: &Stop| doc.virtual_start_of_rows(&stop.rows, Side::Right) as usize;
        let mut is_here = false;
        let mut target = match self.canvas.edit_selection().filter(|_| !self.detached_from_focus) {
            Some(selection) => {
                let caret = selection.head.row;
                is_here = stops.iter().any(|s| row(s) == caret || s.rows.contains(&caret));
                if delta > 0 {
                    stops.iter().position(|s| row(s) > caret)
                } else {
                    stops.iter().rposition(|s| row(s) < caret)
                }
            }
            None if delta > 0 => {
                let from = self.canvas.top_row();
                stops.iter().position(|s| top(s) > from)
            }
            None => {
                let limit = self.canvas.row_in_view(0.25);
                stops.iter().rposition(|s| top(s) < limit)
            }
        };
        // One left behind further up comes before the next file.
        if target.is_none() && !is_here && three.merge().open_count() > 0 {
            target = Some(if delta > 0 { 0 } else { stops.len() - 1 });
        }
        let Some(rows) = target.map(|index| stops[index].rows.clone()) else { return self.step_file_with_confirmation(delta) };
        self.armed = None;
        self.detached_from_focus = false;
        self.canvas.go_to_rows(&rows, true);
    }

    /// At the last change the first press only hints; a second press moves to the next file.
    fn step_file_with_confirmation(&mut self, delta: i32) {
        if self.texts.is_some() {
            self.step_round_texts(delta);
            return;
        }
        let armed = self.armed.is_some_and(|(d, at)| d == delta && at.elapsed() < Duration::from_secs(3));
        if self.hunk_count() == 0 || armed {
            self.armed = None;
            self.land_on_last_hunk = delta < 0;
            self.events.push(ViewerEvent::StepFile(delta));
        } else {
            self.armed = Some((delta, Instant::now()));
            let has_open = self.three_way().is_some_and(|three| three.merge().open_count() > 0);
            // What is next to the last change: a file, or another of Codex's turns (#206).
            let is_turn = self.request.as_ref().is_some_and(|r| matches!(r.source, Source::Turn(_)));
            toast(
                &mut self.events,
                if has_open && delta > 0 {
                    l("Last conflict · press F7 again for the next file", "已是最后一处冲突 · 再按 F7 进入下一个文件")
                } else if has_open {
                    l("First conflict · press Shift+F7 again for the previous file", "已是第一处冲突 · 再按 Shift+F7 回到上一个文件")
                } else if is_turn && delta > 0 {
                    l("Last change · press F7 again for the next turn", "已是最后一处变更 · 再按 F7 进入下一条记录")
                } else if is_turn {
                    l("First change · press Shift+F7 again for the previous turn", "已是第一处变更 · 再按 Shift+F7 回到上一条记录")
                } else if delta > 0 {
                    l("Last change · press F7 again for the next file", "已是最后一处变更 · 再按 F7 进入下一个文件")
                } else {
                    l("First change · press Shift+F7 again for the previous file", "已是第一处变更 · 再按 Shift+F7 回到上一个文件")
                },
            );
        }
    }

    // MARK: View options

    pub fn set_unified(&mut self, unified: bool) {
        if unified == self.unified {
            return;
        }
        self.unified = unified;
        let focused = self.canvas.focused_hunk;
        self.canvas.set_mode(self.mode());
        if let Some(f) = focused.filter(|f| *f < self.hunk_count()) {
            self.canvas.scroll_to_row(self.canvas.hunk_row(f), 0.25, false);
        }
        if self.find_visible {
            self.run_find(false);
        }
    }

    /// Ignore Whitespace changed: the document is read again with the new setting.
    pub fn set_ignore_whitespace(&mut self, ignore: bool) {
        if self.texts.is_some() {
            self.ignore_whitespace_in_texts(ignore);
            return;
        }
        let Some(mut request) = self.request.clone() else { return };
        if request.ignore_whitespace == ignore {
            return;
        }
        request.ignore_whitespace = ignore;
        self.load(request, None, true);
    }

    // MARK: Find in file

    pub fn show_find(&mut self) {
        if !self.is_text_document() {
            return;
        }
        if let Some(selected) = self.canvas.selected_text().filter(|s| !s.is_empty() && !s.contains('\n')) {
            self.find_field.set_text(&selected);
        }
        self.find_field.select_all();
        self.find_visible = true;
        self.find_focus_request = true;
        self.run_find(true);
    }

    pub fn hide_find(&mut self) {
        self.find_visible = false;
        self.find_count = 0;
        self.find_index = 0;
        self.canvas.set_highlights([HashMap::new(), HashMap::new()], Vec::new(), None);
        self.canvas.set_incoming_highlights(HashMap::new());
        self.events.push(ViewerEvent::FocusCanvas);
    }

    pub fn run_find(&mut self, reveal: bool) {
        let query = self.find_field.text.clone();
        let Some(doc) = self.canvas.document().filter(|d| matches!(d.content, Content::Text) && !query.is_empty()) else {
            self.find_count = 0;
            self.find_index = 0;
            self.canvas.set_highlights([HashMap::new(), HashMap::new()], Vec::new(), None);
            self.canvas.set_incoming_highlights(HashMap::new());
            return;
        };
        // Smart case: an uppercase letter in the query makes the search case-sensitive.
        let insensitive = query == query.to_lowercase();
        let mut by_side: [HashMap<usize, Vec<Range<usize>>>; 2] = [HashMap::new(), HashMap::new()];
        let mut navigation: Vec<(f64, SearchMatch)> = Vec::new();
        let found = |line: &str| if line.len() < query.len() && !insensitive { Vec::new() } else { find_all(line, &query, insensitive) };
        // The incoming version of three panes (#178) is lit up as well; what it has beyond the result is no stop.
        let incoming: HashMap<usize, Vec<Range<usize>>> = doc.incoming.as_ref().map_or_else(HashMap::new, |incoming| {
            let lines = incoming.right.lines().iter().enumerate();
            lines.map(|(index, line)| (index, found(line))).filter(|(_, ranges)| !ranges.is_empty()).collect()
        });
        for side in [Side::Left, Side::Right] {
            if side == Side::Left && doc.is_plain_file {
                continue;
            }
            // The left side repeats every unchanged line; only its changed lines are navigation stops (all of them while
            // a text to compare it with has yet to be pasted).
            let mut hunk = 0;
            let hunks = doc.hunks();
            for (index, line) in doc.buffer(side).lines().iter().enumerate() {
                let ranges = found(line);
                if ranges.is_empty() {
                    continue;
                }
                let stop = if side == Side::Right || doc.right.is_blank() {
                    true
                } else {
                    while hunk < hunks.len() && hunks[hunk].left_start + hunks[hunk].left_count <= index {
                        hunk += 1;
                    }
                    hunk < hunks.len() && hunks[hunk].left_start <= index
                };
                if stop {
                    let key = doc.virtual_position(index, side) + if side == Side::Right { 0.5 } else { 0.0 };
                    for range in &ranges {
                        navigation.push((key, SearchMatch { side, line: index, range: range.clone() }));
                    }
                }
                by_side[side as usize].insert(index, ranges);
            }
        }
        navigation.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.range.start.cmp(&b.1.range.start)));
        let list: Vec<SearchMatch> = navigation.into_iter().map(|(_, m)| m).collect();
        // Start from the first match at or below the top of the viewport.
        let top = self.canvas.top_row();
        let current = if list.is_empty() {
            None
        } else {
            Some(list.iter().position(|m| self.canvas.row_for_line(m.line, m.side) >= top).unwrap_or(0))
        };
        self.find_count = list.len();
        self.find_index = current.map_or(0, |c| c + 1);
        let target = current.map(|c| list[c].clone());
        self.canvas.set_highlights(by_side, list, current);
        self.canvas.set_incoming_highlights(incoming);
        if reveal {
            if let Some(m) = target {
                self.reveal_match(&m);
            }
        }
    }

    pub fn step_find(&mut self, delta: i32) {
        let count = self.canvas.matches.len();
        if count == 0 {
            return;
        }
        let current = self.canvas.current_match.map_or(-1, |c| c as i64);
        let next = ((current + delta as i64) % count as i64 + count as i64) % count as i64;
        let next = next as usize;
        self.canvas.set_current_match(Some(next));
        self.find_index = next + 1;
        let m = self.canvas.matches[next].clone();
        self.reveal_match(&m);
    }

    fn reveal_match(&mut self, m: &SearchMatch) {
        // A hit in folded code unfolds it; where it lands waits for the rows to be laid out again.
        let unfolded = self.canvas.unfold_line(m.line, m.side);
        let row = self.canvas.row_for_line(m.line, m.side);
        if unfolded || !self.canvas.shows_row(row, 2, 4) {
            self.canvas.scroll_to_row(row, 0.4, true);
        }
        self.detached_from_focus = true;
    }

    // MARK: The canvas

    /// What the canvas asked for this frame.
    pub fn handle_canvas_actions(&mut self, actions: Vec<CanvasAction>, font_size: &mut f32) -> bool {
        let mut font_changed = false;
        for action in actions {
            match action {
                CanvasAction::Exit => {
                    if self.find_visible {
                        self.hide_find();
                    } else {
                        self.events.push(ViewerEvent::Exit);
                    }
                }
                CanvasAction::RevertHunk(index) => {
                    if self.can_revert_hunks() {
                        self.canvas.focused_hunk = Some(index);
                        self.events.push(ViewerEvent::RevertHunk(index));
                    }
                }
                CanvasAction::ToggleCommitHunk(index) => self.events.push(ViewerEvent::ToggleCommitHunk(index)),
                CanvasAction::ResolveConflict(index, choice) => self.resolve_conflict(index, choice),
                CanvasAction::AnswerConflict { index, side, take } => self.answer_conflict(index, side, take),
                CanvasAction::Run => {
                    let first_line = self.document().and_then(|d| d.right.lines().first().cloned()).unwrap_or_default();
                    if let (Some(request), Some((path, _)), false) = (&self.request, self.runnable(), self.is_loading) {
                        self.events.push(ViewerEvent::RunFile { root: request.root.clone(), path, first_line });
                    }
                }
                CanvasAction::OpenAnnotation(entry) => {
                    self.canvas.annotation_hover = None;
                    self.events.push(ViewerEvent::OpenAnnotation(entry));
                }
                CanvasAction::ContextMenu { at, hunk } => self.events.push(ViewerEvent::ContextMenu { at, hunk }),
                CanvasAction::AnnotationMenu { at, line } => self.events.push(ViewerEvent::AnnotationMenu { at, line }),
                CanvasAction::Edited => self.did_edit(),
                CanvasAction::CompositionDropped => self.text_did_change(),
                CanvasAction::UserScrolled => self.detached_from_focus = true,
                // Pulled past an end of the file: straight to the next or previous one, the previous at its last change.
                CanvasAction::PullFile(delta) => {
                    self.armed = None;
                    self.land_on_last_hunk = delta < 0;
                    self.events.push(ViewerEvent::StepFile(delta));
                }
                // Kept in the settings by the panel that shows the canvas.
                CanvasAction::DividerMoved(_) => {}
                CanvasAction::Zoom(delta) => {
                    let size = (*font_size + delta as f32).clamp(9.0, 28.0);
                    if size != *font_size {
                        *font_size = size;
                        font_changed = true;
                    }
                }
            }
        }
        font_changed
    }

    // MARK: Editing: the session

    /// Starts editing the freshly loaded document if its right side can be edited, with the caret where it was and
    /// the history the same text had, if it was edited before.
    fn begin_editing(&mut self, caret: Option<Selection>) {
        let Some(doc) = self.canvas.document() else { return };
        let reason = doc.editing.as_ref().and_then(|e| e.read_only_reason.clone());
        self.read_only_reason = reason.clone();
        let Some(request) = self.request.clone() else { return };
        let key = history_key(&request.root, &request.path);
        let steps = steps_key(&key, doc.three_way.is_some());
        let Some(mut session) = EditorSession::new(doc, request.root.clone(), request.path.clone(), request.ignore_whitespace) else {
            if let Some(reason) = reason {
                if self.unsaved_texts.iter().any(|u| u.key == key) {
                    toast(
                        &mut self.events,
                        lf!(
                            "Your unsaved changes to this file are still kept, but it cannot be edited now: {reason}",
                            "这个文件没保存成功的修改还暂存着，但它现在不能编辑：{reason}"
                        ),
                    );
                }
            }
            return;
        };
        if let (Some(index), Some(doc)) = (self.histories.iter().rposition(|(k, _)| *k == steps), self.canvas.document_mut()) {
            let (_, history) = self.histories.remove(index);
            session.adopt(doc, history);
        }
        self.canvas.editor = Some(session);
        if let Some(c) = caret {
            self.canvas.set_selection(c.anchor, c.head);
        }
        if let Some(index) = self.unsaved_texts.iter().rposition(|u| u.key == key) {
            let entry = self.unsaved_texts.remove(index);
            self.resume(entry.unsaved, entry.announced);
        }
    }

    /// Typing that could not be written comes back (when the file is opened again, or read again), and is written as
    /// soon as it can be.
    fn resume(&mut self, unsaved: Unsaved, announce: bool) {
        let caret = self.canvas.edit_selection().unwrap_or_default();
        let mut changed_since = false;
        self.canvas.perform_edit(caret.head.row, |e, d| {
            let (outcomes, changed) = e.resume(d, unsaved, caret);
            changed_since = changed;
            outcomes
        });
        self.canvas.set_selection(caret.anchor, caret.head);
        self.did_edit();
        if changed_since && self.keeps_typing {
            toast(&mut self.events, l(CHANGED_BY_ANOTHER.0, CHANGED_BY_ANOTHER.1));
        } else if changed_since {
            toast(
                &mut self.events,
                l(
                    "Changed by another program after your changes could not be saved · its version is loaded; Ctrl+Z brings yours back",
                    "修改没保存成功之后，文件被其他程序改了，已载入新版本；Ctrl+Z 找回你的修改",
                ),
            );
        } else if announce {
            toast(&mut self.events, l("Your unsaved changes are back · saving again", "没保存成功的修改已恢复，正在重新保存"));
        }
    }

    /// Lets go of the session, keeping its history for when the file is opened again.
    fn end_editing(&mut self) {
        self.save_at = None;
        self.diff_at = None;
        self.diff_generation += 1;
        if self.canvas.editor.is_some() {
            self.canvas.commit_composition();
        }
        if let Some(editor) = self.canvas.editor.take() {
            let key = history_key(&editor.root, &editor.path);
            if let Some(history) = self.canvas.document().and_then(|d| editor.history(d)) {
                let steps = steps_key(&key, self.three_way().is_some());
                self.histories.retain(|(k, _)| *k != steps);
                self.histories.push((steps, history));
                if self.histories.len() > HISTORY_LIMIT {
                    let extra = self.histories.len() - HISTORY_LIMIT;
                    self.histories.drain(..extra);
                }
            } else if let Some(unsaved) = self.canvas.document().and_then(|d| editor.unsaved(d)) {
                // Writing it failed (what went wrong was shown): it is kept, not thrown away with the session.
                let name = crate::core::util::file_name(&editor.path).to_string();
                let leaving = self.request.as_ref().is_none_or(|r| r.root != editor.root || r.path != editor.path);
                self.unsaved_texts.retain(|u| u.key != key);
                if leaving {
                    toast(
                        &mut self.events,
                        lf!(
                            "Changes to {name} could not be saved · they are kept and come back when you open it again",
                            "“{name}”的修改没能保存，已暂存；再次打开它时会恢复"
                        ),
                    );
                }
                self.unsaved_texts.push(UnsavedText { key, name, unsaved, announced: leaving });
            }
        }
        self.is_dirty = false;
    }

    /// Files whose typing could not be written and is kept here, for the question before quitting.
    pub fn unsaved_names(&self) -> Vec<String> {
        self.unsaved_texts.iter().map(|u| u.name.clone()).collect()
    }

    /// Whether the viewer is editing `path` of the repository at `root` and has changed it since it was opened.
    pub fn is_editing(&self, root: &Path, path: &str) -> bool {
        let editing = self.canvas.editor.as_ref().is_some_and(|e| e.has_edits());
        editing && self.request.as_ref().is_some_and(|r| r.root == root && r.path == path)
    }

    fn update_dirty(&mut self) {
        self.is_dirty = self.canvas.editor.as_ref().is_some_and(|e| e.is_dirty());
    }

    fn did_edit(&mut self) {
        // Typing in the preview tab keeps it open (#120).
        if self.texts.is_none() {
            self.events.push(ViewerEvent::Edited);
        }
        self.text_did_change();
    }

    fn text_did_change(&mut self) {
        if self.texts.is_some() {
            self.texts_edited();
            return;
        }
        self.update_dirty();
        self.refresh_conflicts();
        self.schedule_save();
        self.schedule_diff();
        self.events.push(ViewerEvent::DocumentChanged);
    }

    // MARK: Editing: writing

    fn schedule_save(&mut self) {
        self.save_at = Some(Instant::now() + SAVE_DELAY);
    }

    /// Ctrl+S: writes now.
    pub fn save_now(&mut self) {
        if self.canvas.editor.is_none() {
            if let Some(reason) = self.read_only_reason.clone() {
                toast(&mut self.events, reason);
            }
            return;
        }
        self.save_edits();
    }

    /// Writes the text on screen to the file, if anything in it is not written yet. Returns false when it could not
    /// be written (what happened is shown), true when it was written or there was nothing to write.
    ///
    /// The file must still hold what was last read or written here; if something else changed it, its version comes
    /// in instead, and Ctrl+Z brings back what was typed. Written in place, so the file keeps its permissions and
    /// whatever watches it sees an edit.
    pub fn save_edits(&mut self) -> bool {
        self.save_at = None;
        if self.canvas.editor.is_none() || self.request.is_none() {
            return true;
        }
        self.canvas.commit_composition();
        let (Some(editor), Some(doc)) = (self.canvas.editor.as_ref(), self.canvas.document()) else { return true };
        if !editor.is_dirty() {
            return true;
        }
        let Some(data) = editor.encoded(doc) else {
            toast(&mut self.events, l("Not saved: the text cannot be written in the file's encoding", "没有保存：内容无法用文件原来的编码写入"));
            return false;
        };
        if editor.matches_disk(&data) {
            // Typed and undone back to what the file holds.
            if let Some(e) = self.canvas.editor.as_mut() {
                e.mark_saved();
            }
            self.update_dirty();
            if self.annotating {
                self.blame_at = Some(Instant::now() + BLAME_DELAY);
            }
            return true;
        }
        if crate::core::ssh::is_remote(&editor.root) {
            self.save_remotely(data);
            return true;
        }
        let path = editor.full_path();
        let Some(current) = read_file(&path) else {
            toast(&mut self.events, l("Not saved: the file is gone", "没有保存：文件已经不在了"));
            return false;
        };
        if !editor.matches_disk(&current) {
            self.take_disk_version(&current);
            return false;
        }
        if let Err(error) = working_tree::write_in_place(&path, &data) {
            toast(&mut self.events, lf!("Not saved: {error}", "保存失败：{error}"));
            return false;
        }
        if let Some(e) = self.canvas.editor.as_mut() {
            e.did_write(&data);
        }
        let request = self.request.clone().expect("request");
        // Its new date is this save's, not news to reload for.
        self.signature = Some(signature(&request, self.loaded_stamp.as_deref()));
        self.update_dirty();
        self.events.push(ViewerEvent::FileWritten(request.root.clone()));
        // Who changed what is worked out again from the file as written.
        if self.annotating {
            self.blame_at = Some(Instant::now() + BLAME_DELAY);
        }
        true
    }

    /// Writing to another computer (#13) without making the window wait: the text counts as written at once, and
    /// whatever is asked of that computer next waits for the write. The checks a save here makes are made there, in the
    /// same command: if the file no longer holds what was last read or written, nothing is written and its version comes
    /// back, to replace the text as a step Ctrl+Z takes back.
    fn save_remotely(&mut self, data: Vec<u8>) {
        let Some(request) = self.request.clone() else { return };
        let typing = match (self.canvas.editor.as_ref(), self.canvas.document()) {
            (Some(editor), Some(doc)) => editor.unsaved(doc),
            _ => None,
        };
        let Some(editor) = self.canvas.editor.as_mut() else { return };
        let path = editor.full_path();
        let Some(at) = crate::core::ssh::location(&path) else { return };
        let confirmed = editor.confirmed_fingerprint();
        let (expected, number) = editor.begin_remote_write(&data);
        let (id, key) = (editor.id, history_key(&editor.root, &editor.path));
        let name = crate::core::util::file_name(&editor.path).to_string();
        // Asked for here, on this thread: nothing asked of that computer from now on can slip ahead of it.
        let turn = crate::core::ssh::ask_write(&at.target);
        let writes = self.remote_writes.entry(id).or_insert(RemoteWrites { name: name.clone(), latest: 0, on_their_way: 0, confirmed });
        writes.latest = number;
        writes.on_their_way += 1;
        self.signature = Some(signature(&request, self.loaded_stamp.as_deref()));
        self.update_dirty();
        self.events.push(ViewerEvent::FileWritten(request.root.clone()));
        if self.annotating {
            self.blame_at = Some(Instant::now() + BLAME_DELAY);
        }
        let expected = Expectation::Checksum(expected);
        self.jobs.spawn(
            move || {
                let outcome = crate::core::host::write_in_turn(&path, &data, &expected, Some(turn));
                (outcome, data)
            },
            move |viewer: &mut Viewer, (outcome, data): (WriteOutcome, Vec<u8>)| {
                viewer.remote_write_answered(outcome, &data, id, number, typing, key);
            },
        );
    }

    fn remote_write_answered(&mut self, outcome: WriteOutcome, data: &[u8], id: u64, number: u64, typing: Option<Unsaved>, key: String) {
        let Some(writes) = self.remote_writes.get_mut(&id) else { return };
        writes.on_their_way -= 1;
        if outcome == WriteOutcome::Written {
            writes.confirmed = Some(text_codec::fingerprint(data));
        }
        let (latest, confirmed, name) = (writes.latest, writes.confirmed, writes.name.clone());
        if writes.on_their_way == 0 {
            self.remote_writes.remove(&id);
        }
        let editor = self.canvas.editor.as_mut().filter(|e| e.id == id);
        if outcome == WriteOutcome::Written {
            if let Some(editor) = editor {
                editor.remote_write_confirmed(data);
            }
            return;
        }
        // A later write is on its way, made over this one: its answer is the one that tells.
        if number != latest {
            return;
        }
        self.remote_writes_refused.push(name.clone());
        let Some(editor) = editor else {
            // The file is off screen by now: the typing is kept, for when it is opened again.
            let Some(typing) = typing else { return };
            let steps = steps_key(&key, typing.is_three_way());
            self.histories.retain(|(k, _)| *k != steps);
            self.unsaved_texts.retain(|u| u.key != key);
            let unsaved = if confirmed.is_some() { typing.over(confirmed) } else { typing };
            self.unsaved_texts.push(UnsavedText { key, name: name.clone(), unsaved, announced: true });
            toast(
                &mut self.events,
                lf!(
                    "Changes to {name} could not be saved · they are kept and come back when you open it again",
                    "“{name}”的修改没能保存，已暂存；再次打开它时会恢复"
                ),
            );
            return;
        };
        editor.remote_writes_failed();
        self.update_dirty();
        match outcome {
            WriteOutcome::Changed(current) if Some(text_codec::fingerprint(&current)) != confirmed => {
                // Changed there by something else meanwhile.
                self.take_disk_version(&current);
            }
            // Still what it was: an earlier write did not go through. This one is sent again.
            WriteOutcome::Changed(_) => self.schedule_save(),
            WriteOutcome::Gone => toast(&mut self.events, l("Not saved: the file is gone", "没有保存：文件已经不在了")),
            WriteOutcome::Failed(message) => toast(&mut self.events, lf!("Not saved: {message}", "保存失败：{message}")),
            WriteOutcome::Written => {}
        }
    }

    /// Writes to other computers still on their way (#13), by file name.
    pub fn remote_writes_on_their_way(&self) -> Vec<String> {
        self.remote_writes.values().filter(|w| w.on_their_way > 0).map(|w| w.name.clone()).collect()
    }

    /// The file changed underneath unsaved typing: its version replaces the text, as a step Ctrl+Z takes back.
    fn take_disk_version(&mut self, data: &[u8]) {
        if self.canvas.editor.is_none() {
            return;
        }
        if self.three_way().is_some() {
            return self.reload_keeping_typing();
        }
        let text = (data.len() <= text_editing::MAX_EDITABLE_BYTES)
            .then(|| text_codec::decode_for_editing(data))
            .flatten()
            .filter(|t| !t.lines.iter().any(|l| l.len() > text_editing::MAX_LINE_BYTES));
        let Some(text) = text else {
            // It became something that cannot be edited here; show it as it is now.
            if let Some(e) = self.canvas.editor.as_mut() {
                e.mark_saved();
            }
            toast(&mut self.events, l("The file was changed by another program and can no longer be edited here", "文件被其他程序改成了无法在这里编辑的内容"));
            self.reload();
            return;
        };
        self.canvas.commit_composition();
        let caret = self.canvas.edit_selection().unwrap_or_default();
        self.canvas.perform_edit(caret.head.row, |e, d| vec![e.take_disk_version(d, &text, data, caret)]);
        self.canvas.set_selection(caret.anchor, caret.head);
        self.update_dirty();
        self.schedule_diff();
        toast(&mut self.events, l(CHANGED_BY_ANOTHER.0, CHANGED_BY_ANOTHER.1));
    }

    // MARK: Editing: keeping the diff current

    /// Works the diff out again after a pause in the typing. Until then the changes are moved along by the edits.
    pub(super) fn schedule_diff(&mut self) {
        self.diff_at = Some(Instant::now() + DIFF_DELAY);
    }

    fn rediff(&mut self) {
        if self.texts.is_some() {
            self.rediff_texts();
            return;
        }
        let (Some(editor), Some(doc)) = (self.canvas.editor.as_ref(), self.canvas.document()) else { return };
        if doc.is_plain_file {
            return;
        }
        if editor.marked().is_some() {
            self.schedule_diff();
            return;
        }
        if doc.three_way.is_some() {
            return self.compare_three_ways();
        }
        let Some(data) = editor.encoded(doc) else { return };
        let version = editor.version();
        let base = editor.base.clone();
        let ignore_whitespace = editor.ignore_whitespace;
        let near = self.request.as_ref().map(|r| r.root.clone()).unwrap_or_default();
        self.diff_generation += 1;
        let generation = self.diff_generation;
        self.jobs.spawn(
            move || {
                let computed = base.as_ref().map(|b| diff::compute_hunks(Some(b), Some(&data), ignore_whitespace, &near));
                (computed, data, base)
            },
            move |viewer: &mut Viewer, (computed, data, base): (Option<Option<Vec<Hunk>>>, Vec<u8>, Option<Vec<u8>>)| {
                if viewer.diff_generation != generation || viewer.canvas.editor.as_ref().is_none_or(|e| e.version() != version) {
                    return;
                }
                let Some(doc) = viewer.canvas.document() else { return };
                let mut hunks = match computed {
                    // A new file: every line is added; an empty one has nothing to show.
                    None if data.is_empty() => Vec::new(),
                    None => vec![Hunk::lines(0, 0, 0, doc.right.len())],
                    Some(Some(h)) => h,
                    Some(None) => return,
                };
                diff::add_inline_highlights(&mut hunks, doc.left.lines(), doc.right.lines(), ignore_whitespace);
                viewer.canvas.replace_hunks(hunks);
                if let Some(doc) = viewer.canvas.document_mut() {
                    doc.note = diff::note(doc.hunks(), base.as_deref(), Some(&data), ignore_whitespace);
                }
                viewer.diff_is_current();
            },
        );
    }

    fn diff_is_current(&mut self) {
        self.diff_revision += 1;
        self.events.push(ViewerEvent::DocumentChanged);
        if self.find_visible && !self.find_field.text.is_empty() {
            self.run_find(false);
        }
    }

    // MARK: Three panes (#178)

    /// Whether a file asked for shows in three panes: one in conflict, while that is what the user wants and there is room for
    /// them. One on screen stays as it is, however narrow the view becomes.
    fn shows_three_panes(&self, request: &DiffRequest) -> bool {
        if request.kind != Some(ChangeKind::Conflicted) || !matches!(request.source, Source::Worktree { .. }) {
            return false;
        }
        let key = history_key(&request.root, &request.path);
        if let Some(typed) = self.unsaved_texts.iter().rfind(|u| u.key == key) {
            return typed.unsaved.is_three_way();
        }
        if let Some((_, three)) = self.panes_asked_for.as_ref().filter(|(asked, _)| *asked == key) {
            return *three;
        }
        let shown = self.document_request.as_ref().filter(|r| r.root == request.root && r.path == request.path && r.kind == request.kind);
        if let Some(doc) = self.document().filter(|d| shown.is_some() && !d.is_unread) {
            return doc.three_way.is_some();
        }
        self.three_pane_merge && self.fits_three_panes()
    }

    /// Whether there is room for three panes with some code in each. Not known before the text is on screen: then there is.
    pub fn fits_three_panes(&self) -> bool {
        self.text_width <= 1.0 || self.canvas.fits_three_panes(self.text_width)
    }

    /// Whether the file in conflict on screen can be switched between three panes and two: texts, and one to type in.
    pub fn offers_three_panes(&self) -> bool {
        let is_conflicted = |r: &DiffRequest| r.kind == Some(ChangeKind::Conflicted) && matches!(r.source, Source::Worktree { .. });
        self.request.as_ref().is_some_and(is_conflicted) && (self.three_way().is_some() || self.canvas.editor.is_some())
    }

    /// The switch over a file in conflict: three panes or two, here and for every file from now on. The place in the file stays
    /// in view.
    pub fn set_three_panes(&mut self, on: bool) {
        self.three_pane_merge = on;
        let Some(request) = self.request.clone().filter(|_| self.three_way().is_some() != on) else { return };
        if !self.save_edits() {
            return;
        }
        self.panes_asked_for = Some((history_key(&request.root, &request.path), on));
        let line = self.canvas.editor_location().0;
        self.load(request, Some(line), false);
    }

    /// Typing kept for this file that was typed in two panes, or in three over another merge than `doc` is of: it comes back in
    /// two, git's markers and all.
    fn brings_typing_back_in_two_panes(&mut self, doc: &DiffDocument) -> bool {
        let Some(key) = self.request.as_ref().filter(|_| doc.three_way.is_some()).map(|r| history_key(&r.root, &r.path)) else { return false };
        let Some(typed) = self.unsaved_texts.iter_mut().rfind(|u| u.key == key).filter(|u| !u.unsaved.fits(doc)) else { return false };
        typed.unsaved = typed.unsaved.clone().as_in_file();
        true
    }

    /// Both comparisons of a file in three panes, made again for the result as it reads now.
    fn compare_three_ways(&mut self) {
        let (Some(editor), Some(doc)) = (self.canvas.editor.as_ref(), self.canvas.document()) else { return };
        let Some(three) = &doc.three_way else { return };
        let (versions, merge, result) = (three.versions.clone(), three.merge().clone(), doc.right.lines().to_vec());
        let (version, near) = (editor.version(), editor.root.clone());
        self.diff_generation += 1;
        let generation = self.diff_generation;
        self.jobs.spawn(
            move || three_way_text::changes(&versions, &result, &merge, &near),
            move |viewer: &mut Viewer, changes| {
                let Some(changes) = changes else { return };
                if viewer.diff_generation == generation && viewer.canvas.editor.as_ref().is_some_and(|e| e.version() == version) {
                    viewer.canvas.place_changes(changes);
                    viewer.diff_is_current();
                }
            },
        );
    }

    /// A button beside a conflict: a side's lines go into the result, in the place of what is there, or below the other side's
    /// when those are in it already; or they stay out of it. One step of Ctrl+Z, and the file is written at once.
    pub fn answer_conflict(&mut self, index: usize, side: ConflictSide, take: bool) {
        self.answer_conflicts(&[index], side, take);
    }

    /// The same for every conflict still open, as one step.
    pub fn answer_open_conflicts(&mut self, side: ConflictSide) {
        // What is being composed in one of them is typed by this, and it is not open any more.
        self.canvas.commit_composition();
        let open: Vec<usize> = self.three_way().map_or_else(Vec::new, |three| {
            let conflicts = three.merge().conflicts.iter().enumerate();
            conflicts.filter(|(_, c)| c.is_open()).map(|(index, _)| index).collect()
        });
        self.answer_conflicts(&open, side, true);
    }

    fn answer_conflicts(&mut self, indices: &[usize], side: ConflictSide, take: bool) {
        if self.canvas.editor.is_none() {
            return;
        }
        self.canvas.commit_composition();
        let decision = self.document().and_then(|d| d.three_way.as_ref()?.decide(indices, side, take, d.right.lines()));
        let Some(decision) = decision else { return };
        self.canvas.apply_decision(decision);
        self.update_dirty();
        self.schedule_diff();
        self.refresh_conflicts();
        self.save_edits();
    }

    // MARK: Conflicts

    /// A file git is merging, shown against one of its versions: its conflict markers get buttons. One that was
    /// `git add`ed with them still in it is resolved as far as git knows; until the merge is done they count all the
    /// same (D#156).
    pub fn shows_conflicts(&self) -> bool {
        self.request.as_ref().is_some_and(|r| {
            matches!(r.source, Source::Worktree { .. })
                && (r.kind == Some(ChangeKind::Conflicted) || (self.is_merging && r.is_against_head() && self.conflict_count > 0))
        })
    }

    /// A staged file (#35) with conflict markers in it, during a merge: they can be resolved once it is unstaged.
    pub fn shows_staged_conflicts(&self) -> bool {
        self.is_merging && self.conflict_count > 0 && self.request.as_ref().is_some_and(|r| r.is_staged())
    }

    /// Finds the conflicts in the text on screen again (after it loaded, or was edited, or a merge began or ended).
    fn refresh_conflicts(&mut self) {
        if let Some(open) = self.three_way().map(|three| three.merge().open_count()) {
            // They are not in the text here, and what was decided about them may be all that changed.
            self.conflict_count = open;
            self.canvas.conflicts.clear();
            self.canvas.shows_revert_buttons = false;
            return;
        }
        let looks = self.request.as_ref().is_some_and(|r| {
            (r.kind == Some(ChangeKind::Conflicted) && matches!(r.source, Source::Worktree { .. }))
                || (self.is_merging && (r.is_against_head() || r.is_staged()))
        });
        let blocks = match self.document() {
            Some(d) if looks && !d.is_plain_file && matches!(d.content, Content::Text) => ConflictBlock::find(d.right.lines()),
            _ => Vec::new(),
        };
        self.conflict_count = blocks.len();
        self.canvas.conflicts = if self.shows_conflicts() { blocks } else { Vec::new() };
        self.canvas.shows_revert_buttons = self.can_revert_hunks();
    }

    /// Replaces conflict `index` with HEAD's lines, the incoming ones, or both: an edit of the text, which Ctrl+Z
    /// takes back.
    pub fn resolve_conflict(&mut self, index: usize, choice: ConflictChoice) {
        if self.canvas.editor.is_none() {
            let reason = self.read_only_reason.clone().unwrap_or_else(|| l("This file cannot be edited here", "这个文件无法在这里编辑"));
            toast(&mut self.events, reason);
            return;
        }
        self.canvas.commit_composition();
        let Some(doc) = self.document() else { return };
        let lines = doc.right.lines();
        let blocks = ConflictBlock::find(lines);
        let Some(block) = blocks.get(index).copied() else { return };
        let Some((from, to, text)) = text_editing::edit_of_rows(lines, block.start..block.end + 1, &block.resolution(choice, lines), false) else { return };
        self.canvas.apply_command_edit(from, to, &text, Some(from));
        self.update_dirty();
        self.schedule_diff();
        self.refresh_conflicts();
        self.save_edits();
    }

    // MARK: Rolling back a change

    /// Puts change `index` back the way the left side has it, as an edit of the text (Ctrl+Z in the editor takes it
    /// back), and writes the file. Returns false when it could not be done or written.
    pub fn revert_hunk_in_editor(&mut self, index: usize) -> bool {
        if self.canvas.editor.is_none() {
            return false;
        }
        self.canvas.commit_composition();
        let Some(doc) = self.document() else { return false };
        let Some(hunk) = doc.hunks().get(index).cloned() else { return false };
        let (left, right) = (doc.left.lines(), doc.right.lines());
        // With an empty line left that is one of the file's, the change is not all of the other side.
        let right_is_empty = right.len() == 1 && right[0].is_empty() && hunk.left_count == left.len();
        let edit = text_editing::edit_of_rows(right, hunk.right_start..hunk.right_end(), &left[hunk.left_start..hunk.left_end()], right_is_empty);
        let Some((from, to, text)) = edit else { return false };
        let at_end = hunk.right_end() >= right.len() || hunk.left_end() >= left.len();
        self.canvas.apply_command_edit(from, to, &text, Some(from));
        // At the end of the file, whether it ends with a line break is part of the change too.
        if at_end {
            if let Some(editor) = self.canvas.editor.as_mut() {
                if let Some(base) = editor.base.clone() {
                    let last = text_codec::decode_for_editing(&base).map_or(base.last() == Some(&b'\n'), |t| t.format.final_newline);
                    editor.set_final_newline(last);
                }
            }
        }
        self.update_dirty();
        self.schedule_diff();
        self.save_edits()
    }

    /// Whether the text on screen is, byte for byte, its left side (a change rolled back was the last one).
    pub fn text_matches_base(&self) -> bool {
        let (Some(editor), Some(doc)) = (self.canvas.editor.as_ref(), self.document()) else { return false };
        match (&editor.base, editor.is_dirty(), editor.encoded(doc)) {
            (Some(base), false, Some(data)) => data == *base,
            _ => false,
        }
    }

    /// The toast's Undo after a change was rolled back in the editor.
    pub fn undo_in_editor(&mut self) {
        if self.canvas.editor.is_none() {
            return;
        }
        self.canvas.undo();
        self.did_edit();
        self.save_edits();
        self.events.push(ViewerEvent::FocusCanvas);
    }

    // MARK: Annotate

    pub fn toggle_annotate(&mut self) {
        self.annotating = !self.annotating;
        if self.annotating {
            self.load_annotations(true);
        } else {
            self.blame_at = None;
            self.blame_generation += 1;
            self.is_blaming = false;
            self.annotation_columns = None;
            self.canvas.set_annotations(None);
        }
    }

    /// Whether the file on screen can be annotated: it has commits, and the side shown exists.
    pub fn can_annotate(&self) -> bool {
        self.blame_target().is_some()
    }

    /// What `git blame` reads for the document on screen: the file in the working tree (rev None) or in a commit.
    fn blame_target(&self) -> Option<(String, Option<String>)> {
        let request = self.request.as_ref()?;
        let is_none = |d: &DiffDocument| d.is_submodule || d.three_way.is_some();
        if self.is_loading || !self.is_text_document() || self.loose || self.document().is_some_and(is_none) {
            return None;
        }
        match &request.source {
            Source::File => Some((request.path.clone(), None)),
            Source::Worktree { .. } => {
                // A file never committed has nothing to tell; one added since the commit compared with may well have.
                if matches!(request.kind, Some(ChangeKind::Deleted) | Some(ChangeKind::Untracked)) {
                    return None;
                }
                if request.is_against_head() && request.kind == Some(ChangeKind::Added) {
                    return None;
                }
                Some((request.path.clone(), None))
            }
            Source::Commit { hash, .. } => {
                if request.kind == Some(ChangeKind::Deleted) {
                    return None;
                }
                Some((request.path.clone(), Some(hash.clone())))
            }
            Source::Revision { hash } => Some((request.path.clone(), Some(hash.clone()))),
            // The index's version is in no commit and in no file to read.
            Source::Staged { .. } | Source::Folders { .. } | Source::Turn(_) => None,
        }
    }

    /// Runs `git blame` for the document on screen and shows the result, unless the text changed meanwhile.
    /// `explicit`: the user just asked; say so when there is nothing to show.
    pub fn load_annotations(&mut self, explicit: bool) {
        self.blame_at = None;
        let Some(request) = self.request.clone() else { return };
        if !self.annotating || self.document().is_none() {
            return;
        }
        self.blame_generation += 1;
        let Some((path, rev)) = self.blame_target() else {
            self.canvas.set_annotations(None);
            self.is_blaming = false;
            if explicit && matches!(request.kind, Some(ChangeKind::Untracked) | Some(ChangeKind::Added)) {
                toast(&mut self.events, l("Not committed yet · nothing to annotate", "这个文件还没有提交过 · 没有可追溯的记录"));
            }
            return;
        };
        // Blame reads the file on disk, so what was typed goes there first.
        if rev.is_none() && self.is_dirty && !self.save_edits() {
            return;
        }
        let line_count = self.document().map_or(0, |d| d.right.len());
        if self.canvas.annotations().is_none() {
            if let Some(columns) = self.annotation_columns {
                self.canvas.set_annotations(Some(LineAnnotations::placeholder(columns, line_count)));
            }
        }
        let edits = self.canvas.edit_count;
        let generation = self.blame_generation;
        self.is_blaming = true;
        let started = Instant::now();
        let root = request.root.clone();
        self.jobs.spawn(
            move || history::blame(&path, rev.as_deref(), &root).ok(),
            move |viewer: &mut Viewer, blame| {
                if viewer.blame_generation != generation || viewer.request.as_ref() != Some(&request) {
                    return;
                }
                viewer.is_blaming = false;
                // Typed meanwhile: the annotations already follow the typing, and the next save reads the blame again.
                if viewer.canvas.edit_count != edits {
                    return;
                }
                let Some(blame) = blame else {
                    viewer.canvas.set_annotations(None);
                    if explicit {
                        toast(&mut viewer.events, l("Could not annotate this file", "无法追溯这个文件"));
                    }
                    return;
                };
                let line_count = viewer.document().map_or(0, |d| d.right.len());
                let annotations = LineAnnotations::from_blame(&blame, line_count);
                viewer.annotation_columns = Some(annotations.columns);
                viewer.canvas.set_annotations(Some(annotations));
                viewer.blame_milliseconds = started.elapsed().as_secs_f64() * 1000.0;
            },
        );
    }
}

/// What tells whether the file (or the base) changed since it was read: its date and size, and the base.
fn signature(request: &DiffRequest, base: Option<&str>) -> String {
    if crate::core::ssh::is_remote(&request.root) {
        // On another computer (#13): what the last refresh found there, never a look over the network from here.
        let stamp = crate::core::host::remote_stamp(&request.root, &request.path).unwrap_or_else(|| "remote".into());
        return format!("{stamp}|{}", base.unwrap_or(""));
    }
    let path = diff::join_repo_path(&request.root, &request.path);
    let (modified, size) = match std::fs::metadata(&path) {
        Ok(m) => (m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos()), m.len() as i64),
        Err(_) => (0, -1),
    };
    format!("{modified}|{size}|{}", base.unwrap_or(""))
}

fn read_file(path: &Path) -> Option<Vec<u8>> {
    if path.is_dir() {
        return None;
    }
    std::fs::read(path).ok()
}

/// Every occurrence of `query` in `line`, as byte ranges; case-insensitive compares character by character.
pub fn find_all(line: &str, query: &str, insensitive: bool) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    if !insensitive {
        let mut from = 0;
        while let Some(at) = line[from..].find(query) {
            let start = from + at;
            out.push(start..start + query.len());
            from = start + query.len().max(1);
            if from > line.len() {
                break;
            }
        }
        return out;
    }
    let needle: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    let mut start = 0;
    while start < line.len() {
        // Match lowercased characters of the line against the lowercased query.
        let mut matched = 0;
        let mut end = start;
        let mut chars = line[start..].char_indices();
        'outer: for (offset, c) in chars.by_ref() {
            for lc in c.to_lowercase() {
                if matched < needle.len() && needle[matched] == lc {
                    matched += 1;
                } else {
                    matched = usize::MAX;
                    break 'outer;
                }
            }
            if matched == needle.len() {
                end = start + offset + c.len_utf8();
                break;
            }
        }
        if matched == needle.len() {
            out.push(start..end);
            start = end;
        } else {
            start += line[start..].chars().next().map_or(1, |c| c.len_utf8());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::diff::TextBuffer;

    #[test]
    fn smart_case_find() {
        assert_eq!(find_all("Foo foo FOO", "foo", true), vec![0..3, 4..7, 8..11]);
        assert_eq!(find_all("Foo foo FOO", "Foo", false), vec![0..3]);
        assert_eq!(find_all("中文 中文", "中文", true), vec![0..6, 7..13]);
        assert_eq!(find_all("aaa", "aa", false), vec![0..2]);
        assert!(find_all("abc", "", true).is_empty());
    }

    /// Markdown (#42) opens as it reads, a comparison of it as text; each keeps the view last picked for it, and
    /// the rendered view exists only while something is shown in it.
    #[test]
    fn markdown_is_shown_as_it_reads_or_as_text() {
        let request = |path: &str| DiffRequest {
            root: PathBuf::from("/nowhere"),
            path: path.to_string(),
            old_path: None,
            kind: None,
            source: Source::File,
            ignore_whitespace: false,
            index_version: None,
        };
        let doc = |plain: bool| {
            let lines = vec!["# Title".to_string(), String::new(), "Text.".to_string()];
            let mut doc = DiffDocument::new(TextBuffer::new(Vec::new()), TextBuffer::new(lines), Vec::new(), crate::core::syntax::detect("a.md"));
            doc.is_plain_file = plain;
            doc
        };
        let theme = crate::theme::Theme::new(crate::theme_file::builtin("default").unwrap(), false, 13.0, 13.0);
        let mut viewer = Viewer { request: Some(request("docs/guide.md")), ..Default::default() };
        viewer.apply(doc(true), false);
        assert_eq!(viewer.markdown_mode, Some(MarkdownMode::Rendered));
        viewer.prepare_markdown(&theme);
        assert!(viewer.markdown.is_some());

        // The same file read again keeps its view (and so its caret and where it was scrolled to).
        let view = viewer.markdown.as_deref().map(|v| v as *const MarkdownView);
        viewer.apply(doc(true), true);
        viewer.prepare_markdown(&theme);
        assert_eq!(viewer.markdown.as_deref().map(|v| v as *const MarkdownView), view);

        // A comparison is text until asked otherwise, and remembers what was asked.
        viewer.request = Some(request("README.md"));
        viewer.apply(doc(false), false);
        assert_eq!(viewer.markdown_mode, Some(MarkdownMode::Source));
        viewer.prepare_markdown(&theme);
        assert!(viewer.markdown.is_none());
        assert_eq!(viewer.set_markdown_mode(MarkdownMode::Split), Some(false));
        viewer.prepare_markdown(&theme);
        assert!(viewer.markdown.is_some());
        viewer.request = Some(request("docs/guide.md"));
        viewer.apply(doc(true), false);
        assert_eq!(viewer.markdown_mode, Some(MarkdownMode::Rendered));
        viewer.request = Some(request("CHANGELOG.markdown"));
        viewer.apply(doc(false), false);
        assert_eq!(viewer.markdown_mode, Some(MarkdownMode::Split));
        assert_eq!(viewer.markdown_views, (MarkdownMode::Rendered, MarkdownMode::Split));

        // Any other file is text, with nothing to switch and no view kept for it.
        viewer.request = Some(request("src/main.rs"));
        viewer.apply(doc(true), false);
        assert_eq!(viewer.markdown_mode, None);
        assert_eq!(viewer.set_markdown_mode(MarkdownMode::Rendered), None);
        viewer.prepare_markdown(&theme);
        assert!(viewer.markdown.is_none());

        // A link leads to the web or to a file of the repository.
        viewer.request = Some(request("docs/guide.md"));
        viewer.events.clear();
        viewer.open_markdown_link("../README.md#install");
        viewer.open_markdown_link("https://example.com");
        viewer.open_markdown_link("#top");
        let led: Vec<String> = viewer
            .events
            .iter()
            .filter_map(|event| match event {
                ViewerEvent::OpenRepositoryFile(path) => Some(format!("file {path}")),
                ViewerEvent::OpenAddress(address) => Some(format!("address {address}")),
                _ => None,
            })
            .collect();
        assert_eq!(led, ["file README.md", "address https://example.com"]);
    }

    /// Another commit checked out in a submodule (#170) shows in no date or size of a file: the diff on screen follows.
    #[test]
    fn a_submodule_on_screen_follows_its_commit() {
        if !crate::core::git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let git = |at: &str, args: &[&str]| {
            let identity = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "-c", "protocol.file.allow=always"];
            std::fs::create_dir_all(base.join(at)).unwrap();
            let output = crate::core::git::cmd(&base.join(at), identity.iter().chain(args).copied()).run().unwrap();
            String::from_utf8_lossy(&output).trim().to_string()
        };
        git("core", &["init", "-q", "-b", "main"]);
        let steps: Vec<String> = (0..3)
            .map(|_| {
                git("core", &["commit", "-q", "--allow-empty", "-m", "Step"]);
                git("core", &["rev-parse", "HEAD"])
            })
            .collect();
        git("app", &["init", "-q", "-b", "main"]);
        git("app", &["submodule", "add", "-q", "../core", "lib"]);
        git("app", &["commit", "-q", "-m", "With the library"]);
        git("app/lib", &["checkout", "-q", "--detach", &steps[0]]);

        let mut viewer = Viewer::default();
        viewer.open(
            DiffRequest {
                root: base.join("app"),
                path: "lib".to_string(),
                old_path: None,
                kind: Some(ChangeKind::Modified),
                source: Source::Worktree { base: "HEAD".to_string() },
                ignore_whitespace: false,
                index_version: None,
            },
            None,
            false,
        );
        let shown = |viewer: &Viewer| {
            let doc = viewer.document()?;
            Some((doc.left.lines().first()?.clone(), doc.right.lines().first()?.clone()))
        };
        let sides = |step: usize| Some((format!("Subproject commit {}", steps[2]), format!("Subproject commit {}", steps[step])));
        let settle = |viewer: &mut Viewer, step: usize| {
            for _ in crate::patience() {
                viewer.tick();
                if !viewer.is_loading && shown(viewer) == sides(step) {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("still {:?}", shown(viewer));
        };
        settle(&mut viewer, 0);
        assert!(!viewer.can_revert_hunks() && !viewer.can_annotate() && viewer.editor().is_none());

        // The same answer leaves what is on screen, with what is selected in it.
        let generation = viewer.load_generation;
        viewer.reload_if_stale(None);
        for _ in 0..40 {
            viewer.tick();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(viewer.load_generation, generation);

        git("app/lib", &["checkout", "-q", "--detach", &steps[1]]);
        viewer.reload_if_stale(None);
        settle(&mut viewer, 1);
    }

    /// What cannot be read is not taken for what is not there (#172): without its committed version a changed file showed
    /// whole, as a new one, until another file had been looked at. The same cases as in the Mac app's `UnreadFileTests`.
    #[test]
    fn a_file_that_could_not_be_read_is_read_again() {
        if !crate::core::git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let git = |args: &[&str]| {
            let identity = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"];
            let output = crate::core::git::cmd(&root, identity.iter().chain(args).copied()).run().unwrap();
            String::from_utf8_lossy(&output).trim().to_string()
        };
        let notes = root.join("notes.txt");
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(&notes, "one\ntwo\nthree\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "Start"]);
        let first = git(&["rev-parse", "HEAD"]);
        std::fs::write(&notes, "one\ntwo, changed\nthree\n").unwrap();
        let request = |source: Source| DiffRequest {
            root: root.clone(),
            path: "notes.txt".to_string(),
            old_path: None,
            kind: Some(ChangeKind::Modified),
            source,
            ignore_whitespace: false,
            index_version: None,
        };
        let local = || request(Source::Worktree { base: "HEAD".to_string() });
        let settled = |viewer: &mut Viewer| {
            for _ in crate::patience() {
                viewer.tick();
                if !viewer.is_loading {
                    let doc = viewer.document().expect("a document");
                    return match &doc.content {
                        Content::Text => format!("{} lines, -{} +{}", doc.right.lines().len(), doc.deletions(), doc.additions()),
                        _ => "not read".to_string(),
                    };
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            panic!("still loading");
        };

        // The branch cannot be read for a moment, as when something writes it.
        let (branch, away) = (root.join(".git/refs/heads/main"), root.join(".git/away"));
        let mut viewer = Viewer::default();
        std::fs::rename(&branch, &away).unwrap();
        viewer.open(local(), None, false);
        assert_eq!(settled(&mut viewer), "not read");
        viewer.reload_if_stale(None);
        assert_eq!(settled(&mut viewer), "not read");
        std::fs::rename(&away, &branch).unwrap();
        viewer.reload_if_stale(None);
        assert_eq!(settled(&mut viewer), "3 lines, -1 +1");

        // Already on screen, it stays there until it can be read again.
        std::fs::rename(&branch, &away).unwrap();
        std::fs::write(&notes, "one\ntwo, changed\nthree\nfour\n").unwrap();
        viewer.reload_if_stale(None);
        assert_eq!(settled(&mut viewer), "3 lines, -1 +1");
        std::fs::rename(&away, &branch).unwrap();
        viewer.reload_if_stale(None);
        assert_eq!(settled(&mut viewer), "4 lines, -1 +2");

        // A commit's change is asked for again too, though a commit never changes.
        git(&["commit", "-q", "-a", "-m", "More"]);
        let second = git(&["rev-parse", "HEAD"]);
        let version = git(&["rev-parse", &format!("{first}:notes.txt")]);
        let object = root.join(".git/objects").join(&version[..2]).join(&version[2..]);
        let commit = || request(Source::Commit { hash: second.clone(), parent: Some(first.clone()) });
        std::fs::rename(&object, &away).unwrap();
        viewer.open(commit(), None, false);
        assert_eq!(settled(&mut viewer), "not read");
        std::fs::rename(&away, &object).unwrap();
        viewer.open(commit(), None, false);
        assert_eq!(settled(&mut viewer), "4 lines, -1 +2");

        // Nobody asks: it is read again by itself, where the message is and where the file is on screen already.
        let by_itself = |viewer: &mut Viewer, expected: &str| {
            let started = Instant::now();
            while settled(viewer) != expected {
                assert!(started.elapsed() < crate::PATIENCE, "still {}", settled(viewer));
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        std::fs::rename(&branch, &away).unwrap();
        std::fs::write(&notes, "one\ntwo\nthree\nfour, changed\n").unwrap();
        viewer.open(local(), None, false);
        assert_eq!(settled(&mut viewer), "not read");
        std::fs::rename(&away, &branch).unwrap();
        by_itself(&mut viewer, "4 lines, -2 +2");
        std::fs::rename(&branch, &away).unwrap();
        std::fs::write(&notes, "one\n").unwrap();
        viewer.reload_if_stale(None);
        assert_eq!(settled(&mut viewer), "4 lines, -2 +2");
        std::fs::rename(&away, &branch).unwrap();
        by_itself(&mut viewer, "1 lines, -3 +0");
        assert!(viewer.unread_at.is_none() && viewer.unread_tries == 0);

        // What the commit really does not have is new, whatever the list said.
        std::fs::write(root.join("new.txt"), "new\n").unwrap();
        viewer.open(DiffRequest { path: "new.txt".to_string(), ..local() }, None, false);
        assert_eq!(settled(&mut viewer), "1 lines, -0 +1");
    }

    /// A file written again while its diff was being made, by a tool that empties it first, say: what was read is old by
    /// the time it shows, so the next look reads it again (#172).
    #[test]
    fn a_file_written_while_it_is_read_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::write(root.join("notes.txt"), "").unwrap();
        let mut viewer = Viewer::default();
        let request = DiffRequest {
            root: root.clone(),
            path: "notes.txt".to_string(),
            old_path: None,
            kind: None,
            source: Source::File,
            ignore_whitespace: false,
            index_version: None,
        };
        viewer.open(request, None, false);
        // Long enough for the empty file to be read, not yet shown.
        std::thread::sleep(std::time::Duration::from_millis(250));
        std::fs::write(root.join("notes.txt"), "one\ntwo\n").unwrap();
        let settle = |viewer: &mut Viewer| {
            for _ in crate::patience() {
                viewer.tick();
                if !viewer.is_loading {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        };
        settle(&mut viewer);
        viewer.reload_if_stale(None);
        settle(&mut viewer);
        assert_eq!(viewer.document().unwrap().right.lines(), ["one", "two"]);
    }

    /// Conflict markers in a file that git takes for resolved, because it was `git add`ed with them (D#156): until the
    /// merge is done they get their buttons all the same. The same cases as in `MergeConflictTests.swift`.
    #[test]
    fn a_file_added_with_its_markers_keeps_the_buttons() {
        use crate::app::project::Project;
        use crate::app::settings::Settings;
        use crate::app::App;
        use crate::core::git::Stage;
        if !crate::core::git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let git = |args: &[&str]| crate::core::git::cmd(&root, args.iter().copied()).run().is_ok();
        let story = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";
        let commit = |text: &str, message: &str| {
            std::fs::write(root.join("story.txt"), text).unwrap();
            assert!(git(&["add", "-A"]) && git(&["commit", "-q", "-m", message]));
        };
        assert!(git(&["init", "-q", "-b", "main"]));
        for (key, value) in [
            ("user.name", "Test Author"),
            ("user.email", "test@example.com"),
            ("commit.gpgsign", "false"),
            ("merge.conflictStyle", "merge"),
            ("core.autocrlf", "false"),
        ] {
            assert!(git(&["config", key, value]));
        }
        commit(story, "Start");
        assert!(git(&["checkout", "-q", "-b", "other"]));
        commit(&story.replace("two", "two of theirs").replace("eight", "eight of theirs"), "Theirs");
        assert!(git(&["checkout", "-q", "main"]));
        commit(&story.replace("two", "two of ours").replace("eight", "eight of ours"), "Ours");
        assert!(!git(&["merge", "-q", "other"]), "it stops at the conflicts");

        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        // In two panes: three (#178) have no use for the markers.
        app.viewer.three_pane_merge = false;
        app.projects = vec![Project::new(1, root.clone())];
        app.next_project_id = 2;
        app.selected = Some(1);
        let settle = |app: &mut App, what: &str, done: &dyn Fn(&App) -> bool| {
            app.projects[0].refresh();
            for _ in crate::patience() {
                app.tick();
                app.drain_events();
                if !app.projects[0].is_refreshing && !app.is_applying_edit {
                    app.sync_viewer();
                    if !app.viewer.is_loading && app.viewer.document().is_some() && done(app) {
                        return;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("{what}: {:?}, {} conflicts", app.viewer.request, app.viewer.conflict_count);
        };

        // As git left it: a conflict, also with none of its markers left.
        settle(&mut app, "in conflict", &|app| app.viewer.conflict_count == 2);
        assert_eq!(app.viewer.request.as_ref().unwrap().kind, Some(ChangeKind::Conflicted));
        assert!(app.viewer.shows_conflicts() && app.viewer.canvas.conflicts.len() == 2);

        // With the staging area (#35) the staged half cannot be typed in: it says so, and leads to the one that can.
        assert!(git(&["add", "story.txt"]));
        app.set_staging_area(true);
        settle(&mut app, "staged", &|app| app.viewer.shows_staged_conflicts());
        assert!(!app.viewer.shows_conflicts() && app.viewer.canvas.conflicts.is_empty());
        app.unstage_to_resolve("story.txt", 1);
        settle(&mut app, "unstaged", &|app| app.viewer.shows_conflicts());
        assert!(!app.viewer.shows_staged_conflicts());
        assert_eq!(app.projects[0].changes().iter().map(|c| c.stage).collect::<Vec<_>>(), [Some(Stage::Unstaged)]);

        // Without it the file is a changed one, resolved as far as git knows.
        app.set_staging_area(false);
        settle(&mut app, "a changed file", &|app| app.viewer.shows_conflicts() && app.projects[0].changes()[0].stage.is_none());
        assert_eq!(app.viewer.request.as_ref().unwrap().kind, Some(ChangeKind::Modified));
        assert!(app.viewer.canvas.conflicts.len() == 2 && !app.viewer.can_revert_hunks());
        app.viewer.resolve_conflict(0, ConflictChoice::Theirs);
        assert!(app.viewer.conflict_count == 1 && app.viewer.shows_conflicts());
        app.viewer.resolve_conflict(0, ConflictChoice::Both);
        assert!(app.viewer.conflict_count == 0 && !app.viewer.shows_conflicts(), "nothing left to say");
        let resolved = story.replace("two", "two of theirs").replace("eight", "eight of ours\neight of theirs");
        assert_eq!(std::fs::read_to_string(root.join("story.txt")).unwrap(), resolved);
        settle(&mut app, "resolved", &|app| app.viewer.can_revert_hunks() && app.viewer.canvas.shows_revert_buttons);
        // Taken back in the editor, the last one is there again.
        app.viewer.undo_in_editor();
        assert!(app.viewer.conflict_count == 1 && !app.viewer.canvas.shows_revert_buttons);

        // With the merge over, markers are text.
        assert!(git(&["merge", "--quit"]));
        settle(&mut app, "after the merge", &|app| !app.viewer.is_merging);
        assert!(!app.viewer.shows_conflicts() && app.viewer.canvas.conflicts.is_empty() && app.viewer.can_revert_hunks());
    }
}
