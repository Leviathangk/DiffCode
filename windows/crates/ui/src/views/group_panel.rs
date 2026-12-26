//! The middle column for a group (#32): the changes of all its repositories, each under its own header, and one
//! message that commits each repository's ticked files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use super::components::{self, ListView, ViewState};
use super::project_panel::{add_patch_items, draw_change_row, hover_tip, reveal_items, tab_button, RowClicks};
use crate::app::change_tree::{ChangeRow, RowKind};
use crate::app::edits::{can_delete, can_rollback};
use crate::app::group_changes::split;
use crate::app::listing::Listing;
use crate::app::project::ProjectId;
use crate::app::settings::COMMIT_BOX_RANGE;
use crate::app::{ids, App, MenuItem, PlatformRequest};
use crate::core::git::{ChangeKind, FileChange};
use crate::core::lang::l;
use crate::core::lf;
use crate::geom::{Point, Rect, Size};
use crate::icons::Icon;
use crate::input::Key;
use crate::paint::{Overflow, Weight};
use crate::platform::Platform;
use crate::text_field::FieldOutcome;
use crate::ui::{Align, Id, Ui};
use crate::widgets::{icon_button, splitter};

pub fn group_panel(app: &mut App, vs: &mut ViewState, ui: &mut Ui, platform: &mut dyn Platform, folder: PathBuf, rect: Rect) {
    let t = ui.theme;
    ui.fill(rect, t.panel);
    app.follow_active_selection();
    let members = app.group_projects(&folder);
    let total: usize = members.iter().filter_map(|id| app.project(*id)).map(|p| p.listed_files().len()).sum();
    let mut area = rect;
    let tabs_rect = area.take_top(t.s(38.0));
    tabs(app, ui, &folder, total, tabs_rect);
    ui.hline(area.x, area.y, area.w, t.hairline);
    area.take_top(1.0);
    let column_h = area.h;
    if total > 0 {
        let h = commit_height(app, ui, column_h);
        let bottom = area.take_bottom(h.min(area.h));
        commit_panel(app, ui, platform, &folder, &members, bottom, column_h);
    }
    if total > 8 || !app.group_filter.text.is_empty() {
        let row = area.take_top(t.s(36.0));
        let field = Rect::new(row.x + t.s(8.0), row.y + t.s(8.0), row.w - t.s(16.0), t.s(26.0));
        let outcome = components::filter_field(ui, platform, Id::new("group-filter"), field, &mut app.group_filter, &l("Filter files", "筛选文件"));
        if matches!(outcome, FieldOutcome::Submit | FieldOutcome::Cancel) {
            if outcome == FieldOutcome::Cancel {
                app.group_filter.set_text("");
            }
            app.focus_request = Some(ids::list());
        }
    }
    if total == 0 {
        if members.iter().all(|id| app.project(*id).is_some_and(|p| p.has_loaded)) {
            let n = members.len();
            let detail = if n == 1 { l("1 repository in this group", "这个分组里有 1 个仓库") } else { lf!("{n} repositories in this group", "这个分组里有 {n} 个仓库") };
            // Narrowed to a folder, one may have changes elsewhere.
            let left_out: usize = members.iter().filter_map(|id| app.project(*id)).map(|p| p.left_out()).sum();
            let (title, detail) = match left_out {
                0 => (l("Every repository is clean", "所有仓库都很干净"), detail),
                1 => (l("No changes to show", "没有可显示的改动"), l("1 change is outside the folder its repository is narrowed to.", "有 1 个改动在仓库“只看”的文件夹之外。")),
                _ => (l("No changes to show", "没有可显示的改动"), lf!("{left_out} changes are outside the folders their repositories are narrowed to.", "有 {left_out} 个改动在仓库“只看”的文件夹之外。")),
            };
            components::empty_state(ui, area, Icon::CheckmarkCircle, &title, &detail);
        }
        return;
    }
    let listing = vs.listing(ids::list().with("group-changes"), app.group_listing_key(&folder), |key| app.group_listing(&folder, key));
    if listing.rows.is_empty() {
        components::empty_state(ui, area, Icon::Filter, &l("No files match", "没有匹配的文件"), "");
        return;
    }
    list(app, vs, ui, &folder, &listing, area);
}

/// The top row, level with the window's title bar, as a repository's own list has it: the list's name and count, then
/// its buttons.
fn tabs(app: &mut App, ui: &mut Ui, folder: &Path, total: usize, rect: Rect) {
    let t = ui.theme;
    let mut x = rect.x + t.s(8.0);
    let cy = rect.center().y;
    if tab_button(ui, &mut x, cy, &l("Changes", "变更"), Some(total), "Alt+0", true) {
        app.focus_list();
    }
    let size = Size::new(t.s(26.0), t.s(24.0));
    // The caption buttons and the layout button, as a repository's own list has them (#43).
    let caption = if app.is_top_right(crate::layout::Region::List) { app.caption_width } else { 0.0 };
    let mut right = rect.right() - t.s(8.0) - caption;
    if app.hosts_switches(crate::layout::Region::List) {
        right = super::layout_switches::button(app, ui, right, cy, true) - t.s(8.0);
    }
    let mut next = || {
        right -= size.w;
        let r = Rect::new(right, cy - size.h / 2.0, size.w, size.h);
        right -= t.s(4.0);
        r
    };
    let flat = app.settings.flat_list;
    let icon = if flat { Icon::List } else { Icon::TextBulletListTree };
    if icon_button(ui, Id::new("group-flat"), next(), icon, &l("Toggle Tree / Flat List", "切换 目录树 / 平铺列表"), true, false).clicked {
        app.settings.flat_list = !app.settings.flat_list;
        app.settings.save();
    }
    if icon_button(ui, Id::new("group-refresh"), next(), Icon::ArrowClockwise, &app.tip(l("Refresh", "刷新"), "git.refresh"), true, false).clicked {
        app.refresh_group_changes(folder);
    }
    let targets: usize = app.group_selected_files().iter().map(|(_, files)| files.iter().filter(|c| can_rollback(c)).count()).sum();
    if icon_button(ui, Id::new("group-rollback"), next(), Icon::ArrowUndo, &l("Rollback… (Ctrl+Alt+Z)", "回滚… (Ctrl+Alt+Z)"), targets > 0, false).clicked {
        let parts = app.group_selected_files();
        app.rollback_in_group(parts);
    }
    // The group's name, in what room is left.
    let name = app.group_name(folder);
    let gap = t.s(8.0);
    let end = right - gap;
    if end - x > t.s(24.0) {
        let r = Rect::new(x + gap, rect.y, end - x - gap, rect.h);
        ui.label_with(r, &name, t.font(11.5), t.text3, Align::Left, Overflow::EllipsisMiddle);
        let hit = ui.interact(Id::new("group-name"), r);
        ui.tooltip(&hit, &app.group_tip(folder));
    }
}

fn list(app: &mut App, vs: &mut ViewState, ui: &mut Ui, folder: &Path, listing: &Listing, area: Rect) {
    let t = ui.theme;
    let rows = &listing.rows;
    let members = app.group_projects(folder);
    let selected = app.group_selection.clone();
    let multi = app.group_selected_ids.clone();
    let flat = app.settings.flat_list;
    let staging = app.settings.use_staging_area;
    let mut clicks = RowClicks::default();
    let row_h = t.s(24.0);
    let list_id = ids::list();
    let memory = list_id.with(("group-changes", folder));
    let view = ListView::new(list_id, area, row_h, &listing.ids, selected.as_deref()).multi(&multi).draggable().steady();
    let result = components::list(ui, vs.list(memory), view, |ui, i, r, _, _| {
        let from = split(&rows[i].id).filter(|_| flat).and_then(|(id, _)| app.project(id)).map(|p| p.listed_from());
        draw_change_row(ui, list_id, &rows[i], i, r, from, Some((app.group_inclusion(&rows[i], &members, listing), staging)), &mut clicks);
    });
    hover_tip(ui, vs, area, row_h, rows, memory, !staging);

    if let Some(set) = result.multi.clone() {
        app.group_selected_ids = set;
    }
    if let Some(i) = clicks.chevron {
        app.toggle_group_row(&rows[i]);
    }
    if let Some(i) = clicks.tick {
        let parts = app.group_files_for(&HashSet::from([rows[i].id.clone()]), folder);
        app.toggle_group_inclusion(parts);
    }
    if let Some(sel) = result.select.clone() {
        if sel != app.group_selection {
            app.pick_in_group(sel);
        }
    }
    if let Some(i) = result.drag {
        app.drag_group_rows(&rows[i].id, folder);
    }
    if let Some(i) = result.double_clicked {
        if rows[i].file().is_some() {
            app.pin_preview();
            app.focus_viewer();
        } else {
            app.toggle_group_row(&rows[i]);
        }
    }
    if let Some((i, at)) = result.menu {
        let items = row_menu(app, folder, &rows[i]);
        app.open_menu(at, items);
    }
    if let Some((key, mods, index)) = result.key {
        if !mods.none() {
            return;
        }
        let row = index.map(|i| rows[i].clone());
        let handled = match key {
            Key::Escape => {
                let had = !app.group_filter.text.is_empty();
                if had {
                    app.group_filter.set_text("");
                }
                had
            }
            // Backspace and Delete: new files go to the Recycle Bin.
            Key::Backspace => {
                let parts = app.group_selected_files();
                app.delete_in_group(parts);
                true
            }
            // Space ticks or unticks the selection.
            Key::Space => {
                let parts = app.group_selected_files();
                app.toggle_group_inclusion(parts);
                true
            }
            // ← folds, or moves to the row above.
            Key::Left => {
                if let Some(row) = row {
                    if row.file().is_none() && row.expanded {
                        app.set_group_row(&row, false);
                    } else if let Some(i) = rows.iter().position(|r| r.id == row.id) {
                        if let Some(parent) = rows[..i].iter().rev().find(|r| r.depth < row.depth) {
                            app.group_selected_ids = [parent.id.clone()].into_iter().collect();
                            app.pick_in_group(Some(parent.id.clone()));
                        }
                    }
                }
                true
            }
            Key::Right => {
                if let Some(row) = row {
                    app.set_group_row(&row, true);
                }
                true
            }
            Key::Enter => {
                match row {
                    Some(r) if r.file().is_none() => app.toggle_group_row(&r),
                    _ => app.focus_viewer(),
                }
                true
            }
            _ => false,
        };
        if handled {
            ui.consume();
        }
    }
}

fn row_menu(app: &mut App, folder: &Path, row: &ChangeRow) -> Vec<MenuItem> {
    let mut items = Vec::new();
    let targets = app.group_edit_targets(&row.id, folder);
    let project = split(&row.id).map(|(id, _)| id);
    if let (Some(file), Some(id)) = (row.file(), project) {
        let r = row.id.clone();
        items.push(
            MenuItem::new(l("Show Diff", "查看差异"), move |app| {
                app.pick_in_group(Some(r));
                app.focus_viewer();
            })
            .shortcut("Ctrl+D"),
        );
        if !matches!(file.kind, ChangeKind::Untracked | ChangeKind::Added | ChangeKind::Conflicted) {
            let path = file.path.clone();
            items.push(MenuItem::new(l("Show History", "查看历史"), move |app| app.show_history_of_path(&path, id)));
        }
        app.add_codex_item(&mut items, &file.path, id);
        items.push(MenuItem::separator());
        add_edit_items(targets.clone(), &mut items);
        add_group_patch_items(app, targets, &mut items);
        reveal_items(app, id, &file.path, &mut items);
        return items;
    }
    add_edit_items(targets.clone(), &mut items);
    add_group_patch_items(app, targets, &mut items);
    let r = row.clone();
    items.push(MenuItem::new(if row.expanded { l("Collapse", "折叠") } else { l("Expand", "展开") }, move |app| app.toggle_group_row(&r)));
    let f = folder.to_path_buf();
    items.push(MenuItem::new(l("Expand All", "全部展开"), move |app| app.expand_all_in_group(&f)));
    if let (RowKind::Repository { .. }, Some(id)) = (&row.kind, project) {
        items.push(MenuItem::separator());
        items.push(MenuItem::new(l("Show in Its Own List", "在它自己的列表中查看"), move |app| app.select(id)));
        if let Some(url) = app.project(id).map(|p| p.url.clone()).filter(|u| !crate::core::ssh::is_remote(u)) {
            items.push(MenuItem::new(l("Reveal in File Explorer", "在资源管理器中显示"), move |app| app.requests.push(PlatformRequest::Reveal(url))));
        }
    }
    items
}

/// "Create Patch…" and "Copy as Patch" (#141): a patch is of one repository.
fn add_group_patch_items(app: &App, targets: Vec<(ProjectId, Vec<FileChange>)>, items: &mut Vec<MenuItem>) {
    let mut parts = targets.into_iter().filter(|(_, files)| files.iter().any(crate::core::patches::takes));
    if let (Some((id, files)), None) = (parts.next(), parts.next()) {
        add_patch_items(app, id, files, items);
    }
}

/// "Rollback…" and "Delete…" for whatever the menu applies to, in each repository.
fn add_edit_items(targets: Vec<(ProjectId, Vec<FileChange>)>, items: &mut Vec<MenuItem>) {
    let rollback: Vec<(ProjectId, Vec<FileChange>)> =
        targets.iter().map(|(id, f)| (*id, f.iter().filter(|c| can_rollback(c)).cloned().collect::<Vec<_>>())).filter(|(_, f)| !f.is_empty()).collect();
    let delete: Vec<(ProjectId, Vec<FileChange>)> =
        targets.iter().map(|(id, f)| (*id, f.iter().filter(|c| can_delete(c)).cloned().collect::<Vec<_>>())).filter(|(_, f)| !f.is_empty()).collect();
    let (rolled, deleted): (usize, usize) = (rollback.iter().map(|(_, f)| f.len()).sum(), delete.iter().map(|(_, f)| f.len()).sum());
    if rolled > 0 {
        let title = if rolled == 1 { l("Rollback…", "回滚…") } else { lf!("Rollback {rolled} Files…", "回滚 {rolled} 个文件…") };
        items.push(MenuItem::new(title, move |app| app.rollback_in_group(rollback)).shortcut("Ctrl+Alt+Z"));
    }
    if deleted > 0 {
        let title = if deleted == 1 { l("Delete…", "删除…") } else { lf!("Delete {deleted} Files…", "删除 {deleted} 个文件…") };
        items.push(MenuItem::new(title, move |app| app.delete_in_group(delete)).shortcut("Delete"));
    }
    if rolled > 0 || deleted > 0 {
        items.push(MenuItem::separator());
    }
}

// MARK: - Commit

fn ceiling(column_h: f32) -> f32 {
    COMMIT_BOX_RANGE.0.max(COMMIT_BOX_RANGE.1.min(column_h - 220.0))
}

fn commit_height(app: &App, ui: &mut Ui, column_h: f32) -> f32 {
    let t = ui.theme;
    t.s(7.0) + t.s(16.0) + t.s(7.0) + app.settings.commit_box_height.min(ceiling(column_h)) + t.s(10.0)
}

/// The bottom of a group's list: what will be committed where, then the message box with the Commit button in it.
fn commit_panel(app: &mut App, ui: &mut Ui, platform: &mut dyn Platform, folder: &Path, members: &[ProjectId], rect: Rect, column_h: f32) {
    let t = ui.theme;
    let mut included = 0;
    let mut total = 0;
    let mut repositories = 0;
    let mut partial = 0;
    let (mut added, mut deleted) = (0usize, 0usize);
    for p in members.iter().filter_map(|id| app.project(*id)) {
        total += p.listed_files().len();
        let (mut picked, mut more, mut fewer) = (0, 0, 0);
        let mut out = Vec::new();
        for change in p.included() {
            picked += 1;
            more += change.additions.unwrap_or(0);
            fewer += change.deletions.unwrap_or(0);
            // In the staging-area mode (#35) lines left out are the index's business: its counts are exact.
            if !p.staging() && !p.excluded_lines.is_empty() {
                out.extend(p.excluded_lines.get(&change.path));
            }
        }
        if picked == 0 {
            continue;
        }
        repositories += 1;
        included += picked;
        partial += out.iter().filter(|s| !s.is_empty()).count();
        let out_added: usize = out.iter().map(|s| s.iter().filter(|l| !l.removed).count()).sum();
        let out_removed: usize = out.iter().map(|s| s.iter().filter(|l| l.removed).count()).sum();
        added += more.saturating_sub(out_added);
        deleted += fewer.saturating_sub(out_removed);
    }
    let committing = app.is_group_committing;
    let has_message = !app.group_message_text(folder).trim().is_empty();
    let can_commit = included > 0 && !committing && has_message;

    ui.hline(rect.x, rect.y, rect.w, t.hairline);
    let inner = rect.inset_by(t.s(10.0), t.s(7.0), t.s(10.0), t.s(10.0));
    let mut y = inner.y;
    let staging = app.settings.use_staging_area;
    let mut text = if staging {
        lf!("{included} staged files to commit", "已暂存 {included} 个文件，将提交")
    } else {
        lf!("{included} of {total} files to commit", "将提交 {included} / {total} 个文件")
    };
    if repositories > 1 {
        text += &lf!(" · {repositories} repositories", " · {repositories} 个仓库");
    }
    if partial > 0 {
        text += &lf!(" · {partial} in part", " · {partial} 个部分提交");
    }
    let line = Rect::new(inner.x, y, inner.w, t.s(16.0));
    let stats = components::stat_badge(ui, line.right(), line.center().y, Some(added), Some(deleted), 11.0);
    ui.label(Rect::new(line.x, line.y, (stats - t.s(8.0) - line.x).max(0.0), line.h), &text, t.font(11.0), t.text3);
    y += line.h + t.s(7.0);

    // The message box, with the Commit button inside it under the text.
    let box_h = app.settings.commit_box_height.min(ceiling(column_h));
    let b = Rect::new(inner.x, y, inner.w, box_h.min(inner.bottom() - y).max(t.s(40.0)));
    let editing = ui.has_focus(ids::commit_message());
    let back = ui.interact(Id::new("group-commit-box"), b);
    ui.round(b, t.s(8.0), t.chip);
    if editing {
        ui.painter.stroke_round_rect(b.inset(0.75), t.s(8.0), 1.5, t.accent.alpha(0.7));
    }
    if back.pressed {
        ui.focus(ids::commit_message());
    }
    let buttons = Rect::new(b.x + t.s(6.0), b.bottom() - t.s(6.0) - t.s(24.0), b.w - t.s(12.0), t.s(24.0));
    let text_rect = Rect::new(b.x + t.s(10.0), b.y + t.s(7.0), b.w - t.s(20.0), buttons.y - t.s(4.0) - b.y - t.s(7.0));
    let target = crate::app::ai_actions::MessageTarget::Group(folder.to_path_buf());
    let text_rect = super::commit_panel::above_generation(ui, app, &target, text_rect);
    let field = app.group_message(folder);
    if !field.multiline {
        field.multiline = true;
    }
    let outcome = components::field_input(ui, platform, ids::commit_message(), field);
    let r = ui.interact(ids::commit_message(), text_rect);
    if r.pressed {
        ui.focus(ids::commit_message());
    }
    if r.hovered {
        ui.set_cursor(crate::paint::CursorIcon::Text);
    }
    field.draw_text(ui, ids::commit_message(), text_rect, &l("Commit message, for every repository", "提交说明，各仓库共用"), t.font(12.5), editing, &r);
    match outcome {
        FieldOutcome::Submit => app.commit_group(),
        FieldOutcome::Cancel => app.focus_list(),
        _ => {}
    }

    let title = if repositories > 1 { lf!("Commit to {repositories} Repositories", "提交到 {repositories} 个仓库") } else { l("Commit", "提交") };
    let hint = "Ctrl+Enter";
    let font = t.font_w(12.0, Weight::Semibold);
    let hint_font = t.font_w(10.0, Weight::Medium);
    let spin = if committing { t.s(12.0) + t.s(6.0) } else { 0.0 };
    let tw = ui.text_width(&title, font).ceil();
    let hw = ui.text_width(hint, hint_font).ceil();
    let w = t.s(11.0) + spin + tw + t.s(6.0) + hw + t.s(11.0);
    let cy = buttons.center().y;
    let cb = Rect::new(buttons.right() - w, buttons.y, w, buttons.h);
    super::commit_panel::generate_button(ui, app, target, buttons, cb.x - t.s(4.0));
    let r = ui.interact(Id::new("group-commit-button"), cb);
    let fill = t.accent.alpha(if can_commit { if r.hovered { 0.88 } else { 1.0 } } else { 0.38 });
    ui.round(cb, t.s(6.0), fill);
    let mut bx = cb.x + t.s(11.0);
    if committing {
        components::spinner(ui, Point::new(bx + t.s(6.0), cy), t.s(6.0), t.on_accent);
        bx += spin;
    }
    ui.label_with(Rect::new(bx, cb.y, tw + 1.0, cb.h), &title, font, t.on_accent, Align::Left, Overflow::Clip);
    bx += tw + t.s(6.0);
    ui.label_with(Rect::new(bx, cb.y, hw + 1.0, cb.h), hint, hint_font, t.on_accent.alpha(0.65), Align::Left, Overflow::Clip);
    let tip = if included == 0 {
        crate::app::staging_actions::nothing_to_commit_hint(staging)
    } else if !has_message {
        l("Write a commit message first", "先写提交说明")
    } else if staging {
        l("Commit what is staged, in each repository (Ctrl+Enter)", "在各个仓库里提交暂存区里的内容 (Ctrl+Enter)")
    } else {
        l("Commit the ticked files, in each repository they are in (Ctrl+Enter)", "在各自的仓库里提交勾选的文件 (Ctrl+Enter)")
    };
    ui.tooltip(&r, &tip);
    if r.clicked && can_commit {
        app.commit_group();
    }

    // The line above the panel is the divider: dragging it up gives the message more room.
    let mut h = app.settings.commit_box_height;
    let grip = Rect::new(rect.x, rect.y - 3.0, rect.w, 7.0);
    if splitter(ui, Id::new("split-commit"), grip, false, &mut h, COMMIT_BOX_RANGE.0, ceiling(column_h), -1.0) {
        app.settings.save();
    }
    app.settings.commit_box_height = h;
}
