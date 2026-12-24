//! The projects as a tree: a repository inside another one listed sits under it, and so does a linked work tree
//! under its repository, wherever its folder is. Worked out from the paths and from what git says of work trees,
//! so the list stays a plain list of folders and nothing has to be kept in step.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    /// Where the project is in the list the rows were made from.
    pub index: usize,
    pub depth: usize,
    pub has_children: bool,
    /// The project it sits under, if any (an index like `index`).
    pub parent: Option<usize>,
}

/// A path as compared here: one kind of slash, none at the end, and no difference of case (Windows has none).
pub fn key(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn inside(path: &str, folder: &str) -> bool {
    path.len() > folder.len() + 1 && path.starts_with(folder) && path.as_bytes()[folder.len()] == b'/'
}

/// For each path, the index of the nearest listed folder that contains it; a work tree's repository (`owners`, by
/// index) comes before where its folder is.
pub fn parents(keys: &[String], owners: &[Option<usize>]) -> Vec<Option<usize>> {
    (0..keys.len())
        .map(|i| match owners.get(i).copied().flatten() {
            Some(owner) if owner != i => Some(owner),
            _ => (0..keys.len()).filter(|j| *j != i && inside(&keys[i], &keys[*j])).max_by_key(|j| keys[*j].len()),
        })
        .collect()
}

/// The rows to show, top to bottom: each project followed by its work trees and then the repositories inside it.
/// What is inside a collapsed project is left out.
pub fn rows(keys: &[String], owners: &[Option<usize>], collapsed: &[String]) -> Vec<Row> {
    rows_in(keys, owners, collapsed, None)
}

/// As `rows`; `order`: the indices in the order to list them at each level, instead of the list's own (#142).
pub fn rows_in(keys: &[String], owners: &[Option<usize>], collapsed: &[String], order: Option<&[usize]>) -> Vec<Row> {
    rows_kept(keys, owners, &parents(keys, owners), collapsed, &vec![true; keys.len()], order)
}

/// The order in which `rows_in` lists projects by their last change: the newest first, a repository or a group being as new
/// as the newest thing inside it. `changed`: seconds since 1970, None for one that has not been looked at yet; at the top
/// level that is one just added, which goes first. Ties keep the list's own order.
pub fn recent_order(changed: &[Option<f64>], parents: &[Option<usize>]) -> Vec<usize> {
    let own: Vec<f64> = (0..parents.len()).map(|i| changed[i].unwrap_or(if parents[i].is_none() { f64::INFINITY } else { 0.0 })).collect();
    let mut latest = own.clone();
    for (i, time) in own.iter().enumerate() {
        for up in ancestors(i, parents) {
            latest[up] = latest[up].max(*time);
        }
    }
    let mut order: Vec<usize> = (0..parents.len()).collect();
    order.sort_by(|a, b| latest[*b].total_cmp(&latest[*a]));
    order
}

/// The rows of the projects `kept` leaves, each under the nearest of its parents, which must be kept too. A row has
/// children when a kept project is inside it.
fn rows_kept(
    keys: &[String],
    owners: &[Option<usize>],
    parents: &[Option<usize>],
    collapsed: &[String],
    kept: &[bool],
    order: Option<&[usize]>,
) -> Vec<Row> {
    type Ctx<'a> = (&'a [String], &'a [Option<usize>], &'a [Option<usize>], &'a [String], &'a [usize]);
    fn add(index: usize, depth: usize, ctx: Ctx, rows: &mut Vec<Row>) {
        let (keys, parents, owners, collapsed, listed) = ctx;
        // A repository's own work trees first, then the repositories inside it; each kind in the list's order.
        let is_worktree = |i: &usize| owners.get(*i).copied().flatten().is_some();
        let inside: Vec<usize> = listed.iter().copied().filter(|i| parents[*i] == Some(index)).collect();
        let children: Vec<usize> =
            inside.iter().copied().filter(|i| is_worktree(i)).chain(inside.iter().copied().filter(|i| !is_worktree(i))).collect();
        rows.push(Row { index, depth, has_children: !children.is_empty(), parent: parents[index] });
        if collapsed.contains(&keys[index]) {
            return;
        }
        for child in children {
            add(child, depth + 1, ctx, rows);
        }
    }
    let own: Vec<usize> = (0..keys.len()).collect();
    let listed: Vec<usize> = order.unwrap_or(&own).iter().copied().filter(|i| kept[*i]).collect();
    let mut rows = Vec::new();
    for root in listed.iter().copied().filter(|i| parents[*i].is_none()) {
        add(root, 0, (keys, parents, owners, collapsed, &listed), &mut rows);
    }
    rows
}

/// The rows a search leaves: the projects `found` picks, each with the projects above it so that it shows in its
/// place. What the list has folded is open meanwhile (#132): `collapsed` is what was folded during the search, and a
/// row has an arrow when a project found, or one above a project found, is inside it.
pub fn rows_matching(
    keys: &[String],
    owners: &[Option<usize>],
    found: impl Fn(usize) -> bool,
    collapsed: &[String],
    order: Option<&[usize]>,
) -> Vec<Row> {
    let parents = parents(keys, owners);
    let mut kept = vec![false; keys.len()];
    for i in (0..keys.len()).filter(|i| found(*i)) {
        kept[i] = true;
        for up in ancestors(i, &parents) {
            kept[up] = true;
        }
    }
    rows_kept(keys, owners, &parents, collapsed, &kept, order)
}

/// The keys of the lines that can fold (#132): the groups (by `groups`), and the projects with others under them.
pub fn foldable_keys(lines: &[Line], keys: &[String], groups: &[String]) -> HashSet<String> {
    lines
        .iter()
        .filter_map(|line| match line {
            Line::Group { index, .. } => groups.get(*index).cloned(),
            Line::Project(r) => r.has_children.then(|| keys[r.index].clone()),
        })
        .collect()
}

/// Where the words of `query` are in `name` (#132), to mark them: the byte offset of every character of the first
/// place of each word, whatever the case, in order.
pub fn match_positions(name: &str, query: &str) -> Vec<usize> {
    let chars: Vec<(usize, char)> = name.char_indices().collect();
    let same = |a: char, b: char| a == b || a.to_lowercase().eq(b.to_lowercase());
    let mut positions = Vec::new();
    for word in query.split_whitespace() {
        let word: Vec<char> = word.chars().collect();
        let start = (0..chars.len()).find(|&s| s + word.len() <= chars.len() && word.iter().enumerate().all(|(k, w)| same(chars[s + k].1, *w)));
        if let Some(start) = start {
            positions.extend(chars[start..start + word.len()].iter().map(|(at, _)| *at));
        }
    }
    positions.sort_unstable();
    positions.dedup();
    positions
}

/// Whether text typed in the projects' list starts a search there (#132): something one could type in a name, not a
/// space, a tab or a control character.
pub fn opens_search(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| !c.is_whitespace() && !c.is_control())
}

/// Whether every word of `query` is in one of `names`, whatever the case.
pub fn matches(names: &[&str], query: &str) -> bool {
    let names: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
    query.split_whitespace().all(|word| {
        let word = word.to_lowercase();
        names.iter().any(|n| n.contains(&word))
    })
}

// Groups.

/// What the key of a group of the user's own (#180) starts with. No folder's does.
pub const OWN_GROUP: &str = "own:";

/// Whether a group is one of the user's own, by its key, and not a folder.
pub fn is_own_group(key: &str) -> bool {
    key.starts_with(OWN_GROUP)
}

/// The groups of the list: folders that are no repositories themselves (#32), which hold the projects inside them, and
/// the user's own (#180), which hold those put in them.
#[derive(Clone, Debug, Default)]
pub struct Groups<'a> {
    pub keys: Vec<String>,
    /// Where the user put projects, by their keys: in a group (its key), or in none (empty) for one inside a group's
    /// folder. The others are where their folder is.
    pub chosen: Option<&'a BTreeMap<String, String>>,
}

impl Groups<'_> {
    /// The group a project at the top level is in (an index in `keys`).
    pub fn of(&self, key: &str) -> Option<usize> {
        match self.chosen.and_then(|c| c.get(key)) {
            Some(none) if none.is_empty() => None,
            // Put in a group that is gone: as if it never had been.
            Some(group) => self.keys.iter().position(|g| g == group).or_else(|| self.folder_of(key)),
            None => self.folder_of(key),
        }
    }

    /// The nearest group's folder that holds the project, wherever the user put it.
    pub fn folder_of(&self, key: &str) -> Option<usize> {
        (0..self.keys.len()).filter(|g| inside(key, &self.keys[*g])).max_by_key(|g| self.keys[*g].len())
    }

    /// As `of`, by the group's key.
    pub fn key_of(&self, key: &str) -> Option<String> {
        self.of(key).map(|g| self.keys[g].clone())
    }
}

/// A line of the projects' list: a group, or a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// `index` in the groups' list; `members`, the projects at the top level inside it (indices), in order.
    Group { index: usize, members: Vec<usize> },
    Project(Row),
}

/// The rows with the groups among them: each group where the first of its projects is, with all its projects (and
/// what is under them) after it, one level in; nothing of a collapsed group. A group with no project in it is not
/// shown, and nor is one inside a repository listed: its repositories sit under that one.
pub fn lines(rows: &[Row], keys: &[String], groups: &Groups, collapsed: &[String]) -> Vec<Line> {
    // Each top-level row with what follows it until the next one.
    let mut blocks: Vec<Vec<Row>> = Vec::new();
    for row in rows {
        match blocks.last_mut() {
            Some(block) if row.depth > 0 => block.push(*row),
            _ => blocks.push(vec![*row]),
        }
    }
    let owner: Vec<Option<usize>> = blocks.iter().map(|b| if b[0].depth == 0 { groups.of(&keys[b[0].index]) } else { None }).collect();
    let mut lines = Vec::new();
    let mut shown = Vec::new();
    for (position, block) in blocks.iter().enumerate() {
        let Some(index) = owner[position] else {
            lines.extend(block.iter().map(|r| Line::Project(*r)));
            continue;
        };
        if shown.contains(&index) {
            continue;
        }
        shown.push(index);
        let members: Vec<usize> = (0..blocks.len()).filter(|b| owner[*b] == Some(index)).collect();
        lines.push(Line::Group { index, members: members.iter().map(|b| blocks[*b][0].index).collect() });
        if collapsed.contains(&groups.keys[index]) {
            continue;
        }
        for member in members {
            lines.extend(blocks[member].iter().map(|r| Line::Project(Row { depth: r.depth + 1, ..*r })));
        }
    }
    lines
}

/// The lines in two parts (#64): the blocks (a top-level project or a group, with all that is under it) that are not
/// set aside, then those that are, each part in the list's order.
pub fn sections(lines: Vec<Line>, set_aside: impl Fn(&Line) -> bool) -> (Vec<Line>, Vec<Line>) {
    let (mut kept, mut aside) = (Vec::new(), Vec::new());
    let mut into_aside = false;
    for line in lines {
        if top_level(&line) {
            into_aside = set_aside(&line);
        }
        if into_aside { aside.push(line) } else { kept.push(line) }
    }
    (kept, aside)
}

/// Whether a line starts a block: a group, or a project at the top level.
pub fn top_level(line: &Line) -> bool {
    match line {
        Line::Group { .. } => true,
        Line::Project(r) => r.depth == 0,
    }
}

/// The projects above one, nearest first.
pub fn ancestors(index: usize, parents: &[Option<usize>]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut at = parents[index];
    while let Some(up) = at {
        if found.len() > parents.len() {
            break;
        }
        found.push(up);
        at = parents[up];
    }
    found
}

/// Everything under a project, however deep (indices), given each one's parent.
pub fn descendants(index: usize, parents: &[Option<usize>]) -> Vec<usize> {
    (0..parents.len()).filter(|i| ancestors(*i, parents).contains(&index)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Vec<String> {
        ["C:\\w\\ws", "C:\\w\\other", "C:\\w\\WS\\api", "C:\\w\\ws\\web", "C:\\w\\ws\\api\\services\\core", "C:\\w\\ws-2"]
            .iter()
            .map(|p| key(Path::new(p)))
            .collect()
    }

    #[test]
    fn a_repository_inside_another_sits_under_it() {
        let keys = keys();
        // A name that merely starts the same is no parent, and the nearest folder is.
        assert_eq!(parents(&keys, &[]), vec![None, None, Some(0), Some(0), Some(2), None]);
        let shown: Vec<(usize, usize)> = rows(&keys, &[], &[]).iter().map(|r| (r.index, r.depth)).collect();
        assert_eq!(shown, vec![(0, 0), (2, 1), (4, 2), (3, 1), (1, 0), (5, 0)]);
    }

    #[test]
    fn a_collapsed_project_hides_what_is_inside() {
        let keys = keys();
        let shown = |collapsed: &[&str]| -> Vec<usize> {
            let collapsed: Vec<String> = collapsed.iter().map(|p| key(Path::new(p))).collect();
            rows(&keys, &[], &collapsed).iter().map(|r| r.index).collect()
        };
        assert_eq!(shown(&["C:\\w\\ws\\api"]), vec![0, 2, 3, 1, 5]);
        assert_eq!(shown(&["C:\\w\\ws"]), vec![0, 1, 5]);
        assert!(rows(&keys, &[], &[key(Path::new("C:\\w\\ws"))])[0].has_children);
        assert_eq!(descendants(0, &parents(&keys, &[])), vec![2, 3, 4]);
        assert_eq!(ancestors(4, &parents(&keys, &[])), vec![2, 0]);
    }

    /// A search shows the projects found where they are, under the projects above them, folded or not.
    #[test]
    fn a_search_shows_what_it_finds_in_its_place() {
        let keys = keys();
        let shown: Vec<(usize, usize)> = rows_matching(&keys, &[], |i| i == 4 || i == 5, &[], None).iter().map(|r| (r.index, r.depth)).collect();
        assert_eq!(shown, vec![(0, 0), (2, 1), (4, 2), (5, 0)]);
        assert!(rows_matching(&keys, &[], |_| false, &[], None).is_empty());
    }

    /// The arrows stay while searching (#132), for what is still under a row: a project found with nothing found
    /// inside it has none. Folding during the search hides what is under the row, and nothing else.
    #[test]
    fn a_search_keeps_its_arrows_and_folds_on_its_own() {
        let keys = keys();
        let shown = |found: &[usize], collapsed: &[usize]| -> Vec<(usize, usize, bool)> {
            let collapsed: Vec<String> = collapsed.iter().map(|i| keys[*i].clone()).collect();
            rows_matching(&keys, &[], |i| found.contains(&i), &collapsed, None).iter().map(|r| (r.index, r.depth, r.has_children)).collect()
        };
        assert_eq!(shown(&[4, 5], &[]), vec![(0, 0, true), (2, 1, true), (4, 2, false), (5, 0, false)]);
        assert_eq!(shown(&[4, 5], &[2]), vec![(0, 0, true), (2, 1, true), (5, 0, false)]);
        // "api" found alone: nothing found is inside it, so it has nothing to fold.
        assert_eq!(shown(&[2], &[]), vec![(0, 0, true), (2, 1, false)]);
        assert_eq!(shown(&[2], &[0]), vec![(0, 0, true)]);
        let lines: Vec<Line> = rows(&keys, &[], &[]).into_iter().map(Line::Project).collect();
        let mut foldable: Vec<String> = foldable_keys(&lines, &keys, &[]).into_iter().collect();
        foldable.sort();
        assert_eq!(foldable, vec![keys[0].clone(), keys[2].clone()]);
    }

    #[test]
    fn the_words_found_are_marked_in_the_name() {
        let marked = |name: &str, query: &str| -> String {
            let at = match_positions(name, query);
            name.char_indices().map(|(i, c)| if at.contains(&i) { c.to_ascii_uppercase() } else { c }).collect()
        };
        assert_eq!(marked("belray-market", "MAR bel"), "BELray-MARket");
        assert_eq!(marked("belray-market", "mark ark"), "belray-MARKet");
        assert_eq!(marked("core", "web"), "core");
        assert_eq!(marked("core", ""), "core");
        // Byte offsets, for names that are not ASCII.
        assert_eq!(match_positions("我的app", "APP"), vec![6, 7, 8]);
        assert_eq!(match_positions("我的app", "的"), vec![3]);
    }

    #[test]
    fn only_text_to_type_opens_the_search() {
        assert!(opens_search("a"));
        assert!(opens_search("A"));
        assert!(opens_search("中"));
        assert!(opens_search("-"));
        assert!(!opens_search(" "));
        assert!(!opens_search("\t"));
        assert!(!opens_search("\r"));
        assert!(!opens_search("\u{7f}"));
        assert!(!opens_search("\u{1b}"));
        assert!(!opens_search(""));
    }

    #[test]
    fn a_search_finds_every_word_whatever_its_case() {
        assert!(matches(&["belray-market"], "Market"));
        assert!(matches(&["belray-market"], "bel mar"));
        assert!(!matches(&["belray-market"], "bel core"));
        // The words may be in different names: the folder's, and the path under its parent.
        assert!(matches(&["core", "services/core"], "services core"));
        assert!(matches(&["any"], "  "));
    }

    /// Below the divider (#64) a block goes whole: a project with the repositories inside it, a group with its own.
    #[test]
    fn a_block_set_aside_goes_below_the_divider_whole() {
        let keys = keys();
        let groups = vec![key(Path::new("C:\\w"))];
        let plain = lines(&rows(&keys, &[], &[]), &keys, &Groups::default(), &[]);
        let top = |line: &Line| match line {
            Line::Project(r) => keys[r.index].clone(),
            Line::Group { index, .. } => groups[*index].clone(),
        };
        let aside = [keys[0].clone()];
        let (kept, below) = sections(plain.clone(), |l| aside.contains(&top(l)));
        let index = |ls: &[Line]| ls.iter().map(|l| if let Line::Project(r) = l { r.index } else { 99 }).collect::<Vec<_>>();
        assert_eq!(index(&kept), vec![1, 5]);
        assert_eq!(index(&below), vec![0, 2, 4, 3]);
        assert!(sections(plain.clone(), |_| false).1.is_empty());
        // A group and everything in it.
        let grouped = lines(&rows(&keys, &[], &[]), &keys, &Groups { keys: groups.clone(), chosen: None }, &[]);
        let (kept, below) = sections(grouped.clone(), |l| matches!(l, Line::Group { .. }));
        assert!(kept.is_empty());
        assert_eq!(below.len(), grouped.len());
        assert!(top_level(&below[0]) && below[1..].iter().all(|l| !top_level(l)));
    }

    /// A plain folder the user added groups the repositories in it, wherever they are in the list, one level in; a
    /// repository inside another stays under that one.
    #[test]
    fn a_group_holds_the_repositories_in_its_folder() {
        let k = |p: &str| key(Path::new(p));
        let keys: Vec<String> = ["C:\\g\\app", "C:\\solo", "C:\\G\\svc\\user", "C:\\g\\app\\plugin", "C:\\g-2\\x", "C:\\mono", "C:\\mono\\pkgs\\a"]
            .iter()
            .map(|p| k(p))
            .collect();
        let groups = Groups { keys: vec![k("C:\\g"), k("C:\\mono\\pkgs"), k("C:\\empty")], chosen: None };
        let shown = |collapsed: &[String]| -> Vec<String> {
            let rows = rows(&keys, &[], collapsed);
            lines(&rows, &keys, &groups, collapsed)
                .into_iter()
                .map(|line| match line {
                    Line::Group { index, members } => format!("[{index}] {members:?}"),
                    Line::Project(r) => format!("{}{}", "  ".repeat(r.depth), r.index),
                })
                .collect()
        };
        assert_eq!(shown(&[]), vec!["[0] [0, 2]", "  0", "    3", "  2", "1", "4", "5", "  6"]);
        assert_eq!(shown(&[k("C:\\g")]), vec!["[0] [0, 2]", "1", "4", "5", "  6"]);
        assert_eq!(shown(&[k("C:\\g\\app")]), vec!["[0] [0, 2]", "  0", "  2", "1", "4", "5", "  6"]);
        let nested = Groups { keys: vec![k("C:\\g"), k("C:\\g\\svc")], chosen: None };
        assert_eq!(nested.of(&k("C:\\g\\svc\\user")), Some(1), "the nearest folder");
        assert_eq!(groups.of(&k("C:\\g-2\\x")), None);
    }

    /// A group of the user's own (#180) holds the projects put in it, whatever folder they are in; one taken out of its
    /// folder's group is in none.
    #[test]
    fn a_group_of_the_users_own_holds_those_put_in_it() {
        let k = |p: &str| key(Path::new(p));
        let keys: Vec<String> = ["C:\\g\\app", "C:\\solo", "C:\\g\\web", "D:\\other", "C:\\g\\docs", "C:\\solo\\plugin"].iter().map(|p| k(p)).collect();
        let chosen: BTreeMap<String, String> = [(&keys[1], "own:1"), (&keys[2], "own:1"), (&keys[3], "own:gone"), (&keys[4], "")]
            .into_iter()
            .map(|(project, group)| (project.clone(), group.to_string()))
            .collect();
        let groups = Groups { keys: vec![k("C:\\g"), "own:1".into()], chosen: Some(&chosen) };
        let shown = |collapsed: &[String]| -> Vec<String> {
            lines(&rows(&keys, &[], collapsed), &keys, &groups, collapsed)
                .into_iter()
                .map(|line| match line {
                    Line::Group { index, members } => format!("[{index}] {members:?}"),
                    Line::Project(r) => format!("{}{}", "  ".repeat(r.depth), r.index),
                })
                .collect()
        };
        assert_eq!(shown(&[]), vec!["[0] [0]", "  0", "[1] [1, 2]", "  1", "    5", "  2", "3", "4"]);
        assert_eq!(shown(&["own:1".into()]), vec!["[0] [0]", "  0", "[1] [1, 2]", "3", "4"]);
        assert_eq!((groups.of(&keys[2]), groups.folder_of(&keys[2])), (Some(1), Some(0)));
        assert!(is_own_group("own:1") && !is_own_group(&k("C:\\own")));
    }

    /// A linked work tree sits under its repository wherever its folder is: beside it, or inside another project.
    #[test]
    fn a_work_tree_sits_under_its_repository() {
        let keys: Vec<String> = ["C:\\w\\ws", "C:\\w\\ws\\api", "D:\\elsewhere\\fix", "C:\\w\\ws\\api\\.claude\\worktrees\\task"]
            .iter()
            .map(|p| key(Path::new(p)))
            .collect();
        let owners = [None, None, Some(1), Some(0)];
        assert_eq!(parents(&keys, &owners), vec![None, Some(0), Some(1), Some(0)]);
        let shown = |collapsed: &[String]| -> Vec<usize> { rows(&keys, &owners, collapsed).iter().map(|r| r.index).collect() };
        // A repository's work trees come before the repositories inside it.
        assert_eq!(shown(&[]), vec![0, 3, 1, 2]);
        assert_eq!(shown(&[keys[1].clone()]), vec![0, 3, 1]);
    }
}
