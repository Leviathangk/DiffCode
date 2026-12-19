//! How a terminal tab is divided into panes (#121): one pane, or two halves that may be divided again, either way.

use crate::geom::{Rect, Size};

/// How the two halves of a split lie: side by side, or one above the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneAxis {
    Row,
    Column,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaneDirection {
    Left,
    Right,
    Up,
    Down,
}

/// The least a pane is given when a split is made or a divider dragged: a terminal this small still shows a few lines.
pub const MIN_PANE: Size = Size { w: 120.0, h: 60.0 };
pub const DIVIDER: f32 = 1.0;

#[derive(Clone, Debug, PartialEq)]
pub enum PaneTree<T> {
    Pane(T),
    /// The first half is the left or the upper one; `ratio` is its share of the room both have.
    Split { axis: PaneAxis, ratio: f32, first: Box<PaneTree<T>>, second: Box<PaneTree<T>> },
}

impl<T: Clone + PartialEq> PaneTree<T> {
    pub fn split_of(axis: PaneAxis, ratio: f32, first: PaneTree<T>, second: PaneTree<T>) -> PaneTree<T> {
        PaneTree::Split { axis, ratio, first: Box::new(first), second: Box::new(second) }
    }

    /// Every pane, from the left and the top.
    pub fn panes(&self) -> Vec<T> {
        match self {
            PaneTree::Pane(id) => vec![id.clone()],
            PaneTree::Split { first, second, .. } => {
                let mut out = first.panes();
                out.extend(second.panes());
                out
            }
        }
    }

    pub fn is_split(&self) -> bool {
        matches!(self, PaneTree::Split { .. })
    }

    pub fn contains(&self, id: &T) -> bool {
        match self {
            PaneTree::Pane(own) => own == id,
            PaneTree::Split { first, second, .. } => first.contains(id) || second.contains(id),
        }
    }

    pub fn map<U>(&self, f: &mut dyn FnMut(&T) -> U) -> PaneTree<U> {
        match self {
            PaneTree::Pane(id) => PaneTree::Pane(f(id)),
            PaneTree::Split { axis, ratio, first, second } => {
                let first = Box::new(first.map(f));
                PaneTree::Split { axis: *axis, ratio: *ratio, first, second: Box::new(second.map(f)) }
            }
        }
    }

    /// Divides the pane `id` in two equal halves, `new` to its right or below it.
    pub fn split(&mut self, id: &T, axis: PaneAxis, new: T) {
        match self {
            PaneTree::Pane(own) if own == id => *self = PaneTree::split_of(axis, 0.5, PaneTree::Pane(id.clone()), PaneTree::Pane(new)),
            PaneTree::Pane(_) => {}
            PaneTree::Split { first, second, .. } => {
                if first.contains(id) {
                    first.split(id, axis, new);
                } else {
                    second.split(id, axis, new);
                }
            }
        }
    }

    /// Takes the pane `id` away: the half beside it gets its room, and the pane there that was nearest is returned. None
    /// when the tree is that pane alone, or has no such pane.
    pub fn remove(&mut self, id: &T) -> Option<T> {
        let PaneTree::Split { first, second, .. } = self else { return None };
        let alone = |half: &PaneTree<T>| matches!(half, PaneTree::Pane(own) if own == id);
        let (rest, next) = if alone(first) {
            ((**second).clone(), second.panes().first().cloned())
        } else if alone(second) {
            ((**first).clone(), first.panes().last().cloned())
        } else {
            return first.remove(id).or_else(|| second.remove(id));
        };
        *self = rest;
        next
    }

    /// Moves the divider of the split at `path` (false the first half, true the second, from the root).
    pub fn set_ratio(&mut self, path: &[bool], value: f32) {
        let PaneTree::Split { ratio, first, second, .. } = self else { return };
        match path.split_first() {
            None => *ratio = value,
            Some((false, rest)) => first.set_ratio(rest, value),
            Some((true, rest)) => second.set_ratio(rest, value),
        }
    }

    /// The pane `delta` places after `id`, around the ends.
    pub fn pane_after(&self, id: &T, delta: i32) -> Option<T> {
        let list = self.panes();
        let index = list.iter().position(|p| p == id)?;
        (list.len() > 1).then(|| list[(index as i32 + delta).rem_euclid(list.len() as i32) as usize].clone())
    }

    /// Where the panes go in `rect`, and the dividers between them.
    pub fn layout(&self, rect: Rect) -> PaneLayout<T> {
        let mut out = PaneLayout { panes: Vec::new(), dividers: Vec::new() };
        self.place(rect, &mut Vec::new(), &mut out);
        out
    }

    fn place(&self, rect: Rect, path: &mut Vec<bool>, out: &mut PaneLayout<T>) {
        let (axis, ratio, first, second) = match self {
            PaneTree::Pane(id) => return out.panes.push((id.clone(), rect)),
            PaneTree::Split { axis, ratio, first, second } => (*axis, *ratio, first, second),
        };
        let room = (if axis == PaneAxis::Row { rect.w } else { rect.h } - DIVIDER).max(0.0);
        let length = (room * ratio).round().clamp(0.0, room);
        let (one, line, two) = match axis {
            PaneAxis::Row => (
                Rect::new(rect.x, rect.y, length, rect.h),
                Rect::new(rect.x + length, rect.y, DIVIDER, rect.h),
                Rect::new(rect.x + length + DIVIDER, rect.y, room - length, rect.h),
            ),
            PaneAxis::Column => (
                Rect::new(rect.x, rect.y, rect.w, length),
                Rect::new(rect.x, rect.y + length, rect.w, DIVIDER),
                Rect::new(rect.x, rect.y + length + DIVIDER, rect.w, room - length),
            ),
        };
        out.dividers.push(PaneDivider { path: path.clone(), axis, line, length, room, least: (first.least(axis), second.least(axis)) });
        path.push(false);
        first.place(one, path, out);
        path.pop();
        path.push(true);
        second.place(two, path, out);
        path.pop();
    }

    /// The least room this part of the tree needs along an axis.
    fn least(&self, axis: PaneAxis) -> f32 {
        match self {
            PaneTree::Pane(_) => {
                if axis == PaneAxis::Row {
                    MIN_PANE.w
                } else {
                    MIN_PANE.h
                }
            }
            PaneTree::Split { axis: own, first, second, .. } => {
                let (one, two) = (first.least(axis), second.least(axis));
                if *own == axis {
                    one + DIVIDER + two
                } else {
                    one.max(two)
                }
            }
        }
    }
}

/// Whether a pane of this size can be divided.
pub fn can_split(size: Size, axis: PaneAxis) -> bool {
    match axis {
        PaneAxis::Row => size.w >= MIN_PANE.w * 2.0 + DIVIDER,
        PaneAxis::Column => size.h >= MIN_PANE.h * 2.0 + DIVIDER,
    }
}

pub struct PaneDivider {
    /// The split it belongs to (see `PaneTree::set_ratio`).
    pub path: Vec<bool>,
    pub axis: PaneAxis,
    pub line: Rect,
    /// How long the first half is, and how long both are together, along the axis.
    pub length: f32,
    pub room: f32,
    /// The least each half can be.
    pub least: (f32, f32),
}

impl PaneDivider {
    /// The shortest and the longest the first half can be dragged; None where the halves have less room than both need.
    pub fn range(&self) -> Option<(f32, f32)> {
        (self.room > 0.0 && self.room >= self.least.0 + self.least.1).then_some((self.least.0, self.room - self.least.1))
    }
}

pub struct PaneLayout<T> {
    pub panes: Vec<(T, Rect)>,
    pub dividers: Vec<PaneDivider>,
}

impl<T: Clone + PartialEq> PaneLayout<T> {
    /// The pane next to `id` on one side: the nearest there, and of several the one that shares the most of the edge.
    pub fn neighbor(&self, id: &T, direction: PaneDirection) -> Option<T> {
        let from = self.panes.iter().find(|(p, _)| p == id)?.1;
        let mut best: Option<(&T, f32, f32)> = None;
        for (pane, rect) in self.panes.iter().filter(|(p, _)| p != id) {
            let distance = match direction {
                PaneDirection::Left => from.x - rect.right(),
                PaneDirection::Right => rect.x - from.right(),
                PaneDirection::Up => from.y - rect.bottom(),
                PaneDirection::Down => rect.y - from.bottom(),
            };
            let shared = match direction {
                PaneDirection::Left | PaneDirection::Right => from.bottom().min(rect.bottom()) - from.y.max(rect.y),
                PaneDirection::Up | PaneDirection::Down => from.right().min(rect.right()) - from.x.max(rect.x),
            };
            if distance < 0.0 || shared <= 0.0 {
                continue;
            }
            if best.is_none_or(|(_, d, s)| distance < d || (distance == d && shared > s)) {
                best = Some((pane, distance, shared));
            }
        }
        best.map(|b| b.0.clone())
    }
}

// MARK: - Saving

impl PaneTree<String> {
    /// The tree as a list of words, a split before its two halves: "r0.5" side by side and "c0.25" one above the other,
    /// with the first half's share, and "=" before a pane's text.
    pub fn encoded(&self) -> Vec<String> {
        match self {
            PaneTree::Pane(text) => vec![format!("={text}")],
            PaneTree::Split { axis, ratio, first, second } => {
                let ratio = (ratio * 10000.0).round() / 10000.0;
                let mut out = vec![format!("{}{ratio}", if *axis == PaneAxis::Row { 'r' } else { 'c' })];
                out.extend(first.encoded());
                out.extend(second.encoded());
                out
            }
        }
    }

    /// Reads `encoded` back; None for anything else.
    pub fn decode(words: &[&str]) -> Option<PaneTree<String>> {
        let mut rest = words.iter().copied();
        let tree = Self::read(&mut rest)?;
        rest.next().is_none().then_some(tree)
    }

    fn read<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<PaneTree<String>> {
        let word = words.next()?;
        if let Some(text) = word.strip_prefix('=') {
            return Some(PaneTree::Pane(text.to_string()));
        }
        let (axis, ratio) = match (word.strip_prefix('r'), word.strip_prefix('c')) {
            (Some(ratio), _) => (PaneAxis::Row, ratio),
            (_, Some(ratio)) => (PaneAxis::Column, ratio),
            _ => return None,
        };
        let ratio = ratio.parse::<f32>().ok().filter(|r| *r > 0.0 && *r < 1.0)?;
        let first = Self::read(words)?;
        Some(PaneTree::split_of(axis, ratio, first, Self::read(words)?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, w: 1001.0, h: 601.0 };

    /// "a" on the left; on the right "b" over "c" and "d" side by side.
    fn nested() -> PaneTree<&'static str> {
        let mut tree = PaneTree::Pane("a");
        tree.split(&"a", PaneAxis::Row, "b");
        tree.split(&"b", PaneAxis::Column, "c");
        tree.split(&"c", PaneAxis::Row, "d");
        tree
    }

    fn frame(tree: &PaneTree<&'static str>, id: &str) -> Rect {
        tree.layout(AREA).panes.into_iter().find(|(p, _)| *p == id).unwrap().1
    }

    #[test]
    fn splitting_divides_one_pane_and_nests_freely() {
        let tree = nested();
        assert_eq!(tree.panes(), vec!["a", "b", "c", "d"]);
        assert_eq!(frame(&tree, "a"), Rect::new(0.0, 0.0, 500.0, 601.0));
        assert_eq!(frame(&tree, "b"), Rect::new(501.0, 0.0, 500.0, 300.0));
        assert_eq!(frame(&tree, "c"), Rect::new(501.0, 301.0, 250.0, 300.0));
        assert_eq!(frame(&tree, "d"), Rect::new(752.0, 301.0, 249.0, 300.0));
        let mut same = nested();
        same.split(&"x", PaneAxis::Row, "y");
        assert_eq!(same, tree, "no such pane");
    }

    #[test]
    fn closing_a_pane_gives_its_room_to_the_half_beside_it() {
        let mut tree = nested();
        assert_eq!(tree.remove(&"d"), Some("c"));
        assert_eq!(tree.remove(&"c"), Some("b"));
        assert_eq!(tree, PaneTree::split_of(PaneAxis::Row, 0.5, PaneTree::Pane("a"), PaneTree::Pane("b")));
        assert_eq!(tree.remove(&"x"), None);
        assert_eq!(tree.remove(&"a"), Some("b"));
        assert_eq!(tree.remove(&"b"), None, "the last pane goes with its tab");
        let mut tree = nested();
        assert_eq!(tree.remove(&"a"), Some("b"));
        assert_eq!(tree.panes(), vec!["b", "c", "d"]);
    }

    #[test]
    fn the_focus_moves_to_the_nearest_pane_that_way() {
        use PaneDirection::*;
        let mut tree = nested();
        let layout = tree.layout(AREA);
        assert_eq!(layout.neighbor(&"b", Left), Some("a"));
        assert_eq!(layout.neighbor(&"c", Left), Some("a"));
        assert_eq!(layout.neighbor(&"d", Left), Some("c"), "the nearest, not the one past it");
        assert_eq!(layout.neighbor(&"d", Up), Some("b"));
        assert_eq!(layout.neighbor(&"b", Down), Some("c"));
        assert_eq!(layout.neighbor(&"a", Up), None);
        assert_eq!(layout.neighbor(&"d", Right), None);
        // From "a", the pane that shares the most of its edge.
        assert_eq!(layout.neighbor(&"a", Right), Some("b"));
        tree.set_ratio(&[true], 0.2);
        assert_eq!(tree.layout(AREA).neighbor(&"a", Right), Some("c"));

        assert_eq!(tree.pane_after(&"d", 1), Some("a"));
        assert_eq!(tree.pane_after(&"a", -1), Some("d"));
        assert_eq!(PaneTree::Pane("a").pane_after(&"a", 1), None);
    }

    #[test]
    fn a_divider_moves_its_own_split_and_leaves_each_pane_its_least() {
        let mut tree = nested();
        let layout = tree.layout(AREA);
        let paths: Vec<Vec<bool>> = layout.dividers.iter().map(|d| d.path.clone()).collect();
        assert_eq!(paths, vec![vec![], vec![true], vec![true, true]]);
        // "c" and "d" side by side need twice the least width, "a" once.
        assert_eq!(layout.dividers[0].range(), Some((MIN_PANE.w, 1000.0 - MIN_PANE.w * 2.0 - DIVIDER)));
        assert_eq!(layout.dividers[1].range(), Some((MIN_PANE.h, 600.0 - MIN_PANE.h)));
        tree.set_ratio(&[true], 0.6);
        assert_eq!(frame(&tree, "b").h, 360.0);
        assert_eq!(frame(&tree, "a"), frame(&nested(), "a"));
        // Too little room for both: it stays.
        assert_eq!(tree.layout(Rect::new(0.0, 0.0, 200.0, 100.0)).dividers[0].range(), None);

        assert!(can_split(Size::new(241.0, 70.0), PaneAxis::Row));
        assert!(!can_split(Size::new(241.0, 70.0), PaneAxis::Column));
    }

    #[test]
    fn the_layout_is_saved_and_read_back() {
        let mut tree = nested();
        tree.set_ratio(&[], 1.0 / 3.0);
        let words = tree.map(&mut |p| format!("/work/{p}")).encoded();
        assert_eq!(words, vec!["r0.3333", "=/work/a", "c0.5", "=/work/b", "r0.5", "=/work/c", "=/work/d"]);
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        assert_eq!(PaneTree::decode(&words).unwrap().encoded(), words);
        for broken in [&[][..], &["r0.5", "=a"], &["=a", "=b"], &["r0", "=a", "=b"], &["r1", "=a", "=b"], &["x0.5", "=a", "=b"], &["rnan", "=a", "=b"], &[""]] {
            assert_eq!(PaneTree::decode(broken), None, "{broken:?}");
        }
    }
}
