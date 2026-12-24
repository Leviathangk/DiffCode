//! The projects as pictures in a narrow column at the window's left edge (#148): the tabs of `project_tabs`, upright
//! and without their names, which the tooltips have. Under them a dashed + adds a project; at the bottom are the less
//! used, which unfold there in a box over their button (#177), and every project, searched.

use super::components;
use super::project_tabs::{all_projects_button, look, tab_menu, Look};
use crate::app::project_tabs::{initials, Tab, TabDrag};
use crate::app::{project_tree, App, MenuItem};
use crate::core::lang::l;
use crate::core::lf;
use crate::geom::{Color, Point, Rect, Size};
use crate::icons::Icon;
use crate::input::{Event, MouseButton};
use crate::paint::{Overflow, Weight};
use crate::platform::Platform;
use crate::ui::{Align, Id, Response, Ui};
use crate::widgets::icon_button;

/// A picture's place: its side, and the picture's in it.
const PLACE: f32 = 38.0;
const PICTURE: f32 = 28.0;
const GAP: f32 = 6.0;
/// How much of the column the less used take at most while there is not enough room for all.
const ASIDE_SHARE: f32 = 0.45;

pub fn width(ui: &Ui) -> f32 {
    ui.theme.s(52.0).round()
}

/// The heights of the two parts of the column, the pictures in use and the less used, given the room for both and what
/// each would fill: when it is too little, both scroll.
fn heights(room: f32, kept: f32, aside: f32) -> (f32, f32) {
    let aside = aside.min((room * ASIDE_SHARE).max(room - kept)).max(0.0);
    ((room - aside).max(0.0), aside)
}

/// Where a picture let go at `y` goes among `count` others, the first one's top at `top`: before the one whose middle is
/// past the pointer, or to the end.
fn slot(y: f32, top: f32, step: f32, side: f32, count: usize) -> Option<usize> {
    (0..count).find(|i| top + *i as f32 * step + side / 2.0 > y)
}

/// One part of the column: its pictures, where they show, and how far down the first begins (above it, scrolled).
struct Part<'a> {
    tabs: Vec<&'a Tab>,
    area: Rect,
    top: f32,
    /// What they are drawn on.
    under: Color,
}

impl Part<'_> {
    /// Scrolls the part: by the wheel, to the tab at `reveal`, and along with a picture dragged near one of its ends.
    fn scroll(&mut self, ui: &mut Ui, id: Id, offset: &mut f32, content: f32, reveal: Option<usize>, drag_over: bool) {
        let t = ui.theme;
        let most = (content - self.area.h).max(0.0);
        if let Some(delta) = ui.scroll_target(id, self.area) {
            *offset += delta.y;
        }
        if let Some(i) = reveal {
            let top = i as f32 * t.s(PLACE + GAP);
            *offset = offset.min(top).max(top + t.s(PLACE) - self.area.h);
        }
        if drag_over {
            let y = ui.mouse().y;
            if y < self.area.y + t.s(24.0) && *offset > 0.0 {
                *offset -= t.s(8.0);
                ui.request_repaint();
            } else if y > self.area.bottom() - t.s(24.0) && *offset < most {
                *offset += t.s(8.0);
                ui.request_repaint();
            }
        }
        *offset = offset.clamp(0.0, most);
        self.top = self.area.y - *offset;
    }
}

pub fn rail(app: &mut App, ui: &mut Ui, platform: &mut dyn Platform, rect: Rect) {
    let t = ui.theme;
    if app.icon_thumbnailer.is_none() {
        app.icon_thumbnailer = Some(platform.thumbnailer());
    }
    ui.fill(rect, t.sidebar);
    ui.fill(Rect::new(rect.right() - 1.0, rect.y, 1.0, rect.h), t.border);
    let cx = rect.x + (rect.w - 1.0) / 2.0;
    let tabs = app.project_tabs();
    let active = app.active_tab();
    let (aside, kept): (Vec<&Tab>, Vec<&Tab>) = tabs.iter().partition(|tab| tab.aside);
    let dragging = app.tabs.drag.clone();
    let mouse = ui.mouse();
    let (side, step) = (t.s(PLACE), t.s(PLACE + GAP));
    let is_active = |tab: &&Tab| Some(&tab.key) == active.as_ref();

    // At the bottom: every project, searched.
    let all = Rect::new(cx - t.s(16.0), rect.bottom() - t.s(6.0) - t.s(26.0), t.s(32.0), t.s(26.0));
    all_projects_button(app, ui, all, Icon::Search);

    // Over it the less used: their button, and over that their pictures, all of them unfolded, else the one on screen.
    let unfolded = app.settings.rail_less_used && !aside.is_empty();
    let count = aside.len();
    let changes: usize = aside.iter().flat_map(|tab| tab.projects.iter()).filter_map(|id| app.project(*id)).map(|p| p.changed_files().len()).sum();
    let shown_aside: Vec<&Tab> = aside.into_iter().filter(|tab| unfolded || is_active(tab)).collect();
    let button = (count > 0 || dragging.is_some()).then(|| Rect::new(all.x, all.y - t.s(8.0) - all.h, all.w, all.h));

    // The pictures in use, with the add button after the last, have the rest.
    let top = rect.y + t.s(8.0);
    let line = if kept.is_empty() { 0.0 } else { t.s(9.0) };
    let kept_content = kept.len() as f32 * step + line + t.s(PICTURE) + t.s(4.0);
    let aside_content = shown_aside.len() as f32 * step;
    let bottom = button.map_or(all.y, |b| b.y);
    let room = bottom - top - t.s(if shown_aside.is_empty() { 6.0 } else { 12.0 });
    let (kept_h, aside_h) = heights(room.max(0.0), kept_content, aside_content);
    let mut kept = Part { tabs: kept, area: Rect::new(rect.x, top, rect.w - 1.0, kept_h), top, under: t.sidebar };
    let area = Rect::new(rect.x, bottom - aside_h, rect.w - 1.0, aside_h);
    let mut aside = Part { tabs: shown_aside, area, top: area.y, under: t.text.alpha(0.05).over(t.sidebar) };
    // The box around the less used and their button; a picture dragged past its top goes among them.
    let group = button.map(|b| {
        let y = if aside.tabs.is_empty() { b.y } else { area.y - t.s(4.0) };
        Rect::new(cx - t.s(23.0), y, t.s(46.0), b.bottom() + t.s(3.0) - y)
    });
    let onto_aside = dragging.is_some() && group.is_some_and(|g| mouse.y >= g.y - t.s(4.0));

    let reveals = active != app.tabs.revealed;
    let place = |part: &Part| if reveals { part.tabs.iter().position(is_active) } else { None };
    let (in_kept, in_aside) = (place(&kept), place(&aside));
    kept.scroll(ui, Id::new("rail-scroll"), &mut app.tabs.scroll, kept_content, in_kept, dragging.is_some() && !onto_aside);
    aside.scroll(ui, Id::new("rail-aside-scroll"), &mut app.tabs.aside_scroll, aside_content, in_aside, onto_aside);
    if reveals {
        app.tabs.revealed = active.clone();
    }

    let mut picked: Option<String> = None;
    if let (Some(b), Some(group)) = (button, group) {
        if !aside.tabs.is_empty() {
            if onto_aside {
                aside.under = t.accent.alpha(0.18).over(t.sidebar);
            }
            ui.round(group, t.s(12.0), aside.under);
        }
        let mut tip = match (count, unfolded) {
            (0, _) => l("Less used projects", "不常用的项目"),
            (n, false) => lf!("Show the less used projects · {n}", "展开不常用的项目 · {n} 个"),
            (n, true) => lf!("Fold the less used projects away · {n}", "收起不常用的项目 · {n} 个"),
        };
        tip = format!("{tip}\n{}", l("Drag icons here to set them aside, and back up to take them out", "把图标拖到这里就移到不常用，拖回上面就移出"));
        if changes > 0 {
            tip = format!("{tip}\n{}", lf!("{changes} changes in them", "其中共有 {changes} 处改动"));
        }
        let hit = icon_button(ui, Id::new("tabs-aside"), b, Icon::Archive, &tip, true, onto_aside && aside.tabs.is_empty());
        if hit.clicked && count > 0 && dragging.is_none() {
            app.toggle_rail_less_used();
        }
        if hit.secondary && count > 0 {
            let items = vec![
                MenuItem::new(if unfolded { l("Collapse", "收起") } else { l("Expand", "展开") }, |app| app.toggle_rail_less_used()),
                MenuItem::new(l("Move All Out of Less Used", "全部移出不常用"), |app| app.bring_all_back()),
            ];
            app.open_menu(mouse, items);
        }
        if let Some(key) = pictures(app, ui, &aside, cx, active.as_deref()) {
            picked = Some(key);
        }
    }
    if let Some(key) = pictures(app, ui, &kept, cx, active.as_deref()) {
        picked = Some(key);
    }
    ui.clipped(kept.area, |ui| {
        let y = kept.top + kept.tabs.len() as f32 * step;
        if !kept.tabs.is_empty() {
            ui.hline(cx - t.s(12.0), y + t.s(1.0), t.s(24.0), t.hairline);
        }
        let tile = t.s(PICTURE);
        add_tile(app, ui, Rect::new(cx - tile / 2.0, y + line, tile, tile));
    });

    // Where a dragged picture would go: in the part it is over, before the one whose middle is past the pointer.
    if let Some(drag) = dragging {
        let part = if onto_aside { &aside } else { &kept };
        // Folded, the less used have no order to put it in: it only goes there.
        let ordered = app.orders_projects_by_hand() && (!onto_aside || unfolded);
        let before = slot(mouse.y, part.top, step, side, part.tabs.len());
        if ordered {
            let y = part.top + before.unwrap_or(part.tabs.len()) as f32 * step - t.s(GAP) / 2.0;
            if y >= part.area.y - t.s(GAP) && y <= part.area.bottom() {
                ui.round(Rect::new(cx - t.s(16.0), y - 1.0, t.s(32.0), 2.0), 1.0, t.accent);
            }
        }
        let released = matches!(ui.event, Some(Event::MouseUp { button: MouseButton::Left, .. })) || !ui.st.buttons[0];
        if released {
            app.tabs.drag = None;
            if drag.aside != onto_aside {
                app.set_aside(drag.path.clone(), onto_aside);
            }
            if ordered {
                app.move_projects_before(&drag.roots, before.map(|i| part.tabs[i].roots[0]));
            }
        }
    }
    if let Some(key) = picked {
        app.pick_tab(&key);
    }
}

/// The pictures of a part, those in sight: a click picks one, which is returned; pulled along, one is dragged.
fn pictures(app: &mut App, ui: &mut Ui, part: &Part, cx: f32, active: Option<&str>) -> Option<String> {
    let t = ui.theme;
    let (side, step) = (t.s(PLACE), t.s(PLACE + GAP));
    let mut picked = None;
    ui.clipped(part.area, |ui| {
        for (i, tab) in part.tabs.iter().enumerate() {
            let place = Rect::new(cx - side / 2.0, part.top + i as f32 * step, side, side);
            if place.bottom() < part.area.y || place.y > part.area.bottom() {
                continue;
            }
            let look = look(app, ui, tab);
            let hit = draw(ui, tab, &look, place, active == Some(tab.key.as_str()), part.under);
            let dragging = app.tabs.drag.as_ref();
            if dragging.is_some_and(|d| d.key == tab.key) {
                ui.fill(place.inset(-t.s(3.0)), part.under.alpha(0.55));
            }
            if hit.clicked && dragging.is_none() {
                picked = Some(tab.key.clone());
            }
            if hit.secondary {
                tab_menu(app, tab, ui.mouse());
            }
            if app.tabs.drag.is_none() && hit.dragging && (ui.mouse().y - ui.press_pos().y).abs() >= t.s(5.0) {
                app.tabs.drag = Some(TabDrag { key: tab.key.clone(), roots: tab.roots.clone(), path: tab.path.clone(), aside: tab.aside });
            }
        }
    });
    picked
}

/// One project or group: its picture, with a line around the one on screen, its number of changes in the corner.
/// `under` is what it is drawn on.
fn draw(ui: &mut Ui, tab: &Tab, look: &Look, place: Rect, active: bool, under: Color) -> Response {
    let t = ui.theme;
    let hit = ui.interact(Id::new("project-tab").with(&tab.key), place);
    if active {
        ui.painter.stroke_round_rect(place.inset(1.0), t.s(9.0), 2.0, t.accent);
    } else if hit.hovered {
        ui.round(place, t.s(10.0), t.hover);
    }
    let picture = place.centered(Size::new(t.s(PICTURE), t.s(PICTURE)));
    if look.group {
        ui.round(picture, picture.w * 0.28, t.chip);
        if project_tree::is_own_group(&tab.key) {
            // Groups of the user's own (#180) are told apart by their names' letters.
            ui.label_with(picture, &initials(&look.name), t.font_w(11.0, Weight::Semibold), t.text2, Align::Center, Overflow::Clip);
        } else {
            ui.icon(Icon::Folder, picture.inset(t.s(6.5)), t.text2);
        }
    } else if let Some((image, size)) = &look.icon {
        components::project_icon(ui, picture, image, *size);
    } else {
        components::monogram(ui, picture, &look.name, &initials(&look.name), 0.4);
    }
    if look.error.is_some() {
        ui.round(picture, picture.w * 0.28, under.alpha(0.6));
        ui.icon(Icon::Warning, picture.inset(t.s(6.5)), Color::hex(0xF0A030));
    }
    if look.changes > 0 {
        let text = if look.changes > 99 { "99+".to_string() } else { look.changes.to_string() };
        let font = t.font_w(8.5, Weight::Bold);
        let h = t.s(13.0);
        let w = (ui.text_width(&text, font).ceil() + t.s(7.0)).max(t.s(14.0));
        let badge = Rect::new(place.right() + t.s(3.0) - w, place.bottom() + t.s(2.0) - h, w, h);
        ui.round(badge.inset(-1.5), h / 2.0 + 1.5, under);
        ui.round(badge, h / 2.0, if active { t.accent } else { t.chip });
        ui.label_with(badge, &text, font, if active { t.on_accent } else { t.text }, Align::Center, Overflow::Clip);
    }
    if look.waiting {
        // A terminal in it rings for attention (an agent waiting on you).
        let r = t.s(4.0);
        let at = Point::new(place.right() - r, place.y + r);
        ui.painter.fill_ellipse(at, r + 1.0, r + 1.0, under);
        ui.painter.fill_ellipse(at, r, r, Color::hex(if t.dark { 0xFF9F0A } else { 0xFF9500 }));
    }
    // That of a group of the user's own starts with its name.
    let mut tip = if project_tree::is_own_group(&tab.key) { look.tip.clone() } else { format!("{}\n{}", look.name, look.tip) };
    if let Some(message) = &look.error {
        tip = format!("{tip}\n{message}");
    }
    ui.tooltip(&hit, &tip);
    hit
}

/// The dashed + under the pictures.
fn add_tile(app: &mut App, ui: &mut Ui, tile: Rect) {
    let t = ui.theme;
    let hit = ui.interact(Id::new("add-project"), tile);
    let radius = tile.w * 0.28;
    if hit.hovered {
        ui.round(tile, radius, t.hover);
    }
    // The outline, seen through gaps in it: along the top and the bottom with their corners, then down both sides.
    let (dash, step) = (tile.w * 0.115, tile.w / 4.71);
    let mut windows = Vec::new();
    for i in 0..5 {
        let at = i as f32 * step;
        windows.push(Rect::new(tile.x + at, tile.y, dash, radius));
        windows.push(Rect::new(tile.x + at, tile.bottom() - radius, dash, radius));
        let y = tile.y + at;
        if y >= tile.y + radius - dash && y + dash <= tile.bottom() - radius + dash {
            windows.push(Rect::new(tile.x, y, radius, dash));
            windows.push(Rect::new(tile.right() - radius, y, radius, dash));
        }
    }
    for window in windows {
        ui.push_clip(window);
        ui.painter.stroke_round_rect(tile.inset(0.5), radius, 1.0, t.text3);
        ui.pop_clip();
    }
    let icon = t.s(14.0);
    ui.icon(Icon::Add, tile.centered(Size::new(icon, icon)), if hit.hovered { t.text } else { t.text2 });
    let tip = app.tip(l("Add Project", "添加项目"), "project.add") + &l(" · right-click for SSH", " · 右键可通过 SSH 添加");
    ui.tooltip(&hit, &tip);
    if hit.clicked {
        app.present_add_project();
    }
    if hit.secondary {
        let items = vec![
            MenuItem::new(l("Add Project…", "添加项目…"), |app| app.present_add_project()).shortcut("Ctrl+N"),
            MenuItem::new(l("Add Repository over SSH…", "通过 SSH 添加仓库…"), |app| app.present_add_ssh_project()),
        ];
        app.open_menu(ui.mouse(), items);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_parts_show_whole_when_they_fit_and_share_the_column_when_they_do_not() {
        assert_eq!(heights(600.0, 200.0, 100.0), (500.0, 100.0), "the less used at the bottom, the rest above");
        assert_eq!(heights(600.0, 200.0, 0.0), (600.0, 0.0));
        // Too many of the less used: they scroll in what the others leave.
        assert_eq!(heights(600.0, 200.0, 900.0), (200.0, 400.0));
        // Too many of both: at most their share, and no more than they need.
        assert_eq!(heights(600.0, 900.0, 900.0), (330.0, 270.0));
        assert_eq!(heights(600.0, 900.0, 80.0), (520.0, 80.0));
        assert_eq!(heights(0.0, 900.0, 80.0), (0.0, 0.0), "a window hardly there");
    }

    #[test]
    fn a_picture_goes_before_the_one_whose_middle_is_past_the_pointer() {
        let at = |y| slot(y, 100.0, 44.0, 38.0, 3);
        assert_eq!(at(20.0), Some(0));
        assert_eq!(at(118.0), Some(0));
        assert_eq!(at(120.0), Some(1), "past the first one's middle");
        assert_eq!(at(206.0), Some(2));
        assert_eq!(at(208.0), None, "after the last");
        assert_eq!(slot(120.0, 100.0, 44.0, 38.0, 0), None);
    }
}
