//! ACP v2 `session/rewind` child-session/descendant pruning and `thread/read` subagent `cwd`
//! backfill (preserving existing `reasoning_effort`).

use std::collections::HashSet;

use serde_json::Value;

use super::*;
use crate::engine::rewind::parse_thread_read_metadata;

impl SubagentTracker {
    /// Record the first `subagent_update` sequence and parent session for `child_session_id`.
    /// First-seen sequence is sticky so later updates never push an earlier child past a cursor.
    pub fn note_child_first_update(
        &mut self,
        child_session_id: &str,
        parent_session_id: Option<&str>,
        seq: u64,
    ) {
        self.child_first_seq
            .entry(child_session_id.to_owned())
            .or_insert(seq);
        if let Some(parent) = parent_session_id
            && !parent.is_empty()
            && parent != child_session_id
        {
            self.child_parents
                .entry(child_session_id.to_owned())
                .or_insert_with(|| parent.to_owned());
        }
    }

    /// Prune all child sessions whose first `subagent_update` occurred strictly after `cursor_seq`
    /// together with all transitive descendants, clearing every per-child map so pruned IDs can
    /// be cleanly reused after rewind.
    pub fn prune_after_cursor(&mut self, cursor_seq: u64) -> Vec<String> {
        let mut pruned: HashSet<String> = self
            .child_first_seq
            .iter()
            .filter(|&(_, &first_seq)| first_seq > cursor_seq)
            .map(|(child, _)| child.clone())
            .collect();
        // Transitive closure: any descendant of a pruned child session is also pruned.
        loop {
            let mut added = Vec::new();
            for (child, parent) in &self.child_parents {
                if !pruned.contains(child) && pruned.contains(parent) {
                    added.push(child.clone());
                }
            }
            if added.is_empty() {
                break;
            }
            pruned.extend(added);
        }
        if pruned.is_empty() {
            return Vec::new();
        }
        let mut pruned_task_ids = HashSet::new();
        let mut pruned_item_ids = HashSet::new();
        self.subagents.retain(|s| {
            let drop_it = s
                .child_session_id
                .as_deref()
                .is_some_and(|c| pruned.contains(c))
                || pruned.contains(&s.native_task_id);
            if drop_it {
                pruned_task_ids.insert(s.native_task_id.clone());
                pruned_item_ids.insert(Self::item_id_of(s));
            }
            !drop_it
        });
        for child in &pruned {
            self.child_first_seq.remove(child);
            self.child_parents.remove(child);
            self.pending_child.remove(child);
            self.child_states.remove(child);
            self.pending_wakes.remove(&child.to_ascii_lowercase());
            self.subagent_cwds.remove(child);
            self.subagent_reasoning_efforts.remove(child);
        }
        self.delegations
            .retain(|task, child| !pruned.contains(child) && !pruned_task_ids.contains(task));
        for task in &pruned_task_ids {
            self.launch_tools.remove(task);
            self.held_tools.remove(task);
        }
        self.finished_children.retain(|(item_id, child)| {
            let keep = !pruned.contains(child) && !pruned_item_ids.contains(item_id);
            if !keep {
                pruned_item_ids.insert(item_id.clone());
            }
            keep
        });
        self.finished_details
            .retain(|(item_id, _)| !pruned_item_ids.contains(item_id));
        let mut result: Vec<String> = pruned.into_iter().collect();
        result.sort();
        result
    }

    /// First `subagent_update` sequence recorded for `child_session_id`, if currently tracked.
    pub fn child_first_update_seq(&self, child_session_id: &str) -> Option<u64> {
        self.child_first_seq.get(child_session_id).copied()
    }

    /// Summary `(native_task_id, title, child_session_id)` of currently running subagents.
    pub fn running_summary(&self) -> Vec<(String, Option<String>, Option<String>)> {
        self.subagents
            .iter()
            .filter(|s| !is_terminal(s.status.clone()))
            .map(|s| {
                (
                    s.native_task_id.clone(),
                    s.title.clone(),
                    s.child_session_id.clone(),
                )
            })
            .collect()
    }

    /// Record a subagent's known `reasoning_effort` (e.g. from its launch parameters).
    pub fn set_subagent_reasoning_effort(&mut self, child_session_id: &str, effort: &str) {
        let effort = effort.trim();
        if !child_session_id.is_empty() && !effort.is_empty() {
            self.subagent_reasoning_efforts
                .insert(child_session_id.to_owned(), effort.to_owned());
        }
    }

    /// Backfill a subagent's `cwd` from a `thread/read` response without ever clobbering an
    /// already-recorded `reasoning_effort`.
    pub fn backfill_from_thread_read(
        &mut self,
        child_session_id: &str,
        response: &Value,
    ) -> Option<String> {
        let (cwd, effort) = parse_thread_read_metadata(response);
        if let Some(ref cwd) = cwd {
            self.subagent_cwds
                .entry(child_session_id.to_owned())
                .or_insert_with(|| cwd.clone());
        }
        // Only fill reasoning_effort when absent; never clobber an existing reasoning effort
        // with null/omitted/fallback values from `thread/read`.
        if let Some(effort) = effort {
            self.subagent_reasoning_efforts
                .entry(child_session_id.to_owned())
                .or_insert(effort);
        }
        self.subagent_cwds.get(child_session_id).cloned()
    }

    pub fn subagent_cwd(&self, child_session_id: &str) -> Option<&str> {
        self.subagent_cwds.get(child_session_id).map(String::as_str)
    }

    pub fn subagent_reasoning_effort(&self, child_session_id: &str) -> Option<&str> {
        self.subagent_reasoning_efforts
            .get(child_session_id)
            .map(String::as_str)
    }
}
