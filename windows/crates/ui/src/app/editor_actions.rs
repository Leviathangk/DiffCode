//! F4: the file on screen, opened in the user's own editor or IDE at the line they are on; Shift+F4: the project.

use std::path::{Path, PathBuf};

use super::dialog::{DialogChoice, DialogRequest, DialogStyle};
use super::project::ProjectId;
use super::{App, AppCallback, MenuItem};
use crate::core::diff::join_repo_path;
use crate::core::external_editor::{self, ExternalEditor};
use crate::core::lang::l;
use crate::icons::Icon;
use crate::core::lf;

impl App {
    /// Opens the file the viewer shows at the caret's line (or the line in view), on its current side.
    pub fn open_in_editor(&mut self) {
        let Some(request) = &self.viewer.request else { return };
        let (root, path) = (request.root.clone(), request.path.clone());
        let (line, column) = self.viewer.canvas.editor_location();
        self.open_file_in_editor(root, path, line, column);
    }

    /// Opens `path` of the repository at `root` in the chosen editor, asking which one first if none is chosen.
    pub fn open_file_in_editor(&mut self, root: PathBuf, path: String, line: usize, column: usize) {
        if crate::core::ssh::is_remote(&root) {
            self.show_toast(l("The file is on another computer: open it from a terminal there", "这个文件在另一台电脑上：请在那里的终端里打开"));
            return;
        }
        let file = join_repo_path(&root, &path);
        if !file.is_file() {
            let name = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(path);
            self.show_toast(lf!("{name} is not in the working tree", "工作区里没有 {name}"));
            return;
        }
        let Some(editor) = self.settings.editor.clone() else {
            self.choose_editor(Some(Box::new(move |app: &mut App| app.open_file_in_editor(root, path, line, column))));
            return;
        };
        let poster = self.jobs.poster();
        let failed = {
            let editor = editor.clone();
            move |output: String| poster.post(move |app: &mut App| app.editor_failed(&editor, output, false))
        };
        if let Err(output) = external_editor::open(&editor, &file, line, column, &root, failed) {
            self.editor_failed(&editor, output, false);
        }
    }

    /// Shift+F4: the selected project's folder, opened in the chosen editor; a JetBrains IDE opens it as a project.
    pub fn open_project_in_editor(&mut self) {
        if let Some(id) = self.selected {
            self.open_project_in_editor_for(id);
        }
    }

    /// Opens the folder of project `id` in the chosen editor, asking which one first if none is chosen.
    pub fn open_project_in_editor_for(&mut self, id: ProjectId) {
        let Some(folder) = self.project(id).map(|p| p.url.clone()) else { return };
        if crate::core::ssh::is_remote(&folder) {
            self.show_toast(l("The project is on another computer: open it from a terminal there", "这个项目在另一台电脑上：请在那里的终端里打开"));
            return;
        }
        if !folder.is_dir() {
            let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            self.show_toast(lf!("The folder {name} is gone", "文件夹 {name} 不存在了"));
            return;
        }
        let Some(editor) = self.settings.editor.clone() else {
            self.choose_editor(Some(Box::new(move |app: &mut App| app.open_project_in_editor_for(id))));
            return;
        };
        let poster = self.jobs.poster();
        let failed = {
            let editor = editor.clone();
            move |output: String| poster.post(move |app: &mut App| app.editor_failed(&editor, output, true))
        };
        if let Err(output) = external_editor::open_folder(&editor, &folder, failed) {
            self.editor_failed(&editor, output, true);
        }
    }

    /// Asks which editor F4 opens files in: one of those installed, or a command. Then runs `then`.
    pub fn choose_editor(&mut self, then: Option<AppCallback>) {
        // Looking through the installed programs touches the disk; it happens only now, never at launch.
        self.jobs.spawn(external_editor::installed, move |app: &mut App, editors| app.present_editor_choice(editors, then));
    }

    fn present_editor_choice(&mut self, editors: Vec<ExternalEditor>, then: Option<AppCallback>) {
        if editors.is_empty() {
            return self.edit_editor_command(then);
        }
        let confirm = if then.is_some() { l("Open", "打开") } else { l("Choose", "选择") };
        let mut request = DialogRequest::new(DialogStyle::Info, Icon::Edit, l("Open files in which editor?", "用哪个编辑器打开文件？"), confirm)
            .message(l(
                "F4 opens the file on screen there, at the line you are on. You can change it in Settings.",
                "按 F4 会在这里选的编辑器中打开当前文件，并跳到你所在的行。之后可以在设置里更改。",
            ));
        request.choices = editors
            .iter()
            .map(|e| DialogChoice { title: e.name.clone(), detail: external_editor::location_of(&e.command), destructive: false })
            .chain(std::iter::once(DialogChoice {
                title: l("Custom Command…", "自定义命令…"),
                detail: l("For any editor that opens a file at a line from the command line", "适用于任何能用命令行打开文件并跳到指定行的编辑器"),
                destructive: false,
            }))
            .collect();
        let current = self.settings.editor.as_ref().map(|e| e.command.clone());
        request.choice = editors.iter().position(|e| Some(&e.command) == current.as_ref()).unwrap_or(0);
        self.ask(request.answer(move |app, answer| {
            if let Some(editor) = editors.get(answer.choice) {
                app.set_editor(Some(editor.clone()));
                if let Some(then) = then {
                    then(app);
                }
            } else {
                app.edit_editor_command(then);
            }
        }));
    }

    /// Asks for the command that opens a file at a line, starting from the one in use.
    pub fn edit_editor_command(&mut self, then: Option<AppCallback>) {
        let current = self.settings.editor.clone();
        let confirm = if then.is_some() { l("Open", "打开") } else { l("Save", "保存") };
        let message = if cfg!(windows) {
            l(
                "The command that opens a file at a line. DiffCode fills in {file}, {line} and {column}; put a path with spaces in double quotes.",
                "用来打开文件并跳到指定行的命令。DiffCode 会把 {file}、{line} 和 {column} 换成文件路径、行号和列号；带空格的路径请用双引号括起来。",
            )
        } else {
            l(
                "The command that opens a file at a line. DiffCode fills in {file}, {line} and {column}; a program that is not in a standard place is looked up in your shell's PATH.",
                "用来打开文件并跳到指定行的命令。DiffCode 会把 {file}、{line} 和 {column} 换成文件路径、行号和列号；不在常用位置的程序会按你的 shell 的 PATH 查找。",
            )
        };
        let text = current.as_ref().map_or("", |e| e.command.as_str());
        let request = DialogRequest::new(DialogStyle::Info, Icon::WindowConsole, l("Editor command", "编辑器命令"), confirm)
            .message(message)
            .with_input(external_editor::EXAMPLE, text, external_editor::problem)
            .answer(move |app, answer| {
                let command = answer.text;
                let name = current.filter(|e| e.command == command).map(|e| e.name).unwrap_or_else(|| external_editor::name_of(&command));
                app.set_editor(Some(ExternalEditor { name, command }));
                if let Some(then) = then {
                    then(app);
                }
            });
        self.ask(request);
    }

    pub fn set_editor(&mut self, editor: Option<ExternalEditor>) {
        self.settings.editor = editor;
        self.settings.save();
    }

    /// What the menus call the command: the editor's own name once there is one.
    pub fn open_in_editor_title(&self) -> String {
        match self.settings.editor.as_ref().map(|e| e.name.as_str()).filter(|n| !n.is_empty()) {
            Some(name) => lf!("Open in {name}", "在 {name} 中打开"),
            None => l("Open in Editor…", "在编辑器中打开…"),
        }
    }

    /// What the menus call opening the whole project (Shift+F4): the editor's own name once there is one.
    pub fn open_project_in_editor_title(&self) -> String {
        match self.settings.editor.as_ref().map(|e| e.name.as_str()).filter(|n| !n.is_empty()) {
            Some(name) => lf!("Open Project in {name}", "在 {name} 中打开项目"),
            None => l("Open Project in Editor…", "在编辑器中打开项目…"),
        }
    }

    /// "Open Project in GoLand" for project `id`, in its menus.
    pub fn open_project_in_editor_item(&self, id: ProjectId) -> MenuItem {
        MenuItem::new(self.open_project_in_editor_title(), move |app| app.open_project_in_editor_for(id))
    }

    /// "Open in GoLand" for a file in a list: at the line the viewer is on when it shows that file, else at the top.
    pub fn open_in_editor_item(&self, root: &Path, path: &str) -> MenuItem {
        let (root, path) = (root.to_path_buf(), path.to_string());
        MenuItem::new(self.open_in_editor_title(), move |app| {
            let shown = app.viewer.request.as_ref().is_some_and(|r| r.root == root && r.path == path);
            let (line, column) = if shown { app.viewer.canvas.editor_location() } else { (1, 1) };
            app.open_file_in_editor(root, path, line, column);
        })
    }

    fn editor_failed(&mut self, editor: &ExternalEditor, output: String, project: bool) {
        let name = &editor.name;
        let title = if project {
            lf!("Could not open the project in {name}", "没能在 {name} 中打开项目")
        } else {
            lf!("Could not open the file in {name}", "没能在 {name} 中打开文件")
        };
        let mut request = DialogRequest::new(DialogStyle::Caution, Icon::Warning, title, l("Change Editor…", "更换编辑器…"))
        .message(l("The editor command failed:", "编辑器命令失败了："))
        .confirm(|app| app.choose_editor(None));
        request.output = Some(output);
        request.cancel_title = Some(l("Close", "关闭"));
        self.ask(request);
    }
}

/// The name a program the file tree's files open in goes by: its file's, without ".exe".
pub fn tree_app_name(program: &Path) -> String {
    program.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

impl App {
    /// Settings: picks the program a double-click in the file tree opens files in (#104).
    pub fn choose_tree_open_app(&mut self) {
        let kind = crate::platform::FileKind { name: l("Programs", "程序"), extension: if cfg!(windows) { "exe".into() } else { String::new() } };
        self.requests.push(super::PlatformRequest::PickFile {
            title: l("Choose the program a double-click in the file tree opens files in", "选择双击文件树里的文件时用来打开它的程序"),
            folder: None,
            kind,
            then: Box::new(|app, program| {
                app.settings.tree_open_app = Some(program);
                app.settings.save();
            }),
        });
    }

    /// Opens `path` of the project in the program chosen for double-clicks in the file tree (#104); false when none
    /// is chosen, or it is gone and the file is better shown here.
    pub fn open_in_tree_app(&mut self, id: ProjectId, path: &str) -> bool {
        let Some(program) = self.settings.tree_open_app.clone() else { return false };
        let Some(root) = self.project(id).map(|p| p.url.clone()).filter(|u| !crate::core::ssh::is_remote(u)) else { return false };
        let name = tree_app_name(&program);
        if !program.is_file() {
            self.show_toast(lf!("{name} is not there any more: choose another program in Settings", "找不到 {name}，请在设置里重新选择程序"));
            return false;
        }
        let file = join_repo_path(&root, path);
        if cfg!(test) {
            // A test run starts no program: what it would have opened is noted.
            OPENED_IN_TESTS.with(|opened| opened.borrow_mut().push(file));
        } else if let Err(message) = external_editor::open_with(&program, &file) {
            self.show_toast(message);
        }
        true
    }

    /// A file of the tree opened (Enter, a double-click, the menu's Open): on screen, with the keyboard, or in the
    /// program chosen for it in Settings (#104). `keep`: a double-click, which keeps its tab open (#120), unless that
    /// program took the file.
    pub fn open_from_tree(&mut self, id: ProjectId, path: &str, keep: bool) {
        if let Some(p) = self.project_mut(id) {
            p.tree_selected_id = Some(super::file_tree::TreeRow::file_id(path));
        }
        self.tree_selection_changed(id);
        if self.open_in_tree_app(id, path) {
            return;
        }
        if keep {
            self.pin_preview();
        }
        self.focus_viewer();
    }
}

thread_local! {
    /// What the tree's program would have opened in a test run, which starts none.
    pub static OPENED_IN_TESTS: std::cell::RefCell<Vec<std::path::PathBuf>> = const { std::cell::RefCell::new(Vec::new()) };
}
