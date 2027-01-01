//! Search Everywhere / Go to File / Find Action / Recent Files, the branch and stash pickers that share the list, and
//! Find in Files.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::commands::{belongs, commands, english_titles, found};
use super::project::ProjectId;
use super::project_scripts::ProjectScript;
use super::{App, Popup};
use crate::canvas::{CodeCanvas, InitialPosition, Mode};
use crate::core::diff::{self, Content, DiffRequest, Side, Source};
use crate::core::fuzzy;
use crate::core::typed_path::{self, Listing, Place, TypedPath};
use crate::core::git::{self, CancelToken, ChangeKind, Commit, GrepHit, GrepOptions};
use crate::core::history::{self, GitRef, RefKind};
use crate::core::history_edits::{self, MergeOptions, StashEntry};
use crate::core::remote::{self, RemoteBranch};
use crate::core::{host, ssh};
use super::push_targets::{new_remote_branches, RemoteBranchUse};
use crate::core::lang::{is_chinese, l, speaking};
use crate::core::lf;
use crate::icons::Icon;
use crate::text_field::TextField;
use crate::widgets::Scroll;

// MARK: - Quick open

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuickOpenMode {
    All,
    Projects,
    Files,
    Actions,
    Recent,
    /// The branches and tags to compare the working tree with (Compare with Branch…).
    Branches,
    /// The stash list.
    Stashes,
    /// The branches to merge into the current one (Git ▸ Merge…, #133).
    Merge,
    /// Where to push to or pull from (#143).
    RemoteBranches,
}

impl QuickOpenMode {
    pub const TABS: [Self; 4] = [Self::All, Self::Projects, Self::Files, Self::Actions];

    /// A picker of branches, rather than of files or actions.
    fn lists_branches(self) -> bool {
        matches!(self, QuickOpenMode::Branches | QuickOpenMode::Merge | QuickOpenMode::RemoteBranches)
    }
}

#[derive(Clone, Debug)]
pub enum QuickItem {
    /// `positions` are the matched bytes of its name.
    Project { project: ProjectId, positions: Vec<usize> },
    File { project: ProjectId, path: String, positions: Vec<usize>, kind: Option<ChangeKind> },
    /// A folder, or a file git ignores.
    Place { project: ProjectId, place: Place },
    /// `english`: the name it was found by, where that is not the one on screen.
    Action { id: &'static str, title: String, english: Option<String>, shortcut: String, icon: Icon },
    /// A script of the current project, to run (#121).
    Script { script: ProjectScript, title: String, english: Option<String> },
    /// A branch or tag to compare with; `positions` are the matched bytes of its short name.
    Ref { r: GitRef, positions: Vec<usize> },
    /// Whatever was typed, taken as a commit to compare with.
    Revision(String),
    /// A stash, to look at; `positions` are the matched bytes of its title.
    Stash { entry: StashEntry, positions: Vec<usize> },
    /// Stash Changes…, at the top of the stash list.
    StashChanges { count: usize },
    /// A branch the remote does not have yet, to push to (#143).
    NewRemoteBranch(RemoteBranch),
}

impl QuickItem {
    /// What tells a row from the others in a list made again.
    fn key(&self) -> Option<(ProjectId, String)> {
        match self {
            QuickItem::File { project, path, .. } | QuickItem::Place { project, place: Place { path, .. } } => Some((*project, path.clone())),
            // No path holds a null character.
            QuickItem::Project { project, .. } => Some((*project, "\0".into())),
            QuickItem::Action { id, .. } => Some((ProjectId::MAX, id.to_string())),
            _ => None,
        }
    }
}

/// A folder of this computer as a path is typed: with "/", and without the start Windows gives a resolved one.
fn local_text(path: &std::path::Path) -> String {
    let text = path.to_string_lossy();
    if !cfg!(windows) {
        return text.into_owned();
    }
    let text = text.replace('\\', "/");
    match text.strip_prefix("//?/") {
        Some(rest) => rest.strip_prefix("UNC/").map_or_else(|| rest.to_string(), |share| format!("//{share}")),
        None => text,
    }
}

/// A branch, tag or commit to compare.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Compared {
    /// A full ref name, a hash, or a commit as it was typed.
    pub name: String,
    /// "main", "v1.0", "a1b2c3d".
    pub title: String,
    /// Here or on a remote. Two branches are compared from where they forked, a tag or a commit as it stands.
    pub is_branch: bool,
}

impl From<GitRef> for Compared {
    fn from(r: GitRef) -> Compared {
        Compared { name: r.name, title: r.short_name, is_branch: r.kind != RefKind::Tag }
    }
}

impl From<&Commit> for Compared {
    fn from(commit: &Commit) -> Compared {
        Compared { name: commit.hash.clone(), title: commit.short_hash(), is_branch: false }
    }
}

pub struct QuickOpen {
    pub scope: QuickOpenMode,
    /// What `Branches` finds something to compare with: what "Compare with Branch…" was chosen on, or None for the working
    /// tree. Each opening says it anew.
    pub compared: Option<Compared>,
    pub field: TextField,
    pub items: Vec<QuickItem>,
    pub selected: usize,
    pub is_indexing: bool,
    /// The path typed is in none of the projects.
    pub is_outside: bool,
    pub scroll: Scroll,
    /// Scroll the selected row into view at the next draw.
    pub reveal: bool,
    generation: u64,
    /// What git ignores in the projects searched, read once each time the window opens; None while it is being read.
    ignored: HashMap<ProjectId, Option<Arc<Vec<String>>>>,
    /// The files searched last, and their folders.
    folders: Option<(Arc<Vec<String>>, Arc<Vec<String>>)>,
    /// The search on screen, while what git ignores is being read for it.
    waiting: Option<FileSearch>,
    /// The branches and tags offered for comparing, read as the picker opens.
    refs: Option<Vec<GitRef>>,
    /// The stash list, read as it opens.
    stashes: Option<Vec<StashEntry>>,
    /// Git ▸ Merge…'s boxes (#133), kept while DiffCode runs, as the IDE's dialog keeps them.
    pub merge_options: MergeOptions,
    /// The branch Git ▸ Merge… merges into, for its header.
    pub merge_target: String,
    /// What a remote branch is picked for, and the project it is in, which need not be the one shown (#143).
    pub remote_use: RemoteBranchUse,
    pub remote_project: Option<ProjectId>,
    remotes: Vec<String>,
}

impl Default for QuickOpen {
    fn default() -> Self {
        QuickOpen {
            compared: None,
            scope: QuickOpenMode::All,
            field: TextField::new(),
            items: Vec::new(),
            selected: 0,
            is_indexing: false,
            is_outside: false,
            scroll: Scroll::default(),
            reveal: false,
            generation: 0,
            ignored: HashMap::new(),
            folders: None,
            waiting: None,
            refs: None,
            stashes: None,
            merge_options: MergeOptions::default(),
            merge_target: String::new(),
            remote_use: RemoteBranchUse::Pull,
            remote_project: None,
            remotes: Vec::new(),
        }
    }
}

/// Splits a trailing ":123" line number off the query.
fn parse_query(raw: &str) -> (String, Option<usize>) {
    let (text, line) = typed_path::without_line(raw.trim());
    (text.to_string(), line)
}

/// The most projects listed among files and actions.
const PROJECTS_IN_ALL: usize = 3;

/// A search for files and folders in one project.
#[derive(Clone)]
struct FileSearch {
    generation: u64,
    project: ProjectId,
    /// Its text is the path in the project.
    typed: TypedPath,
    /// The path typed is in this project, rather than in none.
    is_held: bool,
    files: Arc<Vec<String>>,
    kinds: Arc<HashMap<String, ChangeKind>>,
    /// The projects found, and whether they come before the files.
    projects: (Vec<QuickItem>, bool),
    actions: Vec<QuickItem>,
    ignored: Option<Arc<Vec<String>>>,
    on_disk: Option<Place>,
    /// Rows of this search are up already, and are made again with what took longer to find.
    is_again: bool,
}

/// What Git ▸ Merge… offers (#133): the branches but the current one, as the IDE's dialog lists them; favourites (the
/// Git graph's stars, main and master unless unstarred) first, then local branches, then remote ones, each most recent
/// first (as `refs` come). Tags and commits are typed.
pub fn merge_candidates(refs: Vec<GitRef>, favorites: &HashMap<String, bool>) -> Vec<GitRef> {
    let favorite = |r: &GitRef| {
        if let Some(choice) = favorites.get(&r.name) {
            return *choice;
        }
        let path = match r.kind {
            RefKind::Remote => r.name.strip_prefix("refs/remotes/").and_then(|p| p.split_once('/')).map(|(_, name)| name),
            _ => r.name.strip_prefix("refs/heads/"),
        };
        matches!(path, Some("main" | "master"))
    };
    let mut list: Vec<(usize, bool, GitRef)> = refs
        .into_iter()
        .filter(|r| r.kind != RefKind::Tag && !(r.kind == RefKind::Local && r.is_head))
        .enumerate()
        .map(|(i, r)| (i, favorite(&r), r))
        .collect();
    list.sort_by(|(ia, fa, a), (ib, fb, b)| fb.cmp(fa).then((a.kind != RefKind::Local).cmp(&(b.kind != RefKind::Local))).then(ia.cmp(ib)));
    list.into_iter().map(|(_, _, r)| r).collect()
}

impl App {
    pub fn show_quick_open(&mut self, scope: QuickOpenMode) {
        self.open_quick_open(scope, None);
    }

    fn open_quick_open(&mut self, scope: QuickOpenMode, compared: Option<Compared>) {
        let q = &mut self.quick_open;
        q.compared = compared;
        q.scope = scope;
        // Like the IDE, reopening keeps the previous query selected so typing replaces it.
        if !matches!(scope, QuickOpenMode::All | QuickOpenMode::Projects | QuickOpenMode::Files) {
            q.field.set_text("");
        }
        q.field.select_all();
        if scope.lists_branches() {
            q.refs = None;
        }
        if scope == QuickOpenMode::Stashes {
            q.stashes = None;
        }
        q.ignored.clear();
        q.selected = 0;
        q.scroll = Scroll::default();
        self.present(Popup::QuickOpen);
        self.focus_request = Some(super::ids::popup_field());
        self.update_quick_open();
    }

    pub fn set_quick_open_scope(&mut self, scope: QuickOpenMode) {
        // With no project there are only actions to find.
        if scope != self.quick_open.scope && !self.has_no_projects() {
            self.quick_open.scope = scope;
            self.update_quick_open();
        }
    }

    /// Tab and Shift+Tab follow the tabs in the header.
    pub fn cycle_quick_open_scope(&mut self, delta: isize) {
        let tabs = QuickOpenMode::TABS;
        let Some(index) = tabs.iter().position(|s| *s == self.quick_open.scope) else { return };
        self.set_quick_open_scope(tabs[(index as isize + delta).rem_euclid(tabs.len() as isize) as usize]);
    }

    /// The projects that `text` finds, best first. On their own tab they are found as in the sidebar: by their group and by
    /// the folders they are in, too. Among files and actions, where it is mostly a file one is after, only by their name or
    /// their folder's, a few at the most, and without the one on screen, which has nowhere to go. They come first there
    /// (the bool) only when a name begins with what was typed.
    fn quick_projects(&self, text: &str) -> (Vec<QuickItem>, bool) {
        let places: HashMap<_, _> = self.projects.iter().enumerate().map(|(i, p)| (p.id, i)).collect();
        let listed = self.projects_as_listed();
        let listed = listed.iter().filter_map(|id| places.get(id).map(|&i| (i, &self.projects[i])));
        if text.is_empty() {
            return (listed.map(|(_, p)| QuickItem::Project { project: p.id, positions: Vec::new() }).collect(), true);
        }
        let is_all = self.quick_open.scope == QuickOpenMode::All;
        let found = if is_all { HashSet::new() } else { self.project_matches(text) };
        let shown = self.selected.filter(|_| self.group_in_view().is_none());
        let lower = text.to_lowercase();
        let query: Vec<_> = lower.bytes().filter(|&b| b != b' ').collect();
        let mut ranked = Vec::new();
        for (i, p) in listed {
            // Named in DiffCode (#127): found by its folder's name too.
            let names = [p.name.as_str(), p.folder_name.as_str()];
            if !(if is_all { Some(p.id) != shown && super::project_tree::matches(&names, text) } else { found.contains(&i) }) {
                continue;
            }
            let leads = names.iter().any(|name| name.to_lowercase().starts_with(&lower));
            let score = names.iter().filter_map(|name| fuzzy::match_path(&query, name, false)).map(|m| m.score).max();
            let positions = fuzzy::match_path(&query, &p.name, true).map_or_else(|| super::project_tree::match_positions(&p.name, text), |m| m.positions);
            ranked.push(((leads, score), QuickItem::Project { project: p.id, positions }));
        }
        ranked.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        if is_all {
            ranked.truncate(PROJECTS_IN_ALL);
        }
        let leads = ranked.first().is_some_and(|((leads, _), _)| *leads);
        (ranked.into_iter().map(|(_, item)| item).collect(), leads)
    }

    pub fn update_quick_open(&mut self) {
        self.quick_open.generation += 1;
        self.quick_open.is_indexing = false;
        self.quick_open.is_outside = false;
        self.quick_open.waiting = None;
        let generation = self.quick_open.generation;
        let scope = self.quick_open.scope;
        let (text, _) = parse_query(&self.quick_open.field.text);
        let current = self.selected;
        if scope.lists_branches() {
            self.update_branches(&text);
            return;
        }
        if scope == QuickOpenMode::Stashes {
            let typed = self.quick_open.field.text.trim().to_string();
            self.update_stashes(&typed);
            return;
        }
        if scope == QuickOpenMode::Projects {
            self.set_quick_items(self.quick_projects(&text).0, 0);
            return;
        }
        let projects = if scope == QuickOpenMode::All && !text.is_empty() { self.quick_projects(&text) } else { Default::default() };
        let actions = match scope {
            QuickOpenMode::Actions => self.actions(&text.to_lowercase()),
            QuickOpenMode::All if !text.is_empty() => self.actions(&text.to_lowercase()),
            _ => Vec::new(),
        };
        if scope == QuickOpenMode::Actions {
            self.set_quick_items(actions, 0);
            return;
        }
        let Some(id) = current else {
            self.set_quick_items([projects.0, actions].concat(), 0);
            return;
        };
        let project = self.project(id).expect("project");
        if text.is_empty() {
            // No query: recently viewed files first, then everything with local changes.
            let mut seen = HashSet::new();
            let mut list = Vec::new();
            for entry in &self.recent {
                let Some(owner) = self.project(entry.project) else { continue };
                if !(scope == QuickOpenMode::Recent || owner.id == id) {
                    continue;
                }
                if seen.insert((owner.id, entry.path.clone())) {
                    let kind = owner.changed_files().iter().find(|c| c.path == entry.path).map(|c| c.kind);
                    list.push(QuickItem::File { project: owner.id, path: entry.path.clone(), positions: Vec::new(), kind });
                }
            }
            for change in project.changed_files() {
                if seen.insert((id, change.path.clone())) {
                    list.push(QuickItem::File { project: id, path: change.path.clone(), positions: Vec::new(), kind: Some(change.kind) });
                }
            }
            list.truncate(60);
            // Ctrl+E then Enter flips to the previous file.
            let selected = if scope == QuickOpenMode::Recent && list.len() > 1 { 1 } else { self.quick_open.selected.min(list.len().saturating_sub(1)) };
            self.set_quick_items(list, selected);
            return;
        }
        let mut typed = TypedPath::new(&self.quick_open.field.text);
        // One in no project is searched for as it was typed: "/pay" finds src/pay.
        let held = self.holder(&typed, id);
        let is_held = held.is_some();
        let (id, path) = held.unwrap_or_else(|| (id, typed.text.clone()));
        typed.text = path;
        let actions = if typed.is_whole && is_held { Vec::new() } else { actions };
        let ignored = self.quick_open.ignored.get(&id).cloned().flatten();
        let is_indexing = self.project(id).expect("project").cached_files().is_none();
        // What was listed stays until the files are found, a moment later: a list that empties at every letter flickers, and
        // Enter would meet nothing. Where they are still to be read, over SSH say, the projects need not wait for them.
        if is_indexing {
            self.set_quick_items(projects.0.clone(), 0);
        }
        let project = self.project_mut(id).expect("project");
        let kinds = Arc::new(project.changed_files().iter().map(|c| (c.path.clone(), c.kind)).collect());
        project.with_files(move |p, files| {
            let search = FileSearch { generation, project: id, typed, is_held, files, kinds, projects, actions, ignored, on_disk: None, is_again: is_indexing };
            p.events.push(super::project::ProjectEvent::Callback(Box::new(move |app: &mut App| app.find_files(search))));
        });
        self.quick_open.is_indexing = is_indexing;
    }

    /// The project a typed path is in, and its path there: the one on screen unless it is a path into another. None for
    /// one that is in none.
    fn holder(&self, typed: &TypedPath, id: ProjectId) -> Option<(ProjectId, String)> {
        let project = self.project(id)?;
        let at = ssh::location(&project.url);
        let there = at.as_ref().map(|at| &at.target);
        if typed.is_whole {
            let path = typed_path::plain(&typed.text);
            let others = self.projects.iter().filter_map(|p| ssh::location(&p.url)).map(|at| at.target);
            return self
                .project_holding(&path, there)
                .or_else(|| there.and_then(|_| self.project_holding(&path, None)))
                .or_else(|| others.into_iter().find_map(|target| self.project_holding(&path, Some(&target))));
        }
        if !typed.text.contains('/') && typed.text != ".." {
            return Some((id, typed.text.clone()));
        }
        let root = at.as_ref().map_or_else(|| local_text(&project.url), |at| at.path.clone());
        let found = self.project_holding(&typed_path::plain(&format!("{root}/{}", typed.text)), there);
        // Another repository's own folder may as well be the beginning of a name.
        match found {
            Some((_, path)) if path.is_empty() && typed.text != ".." => Some((id, typed.text.clone())),
            found => found,
        }
    }

    /// The innermost project that holds `path`, a whole one on this computer or on `target`, and the path in it.
    fn project_holding(&self, path: &str, target: Option<&ssh::Target>) -> Option<(ProjectId, String)> {
        let search = |path: &str, real: bool| {
            let held = self.projects.iter().filter_map(|p| {
                let root = match (ssh::location(&p.url), target) {
                    (Some(at), Some(target)) if at.target == *target => at.path,
                    (None, None) if real => local_text(&std::fs::canonicalize(&p.url).ok()?),
                    (None, None) => local_text(&p.url),
                    _ => return None,
                };
                typed_path::below(&root, path).map(|inside| (p.id, inside))
            });
            held.min_by_key(|(id, inside)| (inside.len(), Some(*id) != self.selected))
        };
        search(path, false).or_else(|| {
            if target.is_some() {
                return None;
            }
            // By way of a link: /tmp/shop is /private/tmp/shop. One the path itself ends with is not followed.
            let (folder, name) = path.rsplit_once('/')?;
            let folder = std::fs::canonicalize(if folder.is_empty() { "/" } else { folder }).ok()?;
            search(&format!("{}/{name}", local_text(&folder).trim_end_matches('/')), true)
        })
    }

    fn find_files(&mut self, search: FileSearch) {
        if self.quick_open.generation != search.generation {
            return;
        }
        let known = self.quick_open.folders.as_ref().filter(|(files, _)| Arc::ptr_eq(files, &search.files)).map(|(_, folders)| folders.clone());
        self.jobs.spawn(
            move || {
                let folders = known.unwrap_or_else(|| Arc::new(typed_path::folders(&search.files)));
                let ignored = search.ignored.as_ref().map_or(&[][..], |list| list.as_slice());
                let listing = Listing { files: &search.files, folders: &folders, ignored };
                let places = typed_path::find(&search.typed, listing, search.on_disk.clone(), 80);
                (search, folders, places)
            },
            |app: &mut App, (search, folders, places)| app.show_found(search, folders, places),
        );
    }

    /// Lists what was found, and looks for what takes longer to find; the row picked meanwhile stays picked.
    fn show_found(&mut self, mut search: FileSearch, folders: Arc<Vec<String>>, places: Vec<Place>) {
        if self.quick_open.generation != search.generation {
            return;
        }
        let path = search.typed.text.clone();
        let is_listed = places.iter().any(|place| place.path == path);
        let project = search.project;
        let mut items: Vec<QuickItem> = places
            .into_iter()
            .map(|place| match place.is_folder || place.is_ignored {
                true => QuickItem::Place { project, place },
                false => QuickItem::File { project, kind: search.kinds.get(&place.path).copied(), path: place.path, positions: place.positions },
            })
            .collect();
        let (projects, leads) = &search.projects;
        let at = if *leads { 0 } else { items.len() };
        items.splice(at..at, projects.iter().cloned());
        items.extend(search.actions.iter().cloned());
        let q = &mut self.quick_open;
        q.folders = Some((search.files.clone(), folders));
        q.is_indexing = false;
        q.is_outside = !search.is_held && search.typed.is_whole && items.is_empty();
        let picked = q.items.get(q.selected).filter(|_| search.is_again && q.selected > 0).and_then(QuickItem::key);
        let selected = picked.and_then(|key| items.iter().position(|item| item.key().as_ref() == Some(&key))).unwrap_or(0);
        let reveal = !search.is_again || selected != q.selected;
        self.set_quick_items(items, selected);
        self.quick_open.reveal = reveal;
        search.is_again = true;
        if path.is_empty() {
            return;
        }
        let Some(url) = self.project(project).map(|p| p.url.clone()) else { return };
        if search.ignored.is_none() {
            return self.find_ignored(search, url);
        }
        // A path git lists nothing at: in an ignored folder, or an empty one.
        let is_path = search.typed.is_whole || path.contains('/');
        if is_listed || !is_path || !search.is_held || search.on_disk.is_some() || path.split('/').any(|part| part == ".git") {
            return;
        }
        // Asked of another computer only once typing stops.
        let wait = Duration::from_millis(if ssh::is_remote(&url) { 200 } else { 0 });
        self.jobs.spawn(
            move || std::thread::sleep(wait),
            move |app: &mut App, _| {
                if app.quick_open.generation != search.generation {
                    return;
                }
                app.jobs.spawn(
                    move || host::is_directory(&url.join(&path)).map(|is_folder| (path, is_folder)),
                    move |app: &mut App, found| {
                        let Some((path, is_folder)) = found.filter(|(_, is_folder)| *is_folder || !search.typed.wants_folder) else { return };
                        let is_ignored = search.ignored.as_ref().is_some_and(|list| typed_path::is_ignored(&path, list));
                        search.on_disk = Some(Place { positions: (0..path.len()).collect(), path, is_folder, is_ignored });
                        app.find_files(search);
                    },
                );
            },
        );
    }

    /// Reads what git ignores in the project, once each time the window opens, and searches again with it.
    fn find_ignored(&mut self, mut search: FileSearch, url: std::path::PathBuf) {
        let project = search.project;
        match self.quick_open.ignored.get(&project) {
            Some(Some(list)) => {
                search.ignored = Some(list.clone());
                return self.find_files(search);
            }
            Some(None) => {
                self.quick_open.waiting = Some(search);
                return;
            }
            None => {}
        }
        self.quick_open.ignored.insert(project, None);
        self.quick_open.waiting = Some(search);
        self.jobs.spawn(
            move || Arc::new(git::list_ignored(&url)),
            move |app: &mut App, list| {
                app.quick_open.ignored.insert(project, Some(list.clone()));
                if let Some(mut search) = app.quick_open.waiting.take_if(|search| search.project == project) {
                    search.ignored = Some(list);
                    app.find_files(search);
                }
            },
        );
    }

    /// The commands and the project's scripts found for what was typed, in lower case; all of them for nothing.
    fn actions(&self, typed: &str) -> Vec<QuickItem> {
        let mut list = commands(self);
        list.retain(|c| belongs(self, c.id));
        if typed.is_empty() {
            // What was run lately comes first.
            let recent = &self.settings.recent_actions;
            list.sort_by_key(|c| recent.iter().position(|r| r == c.id).unwrap_or(usize::MAX));
        }
        let title_of = |script: &ProjectScript| {
            let name = &script.name;
            lf!("Run Script: {name}", "运行脚本：{name}")
        };
        let find = |title: &str, english: Option<&str>| match typed {
            "" => Some((0, None)),
            _ => found(typed, title, english).map(|(place, english)| (place, english.map(str::to_string))),
        };
        let names = english_titles(self);
        let mut items: Vec<(usize, QuickItem)> = list
            .into_iter()
            .filter_map(|c| {
                let (place, english) = find(&c.title, names.get(c.id).map(String::as_str))?;
                Some((place, QuickItem::Action { id: c.id, shortcut: c.shortcut_label(), title: c.title, english, icon: c.icon }))
            })
            .collect();
        let id = self.selected.filter(|id| self.can_run_scripts(*id));
        items.extend(id.map(|id| self.scripts(id)).unwrap_or_default().into_iter().filter_map(|script| {
            let title = title_of(&script);
            let name = is_chinese().then(|| speaking(false, || title_of(&script)));
            let (place, english) = find(&title, name.as_deref())?;
            Some((place, QuickItem::Script { script, title, english }))
        }));
        items.sort_by_key(|(place, _)| *place);
        items.into_iter().map(|(_, item)| item).collect()
    }

    fn set_quick_items(&mut self, items: Vec<QuickItem>, selected: usize) {
        self.quick_open.items = items;
        self.quick_open.selected = selected;
        self.quick_open.reveal = true;
    }

    /// The picker of what to compare with: local branches first (the current one at the top), then remote ones and
    /// tags; and, once something is typed that names none of them, that text as a commit.
    fn update_branches(&mut self, text: &str) {
        let scope = self.quick_open.scope;
        let owner = if scope == QuickOpenMode::RemoteBranches { self.quick_open.remote_project } else { self.selected };
        let Some(url) = owner.and_then(|id| self.project(id)).map(|p| p.url.clone()) else {
            self.set_quick_items(Vec::new(), 0);
            return;
        };
        let Some(refs) = self.quick_open.refs.clone() else {
            self.quick_open.is_indexing = true;
            self.quick_open.items.clear();
            let generation = self.quick_open.generation;
            self.jobs.spawn(
                move || {
                    let remotes = if scope == QuickOpenMode::RemoteBranches { remote::remotes(&url) } else { Vec::new() };
                    (history::refs(&url).unwrap_or_default(), remotes)
                },
                move |app: &mut App, (refs, remotes): (Vec<GitRef>, Vec<String>)| {
                    if app.quick_open.generation != generation || !app.quick_open.scope.lists_branches() {
                        return;
                    }
                    app.quick_open.remotes = remotes;
                    app.quick_open.is_indexing = false;
                    app.quick_open.refs = Some(refs);
                    app.update_quick_open();
                },
            );
            return;
        };
        let for_remote = scope == QuickOpenMode::RemoteBranches;
        let sorted: Vec<GitRef> = if scope == QuickOpenMode::Merge || for_remote {
            let favorites = self.settings.branch_favorites.get(&url.to_string_lossy().into_owned()).cloned().unwrap_or_default();
            merge_candidates(refs.into_iter().filter(|r| !for_remote || r.kind == RefKind::Remote).collect(), &favorites)
        } else {
            let rank = |k: RefKind| match k {
                RefKind::Local => 0,
                RefKind::Remote => 1,
                RefKind::Tag => 2,
            };
            let compared = self.quick_open.compared.as_ref();
            let mut sorted: Vec<(usize, GitRef)> = refs.into_iter().filter(|r| compared.is_none_or(|c| c.name != r.name)).enumerate().collect();
            sorted.sort_by(|(ia, a), (ib, b)| b.is_head.cmp(&a.is_head).then(rank(a.kind).cmp(&rank(b.kind))).then(ia.cmp(ib)));
            sorted.into_iter().map(|(_, r)| r).collect()
        };
        let new: Vec<QuickItem> = if for_remote {
            let existing = sorted.iter().map(|r| r.short_name.clone()).collect();
            let q = &self.quick_open;
            new_remote_branches(&q.remote_use, text, &existing, &q.remotes).into_iter().map(QuickItem::NewRemoteBranch).collect()
        } else {
            Vec::new()
        };
        let list = if text.is_empty() {
            // Its own name on a remote that lacks it is the likely one.
            new.into_iter().chain(sorted.into_iter().take(200).map(|r| QuickItem::Ref { r, positions: Vec::new() })).collect()
        } else {
            let mut by_name: HashMap<String, GitRef> = HashMap::new();
            for r in &sorted {
                by_name.entry(r.short_name.clone()).or_insert_with(|| r.clone());
            }
            let names: Vec<String> = sorted.iter().map(|r| r.short_name.clone()).collect();
            let mut list: Vec<QuickItem> = fuzzy::rank(text, &names, 80, || false)
                .into_iter()
                .filter_map(|m| by_name.get(&m.path).map(|r| QuickItem::Ref { r: r.clone(), positions: m.positions }))
                .collect();
            if !for_remote && !by_name.contains_key(text) && !text.starts_with('-') {
                list.push(QuickItem::Revision(text.to_string()));
            }
            list.extend(new);
            list
        };
        self.set_quick_items(list, 0);
    }

    /// The stash list, newest first, under Stash Changes… while there is something to stash.
    fn update_stashes(&mut self, text: &str) {
        let Some((url, change_count)) = self.current_project().map(|p| (p.url.clone(), p.changed_files().len())) else {
            self.set_quick_items(Vec::new(), 0);
            return;
        };
        let Some(stashes) = self.quick_open.stashes.clone() else {
            self.quick_open.is_indexing = true;
            self.quick_open.items.clear();
            let generation = self.quick_open.generation;
            self.jobs.spawn(
                move || history_edits::stashes(&url),
                move |app: &mut App, list: Vec<StashEntry>| {
                    if app.quick_open.generation != generation || app.quick_open.scope != QuickOpenMode::Stashes {
                        return;
                    }
                    app.quick_open.is_indexing = false;
                    app.quick_open.stashes = Some(list);
                    app.update_quick_open();
                },
            );
            return;
        };
        let mut list = Vec::new();
        if text.is_empty() {
            if change_count > 0 {
                list.push(QuickItem::StashChanges { count: change_count });
            }
            list.extend(stashes.into_iter().map(|entry| QuickItem::Stash { entry, positions: Vec::new() }));
        } else {
            // Matched against the title, then where it was made ("main"), as typed.
            let titles: Vec<String> = stashes.iter().map(|s| format!("{}  {}", s.title(), s.branch().unwrap_or(""))).collect();
            let mut by_title: HashMap<&str, &StashEntry> = HashMap::new();
            for (t, s) in titles.iter().zip(&stashes) {
                by_title.entry(t.as_str()).or_insert(s);
            }
            list = fuzzy::rank(text, &titles, 80, || false)
                .into_iter()
                .filter_map(|m| by_title.get(m.path.as_str()).map(|s| QuickItem::Stash { entry: (*s).clone(), positions: m.positions }))
                .collect();
        }
        // Straight to the newest stash rather than to Stash Changes….
        let selected = if list.len() > 1 && text.is_empty() && change_count > 0 { 1 } else { 0 };
        self.set_quick_items(list, selected);
    }

    pub fn move_quick_selection(&mut self, delta: isize) {
        let n = self.quick_open.items.len() as isize;
        if n == 0 {
            return;
        }
        self.quick_open.selected = ((self.quick_open.selected as isize + delta).rem_euclid(n)) as usize;
        self.quick_open.reveal = true;
    }

    /// Picks a branch or tag (or types a commit) to compare the working tree with, or `compared`: the branch, tag or commit
    /// "Compare with Branch…" was chosen on.
    pub fn show_compare_picker(&mut self, compared: Option<Compared>) {
        if self.current_project().is_some() {
            self.open_quick_open(QuickOpenMode::Branches, compared);
        }
    }

    pub fn activate_quick_item(&mut self, index: Option<usize>) {
        let target = index.unwrap_or(self.quick_open.selected);
        let Some(item) = self.quick_open.items.get(target).cloned() else { return };
        let line = TypedPath::new(&self.quick_open.field.text).line;
        match item {
            QuickItem::Project { project, .. } => {
                if self.project(project).is_none() {
                    return;
                }
                self.dismiss_popup(false);
                self.select(project);
            }
            QuickItem::Place { project, place } if place.is_folder => {
                if self.project(project).is_none() {
                    return;
                }
                self.dismiss_popup(false);
                self.go_to_folder(project, &place.path, place.is_ignored);
            }
            QuickItem::File { project, path, .. } | QuickItem::Place { project, place: Place { path, .. } } => {
                if self.project(project).is_none() {
                    return;
                }
                self.dismiss_popup(false);
                self.open_file(project, path, line);
                self.focus_viewer();
            }
            QuickItem::Action { id, .. } => {
                self.dismiss_popup(true);
                self.run_command(id);
            }
            QuickItem::Script { script, .. } => {
                self.dismiss_popup(true);
                if let Some(id) = self.selected {
                    self.run_script(&script, id);
                }
            }
            QuickItem::Ref { r, .. } if self.quick_open.scope == QuickOpenMode::Merge => {
                self.dismiss_popup(true);
                let options = self.quick_open.merge_options;
                if let Some(id) = self.selected {
                    self.merge_revision_with(r.name, r.short_name, id, options, false);
                }
            }
            QuickItem::Revision(text) if self.quick_open.scope == QuickOpenMode::Merge => {
                self.dismiss_popup(true);
                let options = self.quick_open.merge_options;
                if let Some(id) = self.selected {
                    self.merge_revision_with(text.clone(), text, id, options, false);
                }
            }
            QuickItem::Ref { r, .. } if self.quick_open.scope == QuickOpenMode::RemoteBranches => {
                self.dismiss_popup(true);
                if let Some((remote, branch)) = history_edits::split_remote_branch(&r.short_name, &self.quick_open.remotes) {
                    self.remote_branch_picked(RemoteBranch { remote, branch });
                }
            }
            QuickItem::NewRemoteBranch(target) => {
                self.dismiss_popup(true);
                self.remote_branch_picked(target);
            }
            QuickItem::Ref { r, .. } => self.compare_with(self.quick_open.compared.clone(), r.into()),
            QuickItem::Revision(text) => {
                self.compare_with(self.quick_open.compared.clone(), Compared { name: text.clone(), title: text, is_branch: false })
            }
            QuickItem::Stash { entry, .. } => self.show_stash(entry),
            QuickItem::StashChanges { .. } => {
                self.dismiss_popup(true);
                self.stash_changes();
            }
        }
    }
}

// MARK: - Find in Files

#[derive(Clone, Debug)]
pub struct Hit {
    pub project: ProjectId,
    pub path: String,
    pub line: usize,
    pub text: String,
    /// The match within `text`, in bytes.
    pub found: Option<Range<usize>>,
}

pub const FIND_LIMIT: usize = 3000;

pub struct FindInPath {
    pub field: TextField,
    pub mask: TextField,
    pub options: GrepOptions,
    pub all_projects: bool,
    pub hits: Vec<Hit>,
    pub file_count: usize,
    pub selected: usize,
    pub is_searching: bool,
    pub truncated: bool,
    pub error: Option<String>,
    pub preview: CodeCanvas,
    pub preview_path: String,
    pub scroll: Scroll,
    pub reveal: bool,
    /// When the search runs after typing stops.
    pub search_at: Option<Instant>,
    generation: u64,
    cancel: Option<CancelToken>,
    /// Files with results in the search under way (projects can share relative paths, hence the project).
    files: HashSet<(ProjectId, String)>,
    preview_key: Option<(ProjectId, String)>,
    preview_generation: u64,
    /// The project the results on screen were searched in (None: every project).
    searched_project: Option<ProjectId>,
}

impl Default for FindInPath {
    fn default() -> Self {
        let mut preview = CodeCanvas::new();
        preview.shows_revert_buttons = false;
        FindInPath {
            field: TextField::new(),
            mask: TextField::new(),
            options: GrepOptions::default(),
            all_projects: false,
            hits: Vec::new(),
            file_count: 0,
            selected: 0,
            is_searching: false,
            truncated: false,
            error: None,
            preview,
            preview_path: String::new(),
            scroll: Scroll::default(),
            reveal: false,
            search_at: None,
            generation: 0,
            cancel: None,
            files: HashSet::new(),
            preview_key: None,
            preview_generation: 0,
            searched_project: None,
        }
    }
}

/// Finds the match on a result line so it can be emphasised.
pub fn matcher(pattern: &str, options: &GrepOptions) -> Option<regex_lite::Regex> {
    if pattern.is_empty() {
        return None;
    }
    let mut source = if options.regex { format!("(?:{pattern})") } else { regex_lite::escape(pattern) };
    if options.whole_word {
        source = format!(r"\b{source}\b");
    }
    if !options.case_sensitive {
        source = format!("(?i){source}");
    }
    regex_lite::Regex::new(&source).ok()
}

/// Drops indentation so matches line up in the result list, and starts long lines shortly before the match.
fn trim_leading(text: &str, found: Option<Range<usize>>) -> (String, Option<Range<usize>>) {
    let mut skip = text.bytes().take_while(|b| *b == b' ' || *b == b'\t').count();
    if let Some(f) = &found {
        if f.start < skip {
            skip = f.start;
        }
        if f.start > skip + 60 {
            skip = f.start - 40;
            while !text.is_char_boundary(skip) {
                skip -= 1;
            }
        }
    }
    if skip == 0 {
        return (text.to_string(), found);
    }
    (text[skip..].to_string(), found.map(|f| f.start - skip..f.end - skip))
}

impl App {
    pub fn show_find_in_path(&mut self) {
        // The selection in the viewer, if one line of it, seeds the query.
        let seed = self.viewer.canvas.selected_text().filter(|s| !s.contains('\n') && !s.trim().is_empty());
        let current = self.current_project().map(|p| p.id);
        let f = &mut self.find_in_path;
        if let Some(seed) = &seed {
            f.field.set_text(seed);
        }
        f.field.select_all();
        // Results from another project are searched again in this one: opening one would switch projects.
        let stale = !f.all_projects && f.searched_project != current;
        let research = seed.is_some() || (!f.field.text.is_empty() && (f.hits.is_empty() || stale));
        self.present(Popup::FindInPath);
        self.focus_request = Some(super::ids::popup_field());
        if research {
            self.search_in_files();
        }
    }

    /// The query or an option changed: search again once typing pauses.
    pub fn find_in_path_changed(&mut self) {
        self.find_in_path.search_at = Some(Instant::now() + Duration::from_millis(120));
    }

    pub fn search_in_files(&mut self) {
        let f = &mut self.find_in_path;
        f.search_at = None;
        if let Some(c) = f.cancel.take() {
            c.cancel();
        }
        f.generation += 1;
        let token = f.generation;
        let pattern = f.field.text.clone();
        f.hits.clear();
        f.files.clear();
        f.file_count = 0;
        f.selected = 0;
        f.truncated = false;
        f.error = None;
        f.reveal = true;
        let long_enough = pattern.chars().count() >= 2 || (pattern.chars().count() == 1 && !pattern.is_ascii());
        if !long_enough {
            f.is_searching = false;
            self.set_find_preview(None);
            return;
        }
        f.options.file_mask = f.mask.text.trim().to_string();
        if f.options.regex && regex_lite::Regex::new(&pattern).is_err() {
            f.error = Some(l("Invalid regular expression", "正则表达式无效"));
            f.is_searching = false;
            return;
        }
        let targets: Vec<(ProjectId, std::path::PathBuf)> = if f.all_projects {
            self.projects.iter().map(|p| (p.id, p.url.clone())).collect()
        } else {
            self.current_project().map(|p| (p.id, p.url.clone())).into_iter().collect()
        };
        self.find_in_path.searched_project =
            if self.find_in_path.all_projects { None } else { self.current_project().map(|p| p.id) };
        let options = self.find_in_path.options.clone();
        let cancel = CancelToken::new();
        self.find_in_path.cancel = Some(cancel.clone());
        self.find_in_path.is_searching = true;
        let poster = self.jobs.poster();
        self.jobs.spawn(
            move || {
                let highlighter = matcher(&pattern, &options);
                let mut total = 0;
                for (id, url) in targets {
                    if cancel.is_cancelled() || total >= FIND_LIMIT {
                        break;
                    }
                    let remaining = FIND_LIMIT - total;
                    // git grep streams results; each batch goes to the main thread and is shown at once.
                    let _ = git::grep(&pattern, &options, &url, remaining, Some(&cancel), |batch: Vec<GrepHit>| {
                        total += batch.len();
                        let converted: Vec<Hit> = batch
                            .into_iter()
                            .map(|h| {
                                let found = highlighter.as_ref().and_then(|r| r.find(&h.text)).map(|m| m.range()).filter(|r| !r.is_empty());
                                let (text, found) = trim_leading(&h.text, found);
                                Hit { project: id, path: h.path, line: h.line, text, found }
                            })
                            .collect();
                        poster.post(move |app: &mut App| app.append_hits(token, converted));
                    });
                }
            },
            move |app: &mut App, ()| {
                let f = &mut app.find_in_path;
                if f.generation != token {
                    return;
                }
                f.is_searching = false;
                f.truncated = f.hits.len() >= FIND_LIMIT;
                if f.hits.is_empty() {
                    app.set_find_preview(None);
                }
            },
        );
    }

    /// Adds a batch of results as it arrives.
    fn append_hits(&mut self, token: u64, batch: Vec<Hit>) {
        let f = &mut self.find_in_path;
        if f.generation != token {
            return;
        }
        let first = f.hits.is_empty();
        for hit in batch {
            f.files.insert((hit.project, hit.path.clone()));
            f.hits.push(hit);
        }
        f.file_count = f.files.len();
        if first && !f.hits.is_empty() {
            self.load_find_preview();
        }
    }

    pub fn move_find_selection(&mut self, delta: isize) {
        let f = &mut self.find_in_path;
        if f.hits.is_empty() {
            return;
        }
        f.selected = (f.selected as isize + delta).clamp(0, f.hits.len() as isize - 1) as usize;
        f.reveal = true;
        self.load_find_preview();
    }

    pub fn select_find_hit(&mut self, index: usize) {
        if index < self.find_in_path.hits.len() {
            self.find_in_path.selected = index;
            self.load_find_preview();
        }
    }

    pub fn activate_find_hit(&mut self) {
        let f = &self.find_in_path;
        let Some(hit) = f.hits.get(f.selected).cloned() else { return };
        if self.project(hit.project).is_none() {
            return;
        }
        self.dismiss_popup(false);
        self.open_file(hit.project, hit.path, Some(hit.line));
        self.focus_viewer();
    }

    fn set_find_preview(&mut self, doc: Option<diff::DiffDocument>) {
        let f = &mut self.find_in_path;
        if doc.is_none() {
            f.preview_path.clear();
            f.preview_key = None;
        }
        f.preview.set_document(doc, Mode::Single, false);
    }

    fn position_find_preview(&mut self) {
        let f = &mut self.find_in_path;
        let Some(hit) = f.hits.get(f.selected) else { return };
        let Some(doc) = f.preview.document() else { return };
        if !matches!(doc.content, Content::Text) {
            return;
        }
        let count = doc.right.len();
        if count == 0 {
            return;
        }
        let line = hit.line.saturating_sub(1).min(count - 1);
        // Every occurrence near the hit is emphasised, with the same matcher as the result list.
        let mut ranges: HashMap<usize, Vec<Range<usize>>> = HashMap::new();
        if let Some(regex) = matcher(&f.field.text, &f.options) {
            let lines = doc.right.lines();
            for (index, text) in lines.iter().enumerate().take((line + 200).min(count - 1) + 1).skip(line.saturating_sub(200)) {
                if let Some(m) = regex.find(text) {
                    ranges.insert(index, vec![m.range()]);
                }
            }
        }
        f.preview.focus_line = Some((Side::Right, line));
        f.preview.set_highlights([HashMap::new(), ranges], Vec::new(), None);
        f.preview.position_when_laid_out(InitialPosition::Line(line + 1));
    }

    pub fn load_find_preview(&mut self) {
        let f = &self.find_in_path;
        let Some(hit) = f.hits.get(f.selected).cloned() else { return };
        let Some(project) = self.project(hit.project) else { return };
        let prefix = if self.projects.len() > 1 && f.all_projects { format!("{} › ", project.name) } else { String::new() };
        let key = (hit.project, hit.path.clone());
        let url = project.url.clone();
        let f = &mut self.find_in_path;
        f.preview_path = format!("{prefix}{}", hit.path);
        if f.preview_key.as_ref() == Some(&key) && f.preview.document().is_some() {
            self.position_find_preview();
            return;
        }
        f.preview_generation += 1;
        let generation = f.preview_generation;
        let request = DiffRequest { root: url, path: hit.path, old_path: None, kind: None, source: Source::File, ignore_whitespace: false, index_version: None };
        self.jobs.spawn(
            move || diff::load(&request),
            move |app: &mut App, doc: diff::DiffDocument| {
                if app.find_in_path.preview_generation != generation {
                    return;
                }
                app.find_in_path.preview_key = Some(key);
                app.find_in_path.preview.set_document(Some(doc), Mode::Single, false);
                app.position_find_preview();
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::file_tree::TreeRow;
    use super::*;

    fn git_out(root: &std::path::Path, args: &[&str]) -> String {
        git::cmd(root, args.iter().copied()).run_string().unwrap()
    }

    /// Runs what finished in the background until `done` holds.
    #[track_caller]
    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("it did not settle");
    }

    /// What Find Action lists for what was typed: the names on screen, and beside each the English one it was found by.
    fn found_actions(app: &mut App, chinese: bool, typed: &str) -> Vec<(String, String)> {
        speaking(chinese, || {
            app.quick_open.scope = QuickOpenMode::Actions;
            app.quick_open.field.set_text(typed);
            app.update_quick_open();
        });
        let name = |item: &QuickItem| match item {
            QuickItem::Action { title, english, .. } | QuickItem::Script { title, english, .. } => (title.clone(), english.clone().unwrap_or_default()),
            _ => panic!("only actions"),
        };
        app.quick_open.items.iter().map(name).collect()
    }

    /// In a Chinese interface commands go by their English names too: people know git's words.
    #[test]
    fn commands_are_found_by_their_english_names_in_a_chinese_interface() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = App::new(crate::app::settings::Settings::load(&dir.path().join("settings.ini")));
        app.projects.push(crate::app::project::Project::new(1, dir.path().to_path_buf()));
        app.selected = Some(1);
        app.settings.global_scripts = vec![ProjectScript::new("dev", "npm run dev")];
        let pair = |title: &str, english: &str| (title.to_string(), english.to_string());

        // The first is the one Enter runs: "push" is not to commit first, nor "tag" to turn the staging area on.
        assert_eq!(found_actions(&mut app, true, "Push"), [pair("推送…", "Push…"), pair("提交并推送…", "Commit and Push…")]);
        assert_eq!(found_actions(&mut app, false, "push"), [pair("Push…", ""), pair("Commit and Push…", "")]);
        assert_eq!(found_actions(&mut app, true, "fetch")[0], pair("获取远程更新", "Fetch"));
        assert_eq!(found_actions(&mut app, true, "start feature"), [pair("Git Flow：开始功能…", "Git Flow: Start Feature…")]);
        assert_eq!(found_actions(&mut app, true, "run script"), [pair("运行脚本：dev", "Run Script: dev")]);

        // What is on screen needs no English beside it.
        let tag = found_actions(&mut app, true, "tag");
        assert_eq!(tag[0], pair("新建标签 (Tag)…", ""));
        assert!(tag[1..].contains(&pair("使用暂存区（开 / 关）", "Use the Staging Area (On/Off)")), "{tag:?}");
        assert_eq!(found_actions(&mut app, false, "tag")[0], pair("New Tag…", ""));

        // Typed in Chinese, only what is on screen counts, those alike as the menus have them.
        assert_eq!(found_actions(&mut app, true, "推送"), [pair("推送…", ""), pair("提交并推送…", "")]);
        let terminals: Vec<_> = commands_in(&app, true).into_iter().filter(|t| t.contains("终端")).map(|t| (t, String::new())).collect();
        let (first, then): (Vec<_>, Vec<_>) = terminals.into_iter().partition(|(title, _)| title.starts_with("终端"));
        assert_eq!(found_actions(&mut app, true, "终端"), [first, then].concat());
        assert!(found_actions(&mut app, false, "推送").is_empty());

        // Each of them, whatever its name is put together from.
        let (shown, english) = (commands_in(&app, true), commands_in(&app, false));
        for (title, name) in shown.iter().zip(&english) {
            assert!(!name.contains(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)), "{name}");
            let hits = found_actions(&mut app, true, name);
            assert!(hits.iter().any(|(hit, _)| hit == title), "{name}: {hits:?}");
        }
        assert_eq!(found_actions(&mut app, true, "").len(), shown.len() + 1, "all of them and the script for nothing typed");
    }

    fn commands_in(app: &App, chinese: bool) -> Vec<String> {
        speaking(chinese, || commands(app)).into_iter().filter(|c| belongs(app, c.id)).map(|c| c.title).collect()
    }

    fn listed(app: &App) -> Vec<String> {
        app.quick_open
            .items
            .iter()
            .map(|item| match item {
                QuickItem::Ref { r, .. } => r.short_name.clone(),
                QuickItem::Revision(text) => format!("#{text}"),
                _ => "?".into(),
            })
            .collect()
    }

    /// Git ▸ Merge… from the picker to the squash's staged changes and back (#133).
    #[test]
    fn merge_picker_filters_squashes_and_undoes() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["config", "user.name", "Test Author"]);
        git(&root, &["config", "user.email", "test@example.com"]);
        git(&root, &["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "First"]);
        git(&root, &["tag", "v1.0"]);
        git(&root, &["checkout", "-q", "-b", "feature/login"]);
        std::fs::write(root.join("login.txt"), "form\n").unwrap();
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-q", "-m", "Login form"]);
        git(&root, &["checkout", "-q", "main"]);
        std::fs::write(root.join("a.txt"), "one\ntwo\n").unwrap();
        git(&root, &["commit", "-q", "-am", "Second"]);

        let mut app = App::new(super::super::settings::Settings::load(&dir.path().join("settings.ini")));
        let mut p = super::super::project::Project::new(1, root.clone());
        p.refresh();
        app.projects = vec![p];
        app.next_project_id = 2;
        app.selected = Some(1);
        settle(&mut app, |app| app.projects[0].status.branch.is_some() && !app.projects[0].is_refreshing);

        app.show_merge_picker();
        assert_eq!(app.quick_open.scope, QuickOpenMode::Merge);
        assert_eq!(app.quick_open.merge_target, "main");
        settle(&mut app, |app| !app.quick_open.is_indexing && !app.quick_open.items.is_empty());
        assert_eq!(listed(&app), ["feature/login"], "not the current branch, not the tag");
        app.quick_open.field.set_text("v1.0");
        app.update_quick_open();
        assert_eq!(listed(&app), ["#v1.0"], "a tag is typed");
        app.quick_open.field.set_text("login");
        app.update_quick_open();
        assert_eq!(listed(&app), ["feature/login", "#login"], "the branch first, what was typed after it");

        app.quick_open.merge_options.squash = true;
        app.activate_quick_item(None);
        settle(&mut app, |app| app.toast.as_ref().is_some_and(|t| t.action.is_some()) && app.projects[0].activity.is_none());
        assert_eq!(git_out(&root, &["diff", "--cached", "--name-only"]).trim(), "login.txt");
        assert_eq!(git_out(&root, &["log", "-1", "--format=%s"]).trim(), "Second", "a squash commits nothing");
        assert!(app.projects[0].commit_message.text.starts_with("Squashed commit of the following:"), "{}", app.projects[0].commit_message.text);
        assert!(app.quick_open.merge_options.squash, "the boxes are kept for next time");

        let undo = app.toast.take().and_then(|t| t.action).unwrap();
        (undo.handler)(&mut app);
        settle(&mut app, |app| app.projects[0].activity.is_none() && app.toast.is_some());
        assert_eq!(git_out(&root, &["status", "--porcelain"]).trim(), "");
        assert!(!root.join("login.txt").exists());
        assert_eq!(app.projects[0].commit_message.text, "", "the squash's message goes with it");
    }

    #[test]
    fn merge_lists_branches_but_the_current_one_favourites_first() {
        fn r(name: &str, kind: RefKind, head: bool) -> GitRef {
            let prefix = match kind {
                RefKind::Local => "refs/heads/",
                RefKind::Remote => "refs/remotes/",
                RefKind::Tag => "refs/tags/",
            };
            GitRef {
                name: format!("{prefix}{name}"),
                short_name: name.into(),
                kind,
                target: String::new(),
                upstream: None,
                ahead: 0,
                behind: 0,
                upstream_gone: false,
                is_head: head,
                date: 0,
            }
        }
        // As git lists them: most recent first.
        let refs = vec![
            r("topic", RefKind::Local, true),
            r("origin/topic", RefKind::Remote, false),
            r("v1.0", RefKind::Tag, false),
            r("fix", RefKind::Local, false),
            r("origin/main", RefKind::Remote, false),
            r("main", RefKind::Local, false),
            r("old", RefKind::Local, false),
        ];
        let names = |list: Vec<GitRef>| list.into_iter().map(|r| r.short_name).collect::<Vec<_>>();
        assert_eq!(names(merge_candidates(refs.clone(), &HashMap::new())), ["main", "origin/main", "fix", "old", "origin/topic"]);
        let starred: HashMap<String, bool> = [("refs/heads/old".to_string(), true), ("refs/remotes/origin/main".to_string(), false)].into();
        assert_eq!(names(merge_candidates(refs, &starred)), ["main", "old", "fix", "origin/topic", "origin/main"]);
    }

    #[test]
    fn parses_line_suffix() {
        assert_eq!(parse_query("Main.kt:42"), ("Main.kt".to_string(), Some(42)));
        assert_eq!(parse_query(" a:b "), ("a:b".to_string(), None));
        assert_eq!(parse_query("x:0"), ("x:0".to_string(), None));
    }

    #[test]
    fn marks_and_trims() {
        let options = GrepOptions { case_sensitive: false, whole_word: true, ..Default::default() };
        let r = matcher("foo", &options).unwrap();
        assert_eq!(r.find("    let Foo = foobar").map(|m| m.range()), Some(8..11));
        let (text, found) = trim_leading("    let Foo", Some(8..11));
        assert_eq!(text, "let Foo");
        assert_eq!(found, Some(4..7));
        let plain = matcher("a.b", &GrepOptions { case_sensitive: true, ..Default::default() }).unwrap();
        assert!(plain.find("axb").is_none());
    }

    fn git(root: &std::path::Path, args: &[&str]) {
        assert!(std::process::Command::new("git").args(args).current_dir(root).status().unwrap().success(), "git {args:?}");
    }

    /// Runs what finished in the background until the search is done.
    fn finish(app: &mut App) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if !app.find_in_path.is_searching {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the search never finished");
    }

    fn found(app: &App) -> Vec<(ProjectId, String)> {
        let mut out: Vec<(ProjectId, String)> = app.find_in_path.hits.iter().map(|h| (h.project, h.path.clone())).collect();
        out.sort();
        out
    }

    /// Find in Files opened again in another project searches that project: the results left from the last one would
    /// switch back to it when opened.
    #[test]
    fn opening_the_search_in_another_project_searches_that_project() {
        use crate::app::project::Project;
        use crate::app::settings::Settings;
        let dir = tempfile::tempdir().unwrap();
        let mut projects = Vec::new();
        for (id, name) in [(1, "alpha"), (2, "beta")] {
            let root = dir.path().join(name);
            std::fs::create_dir_all(&root).unwrap();
            git(&root, &["init", "-q", "-b", "main"]);
            git(&root, &["config", "user.name", "Test Author"]);
            git(&root, &["config", "user.email", "test@example.com"]);
            git(&root, &["config", "commit.gpgsign", "false"]);
            std::fs::write(root.join(format!("{name}.kt")), format!("val widgetCount = 3 // {name}\n")).unwrap();
            git(&root, &["add", "-A"]);
            git(&root, &["commit", "-q", "-m", "first"]);
            projects.push(Project::new(id, root));
        }
        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        app.projects = projects;
        app.next_project_id = 3;

        app.selected = Some(1);
        app.find_in_path.field.set_text("widgetCount");
        app.search_in_files();
        finish(&mut app);
        assert_eq!(found(&app), vec![(1, "alpha.kt".to_string())]);

        // Opened again in the same project: the results stay as they are.
        app.show_find_in_path();
        assert!(!app.find_in_path.is_searching);
        assert_eq!(found(&app), vec![(1, "alpha.kt".to_string())]);

        // Opened again in another project with the same words: that project's results.
        app.selected = Some(2);
        app.show_find_in_path();
        finish(&mut app);
        assert_eq!(found(&app), vec![(2, "beta.kt".to_string())]);

        // Every project: results from both, kept when the project on screen changes.
        app.find_in_path.all_projects = true;
        app.search_in_files();
        finish(&mut app);
        assert_eq!(found(&app), vec![(1, "alpha.kt".to_string()), (2, "beta.kt".to_string())]);
        app.selected = Some(1);
        app.show_find_in_path();
        assert!(!app.find_in_path.is_searching);
        assert_eq!(found(&app).len(), 2);
    }

    // MARK: Paths, folders and ignored files, as in the Mac app's `FileFinderTests`

    fn repository(base: &std::path::Path, name: &str, files: &[&str], ignoring: &str) {
        let root = base.join(name);
        let write = |path: &str, text: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        files.iter().for_each(|file| write(file, "1\n"));
        if !ignoring.is_empty() {
            write(".gitignore", ignoring);
        }
        git_out(&root, &["init", "-q", "-b", "main"]);
        git_out(&root, &["add", "-A"]);
        git_out(&root, &["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "Start"]);
    }

    /// "shop" with a repository of its own in "vendor/kit", and "other" beside it.
    fn shop_and_other(base: &std::path::Path) {
        let files = ["readme.md", "src/pay/api/deep/Client.kt", "src/pay/Pay.kt", "src/cart/Cart.kt"];
        repository(base, "shop", &files, "build/\n.env\n*.tmp\n");
        for (path, text) in [("build/out/app.txt", "built\n"), ("src/cart/Cat.tmp", "1\n"), (".env", "KEY=1\n")] {
            let path = base.join("shop").join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        repository(base, "shop/vendor/kit", &["lib/kit.c"], "");
        repository(base, "other", &["notes/todo.md"], "");
    }

    fn listing(base: &std::path::Path, urls: &[std::path::PathBuf]) -> App {
        let mut app = App::new(crate::app::settings::Settings::load(&base.join("settings.ini")));
        for (i, url) in urls.iter().enumerate() {
            app.projects.push(crate::app::project::Project::new(i as ProjectId, url.clone()));
        }
        app.select(0);
        app.projects.iter_mut().for_each(|p| p.refresh());
        settle(&mut app, |a| a.projects.iter().all(|p| p.has_loaded));
        app
    }

    /// The rows, each with its project's place in the list; folders end with a slash, ignored ones are in brackets.
    fn rows(app: &App) -> Vec<String> {
        let row = |item: &QuickItem| match item {
            QuickItem::File { project, path, .. } => format!("{project}:{path}"),
            QuickItem::Place { project, place } => {
                let path = format!("{}{}", place.path, if place.is_folder { "/" } else { "" });
                if place.is_ignored { format!("{project}:[{path}]") } else { format!("{project}:{path}") }
            }
            _ => "?".to_string(),
        };
        app.quick_open.items.iter().map(row).collect()
    }

    fn find(app: &mut App, scope: QuickOpenMode, text: &str) {
        app.show_quick_open(scope);
        app.quick_open.field.set_text(text);
        app.update_quick_open();
    }

    fn found_first(app: &mut App, text: &str, first: &str) {
        find(app, QuickOpenMode::Files, text);
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if rows(app).first().is_some_and(|row| row == first) {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("no {first} for {text}, but {:?}", rows(app));
    }

    fn picked_row(app: &App, project: usize) -> String {
        app.projects[project].tree_selected_id.clone().unwrap_or_default()
    }

    fn real(dir: &tempfile::TempDir) -> std::path::PathBuf {
        std::path::PathBuf::from(local_text(&std::fs::canonicalize(dir.path()).unwrap()))
    }

    /// As `rows`, and the projects: `2:` is the third one; `>` an action.
    fn all_rows(app: &App) -> Vec<String> {
        let names = app.quick_open.items.iter().zip(rows(app));
        names.map(|(item, row)| match item {
            QuickItem::Project { project, .. } => format!("{project}:"),
            QuickItem::Action { .. } => ">".into(),
            _ => row,
        }).collect()
    }

    #[test]
    fn projects_keep_their_identity_when_files_arrive() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        repository(&base, "blog", &["shop.kt"], "*.tmp\n");
        std::fs::write(base.join("blog/shop.tmp"), "1").unwrap();
        repository(&base, "one/shop", &["one.kt"], "");
        repository(&base, "two/shop", &["other.kt"], "");
        let mut app = listing(&base, &[base.join("blog"), base.join("one/shop"), base.join("two/shop")]);
        find(&mut app, QuickOpenMode::All, "SHOP");
        assert_eq!(all_rows(&app), ["1:", "2:"], "the files are still to be read: the projects do not wait");
        app.move_quick_selection(1);
        settle(&mut app, |a| rows(a).iter().any(|r| r == "0:[shop.tmp]"));
        assert_eq!(all_rows(&app)[..3], ["1:", "2:", "0:shop.kt"]);
        assert_eq!(app.quick_open.selected, 1);
        app.activate_quick_item(None);
        assert_eq!(app.selected, Some(2));
        assert!(app.popup.is_none());
    }

    /// Among files and actions projects come first only where a name begins with what was typed, three at the most, and
    /// without the one on screen; and the rows stay until the next ones are found.
    #[test]
    fn projects_give_way_to_files_in_all() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        repository(&base, "shop", &["shop.kt", "blog.md", "market.md"], "");
        let others = ["shop-admin", "my-shop", "shop-web", "shop-tools", "blog", "supermarket"];
        for name in others {
            repository(&base, name, &["a.kt"], "");
        }
        let urls: Vec<_> = std::iter::once("shop").chain(others).map(|name| base.join(name)).collect();
        let mut app = listing(&base, &urls);
        // What is listed for `text`, but for the actions.
        let look = |app: &mut App, text: &str, expected: &[&str]| {
            app.quick_open.field.set_text(text);
            app.update_quick_open();
            let listed = |app: &App| all_rows(app).into_iter().filter(|r| r != ">").collect::<Vec<_>>();
            for _ in crate::patience() {
                app.tick();
                app.drain_events();
                if listed(app) == expected {
                    return;
                }
            }
            assert_eq!(listed(app), expected, "{text}");
        };
        app.show_quick_open(QuickOpenMode::All);
        look(&mut app, "blog.md", &["0:blog.md"]);
        // Those that begin with it, the shortest first, the one on screen left out.
        look(&mut app, "shop", &["3:", "1:", "4:", "0:shop.kt"]);

        // Typed on: what was found stays meanwhile.
        let before = all_rows(&app);
        app.quick_open.field.set_text("market");
        app.update_quick_open();
        assert_eq!(all_rows(&app), before);
        // A name that only holds it comes after the files.
        look(&mut app, "market", &["0:market.md", "6:"]);
        let rows = all_rows(&app);
        assert!(rows.iter().position(|r| r == ">").is_none_or(|at| at > 1), "{rows:?}");

        // By its folder's name, and by the one given in DiffCode; what else it is found by is for the tab of projects.
        app.projects[5].set_display_name(Some("Journal".into()));
        look(&mut app, "blog", &["5:", "0:blog.md"]);
        look(&mut app, "journ", &["5:"]);
        app.settings.groups.push(base.clone());
        let group = app.group_name(&base);
        look(&mut app, &group, &[]);
        app.set_quick_open_scope(QuickOpenMode::Projects);
        assert_eq!(app.quick_open.items.len(), 7, "all of the group's");
    }

    #[test]
    fn the_projects_tab_finds_aliases_folders_groups_and_nested_repositories() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        shop_and_other(&base);
        let mut app = listing(&base, &[base.join("shop"), base.join("shop/vendor/kit"), base.join("other")]);
        app.projects[0].set_display_name(Some("我的商店".into()));
        app.settings.groups.push(base.clone());
        find(&mut app, QuickOpenMode::Projects, "");
        let ids = |app: &App| app.quick_open.items.iter().map(|item| match item {
            QuickItem::Project { project, .. } => *project,
            _ => panic!("only projects"),
        }).collect::<Vec<_>>();
        assert_eq!(ids(&app), app.projects_as_listed());
        for (query, expected) in [("商店", 0), ("shop", 0), ("vendor/kit", 1)] {
            app.quick_open.field.set_text(query);
            app.update_quick_open();
            assert_eq!(ids(&app), [expected], "{query}");
        }
        app.quick_open.field.set_text(&format!("{} other", app.group_name(&base)));
        app.update_quick_open();
        assert_eq!(ids(&app), [2]);
        assert!(!app.quick_open.is_indexing);
        app.projects.pop();
        app.activate_quick_item(None);
        assert_eq!(app.selected, Some(0), "a project removed since the search cannot be selected");
    }

    #[test]
    fn a_path_finds_its_file_in_whichever_project_holds_it() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        shop_and_other(&base);
        let mut app = listing(&base, &[base.join("shop"), base.join("shop/vendor/kit"), base.join("other")]);
        let whole = |path: &str| base.join(path).to_string_lossy().into_owned();
        found_first(&mut app, &format!("{}:3", whole("shop/src/pay/Pay.kt")), "0:src/pay/Pay.kt");
        found_first(&mut app, &format!("\"{}\"", whole("other/notes/todo.md")), "2:notes/todo.md");
        found_first(&mut app, "../other/notes", "2:notes/");
        // The repository in the repository, by a whole path and from the project's folder.
        found_first(&mut app, &whole("shop/vendor/kit/lib/kit.c"), "1:lib/kit.c");
        found_first(&mut app, "vendor/kit/lib/kit.c", "1:lib/kit.c");
        found_first(&mut app, &whole("other"), "2:/");
        // As a file manager copies it, in quotes, and with the line behind it.
        found_first(&mut app, &format!("\"{}:3\"", whole("shop/src/pay/Pay.kt")), "0:src/pay/Pay.kt");
        app.activate_quick_item(None);
        assert_eq!(app.viewer.waiting_line(), Some(3));
        #[cfg(windows)]
        found_first(&mut app, &whole("shop/src/pay/Pay.kt").replace('/', "\\").to_lowercase(), "0:src/pay/Pay.kt");

        #[cfg(unix)]
        {
            // By way of a link.
            std::os::unix::fs::symlink(&base, base.join("link")).unwrap();
            found_first(&mut app, &format!("{}/", whole("link/shop/src/cart")), "0:src/cart/");
        }

        find(&mut app, QuickOpenMode::All, "/nowhere/at/all.txt");
        settle(&mut app, |a| a.quick_open.is_outside);
        assert_eq!(rows(&app), Vec::<String>::new());
        // As before, a slash in front may as well be a piece of a path.
        found_first(&mut app, "/pay", "0:src/pay/Pay.kt");
        assert!(!app.quick_open.is_outside);
    }

    #[test]
    fn what_git_ignores_is_found_and_opened() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        shop_and_other(&base);
        let mut app = listing(&base, &[base.join("shop")]);
        found_first(&mut app, ".env", "0:[.env]");
        found_first(&mut app, "build", "0:[build/]");
        // Only on disk: git tells of the ignored folder alone.
        found_first(&mut app, "build/out/app.txt", "0:[build/out/app.txt]");
        app.activate_quick_item(None);
        assert_eq!(app.projects[0].browsed_path.as_deref(), Some("build/out/app.txt"));
        // git's own files are none of the repository's.
        find(&mut app, QuickOpenMode::Files, ".git/config");
        settle(&mut app, |a| a.quick_open.ignored.get(&0).is_some_and(Option::is_some) && a.quick_open.waiting.is_none());
        for _ in 0..10 {
            app.tick();
            app.drain_events();
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(rows(&app), Vec::<String>::new());

        found_first(&mut app, "build/out", "0:[build/out/]");
        app.activate_quick_item(None);
        assert!(app.settings.show_ignored_files);
        let toast = app.toast.take().unwrap();
        assert_eq!(toast.text, "The file tree shows ignored files now");
        settle(&mut app, |a| picked_row(a, 0) == TreeRow::directory_id("build/out"));
        let open = &app.projects[0].tree_expanded;
        assert!(open.contains("build") && open.contains("build/out"));
        (toast.action.unwrap().handler)(&mut app);
        assert!(!app.settings.show_ignored_files);
    }

    #[test]
    fn a_folder_is_picked_in_the_tree() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        shop_and_other(&base);
        let mut app = listing(&base, &[base.join("shop"), base.join("other")]);
        app.sidebar_visible = false;
        found_first(&mut app, "cart/", "0:src/cart/");
        app.activate_quick_item(None);
        assert!(app.popup.is_none() && app.sidebar_visible);
        settle(&mut app, |a| picked_row(a, 0) == TreeRow::directory_id("src/cart"));
        let open = &app.projects[0].tree_expanded;
        assert!(open.contains("src") && open.contains("src/cart"));

        // Its row is the one of the folder in it, the only thing it holds.
        found_first(&mut app, "src/pay/api", "0:src/pay/api/");
        app.activate_quick_item(None);
        settle(&mut app, |a| picked_row(a, 0) == TreeRow::directory_id("src/pay/api/deep"));

        // An empty one is on disk alone, and git's list, which the tree is made of, has none.
        std::fs::create_dir_all(base.join("shop/src/empty")).unwrap();
        found_first(&mut app, "src/empty", "0:src/empty/");
        app.activate_quick_item(None);
        settle(&mut app, |a| a.toast.as_ref().is_some_and(|toast| toast.text == "The file tree does not list src/empty"));

        // In the other project: that one comes up.
        found_first(&mut app, "../other/notes", "1:notes/");
        app.activate_quick_item(None);
        assert_eq!(app.selected, Some(1));
        settle(&mut app, |a| picked_row(a, 1) == TreeRow::directory_id("notes"));

        // Outside the one folder shown: a click away.
        app.select(0);
        app.show_only_folder(0, "src/pay");
        found_first(&mut app, "cart/", "0:src/cart/");
        app.activate_quick_item(None);
        let toast = app.toast.take().unwrap();
        assert_eq!(toast.text, "This folder is outside src/pay");
        (toast.action.unwrap().handler)(&mut app);
        assert_eq!(app.projects[0].only_folder(), None);
        settle(&mut app, |a| picked_row(a, 0) == TreeRow::directory_id("src/cart"));
    }

    #[test]
    fn the_row_picked_meanwhile_stays_picked() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        shop_and_other(&base);
        let mut app = listing(&base, &[base.join("shop")]);
        found_first(&mut app, "ca", "0:src/cart/Cart.kt");
        app.move_quick_selection(1);
        assert_eq!(rows(&app)[app.quick_open.selected], "0:src/cart/");
        // What git ignores comes in later.
        settle(&mut app, |a| rows(a).iter().any(|row| row == "0:[src/cart/Cat.tmp]"));
        assert_eq!(rows(&app)[app.quick_open.selected], "0:src/cart/");
    }

    #[cfg(unix)]
    #[test]
    fn the_same_works_on_another_computer() {
        let dir = tempfile::tempdir().unwrap();
        let base = real(&dir);
        shop_and_other(&base);
        crate::app::ssh_projects::stand_in();
        let target = ssh::Target::parse("me@stand-in-finder").unwrap();
        let root = ssh::Location { target, path: base.join("shop").to_string_lossy().into_owned() }.to_path();
        let mut app = listing(&base, std::slice::from_ref(&root));
        found_first(&mut app, &base.join("shop/src/pay/Pay.kt").to_string_lossy(), "0:src/pay/Pay.kt");
        found_first(&mut app, "src/cart", "0:src/cart/");
        app.activate_quick_item(None);
        settle(&mut app, |a| picked_row(a, 0) == TreeRow::directory_id("src/cart"));
        found_first(&mut app, "build/out/app.txt", "0:[build/out/app.txt]");
        assert_eq!(["src", "readme.md", "nothing"].map(|name| host::is_directory(&root.join(name))), [Some(true), Some(false), None]);
    }
}
