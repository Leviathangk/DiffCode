//! The bottom of the Changes list: what will be committed, then the message box with the Commit button in it. The
//! line above it is a divider: drag it to give the message more room or less.

use super::components::{self, ViewState};
use crate::app::ai_actions::MessageTarget;
use crate::app::project::ProjectId;
use crate::app::settings::COMMIT_BOX_RANGE;
use crate::app::{ids, App, MenuItem};
use crate::core::lang::l;
use crate::core::lf;
use crate::core::remote::RepoOperation;
use crate::geom::{Color, Point, Rect};
use crate::icons::Icon;
use crate::paint::{Overflow, Weight};
use crate::platform::Platform;
use crate::text_field::FieldOutcome;
use crate::ui::{Align, Id, Ui};
use crate::widgets::{draw_checkbox, splitter, Check};

struct Summary {
    /// How many files go in, and of how many.
    included: usize,
    /// The staging-area mode (#35): what is included is what is staged.
    staging: bool,
    partial: usize,
    added: usize,
    deleted: usize,
    operation: Option<RepoOperation>,
    amend: bool,
    can_commit: bool,
    warning: Option<String>,
}

fn summary(app: &App, id: ProjectId) -> Option<Summary> {
    let p = app.project(id)?;
    let staging = p.staging();
    let (mut included, mut added, mut deleted) = (0, 0, 0);
    // Lines left out of a file do not count. In the staging-area mode (#35), the index's own counts are exact.
    let mut out = Vec::new();
    for change in p.included() {
        included += 1;
        added += change.additions.unwrap_or(0);
        deleted += change.deletions.unwrap_or(0);
        if !staging && !p.excluded_lines.is_empty() {
            out.extend(p.excluded_lines.get(&change.path));
        }
    }
    let partial = out.iter().filter(|s| !s.is_empty()).count();
    let out_added: usize = out.iter().map(|s| s.iter().filter(|l| !l.removed).count()).sum();
    let out_removed: usize = out.iter().map(|s| s.iter().filter(|l| l.removed).count()).sum();
    let (added, deleted) = (added.saturating_sub(out_added), deleted.saturating_sub(out_removed));
    let operation = p.status.operation;
    let merging = operation == Some(RepoOperation::Merge);
    let amend = p.amend && operation.is_none();
    let has_message = !p.commit_message.text.trim().is_empty();
    let can_commit = (if merging { p.status.conflict_count() == 0 } else { (included > 0 || amend) && operation.is_none() })
        && !p.is_committing
        && has_message;
    let warning = if amend {
        p.amend_pushed_to.first().map(|remote| {
            let head = p.status.short_head();
            lf!("{head} is already on {remote} · it can then only be pushed by force", "{head} 已推送到 {remote} · 修改后只能强制推送")
        })
    } else {
        None
    };
    Some(Summary { included, staging, partial, added, deleted, operation, amend, can_commit, warning })
}

/// The narrowest the commit box gets beside the list (#43).
pub const LEAST_WIDTH: f32 = 260.0;

fn ceiling(column_h: f32) -> f32 {
    COMMIT_BOX_RANGE.0.max(COMMIT_BOX_RANGE.1.min(column_h - 220.0))
}

/// The whole panel's height, for the list above to leave it room.
pub fn height(app: &App, ui: &mut Ui, id: ProjectId, column_h: f32) -> f32 {
    let t = ui.theme;
    let warning = summary(app, id).is_some_and(|s| s.warning.is_some());
    let box_h = app.settings.commit_box_height.min(ceiling(column_h));
    t.s(7.0) + t.s(16.0) + if warning { t.s(7.0) + t.s(30.0) } else { 0.0 } + t.s(7.0) + box_h + t.s(10.0)
}

/// The commit box in `rect`, under the list (`column_h` being the list's whole height); or with `across` the list's whole
/// width, at its right, as tall as it (#43).
#[allow(clippy::too_many_arguments)]
pub fn commit_panel(app: &mut App, _vs: &mut ViewState, ui: &mut Ui, platform: &mut dyn Platform, id: ProjectId, rect: Rect, column_h: f32, across: Option<f32>) {
    let t = ui.theme;
    let Some(s) = summary(app, id) else { return };
    let Some(p) = app.project(id) else { return };
    let changes = p.listed_files().len();
    let head = p.status.short_head();
    let is_initial = p.status.is_initial;
    let raw_amend = p.amend;
    let committing = p.is_committing;
    let conflicts = p.status.conflict_count();
    let has_message = !p.commit_message.text.trim().is_empty();
    let last = p.last_commit.as_ref().map(|c| (c.hash.chars().take(7).collect::<String>(), c.amended.is_some()));

    if across.is_some() {
        ui.vline(rect.x, rect.y, rect.h, t.hairline);
    } else {
        ui.hline(rect.x, rect.y, rect.w, t.hairline);
    }
    let inner = rect.inset_by(t.s(10.0), t.s(7.0), t.s(10.0), t.s(10.0));
    let mut y = inner.y;

    // What goes in.
    let n = s.included;
    let partial = s.partial;
    let in_part = if partial == 0 { String::new() } else { lf!(" · {partial} in part", " · {partial} 个部分提交") };
    let text = if s.operation == Some(RepoOperation::Merge) {
        if s.staging {
            l("Finishing the merge: what is staged", "完成合并：提交暂存区里的内容")
        } else {
            l("Finishing the merge: what it brought, plus the ticked files", "完成合并：合并带来的改动，加上勾选的文件")
        }
    } else if s.amend {
        if n == 0 {
            lf!("Amending {head}: new message only", "修改 {head}：只改提交说明")
        } else if s.staging {
            if n == 1 {
                lf!("Amending {head}, adding 1 staged file", "修改 {head}，加入 1 个已暂存的文件")
            } else {
                lf!("Amending {head}, adding {n} staged files", "修改 {head}，加入 {n} 个已暂存的文件")
            }
        } else {
            lf!("Amending {head}, adding {n} of {changes} files", "修改 {head}，加入 {n} / {changes} 个文件") + &in_part
        }
    } else if s.staging {
        // "3 files staged": what Commit takes in the staging-area mode (#35).
        match n {
            0 if p.narrows_changes() => l("Nothing staged in this folder · tick files to stage them", "这个文件夹里没有已暂存的文件 · 勾选即可暂存"),
            0 => l("Nothing staged · tick files to stage them", "暂存区是空的 · 勾选文件即可暂存"),
            1 => l("1 file staged to commit", "已暂存 1 个文件，将提交"),
            _ => lf!("{n} files staged to commit", "已暂存 {n} 个文件，将提交"),
        }
    } else {
        lf!("{n} of {changes} files to commit", "将提交 {n} / {changes} 个文件") + &in_part
    };
    let line = Rect::new(inner.x, y, inner.w, t.s(16.0));
    let stats = components::stat_badge(ui, line.right(), line.center().y, Some(s.added), Some(s.deleted), 11.0);
    ui.label(Rect::new(line.x, line.y, (stats - t.s(8.0) - line.x).max(0.0), line.h), &text, t.font(11.0), t.text3);
    y += line.h + t.s(7.0);
    if let Some(warning) = &s.warning {
        let icon = t.s(12.0);
        let orange = Color::hex(0xF0A030);
        ui.icon(Icon::Warning, Rect::new(inner.x, y + t.s(2.0), icon, icon), orange);
        let mut style = crate::paint::TextStyle::new(t.font(11.0));
        style.max_width = Some((inner.w - icon - t.s(6.0)).max(10.0));
        style.overflow = Overflow::Wrap;
        let layout = ui.text_layout(warning, style);
        ui.clipped(Rect::new(inner.x, y, inner.w, t.s(30.0)), |ui| {
            ui.draw_layout(&layout, Rect::new(inner.x + icon + t.s(6.0), y, layout.size().w, layout.size().h), orange, Align::Left);
        });
        y += t.s(30.0) + t.s(7.0);
    }

    // The message box, with the buttons inside it under the text.
    let box_h = if across.is_some() { inner.bottom() - y } else { app.settings.commit_box_height.min(ceiling(column_h)) };
    let b = Rect::new(inner.x, y, inner.w, box_h.min(inner.bottom() - y).max(t.s(40.0)));
    let editing = ui.has_focus(ids::commit_message());
    let back = ui.interact(Id::new("commit-box"), b);
    ui.round(b, t.s(8.0), t.chip);
    if editing {
        ui.painter.stroke_round_rect(b.inset(0.75), t.s(8.0), 1.5, t.accent.alpha(0.7));
    }
    // A click on the box around the text, by the buttons, still means "write here".
    if back.pressed {
        ui.focus(ids::commit_message());
    }
    let buttons = Rect::new(b.x + t.s(6.0), b.bottom() - t.s(6.0) - t.s(24.0), b.w - t.s(12.0), t.s(24.0));
    let text_rect = Rect::new(b.x + t.s(4.0) + t.s(6.0), b.y + t.s(5.0) + t.s(2.0), b.w - t.s(20.0), buttons.y - t.s(4.0) - b.y - t.s(7.0));
    let text_rect = above_generation(ui, app, &MessageTarget::Project(id), text_rect);
    if let Some(p) = app.project_mut(id) {
        if !p.commit_message.multiline {
            p.commit_message.multiline = true;
        }
        let outcome = components::field_input(ui, platform, ids::commit_message(), &mut p.commit_message);
        let r = ui.interact(ids::commit_message(), text_rect);
        if r.pressed {
            ui.focus(ids::commit_message());
        }
        if r.hovered {
            ui.set_cursor(crate::paint::CursorIcon::Text);
        }
        p.commit_message.draw_text(ui, ids::commit_message(), text_rect, &l("Commit message", "提交说明"), t.font(12.5), editing, &r);
        match outcome {
            FieldOutcome::Submit => app.commit_as_usual(),
            FieldOutcome::Cancel => app.focus_list(),
            _ => {}
        }
    }

    let merging = s.operation == Some(RepoOperation::Merge);
    let then_push = app.settings.commit_then_push;
    let title = commit_title(merging, s.amend, then_push);
    let hint = "Ctrl+Enter";
    let font = t.font_w(12.0, Weight::Semibold);
    let hint_font = t.font_w(10.0, Weight::Medium);
    let spin = if committing { t.s(12.0) + t.s(6.0) } else { 0.0 };
    let tw = ui.text_width(&title, font).ceil();
    let hw = ui.text_width(hint, hint_font).ceil();
    // Commit, or Commit and Push, whichever was picked last (#121), and joined to it a ▾ with the other (#68).
    let chevron_w = t.s(20.0);
    let ai_w = if s.operation.is_none() { t.s(4.0) + t.s(26.0) } else { 0.0 };
    // In a narrow column or a big interface the button drops its shortcut before the AI button left of it would run
    // into Amend, and then Amend is only its box.
    let amend_shown = s.operation.is_none() && (!is_initial || raw_amend);
    let amend_label = l("Amend", "修改上次提交");
    let amend_font = t.font(11.5);
    let amend_full = t.s(4.0) + t.s(16.0) + t.s(4.0) + ui.text_width(&amend_label, amend_font).ceil();
    let left = if amend_shown { amend_full + t.s(8.0) } else { 0.0 };
    let with_hint = t.s(11.0) + spin + tw + t.s(6.0) + hw + t.s(9.0);
    let show_hint = buttons.x + left + ai_w + t.s(6.0) + with_hint + chevron_w <= buttons.right();
    let w = if show_hint { with_hint } else { t.s(11.0) + spin + tw + t.s(11.0) };
    let pill = Rect::new(buttons.right() - w - chevron_w, buttons.y, w + chevron_w, buttons.h);
    // Amend and taking back the last commit on the left, Commit on the right.
    let mut x = buttons.x;
    let cy = buttons.center().y;
    if amend_shown {
        let label = amend_label;
        let font = amend_font;
        let named = amend_full <= pill.x - ai_w - t.s(6.0) - x;
        let w = if named { amend_full } else { t.s(24.0) };
        let area = Rect::new(x, buttons.y, w, buttons.h);
        let r = ui.interact(Id::new("amend"), area);
        draw_checkbox(ui, Rect::new(x + t.s(4.0), buttons.y, t.s(16.0), buttons.h), if raw_amend { Check::On } else { Check::Off }, true, r.hovered);
        if named {
            ui.label_with(Rect::new(x + t.s(24.0), buttons.y, w - t.s(24.0) + 1.0, buttons.h), &label, font, t.text2, Align::Left, Overflow::Clip);
        }
        let tip = l(
            "Replace the last commit with this one: its changes plus the ticked files, with this message",
            "用这次提交替换上一次提交：保留它的改动，加上勾选的文件，并使用这里的提交说明",
        );
        // Without its name, the tip says what it is.
        ui.tooltip(&r, &if named { tip } else { format!("{label} · {tip}") });
        if r.clicked {
            app.set_amend(!raw_amend, id);
        }
        x += w + t.s(8.0);
    }

    let cb = Rect::new(pill.x, buttons.y, w, buttons.h);
    let chevron = Rect::new(cb.right(), buttons.y, chevron_w, buttons.h);
    // Where the buttons on the right begin (the AI button sits left of Commit): Undo must stop short of them.
    let free_right = cb.x - t.s(6.0) - if s.operation.is_none() { t.s(4.0) + t.s(26.0) } else { 0.0 };
    // In a narrow column Undo shrinks to its arrow, and gives way altogether before it would run under the buttons.
    let undo_label = last.as_ref().map(|(hash, _)| lf!("Undo {hash}", "撤销 {hash}"));
    let undo_font = t.font(11.5);
    let undo_icon = t.s(11.0);
    let undo_text_w = undo_label.as_ref().map_or(0.0, |label| ui.text_width(label, undo_font).ceil());
    let undo_full = t.s(6.0) + undo_icon + t.s(4.0) + undo_text_w + t.s(6.0);
    let undo_short = t.s(6.0) + undo_icon + t.s(6.0);
    let undo_w = if x + undo_full <= free_right { Some(undo_full) } else if x + undo_short <= free_right { Some(undo_short) } else { None };
    if let (Some((_, amended)), Some(label), Some(w)) = (&last, &undo_label, undo_w) {
        let font = undo_font;
        let icon = undo_icon;
        let area = Rect::new(x, buttons.y, w, buttons.h);
        let r = ui.interact(Id::new("undo-commit"), area);
        if r.hovered {
            ui.round(area, t.s(5.0), t.hover);
        }
        ui.icon(Icon::ArrowUndo, Rect::new(x + t.s(6.0), cy - icon / 2.0, icon, icon), t.text2);
        if w == undo_full {
            ui.label_with(Rect::new(x + t.s(6.0) + icon + t.s(4.0), buttons.y, undo_text_w + 1.0, buttons.h), label, font, t.text2, Align::Left, Overflow::Clip);
        }
        let tip = if *amended {
            l("Undo the amend; the replaced commit comes back", "撤销这次修改，被替换的提交会恢复")
        } else {
            l("Undo the commit just made; its changes come back to the list", "撤销刚才的提交，改动会回到列表里")
        };
        // Shrunk to its arrow, the tip says which commit.
        let tip = if w == undo_full { tip } else { format!("{label} · {tip}") };
        ui.tooltip(&r, &tip);
        if r.clicked {
            app.undo_last_commit();
            return;
        }
    }

    if s.operation.is_none() {
        generate_button(ui, app, MessageTarget::Project(id), buttons, cb.x - t.s(4.0));
    }
    let r = ui.interact(Id::new("commit-button"), cb);
    let more = ui.interact(Id::new("commit-more"), chevron);
    ui.round(pill, t.s(6.0), t.accent.alpha(if s.can_commit { 1.0 } else { 0.38 }));
    // Each half lightens on its own under the pointer.
    for (half, hovered) in [(cb, r.hovered), (chevron, more.hovered)] {
        if s.can_commit && hovered {
            ui.push_clip(half);
            ui.round(pill, t.s(6.0), t.on_accent.alpha(0.12));
            ui.pop_clip();
        }
    }
    ui.fill(Rect::new(chevron.x, cy - t.s(7.0), 1.0, t.s(14.0)), t.on_accent.alpha(0.35));
    let icon = t.s(11.0);
    ui.icon(Icon::ChevronDown, Rect::new(chevron.center().x - icon / 2.0, cy - icon / 2.0, icon, icon), t.on_accent);
    ui.tooltip(&more, &l("More ways to commit", "更多提交方式"));
    if more.clicked && s.can_commit {
        // The way the button is not set to, which it is from then on. A push has its dialog first unless Settings say to
        // push at once (#62).
        let mut name = commit_title(merging, s.amend, !then_push);
        if !then_push && app.settings.confirm_commit_push {
            name.push('…');
        }
        let item = MenuItem::new(name, move |app| app.commit_from_menu(!then_push));
        app.open_menu_from(pill, vec![if then_push { item } else { item.shortcut("Ctrl+Alt+K") }]);
    }
    let mut bx = cb.x + t.s(11.0);
    if committing {
        components::spinner(ui, Point::new(bx + t.s(6.0), cy), t.s(6.0), t.on_accent);
        bx += spin;
    }
    ui.label_with(Rect::new(bx, cb.y, tw + 1.0, cb.h), &title, font, t.on_accent, Align::Left, Overflow::Clip);
    bx += tw + t.s(6.0);
    if show_hint {
        ui.label_with(Rect::new(bx, cb.y, hw + 1.0, cb.h), hint, hint_font, t.on_accent.alpha(0.65), Align::Left, Overflow::Clip);
    }
    let tip = if let Some(operation) = s.operation {
        if operation != RepoOperation::Merge {
            let command = operation.command();
            lf!("A {command} is in progress · Continue it above the list", "正在进行 {command} · 请用列表上方的“继续”")
        } else if conflicts > 0 {
            l("Resolve the conflicts first", "请先解决冲突")
        } else if !has_message {
            l("Write a commit message first", "先写提交说明")
        } else {
            l("Commit the merge (Ctrl+Enter)", "提交合并 (Ctrl+Enter)")
        }
    } else if n == 0 && !s.amend {
        crate::app::staging_actions::nothing_to_commit_hint(s.staging)
    } else if !has_message {
        l("Write a commit message first", "先写提交说明")
    } else if s.amend && then_push {
        l("Replace the last commit, then push (Ctrl+Enter)", "替换上一次提交，然后推送 (Ctrl+Enter)")
    } else if s.amend {
        l("Replace the last commit (Ctrl+Enter)", "替换上一次提交 (Ctrl+Enter)")
    } else if s.staging && then_push {
        l("Commit what is staged, then push (Ctrl+Enter)", "提交暂存区里的内容，然后推送 (Ctrl+Enter)")
    } else if s.staging {
        l("Commit what is staged (Ctrl+Enter)", "提交暂存区里的内容 (Ctrl+Enter)")
    } else if then_push {
        l("Commit the ticked files, then push (Ctrl+Enter)", "提交勾选的文件，然后推送 (Ctrl+Enter)")
    } else {
        l("Commit the ticked files (Ctrl+Enter)", "提交勾选的文件 (Ctrl+Enter)")
    };
    ui.tooltip(&r, &tip);
    if r.clicked && s.can_commit {
        app.commit_as_usual();
    }

    // Beside the list, the line at its left sets its width, and it keeps the list a few hundred points.
    if let Some(row_w) = across {
        let most = (row_w - 300.0).max(LEAST_WIDTH);
        let mut w = rect.w;
        let grip = Rect::new(rect.x - 3.0, rect.y, 7.0, rect.h);
        if splitter(ui, Id::new("split-commit-width"), grip, true, &mut w, LEAST_WIDTH, most, -1.0) {
            app.settings.save();
        }
        if (w - rect.w).abs() >= 0.5 {
            app.settings.commit_box_width = w;
        }
        return;
    }
    // The line above the panel is the divider: dragging it up gives the message more room.
    let mut h = app.settings.commit_box_height;
    let grip = Rect::new(rect.x, rect.y - 3.0, rect.w, 7.0);
    if splitter(ui, Id::new("split-commit"), grip, false, &mut h, COMMIT_BOX_RANGE.0, ceiling(column_h), -1.0) {
        app.settings.save();
    }
    app.settings.commit_box_height = h;
}

/// What the button is called: it always says whether a push comes after the commit (#121).
fn commit_title(merging: bool, amend: bool, then_push: bool) -> String {
    match (merging, amend, then_push) {
        (true, _, true) => l("Commit Merge and Push", "提交合并并推送"),
        (true, _, false) => l("Commit Merge", "提交合并"),
        (_, true, true) => l("Amend and Push", "修改并推送"),
        (_, true, false) => l("Amend Commit", "修改提交"),
        (_, _, true) => l("Commit and Push", "提交并推送"),
        _ => l("Commit", "提交"),
    }
}

/// While the AI writes the message for the box `target` (#169): what it is doing and for how long, a way to stop it, and
/// under that the newest line a command printed. Drawn at the bottom of `area`; returns what is left for the message.
pub fn above_generation(ui: &mut Ui, app: &mut App, target: &MessageTarget, area: Rect) -> Rect {
    let t = ui.theme;
    let Some(running) = app.message_generation(target) else { return area };
    let (status, name) = (running.status(), app.ai_name());
    let (first, second) = (t.s(20.0), t.s(16.0));
    // A line of the message stays in view, however low the box is.
    let room = area.h - t.s(20.0);
    if room < first {
        return area;
    }
    let newest = running.newest_line().filter(|_| room >= first + second);
    let h = first + if newest.is_some() { second } else { 0.0 };
    let line = Rect::new(area.x, area.bottom() - h, area.w, first);
    let font = t.font(11.0);
    let stop = l("Stop", "停止");
    let stop_w = ui.text_width(&stop, font).ceil() + t.s(12.0);
    let button = Rect::new(line.right() + t.s(4.0) - stop_w, line.y, stop_w, line.h);
    let r = ui.interact(Id::new("ai-stop"), button);
    if r.hovered {
        ui.round(button, t.s(5.0), t.hover);
    }
    ui.label_with(button, &stop, font, t.accent, Align::Center, Overflow::Clip);
    ui.tooltip(&r, &lf!("Stop {name}", "停止 {name}"));
    ui.label(Rect::new(line.x, line.y, (button.x - t.s(4.0) - line.x).max(0.0), line.h), &status, font, t.text2);
    if let Some(text) = newest {
        ui.label(Rect::new(area.x, line.bottom(), area.w, second), &text, t.mono(10.5), t.text3);
    }
    // The seconds go on.
    ui.repaint_after(std::time::Duration::from_millis(250));
    if r.clicked {
        app.stop_generating_message(target);
    }
    Rect::new(area.x, area.y, area.w, area.h - h)
}

/// The wand beside Commit: the AI command writes the message for what would be committed (#35). While it runs, a
/// spinner, which stops it when clicked. Drawn with its right edge at `right`.
pub fn generate_button(ui: &mut Ui, app: &mut App, target: MessageTarget, buttons: Rect, right: f32) {
    let t = ui.theme;
    let w = t.s(26.0);
    let area = Rect::new(right - w, buttons.y, w, buttons.h);
    let r = ui.interact(Id::new("ai-generate"), area);
    let running = app.is_generating_message(&target);
    if r.hovered {
        ui.round(area, t.s(6.0), t.hover);
    }
    let c = area.center();
    if running && !r.hovered {
        components::spinner(ui, c, t.s(6.0), t.text2);
    } else {
        let icon = t.s(if running { 11.0 } else { 14.0 });
        let (glyph, color) = if running { (Icon::Dismiss, t.text2) } else { (Icon::TextGrammarWand, t.accent) };
        ui.icon(glyph, Rect::new(c.x - icon / 2.0, c.y - icon / 2.0, icon, icon), color);
    }
    let name = app.ai_name();
    let tip = if running {
        lf!("Stop {name}", "停止 {name}")
    } else if app.settings.ai_tool().is_none() {
        l("Generate the commit message with AI: set it up first", "用 AI 生成提交说明：先设置 AI")
    } else {
        lf!("Generate the commit message with {name}", "用 {name} 生成提交说明")
    };
    ui.tooltip(&r, &tip);
    if r.clicked {
        app.generate_commit_message();
    }
}
