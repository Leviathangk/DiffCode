//! The window with the turns of Codex's that changed a file (#206): the turns in a list, and for the one picked what was
//! asked for, over what it did to the file as the viewer draws a comparison.

use super::components::{self, ListView, ViewState};
use crate::app::codex_turns::CodexTurns;
use crate::app::{ids, App, MenuItem, PlatformRequest};
use crate::commit_message::{Look, MessageAct, MARGIN};
use crate::core::codex_records::Turn;
use crate::core::lang::l;
use crate::core::lf;
use crate::core::util::{date_time_text, home_dir, relative_text};
use crate::geom::{Point, Rect};
use crate::icons::Icon;
use crate::input::Key;
use crate::paint::{Overflow, TextStyle, Weight};
use crate::platform::Platform;
use crate::ui::{Align, Id, Ui};
use crate::widgets::{icon_button, splitter};

pub fn codex_turns(app: &mut App, vs: &mut ViewState, ui: &mut Ui, platform: &mut dyn Platform, bounds: Rect) {
    let t = ui.theme;
    let mut area = bounds;
    let bar = area.take_top(t.s(38.0));
    header(app, ui, bar);
    ui.hline(area.x, area.y, area.w, t.hairline);
    area.take_top(1.0);
    let Some(codex) = &app.codex_turns else { return };
    if codex.turns.is_empty() {
        if codex.shows_look() {
            components::spinner(ui, area.center(), t.s(8.0), t.text3);
            let line = Rect::new(area.x, area.center().y + t.s(18.0), area.w, t.s(18.0));
            ui.label_with(line, &looking(codex), t.font(11.5), t.text3, Align::Center, Overflow::Clip);
        } else {
            components::empty_state(ui, area, Icon::Search, &l("No edits of this file in Codex's records", "Codex 的记录里没有改过这个文件"), &missing());
        }
        return;
    }
    let most = (area.w - t.s(360.0)).clamp(t.s(200.0), t.s(640.0));
    let w = t.s(codex.list_width.unwrap_or(320.0)).clamp(t.s(200.0), most).round();
    let left = area.take_left(w);
    let line = area.take_left(1.0);
    list(app, vs, ui, left);
    prompt(app, vs, ui, &mut area);
    super::viewer_panel::viewer_panel(app, vs, ui, platform, area);
    ui.fill(line, t.border);
    // Over the edges, so a drag there resizes rather than selects.
    let mut value = w;
    splitter(ui, Id::new("split-codex"), Rect::new(line.x - 3.0, line.y, 7.0, line.h), true, &mut value, t.s(200.0), most, 1.0);
    if value != w {
        if let Some(codex) = app.codex_turns.as_mut() {
            codex.list_width = Some(value / t.scale);
        }
    }
}

fn looking(codex: &CodexTurns) -> String {
    match codex.progress {
        Some((done, total)) => lf!("Reading Codex's records… {done} of {total}", "正在读取 Codex 的记录… {done} / {total}"),
        None => l("Reading Codex's records…", "正在读取 Codex 的记录…"),
    }
}

/// What the records do not have, said wherever they are shown.
fn missing() -> String {
    l("Changes Codex makes through shell commands, such as a script, aren't in its records.", "Codex 通过终端命令（比如脚本）做的修改，不在它的记录里。")
}

fn header(app: &mut App, ui: &mut Ui, rect: Rect) {
    let t = ui.theme;
    let cy = rect.center().y;
    let mut right = rect.right() - if app.caption_width > 0.0 { app.caption_width + t.s(6.0) } else { t.s(10.0) };
    let Some(codex) = &app.codex_turns else { return };
    let (name, file, looks) = (codex.root.file_name().unwrap_or(codex.root.as_os_str()), &codex.path, codex.shows_look());
    let (shown, whole) = (format!("{}/{file}", name.to_string_lossy()), crate::core::diff::join_repo_path(&codex.root, file));

    let mut x = rect.x + t.s(14.0);
    let (title, font) = (l("Codex Edit History", "Codex 修改记录"), t.font_w(13.0, Weight::Semibold));
    let w = ui.text_width(&title, font).ceil();
    ui.label_with(Rect::new(x, rect.y, w + 1.0, rect.h), &title, font, t.text, Align::Left, Overflow::Clip);
    x += w + t.s(12.0);
    right -= t.s(26.0);
    // The file, as wide as its path needs.
    let font = t.font(11.5);
    let chip = Rect::new(x, cy - t.s(11.0), (ui.text_width(&shown, font).ceil() + t.s(34.0)).min((right - t.s(8.0) - x).max(0.0)), t.s(22.0));
    ui.round(chip, t.s(6.0), t.chip);
    components::file_icon(ui, Rect::new(chip.x + t.s(7.0), chip.y, t.s(14.0), chip.h), file, 11.0);
    ui.label_with(Rect::new(chip.x + t.s(25.0), chip.y, (chip.w - t.s(33.0)).max(0.0), chip.h), &shown, font, t.text2, Align::Left, Overflow::EllipsisMiddle);
    let hit = ui.interact(Id::new("codex-file"), chip);
    ui.tooltip(&hit, &whole.to_string_lossy());
    let again = Rect::new(right, cy - t.s(12.0), t.s(26.0), t.s(24.0));
    if icon_button(ui, Id::new("codex-again"), again, Icon::ArrowClockwise, &app.tip(l("Look Again", "重新查找"), "git.refresh"), !looks, false).clicked {
        app.look_for_codex_turns(false);
    }
}

fn list(app: &mut App, vs: &mut ViewState, ui: &mut Ui, rect: Rect) {
    let t = ui.theme;
    ui.fill(rect, t.panel);
    let mut area = rect;
    let Some(codex) = &app.codex_turns else { return };
    // At the foot what the list does not have, or how far the look is.
    let looks = codex.shows_look();
    let indent = t.s(if looks { 30.0 } else { 12.0 });
    let mut style = TextStyle::new(t.font(11.0));
    style.max_width = Some((area.w - indent - t.s(12.0)).max(40.0));
    style.overflow = Overflow::Wrap;
    let said = ui.text_layout(&if looks { looking(codex) } else { missing() }, style);
    let foot = area.take_bottom((said.size().h + t.s(14.0)).ceil());
    ui.hline(foot.x, foot.y, foot.w, t.hairline);
    if looks {
        components::spinner(ui, Point::new(foot.x + t.s(18.0), foot.y + t.s(14.0)), t.s(5.0), t.text3);
    }
    ui.draw_layout(&said, Rect::new(foot.x + indent, foot.y + t.s(7.0), foot.w - indent, said.size().h), t.text3, Align::Left);

    let turns = codex.turns.clone();
    let (ids, selected): (Vec<String>, _) = (turns.iter().map(|turn| turn.id.clone()).collect(), codex.selected.clone());
    let list_id = ids::list();
    let view = ListView::new(list_id, area, t.s(46.0), &ids, selected.as_deref()).steady();
    let result = components::list(ui, vs.list(list_id.with("codex")), view, |ui, i, r, _, _| row(ui, list_id, &turns[i], r));
    if let Some((i, at)) = result.menu {
        let items = app.codex_turn_menu(&turns[i]);
        if !items.is_empty() {
            app.open_menu(at, items);
        }
    }
    let enters = result.key.is_some_and(|(key, mods, _)| key == Key::Enter && mods.none());
    if enters {
        ui.consume();
    }
    if let Some(picked) = result.select.filter(|picked| *picked != selected) {
        app.pick_codex_turn(picked);
    }
    if enters || result.double_clicked.is_some() {
        app.focus_viewer();
    }
}

fn row(ui: &mut Ui, list: Id, turn: &Turn, rect: Rect) {
    let t = ui.theme;
    let inside = rect.inset_xy(t.s(14.0), 0.0);
    let (title, color) = if turn.title().is_empty() { (l("No prompt on record", "没有记下提问"), t.text3) } else { (turn.title().to_string(), t.text) };
    ui.label_with(Rect::new(inside.x, rect.y + t.s(5.0), inside.w, t.s(18.0)), &title, t.font(12.5), color, Align::Left, Overflow::Ellipsis);
    let line = Rect::new(inside.x, rect.y + t.s(25.0), inside.w, t.s(15.0));
    let start = components::stat_badge(ui, line.right(), line.center().y, Some(turn.comparison.additions()), Some(turn.comparison.deletions()), 10.5);
    let mut when = relative_text(turn.date / 1000);
    if turn.is_gone || turn.is_new {
        when += &if turn.is_gone { l(" · deleted", " · 删除") } else { l(" · new file", " · 新建") };
    }
    ui.label_with(Rect::new(line.x, line.y, (start - t.s(6.0) - line.x).max(0.0), line.h), &when, t.font(11.0), t.text3, Align::Left, Overflow::Ellipsis);
    let id = list.with(("row", &turn.id));
    let hover = crate::ui::Response { id, rect, hovered: ui.is_hovered(id), ..Default::default() };
    ui.tooltip(&hover, &date_time_text(turn.date / 1000));
}

/// What was asked for in the turn on screen, as it was written, and when: takes the room it needs from the top of `area`.
fn prompt(app: &mut App, vs: &mut ViewState, ui: &mut Ui, area: &mut Rect) {
    let Some(codex) = app.codex_turns.as_mut() else { return };
    let Some(turn) = codex.turn().cloned() else { return };
    let mut view = std::mem::take(&mut codex.prompt);
    let t = ui.theme;
    let (margin, gap, look) = (t.s(MARGIN), t.s(9.0), Look::new(ui, t.font(12.0), t.text));
    view.set(turn.prompt.trim_end());
    let room = (area.h * 0.3).clamp(t.s(60.0), t.s(220.0));
    let text_h = if turn.prompt.is_empty() { t.s(16.0) } else { view.height(ui, (area.w - margin * 2.0).max(10.0), &look).min(room) };
    let rect = area.take_top((gap + t.s(16.0) + t.s(6.0) + text_h + gap).ceil());
    ui.fill(rect, t.panel);
    ui.hline(area.x, area.y, area.w, t.hairline);
    area.take_top(1.0);

    let mut line = Rect::new(rect.x + margin, rect.y + gap, rect.w - margin * 2.0, t.s(16.0));
    let mut parts = vec![(l("Prompt", "提问"), t.font_w(11.0, Weight::Semibold), t.text2), (date_time_text(turn.date / 1000), t.font(11.0), t.text3)];
    if let Some(folder) = &turn.folder {
        // Another copy of the repository: a work tree of Codex's own, say.
        let home = home_dir().to_string_lossy().into_owned();
        let folder = folder.strip_prefix(&home).filter(|rest| rest.starts_with(['/', '\\'])).map_or_else(|| folder.clone(), |rest| format!("~{rest}"));
        parts.push((lf!("in {folder}", "在 {folder}"), t.font(11.0), t.text3));
    }
    for (text, font, color) in parts {
        let w = ui.text_width(&text, font).ceil().min(line.w.max(0.0));
        ui.label_with(Rect::new(line.x, line.y, w + 1.0, line.h), &text, font, color, Align::Left, Overflow::EllipsisMiddle);
        line.take_left(w + t.s(6.0));
    }

    let text = Rect::new(rect.x, rect.y + gap + t.s(22.0), rect.w, text_h);
    if turn.prompt.is_empty() {
        let none = l("Codex's record doesn't say what was asked for.", "Codex 的记录里没有这一轮的提问。");
        ui.label_with(text.inset_xy(margin, 0.0), &none, t.font(12.0), t.text3, Align::Left, Overflow::Ellipsis);
    } else {
        let id = Id::new("codex-prompt");
        // Another turn's starts at its top.
        if vs.appeared(id.with(turn.id.as_str())) {
            vs.scroll(id).offset = 0.0;
        }
        match view.show(ui, id.with("text"), id, vs.scroll(id), text, &look) {
            Some(MessageAct::Leave) => app.focus_list(),
            Some(MessageAct::Copy(text)) => app.requests.push(PlatformRequest::Copy(text)),
            Some(MessageAct::Menu(selected)) => {
                let mut items = app.codex_turn_menu(&turn);
                if !selected.is_empty() {
                    items.insert(0, MenuItem::new(l("Copy", "复制"), move |app| app.requests.push(PlatformRequest::Copy(selected))));
                }
                app.open_menu(ui.mouse(), items);
            }
            None => {}
        }
    }
    if let Some(codex) = app.codex_turns.as_mut() {
        codex.prompt = view;
    }
}
