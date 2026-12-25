//! A question or a notice shown inside the window, in DiffCode's own style, instead of a system message box.

use super::{App, AppCallback, PlatformRequest, Popup};
use crate::core::git::{ChangeKind, FileChange};
use crate::core::lang::l;
use crate::core::{compared_files, ssh};
use crate::icons::Icon;
use crate::text_field::TextField;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogStyle {
    /// Throws work away (roll back, delete): the confirm button is red.
    Destructive,
    /// Stops something running, or reports a failure.
    Caution,
    Info,
}

/// A line in the dialog's list: a file, a running program, or a remote with buttons of its own.
#[derive(Clone, Debug, Default)]
pub struct DialogItem {
    pub title: String,
    pub detail: String,
    pub kind: Option<ChangeKind>,
    pub icon: Option<Icon>,
    /// Heads the lines under it (a repository over its remotes): bold, without an icon.
    pub is_header: bool,
    /// Buttons at the line's end. One closes the dialog and goes to `on_item_action`.
    pub actions: Vec<DialogItemAction>,
    /// A file's lines added and taken away, before its letter (#96).
    pub lines: Option<(usize, usize)>,
    /// A file with no change (#124): its icon goes by its name, as a changed one's does.
    pub is_file: bool,
}

#[derive(Clone, Debug)]
pub struct DialogItemAction {
    pub icon: Icon,
    pub help: String,
    pub destructive: bool,
    /// A button that has nothing to do is dimmed (Move Up on the first line).
    pub enabled: bool,
}

pub struct DialogInput {
    pub placeholder: String,
    pub field: TextField,
    /// Shown over the field, when there is more than one.
    pub label: Option<String>,
    /// Lines the field shows. With more than one, Enter starts a new line and Ctrl+Enter answers.
    pub lines: usize,
    /// Why the text cannot be used yet, shown under the field; None when it can.
    pub problem: Box<dyn Fn(&str) -> Option<String>>,
    /// The second line made from the first, as long as it was not typed in itself (a worktree's folder from its
    /// branch, #104).
    pub follows: Option<Box<dyn Fn(&str) -> String>>,
    /// What `follows` last put in the field: anything else there was typed or picked.
    pub followed: String,
    /// A Choose… button by the field, which picks the folder the path's last part goes in; the picker's title.
    pub pick_parent: Option<String>,
    /// A Choose… button by the field, which picks a file; the picker's title. Two picked at once go in both fields.
    pub pick_file: Option<String>,
}

impl DialogInput {
    fn new(placeholder: String, field: TextField, label: Option<String>, problem: Box<dyn Fn(&str) -> Option<String>>) -> Self {
        DialogInput { placeholder, field, label, lines: 1, problem, follows: None, followed: String::new(), pick_parent: None, pick_file: None }
    }
}

#[derive(Clone, Debug, Default)]
pub struct DialogChoice {
    pub title: String,
    pub detail: String,
    /// Throws work away: the confirm button turns red while it is picked.
    pub destructive: bool,
}

#[derive(Clone, Debug)]
pub struct DialogOption {
    pub title: String,
    pub is_on: bool,
}

#[derive(Clone, Debug, Default)]
pub struct DialogAnswer {
    pub text: String,
    pub choice: usize,
    pub option: bool,
    /// What was typed on the second line, for a dialog that asks for two.
    pub second_text: String,
    /// What was typed on the lines after the second (#116).
    pub more_texts: Vec<String>,
}

pub type AnswerCallback = Box<dyn FnOnce(&mut App, DialogAnswer)>;
/// Which item's button was clicked, and which of its buttons.
pub type ItemActionCallback = Box<dyn FnOnce(&mut App, usize, usize)>;

/// Where a push goes or a pull comes from (#143), as "To [origin/main]": its button closes the dialog and goes to
/// `on_change`, which asks again about another.
pub struct DialogTarget {
    pub label: String,
    pub title: String,
    pub on_change: AppCallback,
}

pub struct DialogRequest {
    pub style: DialogStyle,
    pub icon: Icon,
    pub title: String,
    pub message: String,
    pub items: Vec<DialogItem>,
    /// Items left out of the list: "…and 12 more".
    pub hidden_count: usize,
    /// A program's own words (git's error, a hook's output), shown as they are, in monospace.
    pub output: Option<String>,
    pub confirm_title: String,
    /// None for a notice with a single button.
    pub cancel_title: Option<String>,
    pub on_confirm: Option<AppCallback>,
    pub on_cancel: Option<AppCallback>,
    /// A third answer, between Cancel and the confirm button ("Rebase" beside "Merge").
    pub alternate_title: Option<String>,
    pub on_alternate: Option<AppCallback>,
    /// A line to type (a branch name). The confirm button hands it to `on_answer`.
    pub input: Option<DialogInput>,
    /// Ways to do it, one of which is picked (the modes of a reset); Up and Down move the pick.
    pub choices: Vec<DialogChoice>,
    pub choice: usize,
    /// A box to tick ("Include untracked files").
    pub option: Option<DialogOption>,
    /// Called on confirm with everything that was answered, in place of `on_confirm`.
    pub on_answer: Option<AnswerCallback>,
    /// A second line under the first (a remote's address under its name), answered in `DialogAnswer::second_text`.
    pub second_input: Option<DialogInput>,
    /// Lines after the second (Git Flow's prefixes, #116), answered in `DialogAnswer::more_texts`.
    pub more_inputs: Vec<DialogInput>,
    pub target: Option<DialogTarget>,
    pub on_item_action: Option<ItemActionCallback>,
    /// Wider than usual (points), for long lines (addresses).
    pub width: Option<f32>,
    /// Names a dialog that is shown again when what it lists changes (the remotes).
    pub tag: Option<&'static str>,
}

impl DialogRequest {
    pub fn new(style: DialogStyle, icon: Icon, title: impl Into<String>, confirm_title: impl Into<String>) -> Self {
        DialogRequest {
            style,
            icon,
            title: title.into(),
            message: String::new(),
            items: Vec::new(),
            hidden_count: 0,
            output: None,
            confirm_title: confirm_title.into(),
            cancel_title: Some(l("Cancel", "取消")),
            on_confirm: None,
            on_cancel: None,
            alternate_title: None,
            on_alternate: None,
            input: None,
            choices: Vec::new(),
            choice: 0,
            option: None,
            on_answer: None,
            second_input: None,
            more_inputs: Vec::new(),
            target: None,
            on_item_action: None,
            width: None,
            tag: None,
        }
    }

    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    pub fn confirm(mut self, f: impl FnOnce(&mut App) + 'static) -> Self {
        self.on_confirm = Some(Box::new(f));
        self
    }

    pub fn cancel(mut self, f: impl FnOnce(&mut App) + 'static) -> Self {
        self.on_cancel = Some(Box::new(f));
        self
    }

    pub fn answer(mut self, f: impl FnOnce(&mut App, DialogAnswer) + 'static) -> Self {
        self.on_answer = Some(Box::new(f));
        self
    }

    pub fn notice(mut self) -> Self {
        self.cancel_title = None;
        self
    }

    pub fn with_files(mut self, changes: &[FileChange], limit: usize) -> Self {
        let (items, hidden) = files(changes, limit);
        self.items = items;
        self.hidden_count = hidden;
        self
    }

    pub fn with_input(mut self, placeholder: impl Into<String>, text: &str, problem: impl Fn(&str) -> Option<String> + 'static) -> Self {
        let mut field = TextField::with_text(text);
        field.select_all();
        self.input = Some(DialogInput::new(placeholder.into(), field, None, Box::new(problem)));
        self
    }

    /// A field of several lines to type, with the caret after `text`.
    pub fn with_lines(mut self, placeholder: impl Into<String>, text: &str, lines: usize) -> Self {
        let mut field = TextField::multiline();
        field.set_text(text);
        let mut input = DialogInput::new(placeholder.into(), field, None, Box::new(|_| None));
        input.lines = lines;
        self.input = Some(input);
        self
    }

    /// Two labelled lines to type (a remote's name and URL), each given as (label, placeholder, text).
    pub fn with_two_inputs(
        mut self,
        first: (&str, &str, &str),
        second: (&str, &str, &str),
        first_problem: impl Fn(&str) -> Option<String> + 'static,
        second_problem: impl Fn(&str) -> Option<String> + 'static,
    ) -> Self {
        let make = |(label, placeholder, text): (&str, &str, &str), problem: Box<dyn Fn(&str) -> Option<String>>| {
            let mut field = TextField::with_text(text);
            field.select_all();
            DialogInput::new(placeholder.to_string(), field, Some(label.to_string()), problem)
        };
        self.input = Some(make(first, Box::new(first_problem)));
        self.second_input = Some(make(second, Box::new(second_problem)));
        self
    }

    /// One more labelled line after the others, given as (label, placeholder, text).
    pub fn with_more_input(mut self, (label, placeholder, text): (&str, &str, &str), problem: impl Fn(&str) -> Option<String> + 'static) -> Self {
        let mut field = TextField::with_text(text);
        field.select_all();
        self.more_inputs.push(DialogInput::new(placeholder.to_string(), field, Some(label.to_string()), Box::new(problem)));
        self
    }

    /// The last of the labelled lines holds a secret: shown as dots, and never copied.
    pub fn last_is_secret(mut self) -> Self {
        if let Some(input) = self.more_inputs.last_mut() {
            input.field.masked = true;
        }
        self
    }

    /// The input at `index` in the order they are shown: the first, the second, then the others.
    pub fn input_at(&mut self, index: usize) -> Option<&mut DialogInput> {
        match index {
            0 => self.input.as_mut(),
            1 => self.second_input.as_mut(),
            n => self.more_inputs.get_mut(n - 2),
        }
    }

    /// The second line follows the first until typed in (#104), and has a Choose… button for the folder it goes in.
    pub fn second_follows(mut self, follows: impl Fn(&str) -> String + 'static, pick_parent: impl Into<String>) -> Self {
        if let Some(input) = self.second_input.as_mut() {
            input.follows = Some(Box::new(follows));
            input.pick_parent = Some(pick_parent.into());
        }
        self
    }

    /// Both lines name files, each with a Choose… button (#197).
    pub fn picking_files(mut self, title: &str) -> Self {
        for input in [self.input.as_mut(), self.second_input.as_mut()].into_iter().flatten() {
            input.pick_file = Some(title.to_string());
        }
        self
    }

    pub fn item_action(mut self, f: impl FnOnce(&mut App, usize, usize) + 'static) -> Self {
        self.on_item_action = Some(Box::new(f));
        self
    }

    /// Whether the confirm button turns red: the dialog is destructive, or the picked choice is.
    pub fn is_destructive(&self) -> bool {
        self.style == DialogStyle::Destructive || self.choices.get(self.choice).is_some_and(|c| c.destructive)
    }
}

/// The first few files as list items, and how many did not fit.
pub fn files(changes: &[FileChange], limit: usize) -> (Vec<DialogItem>, usize) {
    let items = changes
        .iter()
        .take(limit)
        .map(|c| DialogItem { title: c.name().to_string(), detail: c.directory().to_string(), kind: Some(c.kind), icon: None, ..Default::default() })
        .collect();
    (items, changes.len().saturating_sub(limit))
}

impl App {
    /// Choose… by a field that names a file: that file, or both fields' at once. Opens where the field's file is, or the
    /// other's.
    pub fn pick_dialog_file(&mut self, which: usize, title: String) {
        let typed = |app: &mut App, at: usize| app.dialog.as_mut().and_then(|d| d.input_at(at)).map(|i| i.field.text.clone()).unwrap_or_default();
        let near = [which, 1 - which.min(1)].map(|at| compared_files::parse(&typed(self, at)).filter(|p| !ssh::is_remote(p)));
        let folder = near.into_iter().flatten().next().and_then(|p| p.parent().map(std::path::Path::to_path_buf)).or_else(|| self.folder_here());
        self.requests.push(PlatformRequest::PickFiles {
            title,
            folder,
            several: true,
            then: Box::new(move |app, files| {
                let first = if files.len() > 1 { 0 } else { which };
                for (at, file) in files.iter().take(2).enumerate() {
                    if let Some(input) = app.dialog.as_mut().and_then(|d| d.input_at(first + at)) {
                        input.field.set_text(&compared_files::label(file));
                    }
                }
            }),
        });
    }

    /// Shows `request`. A newer question replaces an older one, which counts as cancelled.
    pub fn ask(&mut self, request: DialogRequest) {
        if let Some(current) = self.dialog.take() {
            if let Some(cancel) = current.on_cancel {
                cancel(self);
            }
        }
        self.dialog = Some(request);
        self.present(Popup::Dialog);
        self.dialog_focus = true;
    }

    /// The user's answer. Escape, a click outside and Cancel all come here as `false`.
    pub fn answer_dialog(&mut self, confirmed: bool) {
        let Some(request) = self.dialog.as_ref() else { return };
        let mut typed = String::new();
        let mut typed_second = String::new();
        let mut typed_more = Vec::new();
        if confirmed {
            if let Some(input) = &request.input {
                typed = input.field.text.trim().to_string();
                if (input.problem)(&typed).is_some() {
                    return;
                }
            }
            if let Some(input) = &request.second_input {
                typed_second = input.field.text.trim().to_string();
                if (input.problem)(&typed_second).is_some() {
                    return;
                }
            }
            for input in &request.more_inputs {
                let typed = input.field.text.trim().to_string();
                if (input.problem)(&typed).is_some() {
                    return;
                }
                typed_more.push(typed);
            }
        }
        let request = self.dialog.take().expect("dialog");
        self.dismiss_popup(true);
        if !confirmed {
            if let Some(cancel) = request.on_cancel {
                cancel(self);
            }
            return;
        }
        if let Some(answer) = request.on_answer {
            let option = request.option.as_ref().is_some_and(|o| o.is_on);
            answer(self, DialogAnswer { text: typed, choice: request.choice, option, second_text: typed_second, more_texts: typed_more });
        } else if let Some(confirm) = request.on_confirm {
            confirm(self);
        }
    }

    pub fn change_dialog_target(&mut self) {
        if self.dialog.as_ref().is_none_or(|d| d.target.is_none()) {
            return;
        }
        let request = self.dialog.take().expect("dialog");
        self.dismiss_popup(true);
        if let Some(target) = request.target {
            (target.on_change)(self);
        }
    }

    pub fn answer_dialog_alternate(&mut self) {
        if self.dialog.as_ref().is_none_or(|d| d.alternate_title.is_none()) {
            return;
        }
        let request = self.dialog.take().expect("dialog");
        self.dismiss_popup(true);
        if let Some(alternate) = request.on_alternate {
            alternate(self);
        }
    }

    /// One of an item's buttons: the dialog closes, and whoever asked hears which.
    pub fn answer_dialog_item_action(&mut self, item: usize, action: usize) {
        let known = self.dialog.as_ref().and_then(|d| d.items.get(item)).is_some_and(|i| i.actions.get(action).is_some_and(|a| a.enabled));
        if !known {
            return;
        }
        let request = self.dialog.take().expect("dialog");
        self.dismiss_popup(true);
        if let Some(f) = request.on_item_action {
            f(self, item, action);
        }
    }

    /// Picks one of the dialog's choices.
    pub fn pick_dialog_choice(&mut self, index: isize) {
        if let Some(d) = self.dialog.as_mut() {
            if !d.choices.is_empty() {
                d.choice = index.clamp(0, d.choices.len() as isize - 1) as usize;
            }
        }
    }

    pub fn toggle_dialog_option(&mut self) {
        if let Some(o) = self.dialog.as_mut().and_then(|d| d.option.as_mut()) {
            o.is_on = !o.is_on;
        }
    }

    /// Reports a failure. Git's own message is shown as it is; DiffCode's are plain sentences.
    pub fn show_failure(&mut self, title: impl Into<String>, error: &dyn std::fmt::Display, note: Option<String>) {
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::Warning, title, l("OK", "好")).notice();
        request.output = Some(error.to_string());
        request.message = note.unwrap_or_default();
        self.ask(request);
    }

    /// Reports a failure in DiffCode's own words.
    pub fn show_failure_text(&mut self, title: impl Into<String>, message: impl Into<String>) {
        let request = DialogRequest::new(DialogStyle::Caution, Icon::Warning, title, l("OK", "好")).notice().message(message);
        self.ask(request);
    }
}
