//! The part of a thread a phone holds, and the rules both native apps follow while opening one.
//!
//! - [join]: one page out of the saved page and the page the host just sent, without ever leaving lines of an older log
//!   under a new page.
//! - [inherited]: what a fork took over from the threads before it.
//! - [coverage]: which lines arrived, which are missing, and where a subscription continues.
//! - [open_state]: why messages did not arrive, and what the screen says about the connection.
//! - [link_quality]: how much to ask for at once on this connection.
//!
//! Everything here is a pure function or a plain state value. Times are milliseconds from any clock that only moves
//! forward, passed in by the caller.
//!
//! A log only grows while its epoch stays the same: the host rebuilds or rewrites a log under a new epoch
//! (`ResetReason::EpochChanged`). Two pages of one epoch therefore agree on every line they share.

pub mod coverage;
pub mod inherited;
pub mod join;
pub mod link_quality;
pub mod open_state;
#[cfg(test)]
mod tests;

use serde_json::{Map, Value};

use inherited::InheritedPages;

/// Sequence numbers `from..=to` of one log. The first line of a log is 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeqRange {
    pub from: u64,
    pub to: u64,
}

impl SeqRange {
    /// `None` for an empty range or one that starts before the first line.
    pub fn new(from: u64, to: u64) -> Option<Self> {
        (from >= 1 && from <= to).then_some(SeqRange { from, to })
    }

    pub(crate) fn between(lines: &[Value]) -> Option<Self> {
        let from = lines.iter().filter_map(line_seq).min()?;
        let to = lines.iter().filter_map(line_seq).max()?;
        SeqRange::new(from, to)
    }
}

/// The sequence number of a log line. `None` for a line without one.
pub(crate) fn line_seq(line: &Value) -> Option<u64> {
    line["seq"].as_u64().filter(|seq| *seq > 0)
}

/// The host's `page` frame, or a saved page, taken apart for joining. Fields this module does not know stay in `rest`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ThreadPage {
    /// The log the lines come from, when the host or the saved page names it.
    pub epoch: Option<String>,
    pub lines: Vec<Value>,
    /// The thread has lines before the first one here.
    pub has_more: bool,
    pub folded_turns: Vec<Value>,
    pub inherited: Option<InheritedPages>,
    pub rest: Map<String, Value>,
}

impl ThreadPage {
    /// `None` when `page` has no line array, so it is not a page.
    pub fn from_json(mut page: Map<String, Value>) -> Option<Self> {
        let Some(Value::Array(lines)) = page.remove("lines") else {
            return None;
        };
        let epoch = match page.remove("epoch") {
            Some(Value::String(epoch)) if !epoch.is_empty() => Some(epoch),
            _ => None,
        };
        let folded_turns = match page.remove("foldedTurns") {
            Some(Value::Array(turns)) => turns,
            _ => Vec::new(),
        };
        Some(ThreadPage {
            epoch,
            lines,
            has_more: page.remove("hasMore") == Some(Value::Bool(true)),
            folded_turns,
            inherited: page
                .remove("inheritedHistory")
                .and_then(InheritedPages::from_json),
            rest: page,
        })
    }

    pub fn into_json(self) -> Map<String, Value> {
        let mut page = self.rest;
        if let Some(epoch) = self.epoch {
            page.insert("epoch".into(), epoch.into());
        }
        page.insert("lines".into(), self.lines.into());
        page.insert("hasMore".into(), self.has_more.into());
        if !self.folded_turns.is_empty() {
            page.insert("foldedTurns".into(), self.folded_turns.into());
        }
        if let Some(inherited) = self.inherited {
            page.insert("inheritedHistory".into(), inherited.into_json());
        }
        page
    }

    pub fn range(&self) -> Option<SeqRange> {
        SeqRange::between(&self.lines)
    }

    /// Whether the page holds anything to show.
    pub fn has_content(&self) -> bool {
        !self.lines.is_empty()
            || self
                .inherited
                .as_ref()
                .is_some_and(|inherited| !inherited.segments.is_empty())
    }
}
