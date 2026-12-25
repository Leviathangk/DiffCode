//! A question or notice in DiffCode's own style: what it is about, the files it touches, and clear buttons.
//! Enter answers yes, Esc (or a click outside) no.

use super::components::{self, ViewState};
use crate::app::dialog::DialogStyle;
use crate::app::{App, MenuItem, PlatformRequest};
use crate::core::lang::l;
use crate::core::lf;
use crate::geom::{Color, Rect};
use crate::input::{Key, Modifiers};
use crate::paint::{Overflow, TextStyle, Weight};
use crate::platform::Platform;
use crate::text_field::FieldOutcome;
use crate::ui::{layer, Align, Id, Ui};
use crate::widgets::{draw_checkbox, scroll_area, Check};

const PAD: f32 = 20.0;

fn input_id() -> Id {
    Id::new("dialog-input")
}

fn second_input_id() -> Id {
    Id::new("dialog-input-2")
}

/// The field of the dialog's input at `index`: the first, the second, then the ones after (#116).
fn field_id(index: usize) -> Id {
    match index {
        0 => input_id(),
        1 => second_input_id(),
        n => Id::new("dialog-input-more").with(n),
    }
}

/// The indexes of the inputs the dialog has, in the order they are shown.
fn field_indexes(d: &crate::app::dialog::DialogRequest) -> Vec<usize> {
    let mut out = Vec::new();
    if d.input.is_some() {
        out.push(0);
    }
    if d.second_input.is_some() {
        out.push(1);
    }
    out.extend((0..d.more_inputs.len()).map(|i| i + 2));
    out
}

/// Items past this many scroll.
const UNSCROLLED_ITEMS: usize = 10;

pub fn dialog(app: &mut App, vs: &mut ViewState, ui: &mut Ui, platform: &mut dyn Platform) {
    if app.dialog.is_none() {
        return;
    }
    let t = ui.theme;
    ui.with_layer(layer::DIALOG, |ui| {
        let bounds = ui.bounds();
        ui.fill(bounds, Color::BLACK.alpha(0.28));
        if ui.block(Id::new("dialog-back"), bounds).pressed {
            app.answer_dialog(false);
            return;
        }
        if std::mem::take(&mut app.dialog_focus) {
            let has_input = app.dialog.as_ref().is_some_and(|d| d.input.is_some());
            ui.focus(if has_input { input_id() } else { crate::app::ids::dialog() });
        }

        // Keys: the field keeps Enter and Esc for itself while it has the keyboard; Tab goes between the fields.
        let fields = app.dialog.as_ref().map(field_indexes).unwrap_or_default();
        let field_focused = fields.iter().any(|&i| ui.has_focus(field_id(i)));
        let mut answer = None;
        let mut tab_to = None;
        let mut copy = None;
        if let Some((key, mods)) = ui.key() {
            let d = app.dialog.as_ref().expect("dialog");
            match key {
                // The program's words, all of them, as the right-click's Copy does (#45).
                Key::Char('c') if mods == Modifiers::CTRL && !field_focused && d.output.is_some() => {
                    ui.consume();
                    copy = d.output.clone();
                }
                Key::Enter if mods.none() && !field_focused => answer = Some(true),
                Key::Escape if mods.none() && !field_focused => answer = Some(false),
                Key::Tab if !mods.ctrl && !mods.alt && fields.len() > 1 => {
                    ui.consume();
                    let at = fields.iter().position(|&i| ui.has_focus(field_id(i))).unwrap_or(fields.len() - 1);
                    let next = if mods.shift { (at + fields.len() - 1) % fields.len() } else { (at + 1) % fields.len() };
                    tab_to = Some(field_id(fields[next]));
                }
                Key::Down | Key::Up if mods.none() && !d.choices.is_empty() => {
                    let step = if key == Key::Down { 1 } else { -1 };
                    let pick = d.choice as isize + step;
                    ui.consume();
                    app.pick_dialog_choice(pick);
                }
                _ => {}
            }
            if answer.is_some() {
                ui.consume();
            }
        }
        if let Some(text) = copy {
            app.copy_text(text);
        }
        if let Some(confirmed) = answer {
            app.answer_dialog(confirmed);
            return;
        }
        if let Some(id) = tab_to {
            ui.focus(id);
        }

        let width = app.dialog.as_ref().and_then(|d| d.width).unwrap_or(440.0);
        let w = t.s(width).min(bounds.w - 48.0);
        let inner_w = w - t.s(PAD) * 2.0;
        let d = app.dialog.as_ref().expect("dialog");
        let tint = match d.style {
            DialogStyle::Destructive => t.removed,
            DialogStyle::Caution => t.warning,
            DialogStyle::Info => t.accent,
        };

        // Measure first: the panel is centred in the window.
        let glyph = t.s(38.0);
        let text_w = inner_w - glyph - t.s(14.0);
        let wrap = |font, width: f32| {
            let mut s = TextStyle::new(font);
            s.max_width = Some(width.max(1.0));
            s.overflow = Overflow::Wrap;
            s
        };
        let title = ui.text_layout(&d.title, wrap(t.font_w(15.0, Weight::Semibold), text_w));
        let message = (!d.message.is_empty()).then(|| ui.text_layout(&d.message, wrap(t.font(12.5), text_w)));
        let text_h = title.size().h + message.as_ref().map_or(0.0, |m| t.s(6.0) + m.size().h);
        let header_h = text_h.max(glyph);

        let target_h = if d.target.is_some() { t.s(14.0 + 26.0) } else { 0.0 };
        let item_h = t.s(30.0);
        // A long list (the remotes of many repositories) scrolls rather than pushing the buttons away.
        let scrolls = d.items.len() > UNSCROLLED_ITEMS;
        let shown_rows = if scrolls { UNSCROLLED_ITEMS as f32 + 0.5 } else { d.items.len() as f32 };
        let items_h = if d.items.is_empty() { 0.0 } else { t.s(16.0) + shown_rows * item_h + if d.hidden_count > 0 { t.s(28.0) } else { 0.0 } };

        let choice_text_w = inner_w - t.s(12.0) * 2.0 - t.s(14.0) - t.s(10.0);
        let choices: Vec<_> = d
            .choices
            .iter()
            .map(|c| {
                let title = ui.text_layout(&c.title, wrap(t.font_w(12.5, Weight::Semibold), choice_text_w));
                let detail = (!c.detail.is_empty()).then(|| ui.text_layout(&c.detail, wrap(t.font(11.5), choice_text_w)));
                let h = t.s(8.0) * 2.0 + title.size().h + detail.as_ref().map_or(0.0, |x| t.s(2.0) + x.size().h);
                (title, detail, h)
            })
            .collect();
        let choices_h = if choices.is_empty() { 0.0 } else { t.s(14.0) + choices.iter().map(|c| c.2).sum::<f32>() };

        let field_h = t.s(30.0);
        let problem_h = t.s(15.0);
        let label_h = t.s(18.0);
        // A field of several lines (#123) is as tall as they are.
        let input_field_h = |lines: usize| if lines > 1 { t.s(12.0 + 17.0 * lines as f32) } else { field_h };
        let block_h = |i: &crate::app::dialog::DialogInput| if i.label.is_some() { label_h } else { 0.0 } + input_field_h(i.lines) + t.s(5.0) + problem_h;
        let input_h = d.input.as_ref().map_or(0.0, |i| t.s(14.0) + block_h(i))
            + d.second_input.as_ref().map_or(0.0, |i| t.s(4.0) + block_h(i))
            + d.more_inputs.iter().map(|i| t.s(4.0) + block_h(i)).sum::<f32>();
        let option_h = if d.option.is_some() { (if d.input.is_none() { t.s(14.0) } else { t.s(2.0) }) + t.s(20.0) } else { 0.0 };

        let output = d.output.as_ref().filter(|o| !o.is_empty()).map(|o| {
            let mut style = wrap(t.code_font().size(11.5 * t.scale), inner_w - t.s(10.0) * 2.0);
            style.tab_width = 4;
            ui.text_layout(o, style)
        });
        let output_content = output.as_ref().map_or(0.0, |o| o.size().h + t.s(10.0) * 2.0);
        let output_h = if output.is_some() { t.s(14.0) + output_content.min(t.s(180.0)) } else { 0.0 };

        let button_h = t.s(30.0);
        let buttons_h = t.s(20.0) + button_h + t.s(18.0);
        let total = t.s(PAD) + header_h + target_h + items_h + choices_h + input_h + option_h + output_h + buttons_h;
        let h = total.min(bounds.h - 48.0);
        let rect = Rect::new((bounds.w - w) / 2.0, ((bounds.h - h) / 2.0).max(24.0), w, h).snapped(ui.painter.scale());
        components::popup_panel(ui, rect, t.s(14.0));
        let panel = ui.block(crate::app::ids::dialog(), rect);
        if panel.pressed && !fields.iter().any(|&i| ui.has_focus(field_id(i))) {
            ui.focus(crate::app::ids::dialog());
        }

        let x = rect.x + t.s(PAD);
        let mut y = rect.y + t.s(PAD);

        // The icon, the title and the message. A title alone sits level with the icon.
        let g = Rect::new(x, y + if message.is_none() { (header_h - glyph) / 2.0 } else { 0.0 }, glyph, glyph);
        ui.round(g, glyph / 2.0, tint.alpha(0.15));
        let gi = t.s(18.0);
        ui.icon(d.icon, Rect::new(g.center().x - gi / 2.0, g.center().y - gi / 2.0, gi, gi), tint);
        let tx = g.right() + t.s(14.0);
        let ty = if message.is_none() { y + (header_h - title.size().h) / 2.0 } else { y };
        ui.draw_layout(&title, Rect::new(tx, ty, text_w, title.size().h), t.text, Align::Left);
        if let Some(m) = &message {
            let my = ty + title.size().h + t.s(6.0);
            ui.draw_layout(m, Rect::new(tx, my, text_w, m.size().h), t.text2, Align::Left);
        }
        y += header_h;

        // Where a push goes or a pull comes from, and the button that changes it (#143).
        let mut change_target = false;
        if let Some(target) = &d.target {
            y += t.s(14.0);
            let (label_font, title_font) = (t.font(12.5), t.font_w(12.5, Weight::Medium));
            let lw = ui.text_width(&target.label, label_font).ceil();
            ui.label_with(Rect::new(x, y, lw + 1.0, t.s(26.0)), &target.label, label_font, t.text2, Align::Left, Overflow::Clip);
            let bx = x + lw + t.s(8.0);
            let (icon, chevron, pad, gap) = (t.s(13.0), t.s(10.0), t.s(10.0), t.s(7.0));
            let around = pad * 2.0 + icon + chevron + gap * 2.0;
            let tw = ui.text_width(&target.title, title_font).ceil().min((x + inner_w - bx - around).max(0.0));
            let b = Rect::new(bx, y, tw + around, t.s(26.0));
            let hit = ui.interact(Id::new("dialog-target"), b);
            ui.round(b, t.s(7.0), if hit.hovered { t.selection } else { t.chip });
            let cy = b.center().y;
            ui.icon(crate::icons::Icon::Cloud, Rect::new(b.x + pad, cy - icon / 2.0, icon, icon), t.text2);
            ui.label_with(Rect::new(b.x + pad + icon + gap, b.y, tw + 1.0, b.h), &target.title, title_font, t.text, Align::Left, Overflow::EllipsisMiddle);
            ui.icon(crate::icons::Icon::ChevronDown, Rect::new(b.right() - pad - chevron, cy - chevron / 2.0, chevron, chevron), t.text3);
            ui.tooltip(&hit, &l("Pick another branch", "选择其他分支"));
            change_target = hit.clicked;
            y += t.s(26.0);
        }

        // The files it touches, or the lines with buttons of their own (the remotes).
        let mut item_action = None;
        if !d.items.is_empty() {
            y += t.s(16.0);
            let list = Rect::new(x, y, inner_w, shown_rows * item_h);
            ui.round(list, t.s(9.0), t.chip);
            let offset = if scrolls {
                let scroll = vs.scroll(Id::new("dialog-items"));
                scroll_area(ui, Id::new("dialog-items"), list, d.items.len() as f32 * item_h, scroll);
                scroll.offset
            } else {
                0.0
            };
            ui.clipped(list, |ui| {
                for (i, item) in d.items.iter().enumerate() {
                    let row = Rect::new(x, list.y + i as f32 * item_h - offset, inner_w, item_h);
                    if row.bottom() < list.y || row.y > list.bottom() {
                        continue;
                    }
                    if item.is_header {
                        ui.fill(row, t.text.alpha(0.04));
                    }
                    if i > 0 {
                        let indent = if item.is_header { 0.0 } else { t.s(36.0) };
                        ui.hline(row.x + indent, row.y, row.w - indent, t.hairline);
                    }
                    let r = row.inset_xy(t.s(12.0), 0.0);
                    let mut right = r.right();
                    // Its buttons, right to left.
                    let bw = t.s(24.0);
                    for (k, action) in item.actions.iter().enumerate().rev() {
                        let b = Rect::new(right + t.s(6.0) - bw, row.y + (item_h - t.s(22.0)) / 2.0, bw, t.s(22.0));
                        let hit = ui.interact(Id::new("dialog-item-action").with(i).with(k), b);
                        let lit = hit.hovered && action.enabled;
                        if lit {
                            ui.round(b, t.s(5.0), t.text.alpha(0.1));
                        }
                        let color = match lit {
                            _ if !action.enabled => t.text3.alpha(0.5),
                            true if action.destructive => t.removed,
                            true => t.text,
                            false => t.text2,
                        };
                        let s = t.s(13.0);
                        ui.icon(action.icon, Rect::new(b.center().x - s / 2.0, b.center().y - s / 2.0, s, s), color);
                        ui.tooltip(&hit, &action.help);
                        if hit.clicked && action.enabled {
                            item_action = Some((i, k));
                        }
                        right -= bw + t.s(2.0);
                    }
                    let slot = Rect::new(r.x, r.y, if item.is_header { 0.0 } else { t.s(17.0) }, r.h);
                    if !item.is_header {
                        match (item.icon, item.kind) {
                            (Some(icon), _) => {
                                let s = t.s(12.0);
                                ui.icon(icon, Rect::new(slot.center().x - s / 2.0, slot.center().y - s / 2.0, s, s), t.text2);
                            }
                            (None, kind) if kind.is_some() || item.is_file => components::file_icon(ui, slot, &item.title, 12.0),
                            (None, _) => {
                                let s = t.s(12.0);
                                ui.icon(crate::icons::Icon::Document, Rect::new(slot.center().x - s / 2.0, slot.center().y - s / 2.0, s, s), t.text2);
                            }
                        }
                    }
                    if let Some(kind) = item.kind {
                        let lw = t.s(12.0);
                        ui.label_with(Rect::new(right - lw, r.y, lw, r.h), kind.letter(), t.font_w(10.5, Weight::Bold), t.status(Some(kind)), Align::Center, Overflow::Clip);
                        right -= lw + t.s(4.0);
                    }
                    // Its lines added and taken away (#96), right to left.
                    if let Some((added, removed)) = item.lines {
                        let font = t.font_w(11.0, Weight::Medium);
                        for (n, sign, color) in [(removed, "\u{2212}", t.removed), (added, "+", t.added)] {
                            if n == 0 {
                                continue;
                            }
                            let text = format!("{sign}{n}");
                            let w = ui.text_width(&text, font).ceil();
                            ui.label_with(Rect::new(right - w, r.y, w + 1.0, r.h), &text, font, color, Align::Left, Overflow::Clip);
                            right -= w + t.s(4.0);
                        }
                    }
                    let nx = if item.is_header { r.x } else { slot.right() + t.s(8.0) };
                    let font = t.font_w(12.5, if item.is_header { Weight::Semibold } else { Weight::Medium });
                    let nw = ui.text_width(&item.title, font).ceil().min((right - nx).max(0.0));
                    let color = item.kind.map_or(t.text, |k| t.status(Some(k)));
                    ui.label_with(Rect::new(nx, r.y, nw + 1.0, r.h), &item.title, font, color, Align::Left, Overflow::Ellipsis);
                    let dx = nx + nw + t.s(8.0);
                    if !item.detail.is_empty() && right - dx > t.s(16.0) {
                        ui.label_with(Rect::new(dx, r.y, right - dx - t.s(4.0), r.h), &item.detail, t.font(11.5), t.text3, Align::Left, Overflow::EllipsisMiddle);
                    }
                    // The line's own tip, over the part its buttons leave.
                    let hit = ui.interact(Id::new("dialog-item").with(i), Rect::new(row.x, row.y, right - row.x, row.h));
                    let tip = if (item.kind.is_some() || item.is_file) && !item.detail.is_empty() { format!("{}/{}", item.detail, item.title) } else if item.detail.is_empty() { item.title.clone() } else { item.detail.clone() };
                    ui.tooltip(&hit, &tip);
                }
            });
            if d.hidden_count > 0 {
                let row = Rect::new(x, list.bottom(), inner_w, t.s(28.0));
                ui.hline(row.x, row.y, row.w, t.hairline);
                let count = d.hidden_count;
                ui.label(row.inset_xy(t.s(12.0), 0.0), &lf!("…and {count} more", "…以及另外 {count} 个"), t.font(11.5), t.text3);
            }
            y += items_h - t.s(16.0);
        }

        // The ways to do it.
        let mut pick = None;
        if !choices.is_empty() {
            y += t.s(14.0);
            let list = Rect::new(x, y, inner_w, choices_h - t.s(14.0));
            ui.round(list, t.s(9.0), t.chip);
            for (i, (title, detail, ch)) in choices.iter().enumerate() {
                let row = Rect::new(x, y, inner_w, *ch);
                if i > 0 {
                    ui.hline(row.x + t.s(36.0), row.y, row.w - t.s(36.0), t.hairline);
                }
                let hit = ui.interact(Id::new("dialog-choice").with(i), row);
                if hit.hovered {
                    ui.round(row.inset_xy(t.s(3.0), t.s(3.0)), t.s(7.0), t.hover.alpha(0.6));
                }
                let picked = i == d.choice;
                let rs = t.s(14.0);
                let radio = Rect::new(row.x + t.s(12.0), row.y + t.s(8.0) + t.s(1.5), rs, rs);
                if picked {
                    ui.round(radio, rs / 2.0, t.accent);
                    let dot = t.s(5.0);
                    ui.round(Rect::new(radio.center().x - dot / 2.0, radio.center().y - dot / 2.0, dot, dot), dot / 2.0, t.on_accent);
                } else {
                    ui.painter.stroke_round_rect(radio.inset_xy(0.6, 0.6), rs / 2.0, t.s(1.2), t.text3);
                }
                let cx = radio.right() + t.s(10.0);
                let cy = row.y + t.s(8.0);
                ui.draw_layout(title, Rect::new(cx, cy, choice_text_w, title.size().h), t.text, Align::Left);
                if let Some(dl) = detail {
                    ui.draw_layout(dl, Rect::new(cx, cy + title.size().h + t.s(2.0), choice_text_w, dl.size().h), t.text2, Align::Left);
                }
                if hit.clicked {
                    pick = Some(i);
                }
                y += ch;
            }
        }

        // A line to type, or two. The second made from the first, until typed in (#104).
        if let Some(d) = app.dialog.as_mut() {
            let first = d.input.as_ref().map(|i| i.field.text.trim().to_string()).unwrap_or_default();
            if let Some(second) = d.second_input.as_mut() {
                if let Some(follows) = &second.follows {
                    if second.field.text != second.followed {
                        second.follows = None;
                    } else {
                        let want = follows(&first);
                        if want != second.field.text {
                            second.field.set_text(&want);
                            second.followed = want;
                        }
                    }
                }
            }
        }
        let mut submit = false;
        let mut cancel = false;
        let mut blocked = false;
        let mut submitted_from = None;
        let mut pick_parent = None;
        let mut pick_file = None;
        for &which in &fields {
            let (id, top) = (field_id(which), if which == 0 { t.s(14.0) } else { t.s(4.0) });
            let Some(input) = app.dialog.as_mut().and_then(|d| d.input_at(which)) else { continue };
            y += top;
            if let Some(label) = &input.label {
                ui.label_with(Rect::new(x, y, inner_w, label_h - t.s(4.0)), label, t.font_w(11.5, Weight::Medium), t.text2, Align::Left, Overflow::Ellipsis);
                y += label_h;
            }
            let mut field = Rect::new(x, y, inner_w, input_field_h(input.lines));
            if let Some(title) = input.pick_parent.as_ref().or(input.pick_file.as_ref()) {
                let label = l("Choose…", "选择…");
                let bw = crate::widgets::button_width(ui, &label);
                field.w -= bw + t.s(8.0);
                let b = Rect::new(field.right() + t.s(8.0), y, bw, field_h);
                if crate::widgets::button(ui, id.with("choose"), b, &label, crate::widgets::ButtonKind::Secondary, true).clicked {
                    *(if input.pick_file.is_some() { &mut pick_file } else { &mut pick_parent }) = Some((which, title.clone()));
                }
            }
            match components::field_input(ui, platform, id, &mut input.field) {
                FieldOutcome::Submit => submitted_from = Some(which),
                FieldOutcome::Cancel => cancel = true,
                _ => {}
            }
            let text = input.field.text.trim().to_string();
            let problem = if text.is_empty() { None } else { (input.problem)(&text) };
            blocked |= (input.problem)(&text).is_some();
            let focused = ui.has_focus(id);
            ui.round(field, t.s(7.0), t.chip);
            let border = if problem.is_some() {
                Some(t.removed.alpha(0.8))
            } else if focused {
                Some(t.accent.alpha(0.7))
            } else {
                None
            };
            if let Some(c) = border {
                ui.painter.stroke_round_rect(field.inset_xy(0.75, 0.75), t.s(7.0), t.s(1.5), c);
            }
            let inner = field.inset_xy(t.s(10.0), if input.lines > 1 { t.s(6.0) } else { 0.0 });
            let r = ui.interact(id, inner);
            if r.hovered {
                ui.set_cursor(crate::paint::CursorIcon::Text);
            }
            let placeholder = input.placeholder.clone();
            input.field.draw_text(ui, id, inner, &placeholder, t.font(13.0), focused, &r);
            y += field.h + t.s(5.0);
            if let Some(p) = problem {
                ui.label(Rect::new(x, y, inner_w, problem_h), &p, t.font(11.0), t.removed);
            }
            y += problem_h;
        }
        if let Some((which, title)) = pick_file {
            app.pick_dialog_file(which, title);
        }
        // Choose…: the folder the path's last part goes in; the path is that folder and the same last part.
        if let Some((which, title)) = pick_parent {
            app.requests.push(PlatformRequest::PickFolder {
                title,
                then: Box::new(move |app, folder| {
                    let input = app.dialog.as_mut().and_then(|d| d.input_at(which));
                    if let Some(input) = input {
                        let current = input.field.text.trim().to_string();
                        let leaf = std::path::Path::new(&current).file_name().map(|n| n.to_os_string());
                        let path = leaf.map_or(folder.clone(), |leaf| folder.join(leaf));
                        input.field.set_text(&path.to_string_lossy());
                        input.follows = None;
                    }
                }),
            });
        }
        // Enter in the first of two fields: on to the second while that cannot be used yet, otherwise the answer.
        if let Some(which) = submitted_from {
            let second_unusable =
                app.dialog.as_ref().and_then(|d| d.second_input.as_ref()).is_some_and(|i| (i.problem)(i.field.text.trim()).is_some());
            if which == 0 && second_unusable {
                ui.focus(second_input_id());
            } else {
                submit = true;
            }
        }
        let d = app.dialog.as_ref().expect("dialog");

        // A box to tick.
        let mut toggle = false;
        if let Some(option) = &d.option {
            y += if d.input.is_none() { t.s(14.0) } else { t.s(2.0) };
            let font = t.font(12.5);
            let tw = ui.text_width(&option.title, font).ceil();
            let row = Rect::new(x, y, t.s(20.0) + tw, t.s(20.0));
            let hit = ui.interact(Id::new("dialog-option"), row);
            draw_checkbox(ui, Rect::new(x, y, t.s(16.0), t.s(20.0)), if option.is_on { Check::On } else { Check::Off }, true, hit.hovered);
            ui.label_with(Rect::new(x + t.s(22.0), y, tw + 1.0, row.h), &option.title, font, t.text, Align::Left, Overflow::Clip);
            if hit.clicked {
                toggle = true;
            }
            y += t.s(20.0);
        }

        // A program's own words.
        let mut copy_menu = None;
        if let Some(layout) = &output {
            y += t.s(14.0);
            let area = Rect::new(x, y, inner_w, output_h - t.s(14.0));
            ui.round(area, t.s(9.0), t.chip);
            let scroll = vs.scroll(Id::new("dialog-output"));
            scroll_area(ui, Id::new("dialog-output"), area, output_content, scroll);
            let offset = scroll.offset;
            ui.clipped(area, |ui| {
                let r = Rect::new(area.x + t.s(10.0), area.y + t.s(10.0) - offset, inner_w - t.s(20.0), layout.size().h);
                ui.draw_layout(layout, r, t.text2, Align::Left);
            });
            let hit = ui.interact(Id::new("dialog-output-hit"), area);
            if hit.secondary {
                copy_menu = Some(ui.mouse());
            }
        }

        // The buttons, right to left: confirm, alternate, cancel.
        let by = rect.bottom() - t.s(18.0) - button_h;
        let mut right = rect.right() - t.s(PAD);
        let destructive = d.is_destructive();
        let confirm_keys = if d.input.as_ref().is_some_and(|i| i.lines > 1) { "Ctrl+↵" } else { "↵" };
        let (confirm_rect, confirm_w) = dialog_button_rect(ui, right, by, &d.confirm_title, confirm_keys);
        right -= confirm_w + t.s(10.0);
        let alternate = d.alternate_title.clone().map(|a| {
            let (r, w) = dialog_button_rect(ui, right, by, &a, "");
            right -= w + t.s(10.0);
            (r, a)
        });
        let cancel_button = d.cancel_title.clone().map(|c| {
            let (r, _) = dialog_button_rect(ui, right, by, &c, "Esc");
            (r, c)
        });
        let confirm_title = d.confirm_title.clone();
        let kind = if destructive { ButtonStyle::Destructive } else { ButtonStyle::Primary };
        if dialog_button(ui, Id::new("dialog-confirm"), confirm_rect, &confirm_title, confirm_keys, kind, !blocked) {
            submit = true;
        }
        let mut alt = false;
        if let Some((r, title)) = alternate {
            alt = dialog_button(ui, Id::new("dialog-alternate"), r, &title, "", ButtonStyle::Plain, true);
        }
        if let Some((r, title)) = cancel_button {
            if dialog_button(ui, Id::new("dialog-cancel"), r, &title, "Esc", ButtonStyle::Plain, true) {
                cancel = true;
            }
        }

        if let Some(i) = pick {
            app.pick_dialog_choice(i as isize);
        }
        if toggle {
            app.toggle_dialog_option();
        }
        if let Some(at) = copy_menu {
            let text = app.dialog.as_ref().and_then(|d| d.output.clone()).unwrap_or_default();
            app.open_menu(at, vec![MenuItem::new(l("Copy", "复制"), move |app| app.copy_text(text))]);
        }
        if let Some((item, action)) = item_action {
            app.answer_dialog_item_action(item, action);
        } else if change_target {
            app.change_dialog_target();
        } else if alt {
            app.answer_dialog_alternate();
        } else if submit {
            app.answer_dialog(true);
        } else if cancel {
            app.answer_dialog(false);
        }
    });
}

#[derive(Clone, Copy, PartialEq)]
enum ButtonStyle {
    Plain,
    Primary,
    Destructive,
}

fn dialog_button_rect(ui: &mut Ui, right: f32, y: f32, title: &str, keys: &str) -> (Rect, f32) {
    let t = ui.theme;
    let tw = ui.text_width(title, t.font_w(12.5, Weight::Semibold)).ceil();
    let kw = if keys.is_empty() { 0.0 } else { ui.text_width(keys, t.font_w(10.5, Weight::Medium)).ceil() + t.s(7.0) };
    let w = (tw + kw + t.s(14.0) * 2.0).max(t.s(84.0));
    (Rect::new(right - w, y, w, t.s(30.0)), w)
}

/// One of the dialog's buttons: its title and the key that presses it. Returns whether it was clicked.
fn dialog_button(ui: &mut Ui, id: Id, rect: Rect, title: &str, keys: &str, style: ButtonStyle, enabled: bool) -> bool {
    let t = ui.theme;
    let hit = ui.interact(id, rect);
    let hovering = hit.hovered && enabled;
    let fill = match style {
        ButtonStyle::Plain => {
            if hovering {
                t.text.alpha(0.14)
            } else {
                t.chip
            }
        }
        ButtonStyle::Primary => t.accent.alpha(if hovering { 0.85 } else { 1.0 }),
        ButtonStyle::Destructive => Color::hex(0xD9453C).alpha(if hovering { 0.85 } else { 1.0 }),
    };
    let alpha = if enabled { 1.0 } else { 0.45 };
    ui.round(rect, t.s(8.0), fill.alpha(alpha));
    let color = match style {
        ButtonStyle::Plain => t.text,
        ButtonStyle::Primary => t.on_accent,
        ButtonStyle::Destructive => Color::WHITE,
    };
    let tf = t.font_w(12.5, Weight::Semibold);
    let kf = t.font_w(10.5, Weight::Medium);
    let tw = ui.text_width(title, tf).ceil();
    let kw = if keys.is_empty() { 0.0 } else { ui.text_width(keys, kf).ceil() + t.s(7.0) };
    let x = rect.x + (rect.w - tw - kw) / 2.0;
    ui.label_with(Rect::new(x, rect.y, tw + 1.0, rect.h), title, tf, color.alpha(alpha), Align::Left, Overflow::Clip);
    if !keys.is_empty() {
        ui.label_with(Rect::new(x + tw + t.s(7.0), rect.y, kw, rect.h), keys, kf, color.alpha(0.6 * alpha), Align::Left, Overflow::Clip);
    }
    enabled && hit.clicked
}
