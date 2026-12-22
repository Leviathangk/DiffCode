//! The projects as pictures in a narrow column at the window's left edge (#148): the tabs of `project_tabs`, upright
//! and without their names, which the tooltips have. Under them a dashed + adds a project; at the bottom are the less
//! used, and every project, searched.

use super::components;
use super::project_tabs::{aside_menu, close_list, look, tab_menu, Look};
use crate::app::project_tabs::{initials, Tab, TabDrag};
use crate::app::{App, MenuItem};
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

pub fn width(ui: &Ui) -> f32 {
    ui.theme.s(52.0).round()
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
    let shown: Vec<&Tab> = tabs.iter().filter(|tab| !tab.aside || Some(&tab.key) == active.as_ref()).collect();
    let aside: Vec<&Tab> = tabs.iter().filter(|tab| tab.aside).collect();

    // At the bottom: every project, searched.
    let all = Rect::new(cx - t.s(16.0), rect.bottom() - t.s(6.0) - t.s(26.0), t.s(32.0), t.s(26.0));
    let open = app.tabs.list.is_some();
    if icon_button(ui, Id::new("tabs-all"), all, Icon::Search, &l("All Projects", "所有项目"), true, open).clicked {
        if open {
            close_list(app);
        } else {
            app.tabs.list = Some(all);
            app.project_search = Some(Default::default());
            app.focus_request = Some(crate::app::ids::project_search());
        }
    }
    let mut bottom = all.y;

    // The less used, behind a button that lists them; a picture dropped on it goes there.
    let mut aside_button: Option<Rect> = None;
    if !aside.is_empty() || app.tabs.drag.is_some() {
        let b = Rect::new(all.x, all.y - t.s(4.0) - all.h, all.w, all.h);
        let target = app.tabs.drag.is_some() && b.contains(ui.mouse());
        let n = aside.len();
        let mut tip = if n == 0 { l("Less used projects", "不常用的项目") } else { lf!("Less used projects · {n}", "不常用的项目 · {n} 个") };
        tip = format!("{tip}\n{}", l("Drag an icon here to set it aside", "把图标拖到这里即可放进不常用"));
        let changes: usize = aside.iter().flat_map(|tab| tab.projects.iter()).filter_map(|id| app.project(*id)).map(|p| p.changed_files().len()).sum();
        if changes > 0 {
            tip = format!("{tip}\n{}", lf!("{changes} changes in them", "其中共有 {changes} 处改动"));
        }
        if icon_button(ui, Id::new("tabs-aside"), b, Icon::Archive, &tip, true, target).clicked && !aside.is_empty() {
            let items = aside_menu(app, &aside);
            app.open_menu(Point::new(b.right() + t.s(4.0), b.y), items);
        }
        aside_button = Some(b);
        bottom = b.y;
    }

    // The pictures, scrolled when they do not fit, with the add button after the last.
    let area = Rect::new(rect.x, rect.y + t.s(8.0), rect.w - 1.0, (bottom - t.s(6.0) - rect.y - t.s(8.0)).max(0.0));
    let side = t.s(PLACE);
    let step = side + t.s(GAP);
    let line = if shown.is_empty() { 0.0 } else { t.s(9.0) };
    let total = shown.len() as f32 * step + line + t.s(PICTURE) + t.s(4.0);
    let most = (total - area.h).max(0.0);
    if let Some(delta) = ui.scroll_target(Id::new("rail-scroll"), area) {
        app.tabs.scroll += delta.y;
    }
    // Another project on screen: the column scrolls to it.
    if active != app.tabs.revealed {
        if let Some(i) = shown.iter().position(|tab| Some(&tab.key) == active.as_ref()) {
            let top = i as f32 * step;
            app.tabs.scroll = app.tabs.scroll.min(top).max(top + side - area.h);
        }
        app.tabs.revealed = active.clone();
    }
    let dragging = app.tabs.drag.clone();
    if dragging.is_some() {
        // Near an end the column scrolls along.
        let mouse = ui.mouse();
        if mouse.y < area.y + t.s(24.0) && app.tabs.scroll > 0.0 {
            app.tabs.scroll -= t.s(8.0);
            ui.request_repaint();
        } else if mouse.y > area.bottom() - t.s(24.0) && app.tabs.scroll < most {
            app.tabs.scroll += t.s(8.0);
            ui.request_repaint();
        }
    }
    app.tabs.scroll = app.tabs.scroll.clamp(0.0, most);
    let top = area.y - app.tabs.scroll;

    let mut picked: Option<String> = None;
    ui.clipped(area, |ui| {
        for (i, tab) in shown.iter().enumerate() {
            let place = Rect::new(cx - side / 2.0, top + i as f32 * step, side, side);
            if place.bottom() < area.y || place.y > area.bottom() {
                continue;
            }
            let look = look(app, ui, tab);
            let is_active = Some(&tab.key) == active.as_ref();
            let hit = draw(ui, tab, &look, place, is_active);
            if dragging.as_ref().is_some_and(|d| d.key == tab.key) {
                ui.fill(place.inset(-t.s(3.0)), t.sidebar.alpha(0.55));
            }
            if hit.clicked && dragging.is_none() {
                picked = Some(tab.key.clone());
            }
            if hit.secondary {
                tab_menu(app, tab, ui.mouse());
            }
            if dragging.is_none() && hit.dragging && (ui.mouse().y - ui.press_pos().y).abs() >= t.s(5.0) {
                app.tabs.drag = Some(TabDrag { key: tab.key.clone(), roots: tab.roots.clone(), path: tab.path.clone(), aside: tab.aside });
            }
        }
        let y = top + shown.len() as f32 * step;
        if !shown.is_empty() {
            ui.hline(cx - t.s(12.0), y + t.s(1.0), t.s(24.0), t.hairline);
        }
        let tile = t.s(PICTURE);
        add_tile(app, ui, Rect::new(cx - tile / 2.0, y + line, tile, tile));
    });

    // Where a dragged picture would go: before the one whose middle is past the pointer, or onto the less used.
    if let Some(drag) = dragging {
        let mouse = ui.mouse();
        let onto_aside = aside_button.is_some_and(|b| b.inset_xy(-t.s(10.0), -t.s(4.0)).contains(mouse));
        let before = shown.iter().enumerate().position(|(i, tab)| !tab.aside && top + i as f32 * step + side / 2.0 > mouse.y);
        if !onto_aside && app.orders_projects_by_hand() {
            let kept = shown.iter().filter(|tab| !tab.aside).count();
            let y = top + before.unwrap_or(kept) as f32 * step - t.s(GAP) / 2.0;
            if y >= area.y - t.s(GAP) && y <= area.bottom() {
                ui.round(Rect::new(cx - t.s(16.0), y - 1.0, t.s(32.0), 2.0), 1.0, t.accent);
            }
        }
        let released = matches!(ui.event, Some(Event::MouseUp { button: MouseButton::Left, .. })) || !ui.st.buttons[0];
        if released {
            app.tabs.drag = None;
            if onto_aside {
                if !drag.aside {
                    app.set_aside(drag.path.clone(), true);
                }
            } else {
                if drag.aside {
                    app.set_aside(drag.path.clone(), false);
                }
                if app.orders_projects_by_hand() {
                    app.move_projects_before(&drag.roots, before.map(|i| shown[i].roots[0]));
                }
            }
        }
    }
    if let Some(key) = picked {
        app.pick_tab(&key);
    }
}

/// One project or group: its picture, with a line around the one on screen, its number of changes in the corner.
fn draw(ui: &mut Ui, tab: &Tab, look: &Look, place: Rect, active: bool) -> Response {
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
        ui.icon(Icon::Folder, picture.inset(t.s(6.5)), t.text2);
    } else if let Some((image, size)) = &look.icon {
        components::project_icon(ui, picture, image, *size);
    } else {
        components::monogram(ui, picture, &look.name, &initials(&look.name), 0.4);
    }
    if look.error.is_some() {
        ui.round(picture, picture.w * 0.28, t.sidebar.alpha(0.6));
        ui.icon(Icon::Warning, picture.inset(t.s(6.5)), Color::hex(0xF0A030));
    }
    if look.changes > 0 {
        let text = if look.changes > 99 { "99+".to_string() } else { look.changes.to_string() };
        let font = t.font_w(8.5, Weight::Bold);
        let h = t.s(13.0);
        let w = (ui.text_width(&text, font).ceil() + t.s(7.0)).max(t.s(14.0));
        let badge = Rect::new(place.right() + t.s(3.0) - w, place.bottom() + t.s(2.0) - h, w, h);
        ui.round(badge.inset(-1.5), h / 2.0 + 1.5, t.sidebar);
        ui.round(badge, h / 2.0, if active { t.accent } else { t.chip });
        ui.label_with(badge, &text, font, if active { t.on_accent } else { t.text }, Align::Center, Overflow::Clip);
    }
    if look.waiting {
        // A terminal in it rings for attention (an agent waiting on you).
        let r = t.s(4.0);
        let at = Point::new(place.right() - r, place.y + r);
        ui.painter.fill_ellipse(at, r + 1.0, r + 1.0, t.sidebar);
        ui.painter.fill_ellipse(at, r, r, Color::hex(if t.dark { 0xFF9F0A } else { 0xFF9500 }));
    }
    let mut tip = format!("{}\n{}", look.name, look.tip);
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
