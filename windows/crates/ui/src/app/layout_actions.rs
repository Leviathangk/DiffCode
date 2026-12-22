//! Which parts of the window show, and the floor plan that places them (#43).

use super::{ids, App};
use crate::core::lang::l;
use crate::geom::Rect;
use crate::layout::{self, Preset, Region, Solution};

impl App {
    /// The parts this window can show now: the list and the terminals need a project to show.
    pub fn available_regions(&self) -> Vec<Region> {
        let project = self.current_project().is_some() && !self.needs_missing_git();
        Region::ALL
            .into_iter()
            .filter(|r| match r {
                Region::Sidebar | Region::Viewer => true,
                Region::List => project,
                Region::Terminal => project && self.has_terminal(),
            })
            .collect()
    }

    /// The part's own switch.
    pub fn is_on(&self, region: Region) -> bool {
        match region {
            Region::Sidebar => self.sidebar_visible,
            Region::List => self.list_visible,
            Region::Viewer => self.viewer_visible,
            Region::Terminal => self.terminals.visible,
        }
    }

    /// What shows: the parts switched on that can show. Without a project (or git) the viewer's place holds the
    /// welcome or the notice, whatever its switch says; and a window never shows nothing.
    pub fn shown_regions(&self) -> Vec<Region> {
        let mut shown: Vec<Region> = self.available_regions().into_iter().filter(|r| self.is_on(*r)).collect();
        if (self.needs_missing_git() || self.current_project().is_none() || shown.is_empty()) && !shown.contains(&Region::Viewer) {
            shown.push(Region::Viewer);
        }
        shown
    }

    /// The plan with what shows, at a size where everything fits: what lies in which corner does not depend on how big
    /// the window is.
    pub fn layout_shape(&self) -> Solution {
        layout::solve(self.settings.layout, &self.shown_regions(), Rect::new(0.0, 0.0, 4000.0, 3000.0), &self.settings.sizes, layout::VIEWER_HEADER)
    }

    /// The part's header carries the switches: the viewer's, or with the viewer hidden, the top right one.
    pub fn hosts_switches(&self, region: Region) -> bool {
        self.folders.is_none() && self.layout_shape().switches_host() == Some(region)
    }

    /// The part's top edge is the window's, so its header lies in the top bar's row.
    pub fn is_at_top(&self, region: Region) -> bool {
        self.folders.is_none() && self.layout_shape().at_top(region)
    }

    /// The part's header reaches the window's top right corner, where the caption buttons are.
    pub fn is_top_right(&self, region: Region) -> bool {
        self.folders.is_none() && self.layout_shape().top_right() == Some(region)
    }

    // MARK: Switching

    /// A part's switch was clicked: shows or hides it. With Alt, shows that part alone, and a second Alt-click puts
    /// back what showed before.
    pub fn click_switch(&mut self, region: Region, alone: bool) {
        if alone {
            return self.show_alone(region);
        }
        match region {
            Region::Sidebar => self.toggle_sidebar(),
            Region::List => self.toggle_list(),
            Region::Viewer => self.toggle_viewer(),
            // A switch, unlike Alt+F12: a terminal on screen hides even when the keyboard is elsewhere.
            Region::Terminal => {
                if self.terminals.visible {
                    self.hide_terminals();
                } else {
                    self.toggle_terminal();
                }
            }
        }
    }

    /// The last part that shows stays: hiding it would leave the window empty.
    pub fn can_hide(&self, region: Region) -> bool {
        let shown = self.shown_regions();
        !shown.contains(&region) || shown.len() > 1
    }

    pub(super) fn refuse_hiding(&mut self) {
        self.show_toast(l("One part of the window always stays", "窗口里至少要留一块"));
    }

    pub fn toggle_viewer(&mut self) {
        if !self.available_regions().contains(&Region::List) {
            return;
        }
        if self.viewer_visible {
            if !self.can_hide(Region::Viewer) {
                return self.refuse_hiding();
            }
            let had_focus = self.viewer_has_focus();
            self.panels_before_maximize = None;
            self.viewer_visible = false;
            if had_focus {
                self.focus_after_hiding();
            }
        } else {
            self.viewer_visible = true;
        }
    }

    /// The last part that showed went away by itself (its last terminal was closed): the viewer comes back.
    pub fn ensure_something_shows(&mut self) {
        if !self.available_regions().into_iter().any(|r| self.is_on(r)) {
            self.viewer_visible = true;
        }
    }

    pub fn hide_terminals(&mut self) {
        if !self.can_hide(Region::Terminal) {
            return self.refuse_hiding();
        }
        self.hide_terminal();
    }

    /// Shows the viewer if it was hidden, as picking a file to look at does (Enter or a double-click in a list).
    pub fn reveal_viewer(&mut self) {
        self.viewer_visible = true;
    }

    /// Only this part shows (Alt-click on its switch); again, and what showed before comes back.
    pub fn show_alone(&mut self, region: Region) {
        if !self.available_regions().contains(&region) {
            return;
        }
        let shown = self.shown_regions();
        if shown == [region] {
            let back = self.panels_before_maximize.take().unwrap_or_else(|| self.available_regions());
            self.apply(&back);
        } else {
            self.panels_before_maximize = Some(shown);
            self.apply(&[region]);
        }
    }

    /// Ctrl+Shift+F12: the viewer alone, and back.
    pub fn toggle_maximize_viewer(&mut self) {
        self.show_alone(Region::Viewer);
    }

    fn apply(&mut self, regions: &[Region]) {
        let had_focus = self.keyboard_region();
        self.sidebar_visible = regions.contains(&Region::Sidebar);
        self.list_visible = regions.contains(&Region::List);
        self.viewer_visible = regions.contains(&Region::Viewer);
        self.terminals.visible = regions.contains(&Region::Terminal);
        // Brought back without taking the keyboard, with a shell if the project has none yet.
        if regions.contains(&Region::Terminal) {
            if let Some(project) = self.selected.filter(|p| !self.terminals.has_sessions(*p)) {
                self.open_terminal_with(project, None, false);
            }
        }
        if had_focus.is_some_and(|r| !regions.contains(&r)) {
            self.focus_after_hiding();
        }
    }

    /// Lays the window out by another floor plan. Every window follows the next time it starts: the plan is one
    /// setting.
    pub fn set_layout(&mut self, preset: Preset) {
        if self.settings.layout == preset {
            return;
        }
        self.settings.layout = preset;
        self.settings.save();
    }

    /// Remembers what shows, so the window comes back that way.
    pub(super) fn remember_parts(&mut self) {
        let s = &self.settings;
        if (s.sidebar_visible, s.list_visible, s.viewer_visible) != (self.sidebar_visible, self.list_visible, self.viewer_visible) {
            self.settings.sidebar_visible = self.sidebar_visible;
            self.settings.list_visible = self.list_visible;
            self.settings.viewer_visible = self.viewer_visible;
            self.settings.save();
        }
    }

    // MARK: Focus

    /// The part the keyboard is in, as far as it can tell.
    pub fn keyboard_region(&self) -> Option<Region> {
        if self.viewer_has_focus() {
            return Some(Region::Viewer);
        }
        if self.terminal_has_focus() {
            return Some(Region::Terminal);
        }
        match self.focus {
            Some(f) if f == ids::tree() || f == ids::projects() => Some(Region::Sidebar),
            Some(f) if f == ids::list() || f == ids::log_files() => Some(Region::List),
            _ => None,
        }
    }

    /// A part with the keyboard was hidden: the keyboard goes to what shows, the viewer first.
    pub fn focus_after_hiding(&mut self) {
        if self.is_comparison_window() {
            self.focus_request = Some(ids::canvas());
            return;
        }
        let shown = self.shown_regions();
        if shown.contains(&Region::Viewer) && self.viewer_visible {
            self.focus_viewer();
        } else if shown.contains(&Region::List) {
            self.focus_list();
        } else if shown.contains(&Region::Sidebar) && self.current_project().is_some() {
            self.focus_tree();
        } else if let Some(id) = shown.contains(&Region::Terminal).then(|| self.selected.and_then(|p| self.active_terminal(p))).flatten() {
            self.focus_terminal_session(id);
        } else {
            self.focus_request = None;
        }
    }
}
