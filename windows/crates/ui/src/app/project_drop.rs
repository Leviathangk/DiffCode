//! Where a project or a group dragged in the projects' list goes: among the others, across the divider above the less used
//! (#64), into a group or out of one (#180).

use super::project::ProjectId;

/// What a row of the list is to a drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    /// A group's own row: which group, and the first project in it.
    Group(usize, ProjectId),
    /// A project's, and the group it is in.
    Project(ProjectId, Option<usize>),
    /// One under a project.
    Under,
}

impl Spot {
    /// The project a drop above the row goes before.
    fn first(self) -> Option<ProjectId> {
        match self {
            Spot::Group(_, id) | Spot::Project(id, _) => Some(id),
            Spot::Under => None,
        }
    }

    fn is_top_level(self) -> bool {
        matches!(self, Spot::Group(..) | Spot::Project(_, None))
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Slot {
    pub top: f32,
    /// Below the divider.
    pub aside: bool,
    pub spot: Spot,
}

/// The rows' places in the list's content.
#[derive(Clone, Debug, Default)]
pub struct Rows {
    pub slots: Vec<Slot>,
    /// A row's height, and the room between two.
    pub height: f32,
    pub spacing: f32,
    /// The top of the divider, and whether what is below it is folded away: then the first project there.
    pub divider: Option<f32>,
    pub folded: bool,
    pub first_aside: Option<ProjectId>,
    /// Below the last row.
    pub end: f32,
}

/// Where a drop goes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Drop {
    /// The group it goes in; None for none.
    pub group: Option<usize>,
    /// The project it goes before; None: the end of the group, or of its part of the list.
    pub before: Option<ProjectId>,
    pub aside: bool,
    /// The line that shows the place, in the list's content. Without one, the group's row is lit, or the divider.
    pub line: Option<f32>,
}

impl Rows {
    /// Where a drop at `y` goes: before the row whose upper half it is in, after the one whose lower half it is in, and in
    /// the group that one is in if it `takes` what is dragged; onto a group's row, at the group's end. Past the last row it
    /// is in no group. A group dragged goes in none, and past the others whole.
    pub fn drop_at(&self, y: f32, takes: impl Fn(usize) -> bool) -> Drop {
        let aside = self.divider.is_some_and(|d| y >= d);
        let part: Vec<Slot> = self.slots.iter().filter(|s| s.aside == aside).copied().collect();
        if aside && (self.folded || part.is_empty()) {
            return Drop { group: None, before: self.first_aside.filter(|_| self.folded), aside, line: None };
        }
        let end = if aside { self.end } else { self.divider.unwrap_or(self.end) };
        // In `group`, before the project of the row `at`, or at the end of the list or its part.
        let before = |at: Option<usize>, group: Option<usize>| Drop {
            group,
            before: at.and_then(|i| part[i].spot.first()),
            aside,
            line: Some(at.map_or(end, |i| part[i].top) - self.spacing / 2.0),
        };
        let Some(i) = part.iter().rposition(|s| s.top <= y) else { return before((!part.is_empty()).then_some(0), None) };
        let deep = (y - part[i].top) / self.height;
        // Past the last row, or nearly: out of the group that one is in.
        if i + 1 == part.len() && deep > 0.75 {
            return before(None, None);
        }
        let next = |i: usize| (i + 1..part.len()).find(|j| part[*j].spot.is_top_level());
        let after_in = |i: usize, group: usize| {
            let j = (i + 1..part.len()).find(|j| part[*j].spot != Spot::Under);
            let sibling = j.filter(|j| matches!(part[*j].spot, Spot::Project(_, Some(g)) if g == group));
            Drop { before: sibling.and_then(|j| part[j].spot.first()), ..before(j, Some(group)) }
        };
        match part[i].spot {
            Spot::Group(g, _) if takes(g) && deep >= 0.25 => Drop { group: Some(g), before: None, aside, line: None },
            Spot::Project(_, Some(g)) if takes(g) => {
                if deep < 0.5 { before(Some(i), Some(g)) } else { after_in(i, g) }
            }
            spot if spot.is_top_level() && deep < 0.5 => before(Some(i), None),
            Spot::Under => match (0..i).rev().map(|j| part[j].spot).find(|s| *s != Spot::Under) {
                Some(Spot::Project(_, Some(g))) if takes(g) => after_in(i, g),
                _ => before(next(i), None),
            },
            _ => before(next(i), None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROW: f32 = 40.0;
    const STEP: f32 = 42.0;

    /// Rows 40 high with 2 between them: those above the divider, then those below it.
    fn rows(kept: &[Spot], aside: &[Spot]) -> Rows {
        let mut rows = Rows { height: ROW, spacing: 2.0, ..Rows::default() };
        let mut top = 0.0;
        for spot in kept {
            rows.slots.push(Slot { top, aside: false, spot: *spot });
            top += STEP;
        }
        rows.divider = Some(top);
        top += 26.0;
        for spot in aside {
            rows.slots.push(Slot { top, aside: true, spot: *spot });
            top += STEP;
        }
        rows.end = top;
        rows
    }

    /// What it goes before and the group it goes in, for a drop so many rows down.
    fn at(rows: &Rows, y: f32, takes: impl Fn(usize) -> bool) -> (Option<ProjectId>, Option<usize>) {
        let drop = rows.drop_at(y * STEP, takes);
        (drop.before, drop.group)
    }

    #[test]
    fn a_drop_goes_before_the_row_whose_middle_is_past() {
        let mut rows = rows(&[Spot::Project(1, None), Spot::Project(2, None)], &[Spot::Project(3, None), Spot::Under, Spot::Project(4, None)]);
        let none = |_| false;
        assert_eq!(rows.drop_at(-3.0, none), Drop { group: None, before: Some(1), aside: false, line: Some(-1.0) });
        assert_eq!(rows.drop_at(5.0, none).before, Some(1));
        assert_eq!(rows.drop_at(ROW * 0.6, none).before, Some(2));
        let end = rows.drop_at(STEP * 2.0 - 1.0, none);
        assert_eq!(end, Drop { group: None, before: None, aside: false, line: Some(STEP * 2.0 - 1.0) }, "the end of the part above");
        let below = STEP * 2.0 + 26.0;
        assert_eq!(rows.drop_at(below + 2.0, none), Drop { group: None, before: Some(3), aside: true, line: Some(below - 1.0) });
        // A row under another is no place to drop: past it comes the next one at the top level.
        assert_eq!(rows.drop_at(below + STEP + 5.0, none).before, Some(4));
        assert_eq!(rows.drop_at(below + STEP * 2.0 + ROW * 0.6, none).before, None);

        // Onto the divider with the less used folded away: first among them. With none there: the first of them.
        rows.folded = true;
        rows.first_aside = Some(3);
        rows.slots.truncate(2);
        assert_eq!(rows.drop_at(STEP * 2.0 + 4.0, none), Drop { group: None, before: Some(3), aside: true, line: None });
        (rows.folded, rows.first_aside) = (false, None);
        assert_eq!(rows.drop_at(STEP * 2.0 + 4.0, none), Drop { group: None, before: None, aside: true, line: None });
    }

    /// 0: a project; 1: a group that takes it, with 2 (and what is under it) and 3; 4: a group it is no part of, with 5; 6.
    #[test]
    fn a_project_goes_into_a_group_and_out_of_it() {
        let list = rows(
            &[
                Spot::Project(10, None),
                Spot::Group(0, 12),
                Spot::Project(12, Some(0)),
                Spot::Under,
                Spot::Project(13, Some(0)),
                Spot::Group(1, 15),
                Spot::Project(15, Some(1)),
                Spot::Project(16, None),
            ],
            &[],
        );
        let own = |g: usize| g == 0;
        // Onto the group's row: at its end, which the row lit shows. At its very top: before the group.
        assert_eq!(list.drop_at(STEP * 1.5, own), Drop { group: Some(0), before: None, aside: false, line: None });
        assert_eq!(at(&list, 1.1, own), (Some(12), None));
        // Among its projects: before one, or after it and what is under it.
        assert_eq!(at(&list, 2.2, own), (Some(12), Some(0)));
        assert_eq!(at(&list, 2.7, own), (Some(13), Some(0)));
        assert_eq!(at(&list, 3.3, own), (Some(13), Some(0)));
        // After the last: at the end, its line above the next row.
        let end = list.drop_at(STEP * 4.8, own);
        assert_eq!(end, Drop { group: Some(0), before: None, aside: false, line: Some(STEP * 5.0 - 1.0) });
        // A group that does not take it is passed whole.
        assert_eq!(at(&list, 5.3, own), (Some(15), None));
        assert_eq!(at(&list, 5.7, own), (Some(16), None));
        assert_eq!(at(&list, 6.2, own), (Some(16), None));
        assert_eq!(at(&list, 7.2, own), (Some(16), None));
        assert_eq!(at(&list, 7.7, own), (None, None));
        // So is every group when a group is dragged.
        assert_eq!(at(&list, 1.7, |_| false), (Some(15), None));
        assert_eq!(at(&list, 4.2, |_| false), (Some(15), None));
    }

    /// With a group last in the list, the end of the list is still to be reached: past its last row.
    #[test]
    fn below_a_group_that_is_last_is_out_of_it() {
        let open = rows(&[Spot::Group(0, 1), Spot::Project(1, Some(0))], &[]);
        let own = |_| true;
        assert_eq!(at(&open, 1.6, own), (None, Some(0)));
        assert_eq!(open.drop_at(STEP * 1.9, own), Drop { group: None, before: None, aside: false, line: Some(STEP * 2.0 - 1.0) });
        let folded = rows(&[Spot::Group(0, 1)], &[]);
        assert_eq!(at(&folded, 0.5, own), (None, Some(0)));
        assert_eq!(at(&folded, 0.9, own), (None, None));
        // Nothing above the divider at all.
        assert_eq!(rows(&[], &[Spot::Project(1, None)]).drop_at(-1.0, own), Drop { group: None, before: None, aside: false, line: Some(-1.0) });
    }
}
