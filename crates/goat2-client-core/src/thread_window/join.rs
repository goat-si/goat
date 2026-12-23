//! Joining the page the host just sent with the page saved on this phone.
//!
//! The rule for a newest page: saved lines stay only when it is certain that they belong to the same log and touch the
//! new page. Otherwise the new page replaces them. Lines the host can send again are cheaper than wrong ones.
//!
//! `read_page` answers with every line of the log, whatever branch it belongs to, so moving the thread to another branch
//! changes nothing here.

use std::collections::BTreeMap;

use serde_json::Value;

use super::inherited::{join_newest_inherited, join_older_inherited};
use super::{SeqRange, ThreadPage, line_seq};

/// What a join did with the saved page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinOutcome {
    /// Nothing was saved.
    First,
    /// The result holds the lines of both.
    Joined,
    /// The incoming page brought no line.
    KeptSaved(KeepReason),
    /// The saved lines are gone.
    Replaced(ReplaceReason),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeepReason {
    /// The reply has no line. A log is never empty, so this says nothing about the saved lines.
    Empty,
    /// A reply that was overtaken: it ends before the saved page of the same log starts.
    Late,
    /// Older lines of another log than the saved page.
    OtherLog,
    /// Older lines that were not requested from where the saved page starts.
    NotAdjacent,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplaceReason {
    /// The host wrote the log anew.
    EpochChanged,
    /// Same log, but lines between the two pages are missing.
    Gap,
    /// A host or a row from before pages named their log, and no shared line proves it is the same one.
    Unproven,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PageJoin {
    pub page: ThreadPage,
    pub outcome: JoinOutcome,
    /// With [ReplaceReason::Gap]: the lines that separate the two pages.
    pub gap: Option<SeqRange>,
}

impl PageJoin {
    fn new(page: ThreadPage, outcome: JoinOutcome) -> Self {
        PageJoin {
            page,
            outcome,
            gap: None,
        }
    }
}

/// Joins the newest page of a thread with the saved one.
pub fn join_newest(saved: Option<ThreadPage>, incoming: ThreadPage) -> PageJoin {
    let Some(mut saved) = saved.filter(ThreadPage::has_content) else {
        return PageJoin::new(incoming, JoinOutcome::First);
    };
    let is_same_log = match (&saved.epoch, &incoming.epoch) {
        (Some(saved), Some(incoming)) => Some(saved == incoming),
        _ => None,
    };
    if is_same_log == Some(false) {
        return PageJoin::new(incoming, JoinOutcome::Replaced(ReplaceReason::EpochChanged));
    }
    let Some(new) = incoming.range() else {
        saved.inherited = join_newest_inherited(saved.inherited, incoming.inherited);
        return PageJoin::new(saved, JoinOutcome::KeptSaved(KeepReason::Empty));
    };
    let Some(old) = saved.range() else {
        let page = ThreadPage {
            inherited: join_newest_inherited(saved.inherited, incoming.inherited),
            ..incoming
        };
        return PageJoin::new(page, JoinOutcome::Joined);
    };
    if is_same_log == Some(true) {
        if new.to.saturating_add(1) < old.from {
            return PageJoin::new(saved, JoinOutcome::KeptSaved(KeepReason::Late));
        }
        if new.from > old.to.saturating_add(1) {
            return PageJoin {
                page: incoming,
                outcome: JoinOutcome::Replaced(ReplaceReason::Gap),
                gap: SeqRange::new(old.to + 1, new.from - 1),
            };
        }
    } else if !starts_on_a_shared_line(&saved.lines, &incoming.lines) {
        return PageJoin::new(incoming, JoinOutcome::Replaced(ReplaceReason::Unproven));
    }
    // One shared line proves that everything before it is shared too, because a log only grows. It says nothing about
    // what follows, so without an epoch the new page also decides where the thread ends.
    let keeps = |seq: u64| seq < new.from || is_same_log == Some(true);
    let page = ThreadPage {
        has_more: if old.from < new.from {
            saved.has_more
        } else {
            incoming.has_more
        },
        lines: merge_lines(
            saved
                .lines
                .into_iter()
                .filter(|line| line_seq(line).is_some_and(keeps)),
            incoming.lines,
        ),
        folded_turns: merge_folded(saved.folded_turns, incoming.folded_turns, new.from),
        inherited: join_newest_inherited(saved.inherited, incoming.inherited),
        epoch: incoming.epoch,
        rest: incoming.rest,
    };
    PageJoin::new(page, JoinOutcome::Joined)
}

/// Puts older lines in front of the saved page. `requested_before` is the `before` of the request they answer: the host
/// sends the lines right below it.
pub fn join_older(mut saved: ThreadPage, older: ThreadPage, requested_before: u64) -> PageJoin {
    let kept = |saved, reason| PageJoin::new(saved, JoinOutcome::KeptSaved(reason));
    if let (Some(saved_epoch), Some(older_epoch)) = (&saved.epoch, &older.epoch)
        && saved_epoch != older_epoch
    {
        return kept(saved, KeepReason::OtherLog);
    }
    let old = saved.range();
    if older.lines.is_empty() {
        // Only what the thread took over from others can still come. A page asked for with the cursor of that part never
        // has lines of the thread itself, and its `hasMore` says nothing about them.
        if older.inherited.is_none() && old.is_some_and(|old| old.from == requested_before) {
            saved.has_more = older.has_more;
        }
        saved.inherited = join_older_inherited(saved.inherited, older.inherited);
        return PageJoin::new(saved, JoinOutcome::Joined);
    }
    let Some(old) = old else {
        return kept(saved, KeepReason::NotAdjacent);
    };
    // A saved page that shrank or was replaced since the request does not start there any more.
    if requested_before < old.from || requested_before > old.to.saturating_add(1) {
        return kept(saved, KeepReason::NotAdjacent);
    }
    let is_new = |line: &Value| line_seq(line).is_some_and(|seq| seq < old.from);
    if !older.lines.iter().any(is_new) {
        return kept(saved, KeepReason::Late);
    }
    saved.has_more = older.has_more;
    saved.folded_turns = merge_folded(older.folded_turns, saved.folded_turns, old.from);
    saved.lines = merge_lines(older.lines.into_iter().filter(is_new), saved.lines);
    saved.inherited = join_older_inherited(saved.inherited, older.inherited);
    PageJoin::new(saved, JoinOutcome::Joined)
}

/// Whether a saved page may be shown for a thread whose card names this epoch and newest line. A page of another log, or
/// one that knows more lines than the thread has, is about a log that is gone.
pub fn is_saved_page_current(
    saved_epoch: Option<&str>,
    saved_newest: Option<u64>,
    card_epoch: Option<&str>,
    card_newest: Option<u64>,
) -> bool {
    let other_log = matches!((saved_epoch, card_epoch), (Some(saved), Some(card)) if saved != card);
    let ahead = matches!((saved_newest, card_newest), (Some(saved), Some(card)) if saved > card);
    !other_log && !ahead
}

/// Whether the oldest line both pages have is the same line.
fn starts_on_a_shared_line(saved: &[Value], incoming: &[Value]) -> bool {
    let saved: BTreeMap<u64, &Value> = by_seq(saved);
    by_seq(incoming)
        .into_iter()
        .find_map(|(seq, line)| Some(is_same_line(saved.get(&seq)?, line)))
        .unwrap_or(false)
}

fn by_seq(lines: &[Value]) -> BTreeMap<u64, &Value> {
    lines
        .iter()
        .filter_map(|line| Some((line_seq(line)?, line)))
        .collect()
}

fn is_same_line(a: &Value, b: &Value) -> bool {
    a["type"] == b["type"]
        && a["at"] == b["at"]
        && a["runId"] == b["runId"]
        && a["item"]["id"] == b["item"]["id"]
}

/// In order of sequence numbers. `newer` wins where both have a line, and its lines without a number stay at the end.
fn merge_lines(older: impl Iterator<Item = Value>, newer: Vec<Value>) -> Vec<Value> {
    let mut merged = BTreeMap::new();
    let mut unnumbered = Vec::new();
    for line in older.chain(newer) {
        match line_seq(&line) {
            Some(seq) => {
                merged.insert(seq, line);
            }
            None => unnumbered.push(line),
        }
    }
    merged.into_values().chain(unnumbered).collect()
}

/// Turns the host sent without their steps. An older one stays while its first line lies before `newer_from`.
fn merge_folded(older: Vec<Value>, newer: Vec<Value>, newer_from: u64) -> Vec<Value> {
    let mut merged: Vec<Value> = older
        .into_iter()
        .filter(|turn| {
            turn["fromSeq"]
                .as_u64()
                .is_some_and(|from| from < newer_from)
                && !newer.iter().any(|other| other["runId"] == turn["runId"])
        })
        .collect();
    merged.extend(newer);
    merged
}
