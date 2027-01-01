//! The left column: the projects, and under them the file tree of the one that is selected. Also the screens shown
//! where the panels would be: the welcome screen, and the one for a machine without Git.

use super::components::{self, ViewState};
use super::file_tree;
use crate::app::project::ProjectId;
use crate::app::project_drop::{Drop, Rows, Slot, Spot};
use crate::app::project_tree;
use crate::app::{self, ids, App, MenuItem, PlatformRequest, Popup};
use crate::core::lang::l;
use crate::core::lf;
use crate::geom::{Color, Point, Rect, Size};
use crate::icons::Icon;
use crate::input::{Event, Key, MouseButton};
use crate::paint::{Overflow, Weight};
use crate::platform::Platform;
use crate::text_field::FieldOutcome;
use crate::ui::{Align, Id, Response, Ui};
use crate::widgets::{badge, button, button_width, icon_button, scroll_area, splitter_clicks, ButtonKind};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const ROW_SPACING: f32 = 2.0;
const BOTTOM_PADDING: f32 = 6.0;
/// The file tree's least: its filter bar and the path bar under it, so it can be put nearly out of the way and still
/// be found.
const TREE_MINIMUM: f32 = 56.0;

pub fn sidebar(app: &mut App, vs: &mut ViewState, ui: &mut Ui, platform: &mut dyn Platform, rect: Rect) {
    let t = ui.theme;
    if app.icon_thumbnailer.is_none() {
        app.icon_thumbnailer = Some(platform.thumbnailer());
    }
    ui.fill(rect, t.sidebar);
    let mut area = rect;

    // All that shows (#43): a top bar of its own holds the layout button, clear of the caption buttons.
    if app.hosts_switches(crate::layout::Region::Sidebar) {
        let bar = area.take_top(super::caption::bar_height(ui));
        let right = bar.right() - t.s(8.0) - app.caption_width;
        super::layout_switches::button(app, ui, right, bar.center().y, true);
    }

    // With the projects as tabs (#64) or pictures (#148) of their own, the sidebar holds what is in the tab on screen and
    // the file tree, unless that is a tab of the list (#167).
    let tabs = app.has_project_tabs();
    if !tabs {
        // The header: a caption, the search button and the add button.
        let header = area.take_top(t.s(34.0));
        // Expand All and Collapse All only once something can fold (#132): a plain list looks as it always did.
        let folds = app.has_folding_projects();
        let label_w = header.w - t.s(if folds { 142.0 } else { 88.0 });
        components::section_label(ui, header.x + t.s(16.0), header.center().y + t.s(1.0), label_w, &l("Projects", "项目"));
        let b = Rect::new(header.right() - t.s(8.0) - t.s(26.0), header.center().y - t.s(12.0) + t.s(1.0), t.s(26.0), t.s(24.0));
        add_button(app, ui, b);
        let s = Rect::new(b.x - t.s(1.0) - b.w, b.y, b.w, b.h);
        if folds {
            let collapse = Rect::new(s.x - t.s(1.0) - b.w, b.y, b.w, b.h);
            let expand = Rect::new(collapse.x - t.s(1.0) - b.w, b.y, b.w, b.h);
            let (can_expand, can_collapse) = (app.can_expand_all_projects(), app.can_collapse_all_projects());
            if icon_button(ui, Id::new("projects-expand"), expand, Icon::ArrowExpandAll, &l("Expand All", "全部展开"), can_expand, false).clicked {
                app.expand_all_projects();
            }
            if icon_button(ui, Id::new("projects-collapse"), collapse, Icon::ArrowCollapseAll, &l("Collapse All", "全部折叠"), can_collapse, false)
                .clicked
            {
                app.collapse_all_projects();
            }
        }
        let searching = app.project_search.is_some();
        if icon_button(ui, Id::new("search-projects"), s, Icon::Search, &l("Search Projects", "搜索项目"), true, searching).clicked {
            if searching {
                app.end_project_search();
            } else {
                app.project_search = Some(Default::default());
                app.project_search_from_list = false;
                app.focus_request = Some(ids::project_search());
            }
        }
        if app.project_search.is_some() {
            let row = area.take_top(t.s(32.0));
            search_field(app, ui, platform, Rect::new(row.x + t.s(8.0), row.y, row.w - t.s(16.0), t.s(26.0)));
        }
    }

    let footer = area.take_bottom(t.s(34.0));
    ui.hline(footer.x, footer.y, footer.w, t.hairline.alpha(0.5));
    sidebar_footer(app, ui, footer);
    for i in (0..app.clones.len()).rev() {
        let row = area.take_bottom(t.s(50.0));
        clone_row(app, ui, row, i);
    }

    let shows_tree = app.current_project().is_some() && !app.needs_missing_git() && !app.settings.tree_in_list;
    if tabs {
        // The tab's projects take the room they need, over the file tree up to about a third, and scroll past that.
        let Some(key) = app.active_tab() else { return };
        area.take_top(t.s(6.0));
        let row = t.s(40.0);
        let step = row + ROW_SPACING;
        let count = app.tab_lines(&key).len().max(1) as f32;
        let all = count * step - ROW_SPACING + BOTTOM_PADDING;
        let limit = if shows_tree { (step * 1.5).max((step * 6.5).min(area.h * 0.34)) } else { area.h };
        let h = if all <= limit { all } else { ((limit / step - 0.5).floor() + 0.5) * step };
        let tree_min = if shows_tree { t.s(TREE_MINIMUM) } else { 0.0 };
        let list = area.take_top(h.min((area.h - 1.0 - tree_min).max(0.0)));
        projects(app, vs, ui, list, Some(&key));
        if shows_tree {
            ui.hline(area.x, area.y, area.w, t.hairline);
            area.take_top(1.0);
            ui.clipped(area, |ui| file_tree::file_tree(app, vs, ui, platform, area));
        }
    } else if shows_tree {
        // The projects take the room they need, up to about a third; once the divider has been dragged, exactly that
        // much, blank space and all. The tree keeps at least its bar.
        let room = area.h;
        let tree_min = t.s(TREE_MINIMUM);
        let chosen = app.settings.projects_height.map(|v| v * t.scale);
        let (rows, extra) = list_size(app, ui);
        let h = projects_height(t.s(40.0), rows, extra, rect.h, chosen, room, tree_min);
        let list = area.take_top(h.min(area.h));
        projects(app, vs, ui, list, None);
        let line = area.y;
        ui.hline(area.x, area.y, area.w, t.hairline);
        area.take_top(1.0);
        ui.clipped(area, |ui| file_tree::file_tree(app, vs, ui, platform, area));
        // Over the line and after both panes, so a drag there resizes rather than scrolls or selects.
        let mut value = h;
        let (lo, hi) = choice_range(t.s(40.0), room, tree_min);
        let (ended, reset) = splitter_clicks(ui, Id::new("split-projects"), Rect::new(area.x, line - 3.0, area.w, 7.0), false, &mut value, lo, hi, 1.0);
        if reset {
            // Back to the height that follows the number of projects.
            app.settings.projects_height = None;
            app.settings.save();
        } else if value != h && ui.st.is_active(Id::new("split-projects")) && (ui.mouse().y - ui.press_pos().y).abs() >= 1.0 {
            // Only a drag that moved: a click on the divider leaves the height as it was, automatic or not.
            app.settings.projects_height = Some(value / t.scale);
        }
        if ended {
            app.settings.save();
        }
    } else {
        projects(app, vs, ui, area, None);
    }
}

/// What a right-click on a + offers: every way a project gets into the list.
pub(super) fn add_items() -> Vec<MenuItem> {
    vec![
        MenuItem::new(l("Add Project…", "添加项目…"), |app| app.present_add_project()).shortcut("Ctrl+N"),
        MenuItem::new(l("Add by Path…", "按路径添加…"), |app| app.present_add_paths()),
        MenuItem::new(l("Clone Repository…", "克隆仓库…"), |app| app.present_clone("", None)),
        MenuItem::new(l("Add Repository over SSH…", "通过 SSH 添加仓库…"), |app| app.present_add_ssh_project()),
    ]
}

pub(super) fn add_tip(app: &App) -> String {
    app.tip(l("Add Project", "添加项目"), "project.add") + &l(" · right-click to add by path, clone, or use SSH", " · 右键可按路径添加、克隆仓库、通过 SSH 添加")
}

/// The button that adds a project; right-click for the other ways.
pub(super) fn add_button(app: &mut App, ui: &mut Ui, b: Rect) {
    let tip = add_tip(app);
    let add = icon_button(ui, Id::new("add-project"), b, Icon::Add, &tip, true, false);
    if add.clicked {
        app.present_add_project();
    }
    if add.secondary {
        app.open_menu(ui.mouse(), add_items());
    }
}

/// The search over the projects: by name, and for a repository inside another by its path from there. Up and Down
/// select the projects found in turn, Enter picks one and ends the search, Escape ends it.
pub(super) fn search_field(app: &mut App, ui: &mut Ui, platform: &mut dyn Platform, rect: Rect) {
    let id = ids::project_search();
    if ui.has_focus(id) && !ui.is_consumed() {
        let step = match ui.key() {
            Some((Key::Down, mods)) if mods.none() => Some(1),
            Some((Key::Up, mods)) if mods.none() => Some(-1),
            Some((Key::PageDown, mods)) if mods.none() => Some(10),
            Some((Key::PageUp, mods)) if mods.none() => Some(-10),
            _ => None,
        };
        if let Some(step) = step {
            ui.consume();
            app.step_project_found(step);
        }
    }
    let Some(field) = app.project_search.as_mut() else { return };
    match components::filter_field_with(ui, platform, id, rect, field, &l("Search projects", "搜索项目"), Icon::Search) {
        FieldOutcome::Submit => app.pick_project_found(),
        FieldOutcome::Cancel => app.end_project_search(),
        // Every new search starts with everything open: what was found must be in sight (#132).
        FieldOutcome::Changed => app.search_collapsed.clear(),
        _ => {}
    }
}

/// What a drag of the divider may ask for: a row and a half at least, and room left for the tree's bar.
fn choice_range(row: f32, room: f32, tree_min: f32) -> (f32, f32) {
    let least = ((row + ROW_SPACING) * 1.5).round();
    (least, (room - 1.0 - tree_min).max(least))
}

/// Every project when they fit; otherwise a cut that leaves half a row showing, so the list reads as scrollable.
/// A height the user dragged to (`chosen`) is kept as it is, even where it leaves room below the projects: that room
/// takes folders dropped to add them. `room` is what the projects, the divider and the tree share.
fn projects_height(row: f32, count: usize, extra: f32, available: f32, chosen: Option<f32>, room: f32, tree_min: f32) -> f32 {
    let step = row + ROW_SPACING;
    let all = count.max(1) as f32 * step - ROW_SPACING + BOTTOM_PADDING + extra;
    if let Some(chosen) = chosen {
        let (lo, hi) = choice_range(row, room, tree_min);
        return chosen.clamp(lo, hi).round();
    }
    let limit = (step * 2.5).max((step * 6.5).min(available * 0.34));
    let auto = if all <= limit { all } else { ((limit / step - 0.5).floor() + 0.5) * step };
    auto.min(room - 1.0 - tree_min).max(0.0)
}

/// The divider between the projects in use and those set aside as less used (#64).
const DIVIDER_HEIGHT: f32 = 26.0;

/// The rows the list shows when nothing is searched for, and the room the divider takes: what its height follows.
fn list_size(app: &App, ui: &Ui) -> (usize, f32) {
    let (kept, aside) = app.project_sections(app.project_lines());
    let rows = kept.len() + if app.settings.inactive_folded { 0 } else { aside.len() };
    // Not the one a drag shows at the end while nothing is set aside: the list keeps its height meanwhile.
    (rows, if aside.is_empty() { 0.0 } else { ui.theme.s(DIVIDER_HEIGHT) + ROW_SPACING })
}

/// The projects' list: all of them, or with the projects as tabs (#64) only those in the tab `tab` (its key), which
/// neither searches, nor shows the divider, nor drags.
pub(super) fn projects(app: &mut App, vs: &mut ViewState, ui: &mut Ui, rect: Rect, tab: Option<&str>) {
    let t = ui.theme;
    let row_h = t.s(40.0);
    let divider_h = t.s(DIVIDER_HEIGHT);
    let all = match tab {
        Some(key) => app.tab_lines(key),
        None => app.project_lines(),
    };
    let query = if tab.is_some() { String::new() } else { app.project_query() };
    let searching = !query.is_empty();
    let found = if query.is_empty() { HashSet::new() } else { app.project_matches(&query) };
    let lines = if query.is_empty() { all.clone() } else { app.project_lines_matching(&found) };
    // Room for the arrows only when something can be folded, so a plain list looks as it always did.
    let nested = all.iter().any(|line| match line {
        project_tree::Line::Project(r) => r.has_children || r.depth > 0,
        project_tree::Line::Group { .. } => true,
    });
    // Below the divider, the less used (#64); it shows once something is there, or while a drag could put it there.
    // While searching nothing folds, and nothing is dragged.
    if searching {
        app.project_drag = None;
    }
    let (kept, aside) = if tab.is_some() { (lines, Vec::new()) } else { app.project_sections(lines) };
    let aside_count = aside.iter().filter(|l| project_tree::top_level(l)).count();
    // A drag belongs to the whole list, not to a tab's.
    let drag_here = tab.is_none() && app.project_drag.is_some();
    let divider = !aside.is_empty() || drag_here;
    let folded = app.settings.inactive_folded && !searching;
    let first_aside = aside.first().map(|line| first_root(app, line));
    // A window of one folder's repositories has no groups to drag its projects in or out of (#180).
    let grouping = app.is_main_window();
    let item = |line: &project_tree::Line, aside: bool| -> Shown {
        let root = match line {
            project_tree::Line::Project(r) => r.parent.is_none() && grouping,
            project_tree::Line::Group { .. } => false,
        };
        let top = (root || project_tree::top_level(line)).then(|| (block_roots(app, line), app.line_path(line)));
        let kind = match line {
            project_tree::Line::Group { index, members } => Item::Group(app.settings.groups[*index].clone(), members.clone()),
            project_tree::Line::Project(r) => {
                let id = app.projects[r.index].id;
                let group = app.group_of_project(id).map(|g| app.settings.groups[g].clone());
                Item::Project(id, *r, r.parent.map(|p| app.projects[p].id), group)
            }
        };
        Shown { kind, aside, top, key: app.line_key(line) }
    };
    let mut items: Vec<Shown> = kept.iter().map(|l| item(l, false)).collect();
    if divider {
        items.push(Shown { kind: Item::Divider, aside: false, top: None, key: String::new() });
    }
    if !folded {
        items.extend(aside.iter().map(|l| item(l, true)));
    }
    // The rows picked with Ctrl or Shift (#121), of those shown.
    let shown_keys: Vec<String> = items.iter().filter(|s| !matches!(s.kind, Item::Divider)).map(|s| s.key.clone()).collect();
    let picked = app.project_picks.picked(&shown_keys);
    // A click gives the list the keyboard (#132): the sidebar's, not a tab's or the one dropped down from the tabs.
    let focus = tab.is_none() && !app.has_project_tabs();
    let picks = Picks { shown: &shown_keys, picked: &picked, query: &query, focus };
    // Each item's top in the list, and the list's height.
    let mut tops = Vec::with_capacity(items.len());
    let mut y = 0.0;
    for shown in &items {
        tops.push(y);
        y += if matches!(shown.kind, Item::Divider) { divider_h } else { row_h } + ROW_SPACING;
    }
    let content = (y - ROW_SPACING + BOTTOM_PADDING).max(0.0);
    let divider_top = items.iter().position(|s| matches!(s.kind, Item::Divider)).map(|i| tops[i]);

    let salt = if tab.is_some() { "tab" } else { "all" };
    let scroll = vs.scroll(Id::new("projects").with(salt));
    if tab.is_none() && std::mem::take(&mut app.reveal_selected_project) {
        // The selected project in sight, as a search that ended leaves the whole list.
        let at = items.iter().position(|s| matches!(s.kind, Item::Project(id, ..) if Some(id) == app.selected));
        if let Some(i) = at {
            scroll.offset = scroll.offset.min(tops[i]).max(tops[i] + row_h + BOTTOM_PADDING - rect.h);
        }
    }
    let mouse = ui.mouse();
    if drag_here {
        // Near an edge the list scrolls along.
        let edge = t.s(24.0);
        let most = (content - rect.h).max(0.0);
        if mouse.y < rect.y + edge && scroll.offset > 0.0 {
            scroll.offset = (scroll.offset - t.s(8.0)).max(0.0);
            ui.request_repaint();
        } else if mouse.y > rect.bottom() - edge && scroll.offset < most {
            scroll.offset = (scroll.offset + t.s(8.0)).min(most);
            ui.request_repaint();
        }
    }
    ui.block(Id::new("projects-back").with(salt), rect);
    scroll_area(ui, Id::new("projects-scroll").with(salt), rect, content, scroll);
    let offset = scroll.offset;

    // Where a drop would go: among the rows, onto a group's or onto the divider.
    let mut drop: Option<Drop> = None;
    if let Some(mut drag) = drag_here.then(|| app.project_drag.take()).flatten() {
        let slots = items
            .iter()
            .zip(&tops)
            .filter_map(|(shown, top)| {
                let spot = match &shown.kind {
                    Item::Divider => return None,
                    Item::Group(folder, _) => {
                        let index = app.settings.groups.iter().position(|g| g == folder)?;
                        Spot::Group(index, shown.top.as_ref()?.0.first().copied()?)
                    }
                    Item::Project(id, tree, _, group) if tree.parent.is_none() => {
                        Spot::Project(*id, group.as_ref().and_then(|g| app.settings.groups.iter().position(|s| s == g)))
                    }
                    Item::Project(..) => Spot::Under,
                };
                Some(Slot { top: *top, aside: shown.aside, spot })
            })
            .collect();
        let places = Rows { slots, height: row_h, spacing: ROW_SPACING, divider: divider_top, folded, first_aside, end: y };
        drag.to = places.drop_at(mouse.y - rect.y + offset, |group| app.takes_dragged(&drag, group));
        drop = Some(drag.to);
        app.project_drag = Some(drag);
    }
    let by_hand = app.orders_projects_by_hand();
    let drop_on_divider = drop.is_some_and(|d| d.line.is_none() && d.group.is_none());
    // The group a drop goes in shows it: always, where its projects are not in the user's order; else where no line can.
    let lit_group = drop.filter(|d| d.line.is_none() || !by_hand).and_then(|d| d.group).map(|g| app.settings.groups[g].clone());

    let dragged = app.project_drag.as_ref().filter(|_| drag_here).map(|d| d.row);
    ui.clipped(rect, |ui| {
        for (shown, top) in items.into_iter().zip(tops) {
            let y = rect.y + top - offset;
            let h = if matches!(shown.kind, Item::Divider) { divider_h } else { row_h };
            let row = Rect::new(rect.x + t.s(8.0), y, rect.w - t.s(16.0), h);
            if row.bottom() < rect.y || row.y > rect.bottom() {
                continue;
            }
            let project = if let Item::Project(id, ..) = &shown.kind { Some(*id) } else { None };
            let r = match shown.kind {
                // While searching it folds for the search only (#132); it is there for the projects found in it.
                Item::Group(folder, members) => {
                    let r = group_row(app, ui, &folder, &members, row, picks);
                    if lit_group.as_ref() == Some(&folder) {
                        ui.round(row, t.s(8.0), t.accent.alpha(0.12));
                        ui.painter.stroke_round_rect(row.inset(0.75), t.s(7.5), 1.5, t.accent);
                    }
                    r
                }
                Item::Project(id, tree, parent, group) => {
                    // While searching the arrows fold for the search only (#132); a project shown only because one
                    // found is inside it is dimmed, and what was found is marked in the names.
                    let dim = !query.is_empty() && !found.contains(&tree.index);
                    project_row(app, ui, id, row, tree, nested, parent, group, dim, picks)
                }
                Item::Divider => {
                    divider_row(app, ui, row, aside_count, folded, drop_on_divider, !searching);
                    continue;
                }
            };
            if dragged == Some(r.id) {
                ui.round(row, t.s(8.0), t.sidebar.alpha(0.55));
            }
            // A row that is pulled along starts a drag, but for those under a project.
            if let (Some((roots, path)), None, false, None) = (shown.top, dragged, searching, tab) {
                if r.dragging && (ui.mouse().y - ui.press_pos().y).abs() >= t.s(5.0) {
                    let to = Drop { aside: shown.aside, ..Drop::default() };
                    app.project_drag = Some(app::ProjectDrag { row: r.id, roots, project, path, to });
                }
            }
        }
        if let Some((line_y, group)) = drop.filter(|_| by_hand).and_then(|d| Some((d.line?, d.group))) {
            // One step in for a place in a group.
            let left = rect.x + t.s(if group.is_some() { 30.0 } else { 10.0 });
            ui.round(Rect::new(left, rect.y + (line_y - 1.0).max(0.0) - offset, rect.right() - t.s(10.0) - left, 2.0), 1.0, t.accent);
        }
    });
    if drag_here {
        let released = matches!(ui.event, Some(Event::MouseUp { button: MouseButton::Left, .. })) || !ui.st.buttons[0];
        if released {
            if let Some(drag) = app.project_drag.take() {
                app.drop_dragged(drag);
            }
        }
    }
    if focus && ui.has_focus(ids::projects()) {
        list_keys(app, ui, rect);
    }
    if !query.is_empty() && kept.is_empty() && aside.is_empty() {
        let text = l("No projects match", "没有匹配的项目");
        ui.label_with(Rect::new(rect.x, rect.y + t.s(12.0), rect.w, t.s(18.0)), &text, t.font(12.0), t.text3, Align::Center, Overflow::Ellipsis);
    }
}

enum Item {
    Group(PathBuf, Vec<usize>),
    Project(ProjectId, project_tree::Row, Option<ProjectId>, Option<PathBuf>),
    Divider,
}

/// An item of the list as shown: below the divider or not, and for a row under no project what a drag of it moves.
struct Shown {
    kind: Item,
    aside: bool,
    top: Option<(Vec<ProjectId>, PathBuf)>,
    /// What the row goes by among the rows picked (`App::line_key`).
    key: String,
}

/// What every row of the list goes by: the rows (their keys), those picked together (#121), what is searched for
/// (#132), and whether a click gives the list the keyboard.
#[derive(Clone, Copy)]
struct Picks<'a> {
    shown: &'a [String],
    picked: &'a HashSet<String>,
    query: &'a str,
    focus: bool,
}

/// The keys of the projects' list while it has the keyboard (#132): Up and Down move through the rows, Enter takes the
/// keyboard to the list of changes, Escape leaves one row picked, and text typed opens the search with it in. An
/// input method composes here as it would in the field, which then takes the composition on.
fn list_keys(app: &mut App, ui: &mut Ui, rect: Rect) {
    let t = ui.theme;
    ui.st.ime_area = Some(Rect::new(rect.x + t.s(8.0), rect.y, rect.w - t.s(16.0), t.s(26.0)));
    if ui.is_consumed() {
        return;
    }
    match ui.key() {
        Some((Key::Down, mods)) if mods.none() => {
            ui.consume();
            app.step_project_row(1);
        }
        Some((Key::Up, mods)) if mods.none() => {
            ui.consume();
            app.step_project_row(-1);
        }
        Some((Key::Enter, mods)) if mods.none() => {
            ui.consume();
            if app.list_visible {
                app.focus_list();
            }
        }
        Some((Key::Escape, mods)) if mods.none() && !app.project_picks.is_empty() => {
            ui.consume();
            app.project_picks.clear();
        }
        _ => {
            if let Some(event) = ui.event.clone() {
                if app.type_into_project_search(&event) {
                    ui.consume();
                    ui.st.ime_hand_over = true;
                }
            }
        }
    }
}

impl Picks<'_> {
    /// Whether a row looks selected: one of those picked, or with none the one on screen.
    fn lit(&self, key: &str, on_screen: bool) -> bool {
        if self.picked.is_empty() { on_screen } else { self.picked.contains(key) }
    }
}

/// The top-level projects a block moves with: the project, or its group's.
fn block_roots(app: &App, line: &project_tree::Line) -> Vec<ProjectId> {
    match line {
        project_tree::Line::Group { members, .. } => members.iter().map(|i| app.projects[*i].id).collect(),
        project_tree::Line::Project(r) => vec![app.projects[r.index].id],
    }
}

fn first_root(app: &App, line: &project_tree::Line) -> ProjectId {
    block_roots(app, line).first().copied().unwrap_or_default()
}

/// The divider (#64): a click folds the less used away or shows them; projects are dragged across it.
fn divider_row(app: &mut App, ui: &mut Ui, row: Rect, count: usize, folded: bool, drop_here: bool, can_fold: bool) {
    let t = ui.theme;
    let r = ui.interact(Id::new("projects-divider"), row);
    if drop_here {
        ui.round(row, t.s(6.0), t.accent.alpha(0.16));
    } else if r.hovered && count > 0 {
        ui.round(row, t.s(6.0), t.hover);
    }
    let left = row.x + t.s(8.0);
    let gutter = Rect::new(left - t.s(5.0), row.y, t.s(16.0), row.h);
    let s = t.s(10.0);
    if count > 0 {
        let icon = if folded { Icon::ChevronRight } else { Icon::ChevronDown };
        ui.icon(icon, Rect::new(gutter.center().x - s / 2.0, gutter.center().y - s / 2.0, s, s), if r.hovered { t.text } else { t.text3 });
    }
    let label = if count == 0 { l("Drop here to set it aside as less used", "拖到这里，放进不常用") } else { lf!("Less Used · {count}", "不常用 · {count}") };
    let font = t.font_w(11.0, Weight::Medium);
    let text_x = gutter.right() + t.s(3.0);
    let mut right = row.right() - t.s(8.0);
    let changes = if folded { app.set_aside_changes() } else { 0 };
    if changes > 0 {
        let b = badge(ui, right, row.center().y, &changes.to_string(), t.chip, t.text2);
        right = b.x - t.s(6.0);
    }
    let w = ui.text_width(&label, font).min((right - text_x).max(0.0));
    ui.label_with(Rect::new(text_x, row.center().y - t.s(8.0), w, t.s(16.0)), &label, font, if drop_here { t.accent } else { t.text2 }, Align::Left, Overflow::Ellipsis);
    let line_x = text_x + w + t.s(8.0);
    if right > line_x {
        ui.hline(line_x, row.center().y, right - line_x, t.hairline);
    }
    if count > 0 {
        let tip = if folded {
            l("Show the less used projects · drag projects across the line to move them", "展开不常用的项目 · 把项目拖过这条线即可移进移出")
        } else {
            l("Fold the less used projects away · drag projects across the line to move them", "收起不常用的项目 · 把项目拖过这条线即可移进移出")
        };
        ui.tooltip(&r, &tip);
    }
    if r.clicked && can_fold && count > 0 {
        app.toggle_inactive_folded();
    }
    if r.secondary && count > 0 {
        let items = vec![
            MenuItem::new(if folded { l("Expand", "展开") } else { l("Collapse", "收起") }, |app| app.toggle_inactive_folded()),
            MenuItem::new(l("Move All Out of Less Used", "全部移出不常用"), |app| app.bring_all_back()),
        ];
        app.open_menu(ui.mouse(), items);
    }
}

/// A plain folder the user added, with its repositories under it (#32): it folds them away, and counts their changes.
fn group_row(app: &mut App, ui: &mut Ui, folder: &Path, members: &[usize], row: Rect, picks: Picks) -> Response {
    let t = ui.theme;
    let collapsed = app.is_group_collapsed(folder);
    let searching = !picks.query.is_empty();
    let inside = app.projects_in_group(members);
    let changes: usize = inside.iter().filter_map(|id| app.project(*id)).map(|p| p.listed_files().len()).sum();
    let repositories = inside.iter().filter_map(|id| app.project(*id)).filter(|p| p.worktree_of.is_none()).count();
    let key = project_tree::key(folder);
    let selected = app.group_in_view().is_some_and(|g| project_tree::key(&g) == key);
    let r = ui.interact(Id::new("group-row").with(&key), row);
    if picks.lit(&key, selected) {
        ui.round(row, t.s(8.0), t.selection);
    } else if r.hovered && app.project_drag.is_none() {
        ui.round(row, t.s(8.0), t.hover);
    }
    let left = row.x + t.s(8.0);
    let gutter = Rect::new(left - t.s(5.0), row.y, t.s(16.0), row.h);
    // The arrow folds the repositories away in the sidebar; a click elsewhere shows all their changes.
    let hit = ui.interact(Id::new("group-fold").with(&key), gutter);
    let s = t.s(10.0);
    let icon = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
    ui.icon(icon, Rect::new(gutter.center().x - s / 2.0, gutter.center().y - s / 2.0, s, s), if hit.hovered { t.text } else { t.text3 });
    ui.tooltip(&hit, &if collapsed { l("Expand", "展开") } else { l("Collapse", "折叠") });
    let arrow_hit = hit.hovered;
    if hit.clicked {
        app.toggle_group_collapsed(folder.to_path_buf());
    }
    let avatar = t.s(24.0);
    let mark = Rect::new(gutter.right() + t.s(3.0), row.center().y - avatar / 2.0, avatar, avatar);
    ui.round(mark, avatar * 0.28, t.chip);
    ui.icon(if collapsed { Icon::Folder } else { Icon::FolderOpen }, mark.inset(t.s(5.0)), t.text2);
    let text_x = mark.right() + t.s(9.0);
    let mut right = row.right() - t.s(8.0);
    if changes > 0 {
        let (fill, color) = if selected { (t.accent, t.on_accent) } else { (t.chip, t.text2) };
        let b = badge(ui, right, row.center().y, &changes.to_string(), fill, color);
        right = b.x - t.s(4.0);
    }
    let name = app.group_name(folder);
    let name_rect = Rect::new(text_x, row.y + t.s(4.0), (right - text_x).max(0.0), t.s(17.0));
    let marks = project_tree::match_positions(&name, picks.query);
    components::fuzzy_label(ui, name_rect, &name, &marks, 0, t.text, t.font_w(13.0, Weight::Medium), Overflow::Ellipsis);
    let count = if repositories == 1 { l("1 repository", "1 个仓库") } else { lf!("{repositories} repositories", "{repositories} 个仓库") };
    ui.label_with(Rect::new(text_x, row.y + t.s(21.0), (right - text_x).max(0.0), t.s(16.0)), &count, t.font(11.0), t.text2, Align::Left, Overflow::Ellipsis);
    if searching {
        ui.round(row, t.s(8.0), t.sidebar.alpha(0.5));
    }
    let mut tip = app.group_tip(folder);
    if changes > 0 {
        tip.push('\n');
        tip.push_str(&lf!("{changes} changes in its repositories", "其中各仓库共有 {changes} 处改动"));
    }
    if !arrow_hit {
        ui.tooltip(&r, &tip);
    }
    // The release that ends a drag of it is not a click.
    let dragged = app.project_drag.as_ref().is_some_and(|d| d.row == r.id);
    if r.clicked && !arrow_hit && !dragged {
        app.click_project_row(&key, picks.shown, ui.mods());
        if picks.focus {
            app.focus_request = Some(ids::projects());
        }
    }
    if r.secondary && !picked_menu(app, &key, picks, ui.mouse()) {
        group_menu(app, folder.to_path_buf(), members.to_vec(), ui.mouse());
    }
    r
}

/// A right-click inside several picked rows (#121): they go together. False when the row isn't one of them, or none of
/// them can go: the row's own menu opens then.
fn picked_menu(app: &mut App, key: &str, picks: Picks, at: Point) -> bool {
    if !picks.picked.contains(key) {
        return false;
    }
    let picked = app.removable_projects(picks.picked);
    let n = picked.len();
    if n == 0 {
        return false;
    }
    let title = if n == 1 {
        l("Remove 1 Project from DiffCode…", "从 DiffCode 中移除 1 个项目…")
    } else {
        lf!("Remove {n} Projects from DiffCode…", "从 DiffCode 中移除 {n} 个项目…")
    };
    let keys = picks.picked.clone();
    let mut items = app.group_items(&picked);
    if !items.is_empty() {
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::new(title, move |app| app.remove_picked_projects(keys)));
    app.open_menu(at, items);
    true
}

pub(super) fn group_menu(app: &mut App, folder: PathBuf, members: Vec<usize>, at: Point) {
    let collapsed = app.is_group_collapsed(&folder);
    let path = folder.display().to_string();
    let show = folder.clone();
    let aside = app.is_set_aside(&folder);
    let set = folder.clone();
    // One of the user's own (#180) has no folder to show or to open a terminal in.
    let own = project_tree::is_own_group(&project_tree::key(&folder));
    let (a, b, c, d, e, f, g) = (folder.clone(), folder.clone(), folder.clone(), folder.clone(), folder.clone(), folder.clone(), folder);
    let mut items = vec![
        MenuItem::new(l("Show Changes of All Repositories", "查看所有仓库的改动"), move |app| app.select_group(show)),
        MenuItem::new(if collapsed { l("Expand", "展开") } else { l("Collapse", "折叠") }, move |app| app.toggle_group_collapsed(a)),
        MenuItem::new(if aside { l("Move Out of Less Used", "移出不常用") } else { l("Move to Less Used", "移到不常用") }, move |app| app.set_aside(set, !aside)),
    ];
    if !own {
        items.push(MenuItem::new(l("Reveal in File Explorer", "在资源管理器中显示"), move |app| app.requests.push(PlatformRequest::Reveal(b))));
        items.push(MenuItem::new(l("Copy Path", "复制路径"), move |app| app.copy_text(path)));
    }
    items.push(MenuItem::new(l("Refresh", "刷新"), move |app| app.refresh_group(c)));
    if app.is_main_window() {
        items.push(MenuItem::new(l("Rename…", "重命名…"), move |app| app.ask_group_name(g)));
    }
    items.push(MenuItem::separator());
    if !own {
        items.push(MenuItem::new(l("Open Terminal Here", "在这里打开终端"), move |app| app.open_terminal_in_group(f)));
        items.push(MenuItem::separator());
    }
    items.push(MenuItem::new(l("Ungroup", "取消分组"), move |app| app.ungroup(d)));
    items.push(MenuItem::new(l("Remove from DiffCode…", "从 DiffCode 中移除…"), move |app| app.remove_group(e, members)));
    app.open_menu(at, items);
}

/// Has a project's own icon looked for the first time the project is shown, and ready to be drawn once it is found.
pub(super) fn ready_icon(app: &mut App, ui: &mut Ui, id: ProjectId) {
    let thumbnailer = app.icon_thumbnailer.clone().flatten();
    if let Some(p) = app.project_mut(id) {
        p.look_for_icon(thumbnailer, false);
        if !p.icon_pictures.is_empty() {
            p.take_icon(ui.backend);
        }
    }
}

/// What stands for a project in a list: its icon or a monogram, or for a work tree of a repository in the list, which is no
/// repository of its own, a quiet mark.
pub(super) fn project_mark(ui: &mut Ui, rect: Rect, project: &crate::app::project::Project) {
    let t = ui.theme;
    if let Some((image, size)) = project.shown_icon() {
        components::project_icon(ui, rect, image, *size);
    } else if project.worktree_of.is_some() {
        ui.round(rect, rect.w * 0.28, t.chip);
        ui.icon(Icon::Copy, rect.inset(rect.w * 0.25), t.text2);
    } else {
        components::avatar(ui, rect, &project.name);
    }
}

#[allow(clippy::too_many_arguments)]
fn project_row(
    app: &mut App,
    ui: &mut Ui,
    id: ProjectId,
    row: Rect,
    tree: project_tree::Row,
    nested: bool,
    parent: Option<ProjectId>,
    group: Option<PathBuf>,
    dim: bool,
    picks: Picks,
) -> Response {
    let t = ui.theme;
    // While a group's changes are on screen the group is what is selected, not the repository the diff is from.
    let selected = app.selected == Some(id) && app.group_in_view().is_none();
    let collapsed = app.is_collapsed(id);
    let hidden = app.hidden_changes(id);
    // Under its parent a repository goes by its path from there, and so it does in a group.
    let parent_key = parent.and_then(|p| app.project(p)).map(|p| project_tree::key(&p.url)).or(group.map(|g| project_tree::key(&g)));
    // Its own icon, looked for once the row first shows.
    ready_icon(app, ui, id);
    let Some(p) = app.project(id) else { return ui.interact(Id::new("project-row").with(id), Rect::default()) };
    let url = p.url.clone();
    let (worktree, derived) = (p.worktree_of.is_some(), p.is_derived);
    // Under its parent a repository goes by its path from there ("services/core"); a work tree by its folder's
    // name, wherever that folder is. A name given in DiffCode (#127) wins over both.
    let name = match &parent_key {
        Some(parent) if p.display_name.is_none() && !worktree && project_tree::key(&p.url).starts_with(&(parent.clone() + "/")) => {
            let full = p.url.to_string_lossy().replace('\\', "/");
            full.trim_end_matches('/').chars().skip(parent.chars().count() + 1).collect::<String>()
        }
        _ => p.name.clone(),
    };
    let remote = crate::core::ssh::location(&p.url).map(|at| at.target.label());
    let mut path = crate::core::ssh::display(&p.url);
    if worktree {
        path = format!("{} · {path}", l("Worktree", "Worktree"));
    }
    let error = p.error_message.clone();
    let count = p.listed_files().len() + hidden;
    let folder = p.only_folder().map(str::to_string);
    if let Some(folder) = &folder {
        path.push('\n');
        path.push_str(&lf!("Only {folder}", "只看 {folder}"));
    }
    if hidden > 0 {
        path.push('\n');
        path.push_str(&lf!("{hidden} changes folded away under it", "折叠起来的项目里有 {hidden} 处改动"));
    }
    let r = ui.interact(Id::new("project-row").with(id), row);
    let key = project_tree::key(&url);
    let fill = if picks.lit(&key, selected) {
        t.selection
    } else if r.hovered && app.project_drag.is_none() {
        t.hover
    } else {
        Color::TRANSPARENT
    };
    if fill.a > 0.0 {
        ui.round(row, t.s(8.0), fill);
    }
    // The arrow that folds the repositories inside, and the room each level takes.
    let mut left = row.x + t.s(8.0);
    let mut arrow_hit = false;
    if nested {
        let gutter = Rect::new(left + tree.depth as f32 * t.s(14.0) - t.s(5.0), row.y, t.s(16.0), row.h);
        if tree.has_children {
            let hit = ui.interact(Id::new("project-fold").with(id), gutter);
            let s = t.s(10.0);
            let icon = if collapsed { Icon::ChevronRight } else { Icon::ChevronDown };
            ui.icon(icon, Rect::new(gutter.center().x - s / 2.0, gutter.center().y - s / 2.0, s, s), if hit.hovered { t.text } else { t.text3 });
            ui.tooltip(&hit, &if collapsed { l("Expand", "展开") } else { l("Collapse", "折叠") });
            arrow_hit = hit.hovered;
            if hit.clicked {
                app.toggle_collapsed(id);
            }
        }
        left = gutter.right() + t.s(3.0);
    }
    let avatar = t.s(24.0);
    let mark = Rect::new(left, row.center().y - avatar / 2.0, avatar, avatar);
    if let Some(p) = app.project(id) {
        project_mark(ui, mark, p);
    }
    let text_x = left + avatar + t.s(9.0);
    let mut right = row.right() - t.s(8.0);

    // What sits at the end of the row: a warning, or how many files changed.
    if let Some(message) = &error {
        let s = t.s(13.0);
        let w = Rect::new(right - s, row.center().y - s / 2.0, s, s);
        ui.icon(Icon::Warning, w, Color::hex(0xF0A030));
        let hover = ui.interact(Id::new("project-error").with(id), w.inset(-t.s(3.0)));
        ui.tooltip(&hover, message);
        right = w.x - t.s(4.0);
    } else if count > 0 {
        let (fill, color) = if selected { (t.accent, t.on_accent) } else { (t.chip, t.text2) };
        let b = badge(ui, right, row.center().y, &count.to_string(), fill, color);
        right = b.x - t.s(4.0);
    }
    // A terminal is open here; orange once it rings for attention (an agent waiting on you).
    if app.terminals.has_sessions(id) {
        let waiting = app.terminals.needs_attention(id);
        let s = t.s(14.0);
        let icon = Rect::new(right - s, row.center().y - s / 2.0, s, s);
        let color = if waiting { Color::hex(if t.dark { 0xFF9F0A } else { 0xFF9500 }) } else { t.text3 };
        ui.icon(Icon::WindowConsole, icon, color);
        let hover = ui.interact(Id::new("project-terminal").with(id), icon.inset(-t.s(3.0)));
        let tip = if waiting { l("A terminal here wants attention", "这里有终端在等你") } else { l("Has open terminals", "有打开的终端") };
        ui.tooltip(&hover, &tip);
        if hover.clicked {
            app.select(id);
        }
        right = icon.x - t.s(4.0);
    }
    // On another computer (#13).
    if let Some(host) = &remote {
        let s = t.s(13.0);
        let icon = Rect::new(right - s, row.center().y - s / 2.0, s, s);
        ui.icon(Icon::Globe, icon, t.text3);
        let hover = ui.interact(Id::new("project-remote").with(id), icon.inset(-t.s(3.0)));
        ui.tooltip(&hover, &lf!("On {host}, over SSH", "在 {host} 上，通过 SSH"));
        right = icon.x - t.s(4.0);
    }
    let name_rect = Rect::new(text_x, row.y + t.s(4.0), (right - text_x).max(0.0), t.s(17.0));
    let marks = project_tree::match_positions(&name, picks.query);
    let shown = components::fuzzy_label(ui, name_rect, &name, &marks, 0, t.text, t.font_w(13.0, Weight::Medium), Overflow::Ellipsis);
    // The folder that is all it shows, where there is room for some of it.
    if let Some(folder) = &folder {
        let x = name_rect.x + shown.size().w.ceil() + t.s(6.0);
        if name_rect.right() - x > t.s(28.0) {
            ui.label_with(Rect::new(x, name_rect.y, name_rect.right() - x, name_rect.h), folder, t.font(11.0), t.text3, Align::Left, Overflow::EllipsisMiddle);
        }
    }
    let branch_rect = Rect::new(text_x, row.y + t.s(21.0), (right - text_x).max(0.0), t.s(16.0));
    let label_hit = branch_label(app, ui, id, branch_rect);

    if dim {
        // Faded into the sidebar, as the Mac version shows it at half strength.
        ui.round(row, t.s(8.0), t.sidebar.alpha(0.5));
    }
    ui.tooltip(&r, &path);
    // The release that ends a drag of it is not a click.
    let dragged = app.project_drag.as_ref().is_some_and(|d| d.row == r.id);
    if r.clicked && !label_hit && !arrow_hit && !dragged {
        app.click_project_row(&key, picks.shown, ui.mods());
        if picks.focus {
            app.focus_request = Some(ids::projects());
        }
    }
    if r.secondary && !picked_menu(app, &key, picks, ui.mouse()) {
        project_menu(app, id, ui.mouse(), tree.has_children, derived, tree.depth == 0);
    }
    r
}

/// The branch under a project's name. A click opens that project's branches and commit graph just below it.
/// Returns whether the pointer is on it (so the row's own click leaves it alone).
fn branch_label(app: &mut App, ui: &mut Ui, id: ProjectId, rect: Rect) -> bool {
    let t = ui.theme;
    let Some(p) = app.project(id) else { return false };
    let label = p.branch_label();
    let activity = p.activity.clone();
    let (ahead, behind) = (p.status.ahead, p.status.behind);
    let operation = p.status.operation.map(|o| o.title());
    let upstream = p.status.upstream.clone();
    let open = app.popup == Some(Popup::GitGraph) && app.git_graph.project == Some(id);

    // Measure first: the highlight hugs the content.
    let font = t.font(11.0);
    let small = t.font_w(10.5, Weight::Medium);
    let icon = t.s(11.0);
    let gap = t.s(3.0);
    let mut extras: Vec<(String, Color)> = Vec::new();
    if activity.is_none() {
        if ahead > 0 {
            extras.push((format!("↑{ahead}"), Color::TRANSPARENT));
        }
        if behind > 0 {
            extras.push((format!("↓{behind}"), Color::TRANSPARENT));
        }
    }
    if let Some(op) = &operation {
        extras.push((op.clone(), Color::hex(0xF0A030)));
    }
    let extras_w: f32 = extras.iter().map(|(s, _)| ui.text_width(s, small).ceil() + gap).sum();
    let spinner_w = if activity.is_some() { t.s(10.0) + gap } else { 0.0 };
    let chevron = t.s(9.0);
    let fixed = icon + gap + spinner_w + extras_w + chevron;
    let name_w = ui.text_width(&label, font).ceil().min((rect.w - fixed - t.s(8.0)).max(t.s(20.0)));
    let content_w = fixed + name_w;
    let hit = Rect::new(rect.x - t.s(4.0), rect.y, content_w + t.s(8.0), rect.h);
    let r = ui.interact(Id::new("branch-label").with(id), hit);
    let lit = (r.hovered && app.project_drag.is_none()) || open;
    if lit {
        ui.round(hit.inset_xy(0.0, t.s(0.5)), t.s(4.0), t.text.alpha(0.1));
    }
    let color = if lit { t.text } else { t.text2 };
    let cy = rect.center().y;
    let mut x = rect.x;
    ui.icon(Icon::Branch, Rect::new(x, cy - icon / 2.0, icon, icon), color);
    x += icon + gap;
    ui.label_with(Rect::new(x, rect.y, name_w + 1.0, rect.h), &label, font, color, Align::Left, Overflow::EllipsisMiddle);
    x += name_w + gap;
    if activity.is_some() {
        components::spinner(ui, Point::new(x + t.s(5.0), cy), t.s(5.0), color);
        x += spinner_w;
    }
    for (text, c) in &extras {
        let w = ui.text_width(text, small).ceil();
        let c = if c.a > 0.0 { *c } else { color };
        ui.label_with(Rect::new(x, rect.y, w + 1.0, rect.h), text, small, c, Align::Left, Overflow::Clip);
        x += w + gap;
    }
    if lit {
        ui.icon(Icon::ChevronDown, Rect::new(x, cy - chevron / 2.0, chevron, chevron), color);
    }
    app.branch_label_anchors.insert(id, Point::new(hit.x, hit.bottom() + t.s(4.0)));

    let mut tip: Vec<String> = Vec::new();
    if let Some(a) = &activity {
        tip.push(a.clone());
    }
    if let Some(u) = upstream {
        tip.push(lf!("Tracking {u}", "跟踪 {u}"));
    }
    tip.push(app.tip(l("Branches and commit graph", "分支与提交树"), "git.graph"));
    ui.tooltip(&r, &tip.join("\n"));
    if r.clicked {
        app.toggle_git_graph_for(id, Point::new(hit.x, hit.bottom() + t.s(4.0)));
    }
    r.hovered
}

pub(super) fn project_menu(app: &mut App, id: ProjectId, at: Point, has_children: bool, derived: bool, top_level: bool) {
    // Another DiffCode window may have changed the scripts of every project (#136).
    app.settings.read_global_scripts();
    let Some(p) = app.project(id) else { return };
    let url = p.url.clone();
    let (up, down) = (app.can_move_project(id, -1), app.can_move_project(id, 1));
    let collapsed = app.is_collapsed(id);
    let aside = app.is_set_aside(&url);
    let set = url.clone();
    let path = url.to_string_lossy().to_string();
    let remote = crate::core::ssh::is_remote(&url);
    let path = if remote { crate::core::ssh::display(&url) } else { path };
    // Pull and Push want a branch, and say themselves when there is no remote (#130). Both dialogs can go to another
    // branch than the one it follows (#143).
    let status = &p.status;
    let can_pull = status.branch.is_some() && status.operation.is_none();
    let can_push = status.branch.is_some();
    let own_icon = p.has_own_icon;
    let mut items = Vec::new();
    // On another computer (#13): no editor or file manager here can open it.
    if !remote {
        items.push(app.open_project_in_editor_item(id));
        items.push(MenuItem::new(l("Reveal in File Explorer", "在资源管理器中显示"), move |app| app.requests.push(PlatformRequest::Reveal(url))));
    }
    items.push(MenuItem::new(l("Copy Path", "复制路径"), move |app| app.copy_text(path)));
    items.push(MenuItem::new(l("Refresh", "刷新"), move |app| app.refresh_and_discover(id)));
    // Narrowed to a folder of it.
    if app.project(id).is_some_and(|p| p.only_folder().is_some()) {
        items.push(MenuItem::new(l("Show Whole Repository", "显示整个仓库"), move |app| app.show_whole_repository(id)));
    }
    // Its name in DiffCode only (#127): the folder keeps its own.
    items.push(MenuItem::new(l("Rename…", "重命名…"), move |app| app.ask_project_name(id)));
    // And its icon (#183).
    items.push(MenuItem::new(l("Change Icon…", "更换图标…"), move |app| app.ask_project_icon(id)));
    if own_icon {
        items.push(MenuItem::new(l("Restore Default Icon", "恢复默认图标"), move |app| app.restore_project_icon(id)));
    }
    // That project's current branch, shown or not (#130).
    items.extend([
        MenuItem::separator(),
        MenuItem::new(l("Update Project (Pull)…", "更新项目 (拉取)…"), move |app| app.ask_to_pull(None, id)).disabled(!can_pull),
        MenuItem::new(l("Push…", "推送…"), move |app| app.push_project(id)).disabled(!can_push),
        MenuItem::new(l("Fetch", "获取远程更新"), move |app| app.fetch_project(id)),
    ]);
    items.push(MenuItem::separator());
    items.push(MenuItem::new(l("Open Terminal Here", "在这里打开终端"), move |app| app.open_terminal_in_project(id)));
    items.extend(app.run_script_item(id));
    // Worktrees of a repository here (#104).
    if !remote {
        items.push(MenuItem::separator());
        items.push(MenuItem::new(l("New Worktree…", "新建 worktree…"), move |app| app.new_worktree(id)));
        if app.project(id).is_some_and(|p| p.worktree_of.is_some()) {
            items.push(MenuItem::new(l("Remove Worktree", "删除 worktree"), move |app| app.remove_worktree(id)));
        }
    }
    items.push(MenuItem::separator());
    if has_children {
        let title = if collapsed { l("Expand", "展开") } else { l("Collapse", "折叠") };
        items.push(MenuItem::new(title, move |app| app.toggle_collapsed(id)));
    }
    // A work tree git lists follows git: nothing to order or to remove here.
    if !derived {
        items.extend([
            MenuItem::new(l("Move Up", "上移"), move |app| app.move_project(id, -1)).disabled(!up),
            MenuItem::new(l("Move Down", "下移"), move |app| app.move_project(id, 1)).disabled(!down),
        ]);
        items.extend(app.group_items(&[id]));
        // Below the sidebar's divider, or back (#64): a project at the top level, as a group's go with their group.
        if top_level {
            let title = if aside { l("Move Out of Less Used", "移出不常用") } else { l("Move to Less Used", "移到不常用") };
            items.push(MenuItem::new(title, move |app| app.set_aside(set, !aside)));
        }
        items.extend([
            MenuItem::separator(),
            MenuItem::new(l("Remove from DiffCode", "从 DiffCode 中移除"), move |app| app.remove_project(id)),
        ]);
    }
    app.open_menu(at, items);
}

/// A repository being cloned (#196): its name, how far it is, and a button to stop it.
fn clone_row(app: &mut App, ui: &mut Ui, rect: Rect, index: usize) {
    let t = ui.theme;
    let Some(job) = app.clones.get(index) else { return };
    let id = Id::new("clone").with(job.id);
    let side = t.s(22.0);
    let stop = Rect::new(rect.right() - t.s(8.0) - side, rect.y + t.s(6.0) + (t.s(31.0) - side) / 2.0, side, side);
    let x = rect.x + t.s(14.0);
    let w = stop.x - t.s(6.0) - x;
    let name = &job.name;
    let title = Rect::new(x, rect.y + t.s(6.0), w, t.s(16.0));
    ui.label_with(title, &lf!("Cloning {name}", "正在克隆 {name}"), t.font_w(11.5, Weight::Medium), t.text, Align::Left, Overflow::Ellipsis);
    let detail = Rect::new(x, title.bottom(), w, t.s(15.0));
    ui.label_with(detail, &job.detail(), t.font(10.5), t.text2, Align::Left, Overflow::Ellipsis);
    let bar = Rect::new(x, detail.bottom() + t.s(4.0), w, t.s(3.0));
    ui.round(bar, bar.h / 2.0, t.chip);
    ui.push_clip(Rect::new(bar.x, bar.y, bar.w * job.fraction(), bar.h));
    ui.round(bar, bar.h / 2.0, t.accent);
    ui.pop_clip();
    let hover = ui.interact(id, Rect::new(x, rect.y, w, rect.h));
    ui.tooltip(&hover, &format!("{}\n{}", job.address, job.folder.display()));
    let stops = !job.is_stopping();
    if icon_button(ui, id.with("stop"), stop, Icon::Dismiss, &l("Stop, and delete what has arrived", "停止，并删掉已下载的部分"), stops, false).clicked {
        app.clones[index].stop();
    }
}

fn sidebar_footer(app: &mut App, ui: &mut Ui, rect: Rect) {
    let t = ui.theme;
    // The whole point of DiffCode is being light; keep the number honest and visible.
    let icon = t.s(11.0);
    let x = rect.x + t.s(14.0);
    ui.icon(Icon::Flash, Rect::new(x, rect.center().y - icon / 2.0, icon, icon), t.text3);
    let text = format!("{:.0} MB", app.memory_mb);
    let font = t.font_w(11.0, Weight::Medium);
    let w = ui.text_width(&text, font).ceil();
    let label = Rect::new(x + icon + t.s(4.0), rect.y, w + 1.0, rect.h);
    ui.label_with(label, &text, font, t.text3, Align::Left, Overflow::Clip);
    let hover = ui.interact(Id::new("memory"), Rect::new(x, rect.y, label.right() - x, rect.h));
    ui.tooltip(&hover, &l("Memory used by DiffCode right now", "DiffCode 当前占用的内存"));

    let size = Size::new(t.s(26.0), t.s(24.0));
    let settings = Rect::new(rect.right() - t.s(8.0) - size.w, rect.center().y - size.h / 2.0, size.w, size.h);
    let keymap = settings.offset(-(size.w + t.s(2.0)), 0.0);
    if icon_button(ui, Id::new("footer-keymap"), keymap, Icon::Keyboard, &app.tip(l("Keymap", "快捷键"), "help.keymap"), true, false).clicked {
        app.present(Popup::Keymap);
    }
    if icon_button(ui, Id::new("footer-settings"), settings, Icon::Settings, &app.tip(l("Settings", "设置"), "app.settings"), true, false).clicked {
        app.present(Popup::Settings);
    }

    // A newer release: a quiet pill until it is installed or skipped (just the arrow when the sidebar is narrow);
    // while it downloads, how far it has got, then Restart to finish it (#67).
    use crate::app::update::Install;
    let pill = match &app.update.install {
        Some(install @ Install::Downloading { version, .. }) => {
            Some((install.progress_text(), lf!("Downloading DiffCode {version}…", "正在下载 DiffCode {version}…"), install.fraction().or(Some(0.0))))
        }
        Some(Install::Ready { version, .. }) => Some((l("Restart", "重启"), lf!("Restart to update to DiffCode {version}", "重启以更新到 DiffCode {version}"), None)),
        None => app.update_offered().map(|release| {
            let v = &release.version;
            (l("Update", "更新"), lf!("DiffCode {v} is available", "DiffCode {v} 已发布"), None)
        }),
    };
    if let Some((text, tip, fraction)) = pill {
        let font = t.font_w(11.0, Weight::Semibold);
        let glyph = t.s(12.0);
        let full = t.s(8.0) + glyph + t.s(4.0) + ui.text_width(&text, font).ceil() + t.s(9.0);
        let right = keymap.x - t.s(6.0);
        let w = if right - full >= label.right() + t.s(8.0) { full } else { t.s(26.0) };
        let r = Rect::new(right - w, rect.center().y - t.s(11.0), w, t.s(22.0));
        let hit = ui.interact(Id::new("footer-update"), r);
        ui.round(r, t.s(11.0), t.accent.alpha(if hit.hovered { 0.24 } else { 0.14 }));
        if let Some(f) = fraction {
            ui.push_clip(Rect::new(r.x, r.y, r.w * f, r.h));
            ui.round(r, t.s(11.0), t.accent.alpha(0.22));
            ui.pop_clip();
        }
        let gx = if w == full { r.x + t.s(8.0) } else { r.center().x - glyph / 2.0 };
        ui.icon(Icon::ArrowDownload, Rect::new(gx, r.center().y - glyph / 2.0, glyph, glyph), t.accent);
        if w == full {
            ui.label_with(Rect::new(gx + glyph + t.s(4.0), r.y, r.right() - gx - glyph - t.s(4.0), r.h), &text, font, t.accent, Align::Left, Overflow::Clip);
        }
        ui.tooltip(&hit, &tip);
        if hit.clicked {
            app.show_update_dialog();
        }
    }
}

/// Shown when there are no projects yet.
pub fn welcome(app: &mut App, ui: &mut Ui, platform: &mut dyn Platform, area: Rect) {
    let t = ui.theme;
    let button_h = t.s(36.0);
    let (glyph, y) = super::notice_layout(
        ui,
        area,
        &l("Welcome to DiffCode", "欢迎使用 DiffCode"),
        &l("A featherweight viewer for Git changes.", "一个极轻量的 Git 变更查看器。"),
        button_h + t.s(18.0) + t.s(18.0) + t.s(26.0) + t.s(26.0),
    );
    // The app's own icon, at the size in the icon nearest the pixels it covers.
    let pixels = (glyph.w * ui.painter.scale()).round() as u32;
    if app.app_icon.as_ref().is_none_or(|(p, _)| *p != pixels) {
        app.app_icon = platform.app_icon(pixels).map(|png| (pixels, crate::paint::ImageSource::new(png)));
    }
    match &app.app_icon {
        Some((_, icon)) => ui.painter.image(icon, glyph),
        None => {
            ui.round(glyph, t.s(12.0), Color::hex(0x2B2D35));
            ui.icon(Icon::ArrowSwap, glyph.inset(t.s(11.0)), Color::hex(0x4C8DFF));
        }
    }

    let label = l("Add a Git Repository", "添加 Git 仓库");
    let font = t.font_w(13.0, Weight::Medium);
    let caps = "Ctrl+N";
    let caps_w = components::key_caps_width(ui, caps, 11.0);
    let icon = t.s(14.0);
    let w = t.s(16.0) + icon + t.s(8.0) + ui.text_width(&label, font).ceil() + t.s(8.0) + caps_w + t.s(16.0);
    let b = Rect::new(area.center().x - w / 2.0, y, w, button_h).snapped(ui.painter.scale());
    let r = ui.interact(Id::new("welcome-add"), b);
    ui.round(b, t.s(9.0), if r.hovered { t.selection.alpha(1.5f32.min(1.0 / t.selection.a.max(0.01))) } else { t.selection });
    let mut x = b.x + t.s(16.0);
    ui.icon(Icon::Add, Rect::new(x, b.center().y - icon / 2.0, icon, icon), t.text);
    x += icon + t.s(8.0);
    let lw = ui.text_width(&label, font).ceil();
    ui.label_with(Rect::new(x, b.y, lw + 1.0, b.h), &label, font, t.text, Align::Left, Overflow::Clip);
    x += lw + t.s(8.0);
    components::key_caps(ui, x, b.center().y, caps, 11.0);
    if r.clicked {
        app.present_add_project();
    }
    ui.label_with(
        Rect::new(area.x, b.bottom() + t.s(14.0), area.w, t.s(18.0)),
        &l("…or drop folders anywhere in this window", "…或者把文件夹拖进这个窗口"),
        t.font(12.0),
        t.text3,
        Align::Center,
        Overflow::Ellipsis,
    );
    // One not here yet (#196), or on another computer (#13).
    let y = b.bottom() + t.s(38.0);
    let elsewhere =
        [("welcome-clone", l("Clone Repository…", "克隆仓库…")), ("welcome-add-ssh", l("Add Repository over SSH…", "通过 SSH 添加仓库…"))];
    match links(ui, area.center().x, y, &elsewhere) {
        Some(0) => app.present_clone("", None),
        Some(_) => app.present_add_ssh_project(),
        None => {}
    }
    // Neither needs a repository (#174).
    let compare = [("welcome-files", l("Compare Files…", "比较文件…")), ("welcome-folders", l("Compare Folders…", "比较文件夹…"))];
    match links(ui, area.center().x, y + t.s(26.0), &compare) {
        Some(0) => app.present_file_comparison(),
        Some(_) => app.present_folder_comparison(),
        None => {}
    }
}

/// Links side by side, centered on `x`: which one was clicked.
fn links(ui: &mut Ui, x: f32, y: f32, links: &[(&'static str, String)]) -> Option<usize> {
    let t = ui.theme;
    let (font, gap) = (t.font(12.0), t.s(12.0));
    let widths: Vec<f32> = links.iter().map(|(_, text)| ui.text_width(text, font).ceil() + t.s(8.0)).collect();
    let mut x = x - (widths.iter().sum::<f32>() + gap * (links.len() as f32 - 1.0)) / 2.0;
    let mut clicked = None;
    for (i, ((id, text), w)) in links.iter().zip(widths).enumerate() {
        let r = Rect::new(x, y, w, t.s(20.0));
        let hit = ui.interact(Id::new(id), r);
        if hit.hovered {
            ui.round(r, t.s(5.0), t.hover);
        }
        ui.label_with(r, text, font, t.accent, Align::Center, Overflow::Clip);
        if hit.clicked {
            clicked = Some(i);
        }
        x += w + gap;
    }
    clicked
}

/// Shown instead of a project's panels (or the welcome) when it needs Git and none is found. Repositories inside WSL
/// work without it, with the distro's own git (#112): with WSL there, the page says so and offers to add one.
pub fn git_missing(app: &mut App, ui: &mut Ui, platform: &mut dyn Platform, area: Rect) {
    let t = ui.theme;
    let distros = app.wsl_distros.get_or_insert_with(|| platform.wsl_distros()).clone();
    let button_h = t.s(32.0);
    let link_h = if distros.is_empty() { 0.0 } else { t.s(14.0) + t.s(20.0) };
    let detail = if distros.is_empty() {
        l(
            "It uses Git for Windows. Install it from git-scm.com (the default options are fine), then check again.",
            "DiffCode 使用 Git for Windows。请从 git-scm.com 安装（默认选项即可），装好后再检查一次。",
        )
    } else {
        l(
            "Folders on Windows need Git for Windows: install it from git-scm.com (the default options are fine), then check again. Repositories inside WSL work without it, with the distro's own git.",
            "Windows 里的文件夹要用 Git for Windows：请从 git-scm.com 安装（默认选项即可），装好后再检查一次。WSL 里的仓库不用装，用的是发行版自己的 git。",
        )
    };
    let (glyph, y) = super::notice_layout(ui, area, &l("DiffCode needs Git", "DiffCode 需要 Git"), &detail, button_h + link_h);
    ui.icon(Icon::Cube, glyph.inset(t.s(4.0)), t.text3);
    let download = l("Download Git for Windows", "下载 Git for Windows");
    let again = l("Check Again", "重新检查");
    let w1 = button_width(ui, &download) + t.s(8.0);
    let w2 = button_width(ui, &again) + t.s(8.0);
    let gap = t.s(10.0);
    let x = area.center().x - (w1 + gap + w2) / 2.0;
    if button(ui, Id::new("git-download"), Rect::new(x, y, w1, button_h), &download, ButtonKind::Primary, true).clicked {
        app.requests.push(PlatformRequest::OpenUrl("https://git-scm.com/download/win".into()));
    }
    if button(ui, Id::new("git-again"), Rect::new(x + w1 + gap, y, w2, button_h), &again, ButtonKind::Secondary, true).clicked {
        app.check_git_again();
    }
    // The picker opens on the default distro's files, which hold its repositories.
    if let Some(distro) = distros.first() {
        let link = l("Add a Repository in WSL…", "添加 WSL 里的仓库…");
        if links(ui, area.center().x, y + button_h + t.s(14.0), &[("git-add-wsl", link)]).is_some() {
            app.present_add_wsl_project(distro);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The divider goes where it is dragged, from a row and a half down to the file tree's bar.
    #[test]
    fn a_dragged_height_is_kept_as_it_is() {
        let (row, room, tree) = (40.0, 700.0, 56.0);
        assert_eq!(projects_height(row, 40, 0.0, 800.0, Some(600.0), room, tree), 600.0);
        assert_eq!(projects_height(row, 40, 0.0, 800.0, Some(5000.0), room, tree), room - 1.0 - tree);
        // With a few projects the space under them stays, to drop folders on.
        assert_eq!(projects_height(row, 3, 0.0, 800.0, Some(600.0), room, tree), 600.0);
        assert_eq!(projects_height(row, 40, 0.0, 800.0, Some(0.0), room, tree), 63.0);
        // Automatic: about a third, cut mid-row.
        let auto = projects_height(row, 40, 0.0, 800.0, None, room, tree);
        assert!(auto <= 800.0 * 0.34);
        assert!(((auto / 42.0) - (auto / 42.0).floor() - 0.5).abs() < 0.01);
    }
}
