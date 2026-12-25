//! The titles over the two sides of a diff: which versions they are, with the names of the branches compared, and line
//! endings that changed. A diff compares the text of the lines, so CRLF for LF shows on none of them; the titles name both
//! then (`DiffDocument::titles`), and git's own count of the lines tells whether it is a change.

use super::App;
use crate::core::diff::{DiffDocument, Source};
use crate::core::lf;

impl App {
    /// The titles over the two sides of the diff on screen. Where branches are compared, their names go before the
    /// commits.
    pub fn titles_on_screen(&self, doc: &DiffDocument) -> (String, String) {
        let (left, right) = doc.titles(|| self.counted_on_screen());
        let compared = || {
            let request = self.viewer.request.as_ref()?;
            let (base, head) = match &request.source {
                Source::Worktree { base } => (base, None),
                Source::Commit { hash, parent } => (parent.as_ref()?, Some(hash.as_str())),
                _ => return None,
            };
            let c = self.projects.iter().find(|p| p.url == request.root)?.comparison.as_ref()?;
            (c.stash.is_none() && c.base == *base && c.head() == head).then_some(c)
        };
        let Some(c) = compared() else { return (left, right) };
        let name = &c.title;
        let left = match (c.target.starts_with("refs/"), c.fork_point) {
            (true, true) => lf!("Fork from {name} · {left}", "与 {name} 的分叉点 · {left}"),
            (true, false) => format!("{name} · {left}"),
            _ => left,
        };
        let right = match c.other.as_ref().filter(|o| o.target.starts_with("refs/")) {
            Some(other) => format!("{} · {right}", other.title),
            None => right,
        };
        (left, right)
    }

    /// How many lines git says were added to and removed from the working tree's file on screen, against the version it
    /// is shown with. None while the diff leaves out spaces, which git's count does not.
    pub fn counted_on_screen(&self) -> Option<(usize, usize)> {
        let request = self.viewer.request.as_ref().filter(|r| !r.ignore_whitespace)?;
        let Source::Worktree { base } = &request.source else { return None };
        let p = self.projects.iter().find(|p| p.url == request.root)?;
        let change = match &p.comparison {
            Some(comparison) if comparison.base == *base => p.compared_change(&request.path),
            _ => p.changes().iter().find(|c| c.path == request.path && !c.is_staged()),
        }?;
        change.additions.zip(change.deletions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::project::Project;
    use crate::app::settings::Settings;
    use crate::core::diff::DiffRequest;
    use crate::core::git;
    use crate::core::text_codec::LineBreak;
    use std::path::Path;
    use std::time::Duration;

    fn run(root: &Path, args: &[&str]) -> String {
        let identity = ["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"];
        let output = git::cmd(root, identity.iter().chain(args).copied()).run().unwrap();
        String::from_utf8_lossy(&output).trim().to_string()
    }

    fn settle(app: &mut App, done: impl Fn(&App) -> bool) {
        for _ in crate::patience() {
            app.tick();
            app.drain_events();
            if done(app) {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("timed out");
    }

    /// CRLF in the working tree is git's doing in one file and a tool's in the other: only one line differs in either.
    #[test]
    fn line_endings_show_in_the_titles_when_they_changed() {
        if !git::is_available() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lantern");
        std::fs::create_dir_all(&root).unwrap();
        run(&root, &["init", "-q", "-b", "main"]);
        run(&root, &["config", "core.autocrlf", "false"]);
        std::fs::write(root.join(".gitattributes"), "converted.txt text eol=crlf\n").unwrap();
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        for name in ["converted.txt", "rewritten.txt", "mixed.txt"] {
            write(name, "one\ntwo\nthree\n");
        }
        write("open.txt", "one\ntwo\nthree");
        run(&root, &["add", "-A"]);
        run(&root, &["commit", "-q", "-m", "Start"]);
        let first = run(&root, &["rev-parse", "HEAD"]);
        for name in ["converted.txt", "rewritten.txt"] {
            write(name, "one\r\nTWO\r\nthree\r\n");
        }
        write("open.txt", "one\r\nTWO\r\nthree");
        write("mixed.txt", "one\r\ntwo\nthree\n");

        let mut app = App::new(Settings::load(&dir.path().join("settings.ini")));
        let mut p = Project::new(1, root.clone());
        p.refresh();
        app.projects = vec![p];
        app.next_project_id = 2;
        app.selected = Some(1);
        settle(&mut app, |app| app.projects[0].has_loaded && !app.projects[0].is_refreshing);
        let shown = |app: &mut App, path: &str, commit: Option<&str>, ignore_whitespace: bool| {
            let change = app.projects[0].changes().iter().find(|c| c.path == path).cloned();
            let request = match commit {
                None => app.projects[0].request_for(&change.unwrap(), ignore_whitespace),
                Some(hash) => DiffRequest {
                    root: root.clone(),
                    path: path.to_string(),
                    old_path: None,
                    kind: Some(git::ChangeKind::Modified),
                    source: Source::Commit { hash: hash.to_string(), parent: Some(first.clone()) },
                    ignore_whitespace: false,
                    index_version: None,
                },
            };
            app.viewer.open(request.clone(), None, false);
            settle(app, |app| app.viewer.request.as_ref() == Some(&request) && !app.viewer.is_loading && app.viewer.document().is_some());
            let doc = app.viewer.document().unwrap();
            let (left, right) = doc.titles(|| app.counted_on_screen());
            let name = |title: &str| title.split(" · ").nth(1).unwrap_or("-").to_string();
            format!("+{} -{} {} {}", doc.additions(), doc.deletions(), name(&left), name(&right))
        };
        assert_eq!(shown(&mut app, "converted.txt", None, false), "+1 -1 - -");
        assert_eq!(shown(&mut app, "rewritten.txt", None, false), "+1 -1 LF CRLF");
        assert_eq!(shown(&mut app, "rewritten.txt", None, true), "+1 -1 - -");
        assert_eq!(shown(&mut app, "open.txt", None, false), "+1 -1 LF CRLF");
        assert_eq!(shown(&mut app, "mixed.txt", None, false), format!("+0 -0 LF {}", LineBreak::Mixed.name()));

        run(&root, &["commit", "-q", "-a", "-m", "Rewrite"]);
        let second = run(&root, &["rev-parse", "HEAD"]);
        assert_eq!(shown(&mut app, "converted.txt", Some(&second), false), "+1 -1 - -");
        assert_eq!(shown(&mut app, "rewritten.txt", Some(&second), false), "+1 -1 LF CRLF");
    }
}
