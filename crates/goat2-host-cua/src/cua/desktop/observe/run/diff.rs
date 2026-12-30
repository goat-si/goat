//! What a read says against an earlier one: the diff it shows, or why it had to be whole.

use std::collections::HashMap;

use super::super::super::guards::GuardElement;
use super::super::super::tree_state::DesktopTreeState;
use super::super::*;

/// The host's own diff of a whole tree against the last one the agent was shown, when that is the
/// observation this read names as its base.
pub(super) fn diff_against_shown(
    shown: Option<&host_diff::ShownTree>,
    base_id: Option<&str>,
    tree: &DesktopTreeState,
) -> Option<host_diff::HostDiff> {
    let base = shown.filter(|t| t.shown && Some(t.observation_id.as_str()) == base_id)?;
    let current = host_diff::tree_rows(&tree.shown_text, &tree.shown)?;
    host_diff::compare(&base.rows, &current, tree.shown_text.len()).ok()
}

/// What decides why a diff request was answered with a whole read.
pub(super) struct FullRead<'a> {
    pub(super) too_many_moved: bool,
    pub(super) needs_full_for_names: bool,
    pub(super) since: bool,
    /// The call named the observation the window was last read as.
    pub(super) same_base: bool,
    pub(super) text_named_baseline: bool,
    pub(super) window_switched: bool,
    pub(super) retired_by_sheet: bool,
    pub(super) last_read_cut: bool,
    pub(super) compared_here: bool,
    pub(super) status: Option<&'a str>,
}

pub(super) fn full_read_reason(read: &FullRead<'_>) -> String {
    let reason = if read.too_many_moved {
        "too many rows moved"
    } else if read.needs_full_for_names
        || (!read.since && read.same_base && read.text_named_baseline)
    {
        "rows named by their text"
    } else if read.window_switched {
        "window changed"
    } else if read.retired_by_sheet {
        "sheet probe retired the previous observation"
    } else if !read.since {
        if !read.same_base {
            "observation expired"
        } else if read.last_read_cut {
            "the last read was cut"
        } else if read.compared_here {
            "toggles or tabs"
        } else {
            "scope changed"
        }
    } else if read.status == Some("unknown_snapshot") {
        "snapshot expired"
    } else {
        let status = read.status.unwrap_or("diff unavailable").replace('_', " ");
        return format!("full read: {status}");
    };
    format!("full read: {reason}")
}

/// The "; focused element is [n]" part of a driver diff without changes.
pub(super) fn focus_note(diff: &str) -> String {
    const NOTE: &str = "; focused element is [";
    diff.find(NOTE)
        .and_then(|at| {
            let rest = &diff[at + NOTE.len()..];
            let end = rest.find(|c: char| !c.is_ascii_digit())?;
            (end > 0 && rest[end..].starts_with(']'))
                .then(|| diff[at..at + NOTE.len() + end + 1].to_owned())
        })
        .unwrap_or_default()
}

pub(super) struct DiffShown<'a> {
    /// The host's own diff; without one it is the driver's.
    pub(super) host_diff: Option<&'a host_diff::HostDiff>,
    pub(super) base: &'a str,
    pub(super) latest_full: &'a str,
    pub(super) no_change: bool,
    pub(super) numbers_changed: bool,
    pub(super) rows: &'a str,
    pub(super) focus: &'a str,
}

pub(super) fn diff_text_shown(diff: &DiffShown<'_>) -> String {
    let DiffShown {
        base, rows, focus, ..
    } = diff;
    let changed = |rows: &str| {
        format!(
            "{rows}\nother numbers unchanged since {base}; observe({{diff:false}}) lists every current number"
        )
    };
    if let Some(host) = diff.host_diff {
        if host.text.is_empty() {
            format!("no change since {base}; numbers as in that observation")
        } else {
            changed(&host.text)
        }
    } else if diff.no_change {
        if diff.numbers_changed {
            format!("no change since {base}; numbers as in that observation{focus}")
        } else {
            format!("no change; numbers unchanged{focus}")
        }
    } else if diff.numbers_changed {
        changed(rows)
    } else {
        format!(
            "{rows}\nother numbers unchanged; latest full observation is {}",
            diff.latest_full
        )
    }
}

/// The base the next delta read compares with.
pub(super) fn delta_base_of(
    id: &str,
    tree: &DesktopTreeState,
    is_diff: bool,
    started_at: i64,
    guards: Option<&HashMap<String, GuardElement>>,
) -> delta::DeltaBase {
    let entries: HashMap<&str, &Map<String, Value>> = tree
        .elements
        .iter()
        .filter_map(|e| Some((e.get("element_token")?.as_str()?, e)))
        .collect();
    delta::DeltaBase::new(
        id,
        &tree.shown,
        (!is_diff).then_some(tree.shown_text.as_str()),
        started_at,
        |row| {
            let entry = entries.get(row.driver_token.as_str());
            let state = |key| entry.and_then(|e| e.get(key)).cloned();
            delta::NodeState {
                subrole: guards
                    .and_then(|g| g.get(&row.driver_token))
                    .map(|g| g.subrole.as_str()),
                toggle: state("toggle_state").filter(|v| !v.is_null()),
                expanded: state("expanded").filter(|v| !v.is_null()),
            }
        },
    )
}
