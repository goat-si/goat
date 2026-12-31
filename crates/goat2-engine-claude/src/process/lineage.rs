//! Which of the processes that carry a launch's marker a sweep ends (#8154).
//!
//! The marker is an environment entry, so everything a tool command starts inherits it, a database server or a desktop
//! app included. It says where a process came from, not whom it belongs to. That is read from its live ancestors.

use super::scan::Info;
use std::collections::{HashMap, HashSet};

/// Processes by pid and kernel identity ([super::scan::identity]). They are a tree's members whether they carry the
/// marker or not: macOS hides it for system binaries, and a program may drop it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Tree(HashSet<(i32, u64)>);

/// What a sweep ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Scope {
    /// The launch is over: a stop, the CLI's own exit, a dead host. Everything that carries its marker goes, detached
    /// jobs included (#5694), except what launchd started: `open` hands an app the caller's environment, and that app
    /// was never a process of the launch.
    #[default]
    Launch,
    /// A planned reclaim of an idle engine: nobody stopped anything, and an engine with background work of its own is
    /// not reclaimed. Only the engine goes: the CLI and what descends from it, in whatever group or session. A
    /// process that had left that tree (`nohup`, a daemon and the helpers it restarts) stays.
    Reclaim(Tree),
}

impl Tree {
    pub(super) fn of(pid: i32, identity: u64) -> Self {
        Self(HashSet::from([(pid, identity)]))
    }

    /// Whether `pid` is a member or descends from one. It is remembered then: it stays a member when its parent ends first.
    pub(super) fn owns(&mut self, pid: i32, procs: &HashMap<i32, Info>) -> bool {
        let owned = line(pid, procs).any(|(pid, info)| self.0.contains(&(pid, info.id)));
        if owned && let Some(info) = procs.get(&pid) {
            self.0.insert((pid, info.id));
        }
        owned
    }

    /// The boot the identities belong to, then one `<pid> <identity>` line per process.
    pub(crate) fn to_text(&self, boot: &str) -> String {
        let members = self.0.iter();
        std::iter::once(format!("{boot}\n"))
            .chain(members.map(|(pid, identity)| format!("{pid} {identity}\n")))
            .collect()
    }

    /// [Self::to_text] read back. Empty for an unknown or another boot, whose processes are all gone. A line cut short names no
    /// process, so a damaged file spares more, never less.
    pub(crate) fn from_text(text: &str, boot: &str) -> Self {
        let mut lines = text.lines();
        if boot.is_empty() || lines.next() != Some(boot) {
            return Self::default();
        }
        let member = |line: &str| {
            let (pid, identity) = line.split_once(' ')?;
            Some((pid.parse().ok()?, identity.parse().ok()?))
        };
        Self(lines.filter_map(member).collect())
    }
}

/// `pid` and its live ancestors, nearest first, as far as the process table goes.
fn line(pid: i32, procs: &HashMap<i32, Info>) -> impl Iterator<Item = (i32, &Info)> {
    let row = |pid: i32| Some((pid, procs.get(&pid)?));
    // A table read while processes come and go could hold a loop.
    std::iter::successors(row(pid), move |(_, info)| row(info.ppid)).take(procs.len())
}

impl Scope {
    /// Whether `pid` is a member of a reclaimed tree ([Tree::owns]).
    pub(super) fn owns(&mut self, pid: i32, procs: &HashMap<i32, Info>) -> bool {
        match self {
            Self::Launch => false,
            Self::Reclaim(tree) => tree.owns(pid, procs),
        }
    }

    /// Whether a sweep ends the process `pid` because it carries the launch's marker.
    pub(super) fn ends_marked(&self, pid: i32, procs: &HashMap<i32, Info>) -> bool {
        *self == Self::Launch
            && !line(pid, procs)
                .last()
                .is_some_and(|(_, top)| top.by_launchd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (pid, parent, started by launchd); a process's identity is its pid plus 1000.
    fn table(rows: &[(i32, i32, bool)]) -> HashMap<i32, Info> {
        let info = |ppid, id, by_launchd| Info {
            uid: 0,
            ppid,
            pgid: 0,
            id,
            by_launchd,
            zombie: false,
        };
        (rows.iter())
            .map(|(pid, ppid, launchd)| (*pid, info(*ppid, *pid as u64 + 1000, *launchd)))
            .collect()
    }

    #[test]
    fn a_launch_ends_everything_marked_but_what_launchd_started() {
        let procs = table(&[
            (10, 1, false), // a daemon that detached itself
            (11, 10, false),
            (20, 1, true), // an app a command opened, and its helper
            (21, 20, false),
            (30, 31, false), // a loop
            (31, 30, false),
        ]);
        let ended: Vec<i32> = [10, 11, 20, 21, 30]
            .into_iter()
            .filter(|pid| Scope::Launch.ends_marked(*pid, &procs))
            .collect();
        assert_eq!(ended, [10, 11, 30]);
    }

    #[test]
    fn a_reclaim_ends_the_tree_it_was_given_and_remembers_its_members() {
        let mut scope = Scope::Reclaim(Tree::of(10, 1010));
        let procs = table(&[
            (10, 1, false),
            (11, 10, false),
            (12, 11, false),
            (40, 1, false), // detached from the tree
            (41, 40, false),
            (30, 31, false),
            (31, 30, false),
        ]);
        assert!(scope.owns(12, &procs));
        assert!([40, 41, 30].iter().all(|pid| !scope.owns(*pid, &procs)));
        // Its parents ended; a new process that got the CLI's pid is not the CLI.
        let mut procs = table(&[
            (12, 1, false),
            (13, 12, false),
            (10, 1, false),
            (14, 10, false),
        ]);
        procs.get_mut(&10).unwrap().id = 9;
        assert!(scope.owns(12, &procs) && scope.owns(13, &procs));
        assert!(!scope.owns(10, &procs) && !scope.owns(14, &procs));
        assert!(!scope.ends_marked(10, &procs));
    }
    #[test]
    fn a_noted_tree_is_read_back_only_in_its_own_boot() {
        let tree = Tree(HashSet::from([(10, 1010), (11, 1011)]));
        let text = tree.to_text("boot-1");
        assert_eq!(Tree::from_text(&text, "boot-1"), tree);
        assert_eq!(Tree::from_text(&text, "boot-2"), Tree::default());
        assert_eq!(Tree::from_text("", "boot-1"), Tree::default());
        assert_eq!(Tree::from_text(&tree.to_text(""), ""), Tree::default());
        assert_eq!(
            Tree::from_text("boot-1\n10 1010\n11", "boot-1"),
            Tree::of(10, 1010)
        );
    }
}
