//! The projects listed by their last change (#142): the newest first, counting files not committed yet as well as the last
//! commit. The user's own order stays as it is underneath, and what the list goes by is only read again when DiffCode
//! starts and when it comes back to the front, so rows never move under the pointer.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use super::project::ProjectId;
use super::settings::ProjectOrder;
use super::{project_tree, App};

/// The order is to be read again: not before `start`, and at `end` whether every project has been looked at or not.
#[derive(Clone, Copy, Debug)]
pub(super) struct Reorder {
    start: Instant,
    end: Instant,
}

impl App {
    /// Whether the user's own order is the one on screen: only then does dragging or moving a project up or down do anything.
    pub fn orders_projects_by_hand(&self) -> bool {
        self.settings.project_order == ProjectOrder::Manual
    }

    /// The order the list is read in (indices), None for the user's own.
    pub(super) fn project_reading_order(&self) -> Option<Vec<usize>> {
        if self.orders_projects_by_hand() {
            return None;
        }
        let changed: Vec<Option<f64>> = self.project_keys().iter().map(|k| self.settings.project_changes.get(k).copied()).collect();
        Some(project_tree::recent_order(&changed, &self.project_parents()))
    }

    /// Every project, as the sidebar lists them.
    pub(super) fn projects_as_listed(&self) -> Vec<ProjectId> {
        let Some(order) = self.project_reading_order() else { return self.projects.iter().map(|p| p.id).collect() };
        let keys = self.project_keys();
        let rows = project_tree::rows_in(&keys, &self.project_owners(), &[], Some(&order));
        project_tree::lines(&rows, &keys, &self.group_keys(), &[])
            .into_iter()
            .filter_map(|line| match line {
                project_tree::Line::Project(r) => Some(self.projects[r.index].id),
                project_tree::Line::Group { .. } => None,
            })
            .collect()
    }

    /// Settings › General › Order projects.
    pub fn set_project_order(&mut self, order: ProjectOrder) {
        if self.settings.project_order == order {
            return;
        }
        self.settings.project_order = order;
        self.settings.save();
        let recent = order == ProjectOrder::Recent;
        for p in &mut self.projects {
            p.tracks_last_change = recent;
            if recent {
                p.refresh();
            }
        }
        self.reorder = None;
        self.reorder_projects(Duration::ZERO, Duration::from_secs(10));
    }

    /// Reads the order again once every project has been looked at, at most `limit` from now, and not before `wait` is over
    /// or while a mouse button is down: the click that brought DiffCode back may be on a project.
    pub(super) fn reorder_projects(&mut self, wait: Duration, limit: Duration) {
        if self.orders_projects_by_hand() {
            self.reorder = None;
            return;
        }
        let now = Instant::now();
        // Coming to the front while the launch still reads: it has the time it was given.
        let end = self.reorder.map_or(now + limit, |r| r.end.max(now + limit));
        self.reorder = Some(Reorder { start: now + wait, end });
    }

    pub(super) fn step_project_order(&mut self, pressed: bool) {
        let Some(due) = self.reorder else { return };
        let now = Instant::now();
        if now >= due.start && !pressed && (now >= due.end || !self.projects.iter().any(|p| p.is_being_read())) {
            self.reorder = None;
            self.take_project_changes();
        }
    }

    /// When `step_project_order` is to be tried again.
    pub(super) fn project_order_deadline(&self) -> Option<Instant> {
        self.reorder.map(|r| r.start.max(Instant::now() + Duration::from_millis(50)))
    }

    /// The last change of every project as known now is what the list goes by from here on, and at the next launch.
    pub(super) fn take_project_changes(&mut self) {
        let known = &self.settings.project_changes;
        let taken: BTreeMap<String, f64> = self
            .projects
            .iter()
            .map(|p| {
                let key = project_tree::key(&p.url);
                let time = p.last_change.or_else(|| known.get(&key).copied()).unwrap_or(0.0);
                (key, time)
            })
            .collect();
        if taken != self.settings.project_changes {
            self.settings.project_changes = taken;
            self.settings.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::settings::Settings;
    use std::path::{Path, PathBuf};
    use std::process::Command;

    fn git(dir: &Path, time: i64, args: &[&str]) {
        let status = Command::new("git")
            .args(["-c", "user.name=Test Author", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false"])
            .args(args)
            .env("GIT_COMMITTER_DATE", format!("{time} +0000"))
            .env("GIT_AUTHOR_DATE", "100000000 +0000")
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(status.status.success(), "git {args:?}");
    }

    /// A repository whose one commit was made at `time`.
    fn repository(root: &Path, name: &str, time: i64) -> PathBuf {
        let dir = root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        git(&dir, time, &["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&dir, time, &["add", "-A"]);
        git(&dir, time, &["commit", "-q", "-m", "Start"]);
        dir
    }

    fn write(file: &Path, text: &str, time: u64) {
        std::fs::write(file, text).unwrap();
        let at = std::time::UNIX_EPOCH + Duration::from_secs(time);
        std::fs::File::options().write(true).open(file).unwrap().set_modified(at).unwrap();
    }

    fn app(root: &Path) -> App {
        App::new(Settings::load(&root.join("settings.ini")))
    }

    fn listed(app: &App) -> Vec<String> {
        let name = |p: &Path| p.file_name().unwrap().to_string_lossy().into_owned();
        app.project_lines()
            .iter()
            .map(|line| match line {
                project_tree::Line::Group { index, .. } => format!("[{}]", name(&app.settings.groups[*index])),
                project_tree::Line::Project(r) => format!("{}{}", "  ".repeat(r.depth), name(&app.projects[r.index].url)),
            })
            .collect()
    }

    /// Runs what the frames would until the order has been read again.
    fn settle(app: &mut App) {
        let end = Instant::now() + Duration::from_secs(15);
        while app.reorder.is_some() || app.projects.iter().any(|p| p.is_being_read()) {
            assert!(Instant::now() < end, "every project is looked at");
            app.tick();
            app.step_project_order(false);
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_repository_is_as_new_as_the_newest_thing_inside_it() {
        // 0 holds 2, which holds 3; 4 has not been looked at yet, and nor has 5, inside 1.
        let parents = [None, None, Some(0), Some(2), None, Some(1)];
        let changed = [Some(10.0), Some(20.0), Some(5.0), Some(30.0), None, None];
        assert_eq!(project_tree::recent_order(&changed, &parents), [4, 0, 2, 3, 1, 5]);
        assert_eq!(project_tree::recent_order(&[Some(7.0); 3], &[None; 3]), [0, 1, 2], "a tie keeps the list's order");
    }

    #[test]
    fn a_group_goes_where_the_newest_of_its_repositories_does() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = app(dir.path());
        let root = dir.path().join("g");
        for (path, time) in [("solo", 50.0), ("g/old", 1.0), ("last", 40.0), ("g/new", 2.0), ("g/new/inner", 60.0)] {
            let url = dir.path().join(path);
            app.settings.project_changes.insert(project_tree::key(&url), time);
            app.install(url);
        }
        app.settings.groups = vec![root.clone()];
        assert_eq!(listed(&app), ["solo", "[g]", "  old", "  new", "    inner", "last"]);
        assert!(app.can_move_project(app.projects[0].id, 1));
        app.settings.project_order = ProjectOrder::Recent;
        assert_eq!(listed(&app), ["[g]", "  new", "    inner", "  old", "solo", "last"]);
        assert!(!app.can_move_project(app.projects[0].id, 1), "nothing is moved by hand in this order");
        // What steps through the projects goes the same way, folded or not.
        app.settings.collapsed = vec![root];
        assert_eq!(listed(&app), ["[g]", "solo", "last"]);
        let ids: Vec<ProjectId> = [3, 4, 1, 0, 2].map(|i: usize| app.projects[i].id).to_vec();
        assert_eq!(app.projects_as_listed(), ids);
    }

    #[test]
    fn uncommitted_edits_count_as_well_as_the_last_commit() {
        let dir = tempfile::tempdir().unwrap();
        let early = repository(dir.path(), "early", 1_000_000_000);
        let edited = repository(dir.path(), "edited", 1_100_000_000);
        let late = repository(dir.path(), "late", 1_200_000_000);
        let mut app = app(dir.path());
        for url in [&early, &edited, &late] {
            app.install(url.clone());
        }
        app.set_project_order(ProjectOrder::Recent);
        settle(&mut app);
        assert_eq!(listed(&app), ["late", "edited", "early"]);
        assert_eq!(app.projects[0].last_change, Some(1_000_000_000.0));

        // A file edited, and a new one, neither committed; the list stays as it is until it is told to look again.
        write(&edited.join("a.txt"), "two\n", 1_300_000_000);
        write(&early.join("b.txt"), "new\n", 1_250_000_000);
        app.projects.iter_mut().for_each(|p| p.refresh());
        settle(&mut app);
        assert_eq!(app.projects[1].last_change, Some(1_300_000_000.0));
        assert_eq!(listed(&app), ["late", "edited", "early"], "nothing moves while DiffCode is in use");
        app.reorder_projects(Duration::from_millis(150), Duration::from_secs(2));
        app.step_project_order(false);
        assert_eq!(listed(&app), ["late", "edited", "early"], "nor under the click that brings it back");
        std::thread::sleep(Duration::from_millis(200));
        app.step_project_order(true);
        assert_eq!(listed(&app), ["late", "edited", "early"], "nor while the button is down");
        assert!(app.project_order_deadline().is_some());
        settle(&mut app);
        assert_eq!(listed(&app), ["edited", "early", "late"]);
        assert!(app.project_order_deadline().is_none());

        // Kept for the next launch, in the main window only.
        let read = Settings::load(&dir.path().join("settings.ini"));
        assert_eq!((read.project_order, &read.project_changes), (ProjectOrder::Recent, &app.settings.project_changes));
        assert_eq!(read.project_changes.len(), 3);

        // A file deleted: when its folder last changed, which is now. A date in the future counts as now.
        std::fs::remove_file(late.join("a.txt")).unwrap();
        write(&early.join("b.txt"), "three\n", 4_000_000_000);
        app.projects.iter_mut().for_each(|p| p.refresh());
        settle(&mut app);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
        assert!((app.projects[2].last_change.unwrap() - now).abs() < 60.0);
        assert!(app.projects[0].last_change.unwrap() <= now);

        app.set_project_order(ProjectOrder::Manual);
        assert_eq!(listed(&app), ["early", "edited", "late"]);
    }

    #[test]
    fn a_project_just_added_goes_first_until_the_list_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (repository(dir.path(), "a", 1_100_000_000), repository(dir.path(), "b", 1_000_000_000));
        let mut app = app(dir.path());
        app.settings.project_order = ProjectOrder::Recent;
        let id = app.install(b.clone());
        app.projects[0].refresh();
        settle(&mut app);
        app.take_project_changes();
        app.install(a);
        assert_eq!(listed(&app), ["a", "b"]);
        // Removed, nothing of it is kept.
        app.projects.retain(|p| p.id == id);
        app.take_project_changes();
        assert_eq!(app.settings.project_changes, BTreeMap::from([(project_tree::key(&b), 1_000_000_000.0)]));
    }
}
