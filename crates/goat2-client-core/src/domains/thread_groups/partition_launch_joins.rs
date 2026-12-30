//! Cross-machine / cross-project foldable descendant and ancestor BFS joins.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use super::partition_launch_fold::{
    classification_input_for, is_hidden_lineage_child, raw_classification_input_for,
};
use super::partition_models::PartitionThreadInput;
use super::thread_ref::{machine_raw_key, raw_thread_id};
use crate::composer_subagent::{OrganizedParentMode, ThreadChildKind, classify_thread_child};

/// Builds a lightweight candidate-parent lookup over `threads` (plus hidden subagent bridges in
/// `all_threads`) for cross-machine descendant/ancestor BFS joins.
fn build_candidate_parent_edges(
    visible: &[PartitionThreadInput],
    all_threads: &[PartitionThreadInput],
) -> HashMap<String, String> {
    let visible_ids: HashSet<&str> = visible.iter().map(|t| t.id.as_str()).collect();
    let mut by_id: HashMap<&str, &PartitionThreadInput> = HashMap::with_capacity(visible.len());
    let mut by_machine_raw: HashMap<String, &str> = HashMap::with_capacity(visible.len());
    let mut unique_by_raw: HashMap<String, Option<&str>> = HashMap::with_capacity(visible.len());
    for thread in visible {
        by_id.insert(thread.id.as_str(), thread);
        let raw = raw_thread_id(&thread.id);
        by_machine_raw
            .entry(machine_raw_key(&thread.machine_id, &raw))
            .or_insert(thread.id.as_str());
        unique_by_raw
            .entry(raw)
            .and_modify(|slot| {
                if *slot != Some(thread.id.as_str()) {
                    *slot = None;
                }
            })
            .or_insert(Some(thread.id.as_str()));
    }

    let mut hidden_owners: HashMap<String, String> = HashMap::new();
    let mut unique_hidden_by_raw: HashMap<String, Option<String>> = HashMap::new();
    for thread in all_threads {
        if thread.is_archived
            || thread.side_chat_of_thread_id.is_some()
            || visible_ids.contains(thread.id.as_str())
        {
            continue;
        }
        let class = classify_thread_child(&raw_classification_input_for(thread));
        if class.kind != ThreadChildKind::Subagent {
            continue;
        }
        let Some(parent_raw) = class.target_parent_thread_id.as_deref() else {
            continue;
        };
        let raw_self = raw_thread_id(&thread.id);
        let own_key = machine_raw_key(&thread.machine_id, &raw_self);
        let parent_env = class
            .target_parent_environment_id
            .as_deref()
            .unwrap_or(&thread.machine_id);
        let parent_key = machine_raw_key(parent_env, parent_raw);
        if own_key != parent_key {
            hidden_owners.insert(own_key.clone(), parent_key);
            unique_hidden_by_raw
                .entry(raw_self)
                .and_modify(|slot| {
                    if slot.as_deref() != Some(own_key.as_str()) {
                        *slot = None;
                    }
                })
                .or_insert(Some(own_key));
        }
    }

    let resolve_same_machine = |machine: &str, raw: &str, self_id: &str| -> Option<String> {
        if let Some(direct) = by_id.get(raw)
            && direct.id != self_id
            && direct.machine_id == machine
        {
            return Some(direct.id.clone());
        }
        by_machine_raw
            .get(&machine_raw_key(machine, raw))
            .copied()
            .filter(|&id| id != self_id)
            .map(str::to_owned)
    };

    let mut edges = HashMap::new();
    for thread in visible {
        if thread.is_pinned || thread.organized_parent_mode == OrganizedParentMode::Detached {
            continue;
        }
        let class = classify_thread_child(&classification_input_for(thread));
        if !class.folds_under_launcher_row {
            continue;
        }
        let Some(target_raw) = class.target_parent_thread_id.as_deref() else {
            continue;
        };
        let parent = if thread.organized_parent_mode == OrganizedParentMode::Parent {
            resolve_same_machine(&thread.machine_id, target_raw, &thread.id)
        } else {
            let preferred = class.target_parent_environment_id.as_deref();
            let primary = preferred.unwrap_or(&thread.machine_id);
            resolve_same_machine(primary, target_raw, &thread.id)
                .or_else(|| {
                    // A launcher whose machine is named is on that machine or not here.
                    if preferred.is_some() {
                        return None;
                    }
                    unique_by_raw
                        .get(target_raw)
                        .copied()
                        .flatten()
                        .filter(|&id| id != thread.id)
                        .map(str::to_owned)
                })
                .or_else(|| {
                    if hidden_owners.is_empty() {
                        return None;
                    }
                    let primary_h = machine_raw_key(primary, target_raw);
                    let start = if hidden_owners.contains_key(&primary_h) {
                        Some(primary_h)
                    } else if preferred.is_some() {
                        None
                    } else {
                        unique_hidden_by_raw.get(target_raw).cloned().flatten()
                    }?;
                    let mut visited = HashSet::from([start.clone()]);
                    let mut cursor = hidden_owners.get(&start).cloned();
                    while let Some(key) = cursor {
                        if let Some(&hit) = by_machine_raw.get(&key)
                            && hit != thread.id
                        {
                            return Some(hit.to_owned());
                        }
                        if !visited.insert(key.clone()) {
                            return None;
                        }
                        cursor = hidden_owners.get(&key).cloned();
                    }
                    None
                })
        };
        if let Some(parent_id) = parent {
            edges.insert(thread.id.clone(), parent_id);
        }
    }
    edges
}

/// The parent row of every thread in `threads` that folds under another one, as `(child_id, parent_id)` in input order.
/// Archived threads, side chats and hidden subagents have no row, so they are neither child nor parent.
pub fn resolve_parent_links(threads: &[PartitionThreadInput]) -> Vec<(String, String)> {
    let visible: Vec<PartitionThreadInput> = threads
        .iter()
        .filter(|t| {
            !t.is_archived && t.side_chat_of_thread_id.is_none() && !is_hidden_lineage_child(t)
        })
        .cloned()
        .collect();
    let mut edges = build_candidate_parent_edges(&visible, threads);
    visible
        .into_iter()
        .filter_map(|t| edges.remove(&t.id).map(|parent| (t.id, parent)))
        .collect()
}

/// Cross-machine / cross-project launch join (`threadListV2.ts:570-615`):
/// when a scope filter is active, pulls foldable descendants of scoped parents from `all_live`
/// via O(N) BFS so child counts and lifts stay complete. Returns `(listed, joined_ids)`.
pub fn join_foldable_descendants(
    scoped: &[PartitionThreadInput],
    all_live: &[PartitionThreadInput],
    all_threads: &[PartitionThreadInput],
    has_scope_filter: bool,
) -> (Vec<PartitionThreadInput>, BTreeSet<String>) {
    if !has_scope_filter || scoped.is_empty() || all_live.len() <= scoped.len() {
        return (scoped.to_vec(), BTreeSet::new());
    }
    let edges = build_candidate_parent_edges(all_live, all_threads);
    let mut children_by_parent: HashMap<&str, Vec<&PartitionThreadInput>> = HashMap::new();
    for thread in all_live {
        if let Some(parent_id) = edges.get(&thread.id) {
            children_by_parent
                .entry(parent_id.as_str())
                .or_default()
                .push(thread);
        }
    }
    if children_by_parent.is_empty() {
        return (scoped.to_vec(), BTreeSet::new());
    }

    let mut listed = scoped.to_vec();
    let mut listed_set: HashSet<String> = scoped.iter().map(|t| t.id.clone()).collect();
    let mut joined_ids = BTreeSet::new();
    let mut queue: VecDeque<String> = scoped.iter().map(|t| t.id.clone()).collect();

    while let Some(parent_id) = queue.pop_front() {
        if let Some(kids) = children_by_parent.get(parent_id.as_str()) {
            for &child in kids {
                if listed_set.insert(child.id.clone()) {
                    joined_ids.insert(child.id.clone());
                    listed.push(child.clone());
                    queue.push_back(child.id.clone());
                }
            }
        }
    }

    (listed, joined_ids)
}

/// Collects foldable descendant IDs in `candidates` whose ancestor is already present in `roots`.
pub fn collect_foldable_descendant_ids(
    roots: &[PartitionThreadInput],
    candidates: &[PartitionThreadInput],
) -> Vec<String> {
    if roots.is_empty() || candidates.is_empty() {
        return Vec::new();
    }
    let mut combined: Vec<PartitionThreadInput> =
        Vec::with_capacity(roots.len() + candidates.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(roots.len() + candidates.len());
    for t in roots {
        if seen.insert(t.id.as_str()) {
            combined.push(t.clone());
        }
    }
    for t in candidates {
        if !t.is_archived && t.side_chat_of_thread_id.is_none() && seen.insert(t.id.as_str()) {
            combined.push(t.clone());
        }
    }
    let visible: Vec<PartitionThreadInput> = combined
        .iter()
        .filter(|t| !is_hidden_lineage_child(t))
        .cloned()
        .collect();
    let edges = build_candidate_parent_edges(&visible, &combined);
    let mut children_by_parent: HashMap<&str, Vec<&str>> = HashMap::new();
    for t in &visible {
        if let Some(parent_id) = edges.get(&t.id) {
            children_by_parent
                .entry(parent_id.as_str())
                .or_default()
                .push(t.id.as_str());
        }
    }
    let mut known: HashSet<String> = roots.iter().map(|t| t.id.clone()).collect();
    let mut result = Vec::new();
    let mut queue: VecDeque<String> = roots.iter().map(|t| t.id.clone()).collect();
    while let Some(parent_id) = queue.pop_front() {
        if let Some(kids) = children_by_parent.get(parent_id.as_str()) {
            for &kid in kids {
                if known.insert(kid.to_owned()) {
                    result.push(kid.to_owned());
                    queue.push_back(kid.to_owned());
                }
            }
        }
    }
    result
}

/// Collects missing launcher/parent ancestor IDs in `candidates` for any child already in `listed`.
pub fn collect_foldable_ancestor_ids(
    listed: &[PartitionThreadInput],
    candidates: &[PartitionThreadInput],
    allowed_machine_id: Option<&str>,
) -> Vec<String> {
    if listed.is_empty() || candidates.is_empty() {
        return Vec::new();
    }
    let mut combined: Vec<PartitionThreadInput> =
        Vec::with_capacity(listed.len() + candidates.len());
    let mut seen: HashSet<&str> = HashSet::with_capacity(listed.len() + candidates.len());
    for t in listed {
        if seen.insert(t.id.as_str()) {
            combined.push(t.clone());
        }
    }
    for t in candidates {
        if !t.is_archived && t.side_chat_of_thread_id.is_none() && seen.insert(t.id.as_str()) {
            combined.push(t.clone());
        }
    }
    let visible: Vec<PartitionThreadInput> = combined
        .iter()
        .filter(|t| !is_hidden_lineage_child(t))
        .cloned()
        .collect();
    let by_id: HashMap<&str, &PartitionThreadInput> =
        visible.iter().map(|t| (t.id.as_str(), t)).collect();
    let edges = build_candidate_parent_edges(&visible, &combined);
    let mut known: HashSet<String> = listed.iter().map(|t| t.id.clone()).collect();
    let mut result = Vec::new();
    let mut queue: VecDeque<String> = listed.iter().map(|t| t.id.clone()).collect();
    while let Some(child_id) = queue.pop_front() {
        let Some(parent_id) = edges.get(&child_id) else {
            continue;
        };
        let Some(&parent) = by_id.get(parent_id.as_str()) else {
            continue;
        };
        if let Some(allowed) = allowed_machine_id
            && parent.machine_id != allowed
        {
            continue;
        }
        if known.insert(parent.id.clone()) {
            result.push(parent.id.clone());
            queue.push_back(parent.id.clone());
        }
    }
    result
}
