//! Looks again, every few seconds, at the repositories that cannot be watched: those on other computers (#13), those
//! inside WSL, and those whose folders the system refused to watch.
//!
//! The one on screen is looked at often enough to follow an agent at work, the others for their counts in the list. One
//! on another computer a little less often: each look is a few commands over the network. Work trees make it easy to
//! have dozens of repositories on one computer (#166): there the others are looked at about one a second in all, so each
//! of them less often, and never over all of its connections at once, so that what the user opens does not wait in line.
//!
//! The Mac app does the same in `Polling.swift`.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::App;
use crate::core::ssh::{Target, MAX_SESSIONS};

/// How many repositories of one computer are looked at at the same time: one of its connections stays free.
const LOOKS_AT_ONCE: usize = MAX_SESSIONS - 1;

/// A repository that cannot be watched, as its next look is planned.
pub struct Polled<'a> {
    /// The other computer it is on; None inside WSL or on this one.
    pub computer: Option<&'a Target>,
    pub on_screen: bool,
    /// Being read now.
    pub is_busy: bool,
    /// When it was last read; None: to be read as soon as it can be.
    pub last: Option<Instant>,
}

/// Which of `list` to look at now, and when the next one is due after those. One that is due but has to wait for its
/// turn has no time: the look that ends before it wakes the app.
pub fn plan(list: &[Polled], now: Instant) -> (Vec<usize>, Option<Instant>) {
    #[derive(Default)]
    struct Computer {
        listed: u64,
        busy: usize,
    }
    let mut computers: HashMap<&Target, Computer> = HashMap::new();
    for p in list {
        if let Some(target) = p.computer {
            let computer = computers.entry(target).or_default();
            computer.listed += 1;
            computer.busy += usize::from(p.is_busy);
        }
    }
    let mut due = Vec::new();
    let mut next: Option<Instant> = None;
    for (i, p) in list.iter().enumerate().filter(|(_, p)| !p.is_busy) {
        let every = match (p.on_screen, p.computer) {
            (true, None) => 2,
            (false, None) => 10,
            (true, Some(_)) => 5,
            (false, Some(target)) => computers[target].listed.max(15),
        };
        let at = p.last.map_or(now, |last| last + Duration::from_secs(every));
        if at <= now {
            due.push(i);
        } else {
            next = Some(next.map_or(at, |n| n.min(at)));
        }
    }
    // The one on screen first, then the one that has waited longest.
    due.sort_by_key(|&i| (!list[i].on_screen, list[i].last));
    due.retain(|&i| {
        let Some(computer) = list[i].computer.and_then(|target| computers.get_mut(target)) else { return true };
        let has_turn = computer.busy < LOOKS_AT_ONCE;
        computer.busy += usize::from(has_turn);
        has_turn
    });
    (due, next)
}

impl App {
    /// Looks at the repositories that are due. Returns when the next one is.
    pub(super) fn poll_repositories(&mut self) -> Option<Instant> {
        let (places, polled): (Vec<usize>, Vec<Polled>) = self
            .projects
            .iter()
            .enumerate()
            .filter_map(|(place, p)| Some((place, p.polled(Some(p.id) == self.selected)?)))
            .unzip();
        if polled.is_empty() {
            return None;
        }
        let (due, next) = plan(&polled, Instant::now());
        for place in due.into_iter().map(|i| places[i]).collect::<Vec<_>>() {
            self.projects[place].poll();
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(host: &str) -> Target {
        Target::parse(host).unwrap()
    }

    /// One last read `ago` seconds before `now`.
    fn one(computer: Option<&Target>, now: Instant, ago: u64) -> Polled<'_> {
        Polled { computer, on_screen: false, is_busy: false, last: Some(now - Duration::from_secs(ago)) }
    }

    /// `plan`, with the time until the next look in seconds.
    fn planned(list: &[Polled], now: Instant) -> (Vec<usize>, Option<u64>) {
        let (due, next) = plan(list, now);
        (due, next.map(|at| (at - now).as_secs()))
    }

    #[test]
    fn the_one_on_screen_is_looked_at_more_often() {
        let (now, server) = (Instant::now() + Duration::from_secs(1000), target("server"));
        let shown = |p: Polled<'static>| Polled { on_screen: true, ..p };
        assert_eq!(planned(&[], now), (vec![], None));
        // On another computer: every 5 seconds and every 15.
        let on_screen = |ago| Polled { on_screen: true, ..one(Some(&server), now, ago) };
        assert_eq!(planned(&[one(Some(&server), now, 14), on_screen(4)], now), (vec![], Some(1)));
        assert_eq!(planned(&[one(Some(&server), now, 15), on_screen(3)], now), (vec![0], Some(2)));
        assert_eq!(planned(&[one(Some(&server), now, 6), on_screen(5)], now), (vec![1], Some(9)));
        // Inside WSL, or not watched: every 2 and every 10.
        assert_eq!(planned(&[one(None, now, 9), shown(one(None, now, 1))], now), (vec![], Some(1)));
        assert_eq!(planned(&[one(None, now, 10), shown(one(None, now, 2))], now), (vec![1, 0], None));
        // The window came back to the front: whatever the interval.
        assert_eq!(planned(&[Polled { last: None, ..one(Some(&server), now, 1) }], now), (vec![0], None));
    }

    #[test]
    fn many_on_one_computer_take_turns() {
        let (now, server, other) = (Instant::now() + Duration::from_secs(1000), target("server"), target("me@other"));
        // Thirty there: every 30 seconds, one a second in all. Those elsewhere keep their pace.
        let mut list: Vec<Polled> = (0..30).map(|i| one(Some(&server), now, i)).collect();
        list.push(one(Some(&other), now, 15));
        assert_eq!(planned(&list, now), (vec![30], Some(1)));
        list[29].last = Some(now - Duration::from_secs(30));
        assert_eq!(planned(&list, now), (vec![29, 30], Some(2)));

        // All of them due: the one on screen, then the one that has waited longest; the others when a look ends.
        for (i, p) in list.iter_mut().enumerate() {
            p.last = Some(now - Duration::from_secs(100 + i as u64));
        }
        list[3].on_screen = true;
        assert_eq!(planned(&list, now), (vec![3, 30, 29], None));
        list[3].is_busy = true;
        list[29].is_busy = true;
        assert_eq!(planned(&list, now), (vec![30], None));
        list[29].is_busy = false;
        list[29].last = Some(now);
        assert_eq!(planned(&list, now), (vec![30, 28], Some(30)));

        // Inside WSL there are no connections to share.
        let here: Vec<Polled> = (0..5).map(|_| one(None, now, 60)).collect();
        assert_eq!(planned(&here, now), (vec![0, 1, 2, 3, 4], None));
    }
}
