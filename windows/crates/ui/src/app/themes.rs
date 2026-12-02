//! The colour scheme in use (#26): one DiffCode comes with, or a theme file the user imported into the themes folder
//! (`themes` beside settings.ini). Customising one is exporting it, editing the file and importing it again; a file in
//! use that is edited in place shows its new colours when DiffCode is next brought forward.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use super::{App, MenuItem, PlatformRequest};
use crate::core::lang::l;
use crate::core::lf;
use crate::platform::FileKind;
use crate::theme_file::{self, ThemeFile, ThemeSpec, BUILTIN_KEYS};

/// Settings' scheme key for a theme file: this and the file's name without `.json`.
pub const CUSTOM_PREFIX: &str = "custom:";

/// The scheme Settings picked, resolved.
pub struct Themes {
    key: String,
    spec: ThemeSpec,
    /// The theme file it came from and when that file last changed, to notice an edit.
    file: Option<(PathBuf, Option<SystemTime>)>,
}

impl Themes {
    /// The scheme `key` names. A theme file that is missing or broken draws in the default colours (the key is kept,
    /// so it shows again once the file is back).
    pub fn load(key: &str, dir: Option<&Path>) -> Themes {
        if let Some(spec) = theme_file::builtin(key) {
            return Themes { key: key.to_string(), spec: spec.clone(), file: None };
        }
        let path = key.strip_prefix(CUSTOM_PREFIX).zip(dir).map(|(stem, dir)| dir.join(format!("{stem}.json")));
        let spec = path.as_deref().and_then(|p| read(p).ok()).unwrap_or_else(|| {
            // Gone or broken: DiffCode's own colours, under the name Settings shows for the key.
            let mut spec = theme_file::standard().clone();
            if let Some(stem) = key.strip_prefix(CUSTOM_PREFIX) {
                spec.name = stem.to_string();
            }
            spec
        });
        let file = path.map(|p| {
            let stamp = modified(&p);
            (p, stamp)
        });
        Themes { key: key.to_string(), spec, file }
    }

    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn spec(&self) -> &ThemeSpec {
        &self.spec
    }

    /// Reads the theme file in use again when it changed since it was read; true when its colours did. A file that
    /// no longer reads keeps the colours it had.
    pub fn reload_if_changed(&mut self) -> bool {
        let Some((path, stamp)) = &mut self.file else { return false };
        let now = modified(path);
        if now == *stamp {
            return false;
        }
        *stamp = now;
        match read(path) {
            Ok(spec) if spec != self.spec => {
                self.spec = spec;
                true
            }
            _ => false,
        }
    }
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// A theme file, its colours filled in; named after the file when it has no name of its own.
fn read(path: &Path) -> Result<ThemeSpec, String> {
    let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(ThemeFile::read(&text)?.resolve(&stem))
}

/// A theme file in the themes folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CustomTheme {
    /// What Settings keeps: `custom:` and the file's name.
    pub key: String,
    /// The name the file gives, or the file's.
    pub name: String,
}

/// The theme files in `dir` that read, by name.
pub fn custom_themes(dir: &Path) -> Vec<CustomTheme> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut themes: Vec<CustomTheme> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("json")))
        .filter_map(|p| {
            let stem = p.file_stem()?.to_string_lossy().into_owned();
            let spec = read(&p).ok()?;
            Some(CustomTheme { key: format!("{CUSTOM_PREFIX}{stem}"), name: spec.name })
        })
        .collect();
    themes.sort_by_key(|t| (t.name.to_lowercase(), t.key.clone()));
    themes
}

fn theme_kind() -> FileKind {
    FileKind { name: l("DiffCode theme", "DiffCode 主题"), extension: "json".into() }
}

impl App {
    /// Draws in the scheme `key` names from now on, and keeps it.
    pub fn choose_scheme(&mut self, key: String) {
        self.themes = Themes::load(&key, self.settings.themes_dir().as_deref());
        self.settings.scheme = key;
        self.settings.save();
    }

    /// The built-in schemes, the imported ones and the ways to add or change one, for the Settings menu.
    pub fn scheme_menu(&self) -> Vec<MenuItem> {
        let current = self.themes.key().to_string();
        let mut items: Vec<MenuItem> = BUILTIN_KEYS
            .iter()
            .map(|&key| MenuItem::new(theme_file::builtin_title(key), move |app| app.choose_scheme(key.into())).checked(current == key))
            .collect();
        let custom = self.settings.themes_dir().map(|d| custom_themes(&d)).unwrap_or_default();
        if !custom.is_empty() {
            items.push(MenuItem::separator());
        }
        for theme in custom {
            let checked = theme.key == current;
            items.push(MenuItem::new(theme.name, move |app| app.choose_scheme(theme.key)).checked(checked));
        }
        items.push(MenuItem::separator());
        items.push(MenuItem::new(l("Import Theme…", "导入主题…"), |app| app.present_import_theme()));
        items.push(MenuItem::new(l("Export Current Theme…", "导出当前主题…"), |app| app.present_export_theme()));
        items.push(MenuItem::new(l("Show Themes Folder", "打开主题文件夹"), |app| app.show_themes_folder()));
        items
    }

    pub fn present_import_theme(&mut self) {
        self.requests.push(PlatformRequest::PickFile {
            title: l("Import Theme", "导入主题"),
            kind: theme_kind(),
            then: Box::new(|app, path| app.import_theme(&path)),
        });
    }

    /// Copies a theme file into the themes folder, as it is, and draws in it. A file of the same name there is
    /// replaced: importing a theme again after editing it is how a change gets in.
    pub fn import_theme(&mut self, source: &Path) {
        match self.copy_theme(source) {
            Ok((key, name, replaced)) => {
                self.choose_scheme(key);
                self.show_toast(if replaced {
                    lf!("Updated the theme “{name}”", "已更新主题“{name}”")
                } else {
                    lf!("Imported the theme “{name}”", "已导入主题“{name}”")
                });
            }
            Err(message) => self.show_failure_text(l("Couldn't import the theme", "无法导入主题"), message),
        }
    }

    /// The key, name and whether a theme of that name was replaced.
    fn copy_theme(&self, source: &Path) -> Result<(String, String, bool), String> {
        let text = std::fs::read_to_string(source).map_err(|e| lf!("Couldn't read the file: {e}", "无法读取文件：{e}"))?;
        let file = ThemeFile::read(&text)?;
        let source_stem = source.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = file.name.clone().unwrap_or_else(|| source_stem.clone());
        let dir = self.settings.themes_dir().ok_or_else(|| l("There is no folder for themes.", "没有存放主题的文件夹。"))?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stem = theme_file::file_stem(&name);
        let target = dir.join(format!("{stem}.json"));
        let same = std::fs::canonicalize(source).ok().is_some_and(|s| std::fs::canonicalize(&target).ok() == Some(s));
        let replaced = target.exists() && !same;
        if !same {
            std::fs::write(&target, text.as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok((format!("{CUSTOM_PREFIX}{stem}"), name, replaced))
    }

    pub fn present_export_theme(&mut self) {
        let name = format!("{}.json", theme_file::file_stem(&self.themes.spec().name));
        self.requests.push(PlatformRequest::SaveFile {
            title: l("Export Current Theme", "导出当前主题"),
            name,
            kind: theme_kind(),
            then: Box::new(|app, path| app.export_theme(&path)),
        });
    }

    /// Writes the scheme in use with every colour, light and dark: a starting point for one's own.
    pub fn export_theme(&mut self, path: &Path) {
        let path = if path.extension().is_none() { path.with_extension("json") } else { path.to_path_buf() };
        match std::fs::write(&path, theme_file::write(self.themes.spec())) {
            Ok(()) => {
                let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                self.show_toast(lf!("Exported the theme to {file}", "已把主题导出到 {file}"));
            }
            Err(e) => self.show_failure(l("Couldn't export the theme", "无法导出主题"), &e, None),
        }
    }

    pub fn show_themes_folder(&mut self) {
        let Some(dir) = self.settings.themes_dir() else { return };
        let _ = std::fs::create_dir_all(&dir);
        self.requests.push(PlatformRequest::OpenFolder(dir));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings::Settings;
    use crate::theme_file::{builtin, standard, Slot};

    fn app_in(dir: &Path) -> App {
        App::new(Settings::load(&dir.join("settings.ini")))
    }

    #[test]
    fn a_built_in_scheme_is_picked_by_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        assert_eq!(app.themes.spec(), standard());
        app.choose_scheme("dracula".into());
        assert_eq!(app.themes.spec(), builtin("dracula").unwrap());
        assert_eq!(Settings::load(&dir.path().join("settings.ini")).scheme, "dracula");
        // Unknown, or a theme file that is gone: the default colours, the choice kept.
        let unknown = Themes::load("monokai", Some(dir.path()));
        assert_eq!((unknown.key(), unknown.spec()), ("monokai", standard()));
        let gone = Themes::load("custom:Gone", Some(dir.path()));
        assert_eq!((gone.key(), gone.spec().name.as_str()), ("custom:Gone", "Gone"));
        assert_eq!((&gone.spec().light, &gone.spec().dark), (&standard().light, &standard().dark));
    }

    #[test]
    fn an_imported_theme_is_copied_into_the_themes_folder_and_used() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        let source = dir.path().join("download.json");
        std::fs::write(&source, "{\"name\": \"Night: Owl\", \"base\": \"dracula\", \"dark\": {\"ui.accent\": \"#82AAFF\"}}").unwrap();
        app.import_theme(&source);
        assert_eq!(app.settings.scheme, "custom:Night- Owl");
        assert_eq!(app.themes.spec().name, "Night: Owl");
        assert_eq!(app.themes.spec().dark[Slot::Accent], 0x82AAFFFF);
        assert_eq!(app.themes.spec().dark[Slot::Window], builtin("dracula").unwrap().dark[Slot::Window]);
        let copied = dir.path().join("themes/Night- Owl.json");
        assert_eq!(std::fs::read_to_string(&copied).unwrap(), std::fs::read_to_string(&source).unwrap(), "copied as it is");
        assert!(app.dialog.is_none());
        let listed = custom_themes(&dir.path().join("themes"));
        assert_eq!(listed, vec![CustomTheme { key: "custom:Night- Owl".into(), name: "Night: Owl".into() }]);
        let menu: Vec<String> = app.scheme_menu().iter().map(|i| i.title.clone()).collect();
        assert!(menu.contains(&"Night: Owl".to_string()), "{menu:?}");
        // Importing the file that is already there changes nothing.
        app.import_theme(&copied);
        assert_eq!(app.settings.scheme, "custom:Night- Owl");
    }

    #[test]
    fn a_broken_file_is_refused_with_the_reason() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        let source = dir.path().join("vscode.json");
        std::fs::write(&source, "{\"colors\": {\"editor.background\": \"#282A36\"}}").unwrap();
        app.import_theme(&source);
        assert_eq!(app.settings.scheme, "default");
        let dialog = app.dialog.as_ref().expect("the failure is reported");
        assert!(dialog.message.contains("DiffCode"), "{}", dialog.message);
        assert!(!dir.path().join("themes/vscode.json").exists());
    }

    #[test]
    fn an_export_reads_back_as_the_same_scheme() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app_in(dir.path());
        app.choose_scheme("solarized".into());
        let out = dir.path().join("Mine");
        app.export_theme(&out);
        let text = std::fs::read_to_string(dir.path().join("Mine.json")).unwrap();
        assert_eq!(ThemeFile::read(&text).unwrap().resolve("x"), *builtin("solarized").unwrap());
    }

    #[test]
    fn an_edited_theme_file_shows_its_new_colours() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        std::fs::create_dir_all(&themes).unwrap();
        let file = themes.join("Mine.json");
        std::fs::write(&file, "{\"dark\": {\"ui.window\": \"#101010\"}}").unwrap();
        let mut current = Themes::load("custom:Mine", Some(&themes));
        assert_eq!((current.spec().name.as_str(), current.spec().dark[Slot::Window]), ("Mine", 0x101010FF));
        assert!(!current.reload_if_changed(), "nothing changed");
        std::fs::write(&file, "{\"dark\": {\"ui.window\": \"#202020\"}}").unwrap();
        // A file system that keeps whole seconds: make the change visible.
        let later = SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(later).unwrap();
        assert!(current.reload_if_changed());
        assert_eq!(current.spec().dark[Slot::Window], 0x202020FF);
        // Broken while being edited: the colours stay.
        std::fs::write(&file, "{\"dark\": {").unwrap();
        std::fs::File::options().write(true).open(&file).unwrap().set_modified(later + std::time::Duration::from_secs(5)).unwrap();
        assert!(!current.reload_if_changed());
        assert_eq!(current.spec().dark[Slot::Window], 0x202020FF);
    }
}
