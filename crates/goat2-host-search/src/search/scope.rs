//! Scopes of a chat history search (W4-1): the threads a `thread` or `subtree` search covers and the time
//! bounds a person or agent writes. Pure functions over cards and strings; the host and the MCP layer call them.

use std::collections::{HashMap, HashSet, VecDeque};

use goat2_contracts::{ThreadCard, ThreadId};

/// At most this many threads in one `subtree` search (a bound on the SQL `IN` list and the walk).
pub const SUBTREE_MAX_THREADS: usize = 500;

/// A `subtree` search's threads: `root` first, then every thread under it, breadth first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subtree {
    pub thread_ids: Vec<ThreadId>,
    /// More than [SUBTREE_MAX_THREADS] threads: the deepest ones were left out.
    pub truncated: bool,
}

/// `root` and its descendants among `cards`. A thread's parents are its `parent` (a local
/// `task.create` / `thread.start` child), its `launchedBy` (a `thread.launch`) and its `forkedFrom`,
/// as v1 `childrenOf` (`launchedBy` plus `parentThreadId`, which holds forks and task children,
/// orchestratorMcpThreadLineage.ts:34-41 @ 916b5ccc1b2). A launcher on another machine matches no
/// local card, so it adds nothing; a side chat is not a child. Each thread is listed once, so a loop
/// in the lineage ends the walk there.
pub fn subtree_thread_ids(cards: &[ThreadCard], root: &ThreadId) -> Subtree {
    let mut children: HashMap<&str, Vec<&ThreadId>> = HashMap::new();
    for card in cards {
        let parent = card.parent.as_ref().map(|p| p.thread_id.as_str());
        let launcher = card.launched_by.as_ref().map(|l| l.thread_id.as_str());
        let fork = card.forked_from.as_ref().map(|f| f.thread_id.as_str());
        for up in [parent, launcher, fork].into_iter().flatten() {
            if up != card.id.as_str() {
                children.entry(up).or_default().push(&card.id);
            }
        }
    }
    for list in children.values_mut() {
        list.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        list.dedup();
    }
    let mut seen: HashSet<&str> = HashSet::from([root.as_str()]);
    let mut thread_ids = vec![root.clone()];
    let mut queue: VecDeque<&str> = VecDeque::from([root.as_str()]);
    let mut truncated = false;
    'walk: while let Some(id) = queue.pop_front() {
        for child in children.get(id).into_iter().flatten() {
            if !seen.insert(child.as_str()) {
                continue;
            }
            if thread_ids.len() >= SUBTREE_MAX_THREADS {
                truncated = true;
                break 'walk;
            }
            thread_ids.push((*child).clone());
            queue.push_back(child.as_str());
        }
    }
    Subtree {
        thread_ids,
        truncated,
    }
}

/// The thread a `thread` or `subtree` search of another machine starts at. The asking machine does
/// not know the peer's lineage, so it sends the root and the peer walks its own cards
/// ([resolve_scope_root]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeRoot {
    pub thread_id: ThreadId,
    /// `subtree`: the root and every thread under it; else the root alone.
    pub subtree: bool,
}

/// Turn `req.scope_root` into the thread ids of this machine's `cards`. Ok(true) when the subtree
/// passed [SUBTREE_MAX_THREADS] and its deepest threads were left out; Err when this machine has no
/// such thread. A request without a root is left as it is.
pub fn resolve_scope_root(
    req: &mut crate::SearchRequest,
    cards: &[ThreadCard],
) -> Result<bool, &'static str> {
    let Some(root) = req.scope_root.take() else {
        return Ok(false);
    };
    if !cards.iter().any(|c| c.id == root.thread_id) {
        return Err("no such thread on this machine");
    }
    if !root.subtree {
        req.thread_ids = Some(vec![root.thread_id]);
        return Ok(false);
    }
    let subtree = subtree_thread_ids(cards, &root.thread_id);
    req.thread_ids = Some(subtree.thread_ids);
    Ok(subtree.truncated)
}

/// A `since` / `until` bound as RFC 3339 (UTC), from RFC 3339 or a bare `YYYY-MM-DD` date (UTC). `since`
/// is inclusive and `until` exclusive; a bare date as `until` covers that whole day. None when `raw` is
/// neither form.
pub fn time_bound(raw: &str, until: bool) -> Option<String> {
    let raw = raw.trim();
    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(raw) {
        return Some(
            at.with_timezone(&chrono::Utc)
                .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        );
    }
    let day = chrono::NaiveDate::parse_from_str(raw, "%Y-%m-%d").ok()?;
    let day = if until { day.succ_opt()? } else { day };
    Some(
        day.and_hms_opt(0, 0, 0)?
            .and_utc()
            .to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_date_until_covers_that_day_and_rfc3339_passes_through() {
        assert_eq!(
            time_bound("2026-12-01", false).as_deref(),
            Some("2026-12-01T00:00:00.000000Z")
        );
        assert_eq!(
            time_bound("2026-12-01", true).as_deref(),
            Some("2026-12-02T00:00:00.000000Z")
        );
        assert_eq!(
            time_bound("2026-12-01T09:30:00+09:00", true).as_deref(),
            Some("2026-12-01T00:30:00.000000Z")
        );
        assert_eq!(time_bound("yesterday", false), None);
        assert_eq!(time_bound("2026-13-01", false), None);
    }
}
