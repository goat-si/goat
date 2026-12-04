//! Turns a checkpoint file restore undid (backlog P1.md:318, marker half; coordinator option B,
//! 2026-12-05). GOAT 2 kept these only in browser storage, so another client or a reload lost
//! them. The host keeps them in `threads/<id>/checkpoints/reverts.json` (versioned, at most
//! `MAX_RECORDS` records, written atomically under the thread's index lock). A restore to turn `n`
//! records the turns after `n` up to the last one the index had then (a range, so no thread is too
//! long for it); an Undo takes the latest record back and a second Undo, which re-applies the
//! revert, puts it back; a new run start drops a record taken back (its Undo is gone). `vcs_diff`
//! marks those turns `reverted`. An unreadable, too large or other-version file reads as no markers
//! with one warning per thread and never fails a restore or a list; no file is the normal case of a
//! thread that never reverted (no warning). GOAT 1 wrote a `thread.reverted` log event instead
//! (option A, deferred to the owner's conversation-rewind decision).

use serde::{Deserialize, Serialize};

pub(crate) const FILE: &str = "reverts.json";
pub(crate) const VERSION: u32 = 1;
/// Records kept; the oldest go first.
pub(crate) const MAX_RECORDS: usize = 64;
/// Largest file read; a bigger one is unreadable (no markers, one warning).
pub(crate) const MAX_FILE_BYTES: u64 = 1 << 20;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Reverts {
    pub v: u32,
    pub records: Vec<Record>,
    /// The latest record an Undo took back; a second Undo puts it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_back: Option<Record>,
    /// Older records folded into merged `(after, up_to]` ranges once more than `MAX_RECORDS` were
    /// kept: no Undo reaches them any more, and their turns stay marked (R2, macmini @495a05cf7c).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settled: Vec<(u32, u32)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Record {
    pub at_ms: u64,
    pub target_turn: u32,
    /// The last turn the index had when the files were restored: turns in
    /// `(target_turn, up_to_turn]` were undone.
    pub up_to_turn: u32,
}

/// What a restore did, for the markers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Change {
    /// Files restored to `target_turn`.
    Revert { target_turn: u32 },
    /// The revert undo snapshot restored.
    Undo,
}

impl Reverts {
    pub fn empty() -> Self {
        Self {
            v: VERSION,
            ..Self::default()
        }
    }

    /// `text` as markers, or `None` when it is not this version's file.
    pub fn parse(text: &[u8]) -> Option<Self> {
        serde_json::from_slice::<Self>(text)
            .ok()
            .filter(|r| r.v == VERSION)
    }

    /// Applies `change`; `last_turn` is the last turn the index had (for a revert).
    pub fn apply(&mut self, change: Change, last_turn: u32, at_ms: u64) {
        match change {
            Change::Revert { target_turn } => {
                // Every revert is a record, an empty range too, so an Undo takes back its own.
                self.records.push(Record {
                    at_ms,
                    target_turn,
                    up_to_turn: last_turn.max(target_turn),
                });
                self.taken_back = None;
                let over = self.records.len().saturating_sub(MAX_RECORDS);
                let folded: Vec<Record> = self.records.drain(..over).collect();
                for record in folded {
                    self.settle(record.target_turn, record.up_to_turn);
                }
            }
            Change::Undo => match self.taken_back.take() {
                Some(record) => self.records.push(record),
                None => self.taken_back = self.records.pop(),
            },
        }
    }

    /// A new run started: an Undo can no longer re-apply what it took back.
    pub fn run_started(&mut self) -> bool {
        self.taken_back.take().is_some()
    }

    pub fn is_reverted(&self, turn: u32) -> bool {
        self.records
            .iter()
            .any(|r| r.target_turn < turn && turn <= r.up_to_turn)
            || self
                .settled
                .iter()
                .any(|(after, up_to)| *after < turn && turn <= *up_to)
    }

    /// Adds `(after, up_to]` to the settled ranges, merging overlapping or touching ones.
    fn settle(&mut self, after: u32, up_to: u32) {
        if up_to <= after {
            return;
        }
        self.settled.push((after, up_to));
        self.settled.sort_unstable();
        let mut merged: Vec<(u32, u32)> = Vec::with_capacity(self.settled.len());
        for (a, u) in self.settled.drain(..) {
            match merged.last_mut() {
                Some(last) if a <= last.1 => last.1 = last.1.max(u),
                _ => merged.push((a, u)),
            }
        }
        self.settled = merged;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(r: &Reverts, last: u32) -> Vec<u32> {
        (0..=last).filter(|t| r.is_reverted(*t)).collect()
    }

    #[test]
    fn revert_undo_and_redo_move_one_record_and_a_new_run_drops_the_redo() {
        let mut r = Reverts::empty();
        r.apply(Change::Revert { target_turn: 1 }, 3, 10);
        assert_eq!(marked(&r, 9), vec![2, 3]);
        r.apply(Change::Undo, 0, 11);
        assert!(marked(&r, 9).is_empty());
        r.apply(Change::Undo, 0, 12);
        assert_eq!(marked(&r, 9), vec![2, 3], "undo of the undo");
        r.apply(Change::Undo, 0, 13);
        assert!(r.run_started());
        r.apply(Change::Undo, 0, 14);
        assert!(marked(&r, 9).is_empty(), "nothing to put back after a run");
        r.apply(Change::Revert { target_turn: 4 }, 5, 15);
        r.apply(Change::Revert { target_turn: 0 }, 6, 16);
        assert_eq!(marked(&r, 9), vec![1, 2, 3, 4, 5, 6]);
        // A revert to the latest turn undoes nothing, but its Undo takes back only itself.
        r.apply(Change::Revert { target_turn: 6 }, 6, 17);
        r.apply(Change::Undo, 0, 18);
        assert_eq!(marked(&r, 9), vec![1, 2, 3, 4, 5, 6]);
        // A long thread is one range.
        r.apply(Change::Revert { target_turn: 0 }, 100_000, 19);
        assert!(r.is_reverted(100_000) && !r.is_reverted(100_001));
    }

    #[test]
    fn records_are_bounded_and_a_bad_or_other_version_file_is_no_markers() {
        let mut r = Reverts::empty();
        for n in 0..(MAX_RECORDS as u32 + 5) {
            r.apply(Change::Revert { target_turn: n }, n + 1, u64::from(n));
        }
        assert_eq!(r.records.len(), MAX_RECORDS);
        assert_eq!(r.records[0].target_turn, 5, "the oldest went first");
        // ... into the settled ranges: their turns stay marked.
        assert_eq!(r.settled, vec![(0, 5)]);
        assert!(r.is_reverted(1) && r.is_reverted(5));
        assert_eq!(Reverts::parse(b"{"), None);
        assert_eq!(Reverts::parse(br#"{"v":2,"records":[]}"#), None);
        let text = serde_json::to_vec(&r).unwrap();
        assert_eq!(Reverts::parse(&text), Some(r));
    }
}
