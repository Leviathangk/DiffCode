//! The project's files as a tree, in the sidebar under the project list, or as a tab of the list (#167). Built to stay
//! readable in a narrow column: single-child directory chains share a row, indentation tightens as the tree gets
//! deeper, folders are a chevron and a name with no second icon, and a path bar says where the top row lives.

use super::components::{self, ListView, ViewState, LIST_PAD};
use crate::app::edits::can_rollback;
use crate::app::file_details;
use crate::app::file_tree::{self, TreeDetail, TreeRow};
use crate::app::project::ProjectId;
use crate::app::{copy_path_items, ids, App, MenuItem, PlatformRequest};
use crate::core::git::ChangeKind;
use crate::core::lang::l;
use crate::core::lf;
use crate::geom::Rect;
use crate::icons::Icon;
use crate::input::Key;
use crate::paint::{ColorRun, Overflow, TextRequest, TextStyle, Weight};
use crate::platform::Platform;
use crate::text_field::FieldOutcome;
use crate::ui::{Align, Id, Ui};
use crate::widgets::icon_button;

const ROW_HEIGHT: f32 = 22.0;
const LEADING: f32 = 8.0;

pub fn file_tree(app: &mut App, vs: &mut ViewState, ui: &mut Ui, platform: &mut dyn Platform, rect: Rect) {
    let Some(id) = app.selected else { return };
    let t = ui.theme;
    let mut area = rect;

    // The filter and its buttons.
    let top = area.take_top(t.s(36.0));
    let b = t.s(26.0);
    let collapse = Rect::new(top.right() - t.s(6.0) - b, top.y + t.s(9.0), b, t.s(24.0));
    let locate = collapse.offset(-(b + t.s(1.0)), 0.0);
    let ignored = locate.offset(-(b + t.s(1.0)), 0.0);
    let details = ignored.offset(-(b + t.s(1.0)), 0.0);
    let field_rect = Rect::new(top.x + t.s(8.0), top.y + t.s(8.0), details.x - t.s(4.0) - top.x - t.s(8.0), t.s(26.0));
    let tip = l("File Details: size, last change, last commit", "文件详情：大小、修改时间、最近一次提交");
    if icon_button(ui, Id::new("tree-details"), details, Icon::TextBulletListSquare, &tip, true, app.settings.tree_file_details).clicked {
        app.toggle_tree_details();
    }
    let showing = app.settings.show_ignored_files;
    if icon_button(ui, Id::new("tree-ignored"), ignored, Icon::Eye, &l("Show Ignored Files", "显示被忽略的文件"), true, showing).clicked {
        app.toggle_ignored_files();
    }
    let follow = app.settings.follow_file;
    let r = icon_button(ui, Id::new("tree-locate"), locate, Icon::Target, &l("Select Opened File (Alt+F1)", "定位当前文件 (Alt+F1)"), true, follow);
    if r.clicked {
        app.locate_in_tree();
    }
    if r.secondary {
        app.open_menu(
            ui.mouse(),
            vec![MenuItem::new(l("Always Select Opened File", "始终定位打开的文件"), |app| {
                app.settings.follow_file = !app.settings.follow_file;
                app.settings.save();
            })
            .checked(follow)],
        );
    }
    let Some(p) = app.project_mut(id) else { return };
    let was_filtering = !p.tree_filter.text.is_empty();
    let outcome = components::filter_field(ui, platform, Id::new("tree-filter"), field_rect, &mut p.tree_filter, &l("Filter files", "筛选文件"));
    if outcome == FieldOutcome::Changed {
        filter_changed(app, id, was_filtering);
    } else if matches!(outcome, FieldOutcome::Submit | FieldOutcome::Cancel) {
        if outcome == FieldOutcome::Cancel {
            if let Some(p) = app.project_mut(id) {
                p.tree_filter.set_text("");
            }
            filter_changed(app, id, was_filtering);
        }
        app.focus_request = Some(ids::tree());
    }

    if vs.appeared(Id::new("file-tree").with(id)) {
        if let Some(p) = app.project_mut(id) {
            p.load_tree();
        }
    }
    let Some(p) = app.project(id) else { return };
    let loaded = p.tree_index().is_some();
    let loading = p.is_loading_tree;
    let filtering = !p.tree_filter.text.trim().is_empty();
    let listing = vs.tree_rows(p);
    let rows = &listing.rows;
    // Collapse All, drawn once the rows are known: dimmed where a click would change nothing, every folder shown closed
    // or the filter's matches showing (they leave out what is open).
    let any_open = !filtering && rows.iter().any(|r| r.is_directory && r.expanded);
    if icon_button(ui, Id::new("tree-collapse"), collapse, Icon::ArrowCollapseAll, &l("Collapse All", "全部折叠"), any_open, false).clicked {
        if let Some(p) = app.project_mut(id) {
            p.tree_expanded.clear();
        }
        ui.request_repaint();
    }
    if !loaded {
        if loading {
            components::spinner(ui, area.center(), t.s(8.0), t.text3);
        }
        return;
    }
    let Some(p) = app.project(id) else { return };
    let only = p.only_folder().map(str::to_string);
    let list_key = ids::tree().with(("memory", id));
    let row_h = t.s(ROW_HEIGHT);
    if !filtering && (!rows.is_empty() || only.is_some()) {
        let bar = area.take_top(t.s(20.0));
        let top_index = ((vs.list(list_key).scroll.offset - t.s(LIST_PAD)) / row_h).max(0.0) as usize;
        // In the list, the strip under its tabs has the ✕.
        match path_bar(ui, bar, rows, top_index, &p.name, only.as_deref(), !app.settings.tree_in_list) {
            Some(PathBar::Row(target)) => {
                if let Some(p) = app.project_mut(id) {
                    p.tree_selected_id = Some(target);
                    p.tree_reveal = true;
                }
                return;
            }
            Some(PathBar::Whole) => return app.show_whole_repository(id),
            None => {}
        }
    }
    if rows.is_empty() {
        let (icon, title, detail) = match &only {
            _ if filtering => (Icon::Filter, l("No files match", "没有匹配的文件"), String::new()),
            // Another branch may not have it.
            Some(folder) => (Icon::Folder, l("This folder is not here now", "现在没有这个文件夹"), lf!("{folder} may be on another branch, or moved or deleted.", "{folder} 可能在别的分支上，或者已经移走、删除。")),
            None => (Icon::Folder, l("No files", "没有文件"), String::new()),
        };
        components::empty_state(ui, area, icon, &title, &detail);
        return;
    }

    let Some(p) = app.project(id) else { return };
    let deepest = rows.iter().map(|r| r.depth).max().unwrap_or(0).max(1) as f32;
    let indent = t.s(12.0).min((area.w * 0.3 / deepest).floor().max(5.0));
    let selected = p.tree_selected_id.clone();
    let guide = if filtering { None } else { active_guide(rows, selected.as_deref()) };
    let on_screen = app.viewer.request.as_ref().filter(|r| r.root == p.url).map(|r| TreeRow::file_id(&r.path));
    let flash = p.tree_flash.as_ref().map(|(f, _)| f.clone());
    let center = p.tree_reveal;
    let focused = ui.has_focus(ids::tree());

    // Esc: back to one row, then out of the filter.
    let escape = matches!(&ui.event, Some(crate::input::Event::Key { key: Key::Escape, mods, .. }) if mods.none());
    if focused && escape && !ui.is_consumed() {
        if let Some(p) = app.project_mut(id).filter(|p| p.picked_in_tree().len() > 1) {
            p.tree_selected_ids = p.tree_selected_id.iter().cloned().collect();
            ui.consume();
        }
    }

    // Typing in the tree filters it (speed search).
    let mut filter_text_changed = false;
    if let Some(p) = app.project_mut(id) {
        filter_text_changed = components::speed_search(ui, focused, &mut p.tree_filter);
    }
    if filter_text_changed {
        filter_changed(app, id, was_filtering);
        return;
    }

    let picked = app.project(id).map(|p| p.tree_selected_ids.clone()).unwrap_or_default();
    let view = ListView::new(ids::tree(), area, row_h, &listing.ids, selected.as_deref()).multi(&picked).center(center).draggable();
    let result = components::list(ui, vs.list(list_key), view, |ui, i, rect, _selected, _focused| {
        let row = &rows[i];
        let guide_level = guide.as_ref().and_then(|(level, prefix)| (row.depth > *level && row.path.starts_with(prefix.as_str())).then_some(*level));
        // The filter's matches say the folder they are in, from the one the project is narrowed to.
        let from = only.as_deref().map_or(0, |folder| folder.len() + 1);
        draw_row(ui, row, rect, indent, filtering.then_some(from), guide_level, flash.as_deref() == Some(row.id.as_str()), on_screen.as_deref() == Some(row.id.as_str()));
        // The whole path, as on the Mac: a filtered row's name can be cut short (#90).
        let row_id = ids::tree().with(("row", &row.id));
        let hover = crate::ui::Response { id: row_id, rect, hovered: ui.is_hovered(row_id), ..Default::default() };
        ui.tooltip(&hover, &row_tooltip(row));
    });
    if center {
        if let Some(p) = app.project_mut(id) {
            p.tree_reveal = false;
        }
    }

    let mut picked_one = result.select.is_some();
    if let Some(p) = app.project_mut(id) {
        if let Some(set) = result.multi.clone() {
            p.tree_selected_ids = set;
        }
        if let Some(sel) = result.select.clone() {
            p.tree_selected_id = sel;
        }
        // Picking several (#124) only picks; the viewer stays as it is.
        picked_one &= p.tree_selected_ids.len() < 2;
    }
    if picked_one {
        app.tree_selection_changed(id);
    }
    let picked = app.project(id).map(|p| p.picked_in_tree()).unwrap_or_default();
    if let Some(i) = result.clicked {
        if rows[i].is_directory {
            toggle(app, id, &rows[i]);
        }
    }
    // A drag starts inside the tree, where it moves the rows into the folder they are let go on (#81); once it leaves the
    // tree it goes on to other apps as the files.
    if let Some(i) = result.drag {
        let dragged = file_tree::outermost(&file_tree::targets(&rows[i], &picked, rows));
        app.tree_drag = Some(file_tree::TreeDrag { project: id, rows: dragged });
    }
    if let Some(drag) = app.tree_drag.clone().filter(|d| d.project == id) {
        let mouse = ui.mouse();
        let offset = vs.list(list_key).scroll.offset;
        let pad = t.s(LIST_PAD);
        let row_at = |y: f32| -> Option<usize> {
            let i = ((y - area.y + offset - pad) / row_h).floor();
            (i >= 0.0 && (i as usize) < rows.len()).then_some(i as usize)
        };
        let over = if area.contains(mouse) { row_at(mouse.y) } else { None };
        if result.dragging.is_some() && !area.contains(mouse) {
            app.tree_drag = None;
            app.drag_out(id, drag.rows.iter().map(|r| r.path.clone()).collect());
        } else if result.dragging.is_some() {
            // The folder it would land in, lit up.
            if let Some(row) = over.map(|i| &rows[i]).filter(|row| !file_tree::drop_moves(&drag.rows, row).is_empty()) {
                let folder = if row.is_directory { row.path.clone() } else { row.parent_path().to_string() };
                if let Some(at) = rows.iter().position(|r| r.is_directory && r.path == folder) {
                    let rect = Rect::new(area.x, area.y + pad + at as f32 * row_h - offset, area.w, row_h).inset_xy(t.s(6.0), 0.0);
                    ui.clipped(area, |ui| ui.round(rect, t.s(6.0), t.accent.alpha(0.22)));
                }
            }
        } else {
            app.tree_drag = None;
            let released = matches!(ui.event, Some(crate::input::Event::MouseUp { button: crate::input::MouseButton::Left, .. }));
            if let Some(i) = over.filter(|_| released) {
                app.move_in_tree(file_tree::drop_moves(&drag.rows, &rows[i]), id);
            }
        }
    }
    if let Some(i) = result.double_clicked {
        if !rows[i].is_directory {
            // Its tab is kept open (#120), unless the program chosen in Settings takes the file.
            app.open_from_tree(id, &rows[i].path, true);
        }
    }
    if let Some((i, at)) = result.menu {
        let targets = file_tree::targets(&rows[i], &picked, rows);
        let items = if targets.len() > 1 { rows_menu(app, id, targets) } else { row_menu(app, id, &rows[i]) };
        app.open_menu(at, items);
    }
    if let Some((key, mods, index)) = result.key {
        // F2 or Shift+F6 renames, Delete deletes (#81).
        let row = index.map(|i| &rows[i]);
        let rename = (key == Key::F(2) && mods.none()) || (key == Key::F(6) && mods.shift && !mods.ctrl && !mods.alt);
        if rename || (key == Key::Delete && mods.none()) {
            if let Some(row) = row {
                if !rename {
                    app.delete_from_tree(&file_tree::targets(row, &picked, rows), id);
                } else if !matches!(row.change.as_ref().map(|c| c.kind), Some(ChangeKind::Deleted)) {
                    app.rename_in_tree(row.path.clone(), row.is_directory, id);
                }
            }
            ui.consume();
        } else if key == Key::Char('c') && mods.ctrl && !mods.shift && !mods.alt {
            // The files themselves, as in Explorer.
            if let Some(row) = row {
                let paths = file_tree::outermost(&file_tree::targets(row, &picked, rows)).into_iter().map(|r| r.path);
                app.copy_files(&paths.collect::<Vec<_>>(), id);
            }
            ui.consume();
        } else if mods.none() && handle_key(app, id, key, index.map(|i| &rows[i]), rows, filtering) {
            ui.consume();
        }
    }
}

/// A row's path from the project's folder, and whether Git leaves it out.
fn row_tooltip(row: &TreeRow) -> String {
    if row.ignored {
        format!("{} — {}", row.path, l("ignored by Git", "已被 Git 忽略"))
    } else {
        row.path.clone()
    }
}

fn filter_changed(app: &mut App, id: ProjectId, was_filtering: bool) {
    let Some(p) = app.project_mut(id) else { return };
    p.update_tree_filter();
    // Leaving the filter: show the chosen file where it lives.
    if p.tree_filter.text.is_empty() && was_filtering {
        if let Some(path) = p.tree_selected_id.clone().and_then(|s| s.strip_prefix("f:").map(str::to_string)) {
            p.reveal_in_tree(&path, false);
        }
    }
}

/// The guide line to accent: the one that runs down from the selected row's parent.
fn active_guide(rows: &[TreeRow], selected: Option<&str>) -> Option<(usize, String)> {
    let row = rows.iter().find(|r| Some(r.id.as_str()) == selected)?;
    if row.depth == 0 {
        return None;
    }
    Some((row.depth - 1, format!("{}/", row.parent_path())))
}

/// Shows a file and hands it the keyboard.
fn open(app: &mut App, id: ProjectId, row: &TreeRow) {
    app.open_from_tree(id, &row.path, false);
}

fn toggle(app: &mut App, id: ProjectId, row: &TreeRow) {
    if !row.is_directory {
        return;
    }
    if let Some(p) = app.project_mut(id) {
        if !p.tree_expanded.remove(&row.path) {
            p.tree_expanded.insert(row.path.clone());
        }
    }
}

fn handle_key(app: &mut App, id: ProjectId, key: Key, row: Option<&TreeRow>, rows: &[TreeRow], filtering: bool) -> bool {
    match key {
        // Close the folder, or step out to the one above.
        Key::Left => {
            let Some(row) = row.filter(|_| !filtering) else { return true };
            if row.is_directory && row.expanded {
                if let Some(p) = app.project_mut(id) {
                    p.tree_expanded.remove(&row.path);
                }
            } else if let Some(index) = rows.iter().position(|r| r.id == row.id) {
                if let Some(parent) = rows[..index].iter().rev().find(|r| r.depth < row.depth) {
                    if let Some(p) = app.project_mut(id) {
                        p.tree_selected_id = Some(parent.id.clone());
                    }
                }
            }
            true
        }
        // Open the folder, or step into it.
        Key::Right => {
            let Some(row) = row.filter(|r| r.is_directory && !filtering) else { return true };
            if !row.expanded {
                if let Some(p) = app.project_mut(id) {
                    p.tree_expanded.insert(row.path.clone());
                }
            } else if let Some(index) = rows.iter().position(|r| r.id == row.id) {
                if let Some(next) = rows.get(index + 1) {
                    if let Some(p) = app.project_mut(id) {
                        p.tree_selected_id = Some(next.id.clone());
                    }
                }
            }
            true
        }
        Key::Enter => {
            match row {
                Some(r) if r.is_directory => toggle(app, id, r),
                Some(r) => open(app, id, r),
                None => {}
            }
            true
        }
        _ => false,
    }
}

/// What "Add to .gitignore" would leave out for a row: an untracked file, or a folder that holds nothing but untracked
/// files; nothing for anything git tracks or already ignores.
fn ignore_targets(app: &App, id: ProjectId, row: &TreeRow) -> Vec<(String, bool)> {
    let Some(p) = app.project(id) else { return Vec::new() };
    if row.ignored {
        return Vec::new();
    }
    if !row.is_directory {
        let untracked = row.change.as_ref().is_some_and(|c| c.kind == ChangeKind::Untracked);
        return if untracked { vec![(row.path.clone(), false)] } else { Vec::new() };
    }
    if row.changed_below == 0 {
        return Vec::new();
    }
    let untracked: std::collections::HashSet<&str> = p.changes().iter().filter(|c| c.kind == ChangeKind::Untracked).map(|c| c.path.as_str()).collect();
    match p.tree_index() {
        Some(index) if index.holds_only(&row.path, &untracked) => vec![(row.path.clone(), true)],
        _ => Vec::new(),
    }
}

/// Whether "Stop Tracking and Add to .gitignore" is offered for a row: a file git tracks, or a folder holding one; not
/// what git already ignores, nor `.gitignore` itself.
fn tracks_files(app: &App, id: ProjectId, row: &TreeRow) -> bool {
    let Some(p) = app.project(id) else { return false };
    if row.ignored || row.path == ".gitignore" {
        return false;
    }
    if !row.is_directory {
        return !matches!(row.change.as_ref().map(|c| c.kind), Some(ChangeKind::Untracked | ChangeKind::Deleted));
    }
    // A deleted file is not there to stop tracking: one taken out already is a deletion too.
    let gone: std::collections::HashSet<&str> =
        p.changes().iter().filter(|c| matches!(c.kind, ChangeKind::Untracked | ChangeKind::Deleted)).map(|c| c.path.as_str()).collect();
    p.tree_index().is_some_and(|index| index.holds_other_than(&row.path, &gone))
}

/// Whether a folder holds a file git knows, so has commits to list: one of only new files has none.
fn folder_has_history(app: &App, id: ProjectId, row: &TreeRow) -> bool {
    let Some(p) = app.project(id) else { return false };
    if row.ignored {
        return false;
    }
    let new: std::collections::HashSet<&str> =
        p.changes().iter().filter(|c| matches!(c.kind, ChangeKind::Untracked | ChangeKind::Added)).map(|c| c.path.as_str()).collect();
    p.tree_index().is_some_and(|index| index.holds_other_than(&row.path, &new))
}

/// "Copy": the files themselves, to be pasted into Explorer or another app. None for a repository on another computer,
/// which has no files here to copy, and for files that are deleted.
fn copy_item(app: &App, id: ProjectId, rows: &[TreeRow]) -> Option<MenuItem> {
    let there = |r: &TreeRow| !matches!(r.change.as_ref().map(|c| c.kind), Some(ChangeKind::Deleted));
    app.project(id).filter(|p| !crate::core::ssh::is_remote(&p.url) && rows.iter().any(there))?;
    let paths: Vec<String> = file_tree::outermost(rows).into_iter().map(|r| r.path).collect();
    Some(MenuItem::new(l("Copy", "复制"), move |app| app.copy_files(&paths, id)).shortcut("Ctrl+C"))
}

/// The menu of several picked rows (#124).
fn rows_menu(app: &App, id: ProjectId, rows: Vec<TreeRow>) -> Vec<MenuItem> {
    let Some(p) = app.project(id) else { return Vec::new() };
    let paths: Vec<String> = rows.iter().map(|r| r.path.clone()).collect();
    let copy = copy_path_items(paths.clone(), p.url.clone());
    let mut items: Vec<MenuItem> = copy_item(app, id, &rows).into_iter().collect();
    if let Some(compare) = app.compare_rows_item(id, &rows) {
        items.push(compare);
        items.push(MenuItem::separator());
    }
    if app.has_terminal() {
        items.push(MenuItem::new(l("Insert Paths into Terminal", "把路径插入终端"), move |app| app.insert_paths_in_terminal(&paths, id)));
        items.push(MenuItem::separator());
    }
    if rows.iter().any(|r| !matches!(r.change.as_ref().map(|c| c.kind), Some(ChangeKind::Deleted))) {
        items.push(MenuItem::new(l("Delete…", "删除…"), move |app| app.delete_from_tree(&rows, id)).shortcut("Delete"));
        items.push(MenuItem::separator());
    }
    items.extend(copy);
    items
}

fn row_menu(app: &mut App, id: ProjectId, row: &TreeRow) -> Vec<MenuItem> {
    let Some(p) = app.project(id) else { return Vec::new() };
    let full = crate::core::diff::join_repo_path(&p.url, &row.path);
    let copy = copy_path_items(vec![row.path.clone()], p.url.clone());
    let mut items = Vec::new();
    let copy_files = copy_item(app, id, std::slice::from_ref(row));
    let file_items = |items: &mut Vec<MenuItem>| {
        let (path, dir) = (row.path.clone(), row.is_directory);
        items.push(MenuItem::new(l("Rename…", "重命名…"), move |app| app.rename_in_tree(path, dir, id)).shortcut("F2"));
        let rows = [row.clone()];
        items.push(MenuItem::new(l("Delete…", "删除…"), move |app| app.delete_from_tree(&rows, id)).shortcut("Delete"));
    };
    if row.is_directory {
        let r = row.clone();
        items.push(MenuItem::new(if row.expanded { l("Collapse", "折叠") } else { l("Expand", "展开") }, move |app| toggle(app, id, &r)));
        items.push(MenuItem::new(l("Collapse All", "全部折叠"), move |app| {
            if let Some(p) = app.project_mut(id) {
                p.tree_expanded.clear();
            }
        }));
        let history = folder_has_history(app, id, row);
        let only = app.only_folder_item(id, &row.path).filter(|_| !row.ignored);
        if only.is_some() || history || app.has_terminal() {
            items.push(MenuItem::separator());
        }
        items.extend(only);
        if history {
            let path = row.path.clone();
            items.push(MenuItem::new(l("Show History", "查看历史"), move |app| app.show_folder_history(&path, id)));
        }
        if app.has_terminal() {
            let dir = full.clone();
            items.push(MenuItem::new(l("Open Terminal Here", "在这里打开终端"), move |app| {
                app.open_terminal(id, Some(dir));
            }));
        }
        items.push(MenuItem::separator());
        items.extend(copy_files);
        file_items(&mut items);
    } else {
        let r = row.clone();
        items.push(MenuItem::new(l("Open", "打开"), move |app| open(app, id, &r)));
        items.extend(copy_files);
        let root = p.url.clone();
        let remote = crate::core::ssh::is_remote(&root);
        if !remote {
            items.push(app.open_in_editor_item(&root, &row.path));
        }
        if !row.ignored && !matches!(row.change.as_ref().map(|c| c.kind), Some(ChangeKind::Untracked | ChangeKind::Added)) {
            let path = row.path.clone();
            items.push(MenuItem::new(l("Show History", "查看历史"), move |app| app.show_history_of_path(&path, id)));
        }
        app.add_codex_item(&mut items, &row.path, id);
        if app.has_terminal() {
            let paths = [row.path.clone()];
            items.push(MenuItem::new(l("Insert Path into Terminal", "把路径插入终端"), move |app| app.insert_paths_in_terminal(&paths, id)));
        }
        if let Some(change) = row.change.as_ref().filter(|c| !remote && can_rollback(c)) {
            items.push(MenuItem::separator());
            let c = change.clone();
            items.push(MenuItem::new(l("Rollback…", "回滚…"), move |app| app.rollback(vec![c], id, true)));
        }
        if !matches!(row.change.as_ref().map(|c| c.kind), Some(ChangeKind::Deleted)) {
            items.push(MenuItem::separator());
            file_items(&mut items);
        }
    }
    let ignore = app.ignore_menu_items(ignore_targets(app, id, row), id);
    if !ignore.is_empty() {
        items.push(MenuItem::separator());
        items.extend(ignore);
    } else if tracks_files(app, id, row) {
        items.push(MenuItem::separator());
        let (path, dir) = (row.path.clone(), row.is_directory);
        items.push(MenuItem::new(l("Stop Tracking and Add to .gitignore…", "停止跟踪并添加到 .gitignore…"), move |app| app.untrack(path, dir, id)));
    }
    items.push(MenuItem::separator());
    let remote = crate::core::ssh::is_remote(&full);
    if !remote {
        items.push(MenuItem::new(l("Reveal in File Explorer", "在资源管理器中显示"), move |app| app.requests.push(PlatformRequest::Reveal(full))));
    }
    items.extend(copy);
    // The whole project, whichever row was clicked.
    if !remote {
        items.push(MenuItem::separator());
        items.push(app.open_project_in_editor_item(id));
    }
    items
}

/// What of the path bar was clicked: the folder it names, whose row is then selected, or its ✕.
enum PathBar {
    Row(String),
    Whole,
}

/// One line that names the folder the top of the list is inside, so a thinly indented tree never loses its place: at the
/// tree's own top the project, or the folder it is narrowed to (`only`), with a ✕ (`clears`) out of that.
fn path_bar(ui: &mut Ui, rect: Rect, rows: &[TreeRow], top: usize, root: &str, only: Option<&str>, clears: bool) -> Option<PathBar> {
    let t = ui.theme;
    let enclosing = file_tree::enclosing(rows, top.min(rows.len().saturating_sub(1))).pop();
    let r = ui.interact(Id::new("tree-path-bar"), rect);
    let icon = t.s(11.0);
    let x = rect.x + t.s(12.0);
    let folder = enclosing.as_ref().map(|e| e.path.as_str()).or(only);
    let color = if only.is_some() { t.accent } else { t.text3 };
    ui.icon(if folder.is_some() { Icon::Folder } else { Icon::Cube }, Rect::new(x, rect.center().y - icon / 2.0, icon, icon), color);
    let text = folder.map_or_else(|| root.to_string(), |path| path.replace('/', " › "));
    let mut right = rect.right() - t.s(12.0);
    ui.hline(rect.x, rect.bottom() - 1.0, rect.w, t.hairline.alpha(0.7));
    if only.is_some() && clears {
        let close = Rect::new(rect.right() - t.s(6.0) - t.s(16.0), rect.center().y - t.s(8.0), t.s(16.0), t.s(16.0));
        let c = ui.interact(Id::new("tree-path-bar-close"), close);
        if c.hovered {
            ui.round(close, t.s(8.0), t.accent.alpha(0.15));
        }
        ui.icon(Icon::Dismiss, close.inset(t.s(3.5)), color);
        ui.tooltip(&c, &l("Show Whole Repository", "显示整个仓库"));
        if c.clicked {
            return Some(PathBar::Whole);
        }
        right = close.x - t.s(4.0);
    }
    let tr = Rect::new(x + icon + t.s(5.0), rect.y, (right - x - icon - t.s(5.0)).max(0.0), rect.h);
    ui.label_with(tr, &text, t.font_w(10.5, Weight::Medium), color, Align::Left, Overflow::EllipsisMiddle);
    ui.tooltip(&r, &match only {
        Some(only) => format!("{}\n{}", folder.unwrap_or(only), lf!("Only {only}", "只看 {only}")),
        None => folder.unwrap_or(root).to_string(),
    });
    enclosing.filter(|_| r.clicked).map(|e| PathBar::Row(e.id))
}

/// A file's size, last change and last commit, right-aligned beside its name: as many of the three as there is room for
/// right of `name_end`, where the whole name ends, and always the size. Returns where the rest of the row has to stop.
fn draw_details(ui: &mut Ui, detail: &TreeDetail, rect: Rect, name_end: f32, right: f32) -> f32 {
    let t = ui.theme;
    let (font, gap) = (t.font(10.5), t.s(7.0));
    let date = ui.text_width("0000/00/00 00:00", font).ceil();
    let size = file_details::size_text(detail.size);
    let size_w = ui.text_width(&size, font).ceil();
    let room = right - name_end - size_w;
    let mut x = right;
    if room >= 2.0 * (date + gap) {
        x -= date;
        // A file without a commit keeps the column empty, so its last change is not taken for one.
        if let Some(committed) = detail.committed {
            let text = file_details::date_text(committed);
            ui.label_with(Rect::new(x, rect.y, date, rect.h), &text, font, t.text3.alpha(0.75), Align::Right, Overflow::Clip);
        }
        x -= gap;
    }
    if room >= date + gap {
        x -= date;
        ui.label_with(Rect::new(x, rect.y, date, rect.h), &file_details::date_text(detail.modified), font, t.text3, Align::Right, Overflow::Clip);
        x -= gap;
    }
    x -= size_w;
    ui.label_with(Rect::new(x, rect.y, size_w, rect.h), &size, font, t.text3, Align::Left, Overflow::Clip);
    x - t.s(5.0)
}

/// `directories_from`: filtered, a file says the folder it is in, from this place in its path on.
#[allow(clippy::too_many_arguments)]
fn draw_row(ui: &mut Ui, row: &TreeRow, rect: Rect, indent: f32, directories_from: Option<usize>, guide_level: Option<usize>, flashing: bool, on_screen: bool) {
    let t = ui.theme;
    let leading = t.s(LEADING);
    if flashing {
        ui.round(rect.inset_xy(t.s(6.0), 0.0), t.s(6.0), t.accent.alpha(0.32));
    }
    // Hairlines that run down from each open folder's chevron.
    if row.depth > 0 {
        let origin = rect.x + leading + t.s(12.0) / 2.0;
        for level in 0..row.depth {
            let x = (origin + level as f32 * indent).round();
            let color = if Some(level) == guide_level { t.accent.alpha(0.8) } else { t.text3.alpha(0.28) };
            ui.vline(x, rect.y, rect.h, color);
        }
    }
    let x = rect.x + leading + row.depth as f32 * indent;
    let right = rect.right() - t.s(12.0);
    let cy = rect.center().y;
    let slot = t.s(12.0);
    if row.is_directory {
        let s = t.s(10.0);
        ui.icon(if row.expanded { Icon::ChevronDown } else { Icon::ChevronRight }, Rect::new(x + (slot - s) / 2.0, cy - s / 2.0, s, s), t.text3);
        let mut end = right;
        if row.changed_below > 0 {
            let color = t.status(Some(ChangeKind::Modified));
            let font = t.font_w(10.0, Weight::Semibold);
            let text = row.changed_below.to_string();
            let w = ui.text_width(&text, font).ceil() + t.s(10.0);
            let h = t.s(15.0);
            let b = Rect::new(right - w, cy - h / 2.0, w, h);
            ui.round(b, h / 2.0, color.alpha(0.14));
            ui.label_with(b, &text, font, color, Align::Center, Overflow::Clip);
            end = b.x - t.s(4.0);
        }
        // "app/src/main" keeps its last folder at full strength and lets the rest recede. An ignored folder takes the
        // scheme's colour for ignored files.
        let name_x = x + slot + t.s(5.0);
        let lead = row.name.rfind('/').map_or(0, |i| i + 1);
        let mut style = TextStyle::new(t.font_w(12.5, Weight::Medium));
        style.max_width = Some((end - name_x).max(1.0));
        style.overflow = Overflow::EllipsisMiddle;
        let runs = if lead > 0 { vec![ColorRun { range: 0..lead as u32, color: t.text3 }] } else { Vec::new() };
        let layout = ui.layout(TextRequest { text: std::sync::Arc::from(row.name.as_str()), style, runs, bold_ranges: Vec::new() });
        ui.draw_layout(&layout, Rect::new(name_x, rect.y, end - name_x, rect.h), if row.ignored { t.ignored } else { t.text }, Align::Left);
        return;
    }
    components::file_icon(ui, Rect::new(x, rect.y, slot, rect.h), &row.path, 11.5);
    let name_x = x + slot + t.s(5.0);
    let font = t.font_w(12.5, if on_screen { Weight::Semibold } else { Weight::Regular });
    let whole_name = components::fuzzy_width(ui, &row.name, &row.positions, row.path.len() - row.name.len(), font);
    let mut end = right;
    if let Some(detail) = &row.detail {
        let letter = if row.change.is_some() { slot + t.s(4.0) } else { 0.0 };
        end = draw_details(ui, detail, rect, name_x + whole_name + letter + t.s(5.0), right);
    }
    if let Some(change) = &row.change {
        let font = t.font_w(10.5, Weight::Bold);
        ui.label_with(Rect::new(end - slot, rect.y, slot, rect.h), change.kind.letter(), font, t.status(Some(change.kind)), Align::Center, Overflow::Clip);
        end -= slot + t.s(4.0);
    }
    let base = if row.ignored { t.ignored } else { t.status(row.change.as_ref().map(|c| c.kind)) };
    let offset = row.path.len() - row.name.len();
    let name_w = whole_name.min((end - name_x).max(0.0));
    let layout = components::fuzzy_label(ui, Rect::new(name_x, rect.y, name_w + 1.0, rect.h), &row.name, &row.positions, offset, base, font, Overflow::EllipsisMiddle);
    if row.change.as_ref().is_some_and(|c| c.kind == ChangeKind::Deleted) {
        let w = layout.size().w;
        ui.hline(name_x, cy, w, t.status(Some(ChangeKind::Deleted)).alpha(0.7));
    }
    if let Some(from) = directories_from {
        let directory = row.path.rfind('/').and_then(|i| row.path.get(from..i)).unwrap_or("");
        if !directory.is_empty() {
            let dx = name_x + name_w + t.s(5.0);
            if end - dx > t.s(20.0) {
                // Keeps both ends: the module a file belongs to and the folder it sits in.
                components::fuzzy_label(ui, Rect::new(dx, rect.y, end - dx, rect.h), directory, &row.positions, from, t.text3, t.font(11.0), Overflow::EllipsisMiddle);
            }
        }
    }
}
