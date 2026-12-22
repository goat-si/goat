//! Cycle-safe nested thread tree fold and deterministic child ordering for R-20C.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::child_kind::{
    EscapedLaunchChild, FoldedNestedChild, LaunchChildState, LaunchLift, LaunchUnfoldedSummary,
    MixedFoldSummary, OrganizedParentMode, SubagentOrigin, ThreadChildClassification,
    ThreadChildClassificationInput, ThreadChildKind, ThreadFoldNodeInput, ThreadFoldOptions,
    ThreadFoldResult, child_state_sort_rank, classify_thread_child, is_active_local_subagent,
    machine_raw_key, more_urgent_lift, own_lift, state_of_lift, stays_folded_under_launcher,
    summarize_mixed_fold,
};

struct LookupIndex<'a> {
    by_scoped: HashMap<&'a str, usize>,
    by_machine_raw: HashMap<String, usize>,
    unique_by_raw: HashMap<&'a str, Option<usize>>,
    hidden_owners: HashMap<String, String>,
    unique_hidden_by_raw: HashMap<String, Option<String>>,
}

impl<'a> LookupIndex<'a> {
    fn resolve_same_machine(&self, machine: &str, raw_id: &str, self_idx: usize) -> Option<usize> {
        if let Some(&idx) = self.by_machine_raw.get(&machine_raw_key(machine, raw_id))
            && idx != self_idx
        {
            return Some(idx);
        }
        None
    }

    fn resolve_target(
        &self,
        preferred_machine: Option<&str>,
        fallback_machine: &str,
        raw_id: &str,
        self_idx: usize,
        walk_hidden: bool,
    ) -> Option<usize> {
        let primary = preferred_machine.unwrap_or(fallback_machine);
        if let Some(idx) = self.resolve_same_machine(primary, raw_id, self_idx) {
            return Some(idx);
        }
        if preferred_machine.is_some()
            && let Some(idx) = self.resolve_same_machine(fallback_machine, raw_id, self_idx)
        {
            return Some(idx);
        }
        if let Some(Some(idx)) = self.unique_by_raw.get(raw_id)
            && *idx != self_idx
        {
            return Some(*idx);
        }
        if !walk_hidden || self.hidden_owners.is_empty() {
            return None;
        }
        let primary_hidden = machine_raw_key(primary, raw_id);
        let fallback_hidden = machine_raw_key(fallback_machine, raw_id);
        let start = if self.hidden_owners.contains_key(&primary_hidden) {
            Some(primary_hidden)
        } else if preferred_machine.is_some() && self.hidden_owners.contains_key(&fallback_hidden) {
            Some(fallback_hidden)
        } else {
            self.unique_hidden_by_raw.get(raw_id).cloned().flatten()
        }?;

        let mut visited: HashSet<String> = HashSet::new();
        visited.insert(start.clone());
        let mut cursor = self.hidden_owners.get(&start).cloned();
        while let Some(key) = cursor {
            if let Some(&idx) = self.by_machine_raw.get(&key)
                && idx != self_idx
            {
                return Some(idx);
            }
            if !visited.insert(key.clone()) {
                return None;
            }
            cursor = self.hidden_owners.get(&key).cloned();
        }
        None
    }
}

/// The row a thread's launch record folds it under, whatever its pin or display parent says.
fn natural_parent(
    index: &LookupIndex<'_>,
    nodes: &[ThreadFoldNodeInput],
    classifications: &[ThreadChildClassification],
    idx: usize,
    options: ThreadFoldOptions,
) -> Option<usize> {
    let node = &nodes[idx];
    let input = &node.classification;
    let moved = input.is_pinned || input.organized_parent_mode != OrganizedParentMode::Unspecified;
    let natural = moved.then(|| {
        classify_thread_child(&ThreadChildClassificationInput {
            is_pinned: false,
            organized_parent_mode: OrganizedParentMode::Unspecified,
            organized_parent_thread_id: None,
            ..input.clone()
        })
    });
    let class = natural.as_ref().unwrap_or(&classifications[idx]);
    let folds = class.folds_under_launcher_row
        || (options.include_active_local_subagents && is_active_local_subagent(node, class));
    if !folds {
        return None;
    }
    index.resolve_target(
        class.target_parent_environment_id.as_deref(),
        &node.machine_id,
        class.target_parent_thread_id.as_deref()?,
        idx,
        true,
    )
}

fn count_unfolded(
    by_parent: &mut BTreeMap<String, LaunchUnfoldedSummary>,
    parent_scoped_id: &str,
    state: LaunchChildState,
) {
    let entry = by_parent
        .entry(parent_scoped_id.to_owned())
        .or_insert_with(|| LaunchUnfoldedSummary {
            parent_scoped_id: parent_scoped_id.to_owned(),
            ..Default::default()
        });
    entry.total = entry.total.saturating_add(1);
    match state {
        LaunchChildState::Attention => entry.attention = entry.attention.saturating_add(1),
        LaunchChildState::Working => entry.running = entry.running.saturating_add(1),
        LaunchChildState::Finished => {}
    }
}

/// Builds the cycle-safe nested child tree fold, deterministic child ordering, priority lifts,
/// and per-parent [`MixedFoldSummary`] counts over a slice of thread cards.
pub fn fold_nested_thread_tree(
    nodes: &[ThreadFoldNodeInput],
    options: ThreadFoldOptions,
) -> ThreadFoldResult {
    let max_indent = options.max_indent_depth;
    let classifications: Vec<ThreadChildClassification> = nodes
        .iter()
        .map(|n| classify_thread_child(&n.classification))
        .collect();

    let mut excluded_ids = Vec::new();
    let mut hidden_subagent_ids = Vec::new();
    let mut visible_indices: Vec<usize> = Vec::with_capacity(nodes.len());

    for (idx, (node, class)) in nodes.iter().zip(classifications.iter()).enumerate() {
        if node.is_archived || class.kind == ThreadChildKind::SideChat {
            excluded_ids.push(node.scoped_id.clone());
            continue;
        }
        if class.hidden_from_top_level_list {
            if options.include_active_local_subagents && is_active_local_subagent(node, class) {
                visible_indices.push(idx);
            } else {
                hidden_subagent_ids.push(node.scoped_id.clone());
            }
            continue;
        }
        visible_indices.push(idx);
    }

    let visible_set: HashSet<usize> = visible_indices.iter().copied().collect();

    // Build lookup maps for visible nodes and hidden subagent owner bridges.
    let mut by_scoped: HashMap<&str, usize> = HashMap::with_capacity(visible_indices.len());
    let mut by_machine_raw: HashMap<String, usize> = HashMap::with_capacity(visible_indices.len());
    let mut unique_by_raw: HashMap<&str, Option<usize>> =
        HashMap::with_capacity(visible_indices.len());

    for &idx in &visible_indices {
        let node = &nodes[idx];
        by_scoped.entry(node.scoped_id.as_str()).or_insert(idx);
        let mk = machine_raw_key(&node.machine_id, &node.raw_thread_id);
        by_machine_raw.entry(mk).or_insert(idx);
        unique_by_raw
            .entry(node.raw_thread_id.as_str())
            .and_modify(|slot| {
                if *slot != Some(idx) {
                    *slot = None;
                }
            })
            .or_insert(Some(idx));
    }

    let mut hidden_owners: HashMap<String, String> = HashMap::new();
    let mut unique_hidden_by_raw: HashMap<String, Option<String>> = HashMap::new();
    for (idx, (node, class)) in nodes.iter().zip(classifications.iter()).enumerate() {
        if node.is_archived || visible_set.contains(&idx) || class.kind != ThreadChildKind::Subagent
        {
            continue;
        }
        let Some(parent_raw) = class.target_parent_thread_id.as_deref() else {
            continue;
        };
        let own_key = machine_raw_key(&node.machine_id, &node.raw_thread_id);
        let parent_env = class
            .target_parent_environment_id
            .as_deref()
            .unwrap_or(&node.machine_id);
        let parent_key = machine_raw_key(parent_env, parent_raw);
        if own_key != parent_key {
            hidden_owners.insert(own_key.clone(), parent_key);
            unique_hidden_by_raw
                .entry(node.raw_thread_id.clone())
                .and_modify(|slot| {
                    if slot.as_deref() != Some(own_key.as_str()) {
                        *slot = None;
                    }
                })
                .or_insert(Some(own_key));
        }
    }

    let index = LookupIndex {
        by_scoped,
        by_machine_raw,
        unique_by_raw,
        hidden_owners,
        unique_hidden_by_raw,
    };

    // Pass 1: candidate parent edges among visible nodes.
    let mut candidate_parent: HashMap<usize, usize> = HashMap::new();
    for &idx in &visible_indices {
        let node = &nodes[idx];
        let class = &classifications[idx];
        if node.classification.is_pinned
            || node.classification.organized_parent_mode == OrganizedParentMode::Detached
        {
            continue;
        }
        let is_manual = node.classification.organized_parent_mode == OrganizedParentMode::Parent;
        let is_active_local =
            options.include_active_local_subagents && is_active_local_subagent(node, class);
        if !is_manual && !class.folds_under_launcher_row && !is_active_local {
            continue;
        }
        let Some(target_raw) = class.target_parent_thread_id.as_deref() else {
            continue;
        };
        let target_idx = if is_manual {
            index
                .by_scoped
                .get(target_raw)
                .copied()
                .filter(|&p| p != idx && nodes[p].machine_id == node.machine_id)
                .or_else(|| index.resolve_same_machine(&node.machine_id, target_raw, idx))
        } else {
            index.resolve_target(
                class.target_parent_environment_id.as_deref(),
                &node.machine_id,
                target_raw,
                idx,
                true,
            )
        };
        if let Some(parent_idx) = target_idx
            && parent_idx != idx
        {
            candidate_parent.insert(idx, parent_idx);
        }
    }

    // Pass 2: O(N) cycle removal — any node on a cycle stays a top-level root.
    let mut walked: HashSet<usize> = HashSet::with_capacity(candidate_parent.len());
    let mut on_loop: HashSet<usize> = HashSet::new();
    let keys_snapshot: Vec<usize> = candidate_parent.keys().copied().collect();
    for start in keys_snapshot {
        if walked.contains(&start) {
            continue;
        }
        let mut path: Vec<usize> = Vec::new();
        let mut on_path: HashSet<usize> = HashSet::new();
        let mut cur = Some(start);
        while let Some(k) = cur {
            if on_path.contains(&k) {
                if let Some(pos) = path.iter().position(|&x| x == k) {
                    for &cycle_node in &path[pos..] {
                        on_loop.insert(cycle_node);
                    }
                }
                break;
            }
            if walked.contains(&k) {
                break;
            }
            path.push(k);
            on_path.insert(k);
            cur = candidate_parent.get(&k).copied();
        }
        for k in path {
            walked.insert(k);
        }
    }
    for k in on_loop {
        candidate_parent.remove(&k);
    }

    // Pass 3: candidate adjacency lists (preserving deterministic input order).
    let mut candidate_children: HashMap<usize, Vec<usize>> = HashMap::new();
    for &idx in &visible_indices {
        if let Some(&parent_idx) = candidate_parent.get(&idx) {
            candidate_children.entry(parent_idx).or_default().push(idx);
        }
    }

    // Pass 4: bottom-up lift & fold retention decision (iterative post-order to avoid stack overflow
    // on deep chains).
    let mut post_order: Vec<usize> = Vec::with_capacity(visible_indices.len());
    let mut visited_dfs: HashSet<usize> = HashSet::with_capacity(visible_indices.len());
    for &root in &visible_indices {
        if candidate_parent.contains_key(&root) || !visited_dfs.insert(root) {
            continue;
        }
        let mut stack: Vec<(usize, bool)> = vec![(root, false)];
        while let Some((node_idx, expanded)) = stack.pop() {
            if expanded {
                post_order.push(node_idx);
            } else {
                stack.push((node_idx, true));
                if let Some(kids) = candidate_children.get(&node_idx) {
                    for &kid in kids.iter().rev() {
                        if visited_dfs.insert(kid) {
                            stack.push((kid, false));
                        }
                    }
                }
            }
        }
    }

    let mut parent_by_child: HashMap<usize, usize> = HashMap::new();
    let mut folded_children_by_parent: HashMap<usize, Vec<usize>> = HashMap::new();
    let mut combined_lift: HashMap<usize, Option<LaunchLift>> =
        HashMap::with_capacity(visible_indices.len());
    let mut lift_by_parent_idx: HashMap<usize, LaunchLift> = HashMap::new();
    let mut state_by_idx: HashMap<usize, LaunchChildState> =
        HashMap::with_capacity(visible_indices.len());
    let mut unseen_set: BTreeSet<usize> = BTreeSet::new();

    for &idx in &post_order {
        let node = &nodes[idx];
        let mut below: Option<LaunchLift> = None;
        if let Some(kids) = candidate_children.get(&idx) {
            for &kid_idx in kids {
                let kid = &nodes[kid_idx];
                let kid_class = &classifications[kid_idx];
                let raw_kid_lift = combined_lift.get(&kid_idx).copied().flatten();
                let is_manual =
                    kid.classification.organized_parent_mode != OrganizedParentMode::Unspecified;
                let is_remote_task = !is_manual && kid_class.is_remote_delegated;
                let is_local_sub = !is_manual
                    && kid_class.kind == ThreadChildKind::Subagent
                    && kid_class.subagent_origin == Some(SubagentOrigin::LocalParent);

                let effective_lift = if is_remote_task {
                    raw_kid_lift.filter(|l| matches!(l, LaunchLift::Approval | LaunchLift::Input))
                } else if is_local_sub {
                    raw_kid_lift.filter(|l| *l != LaunchLift::Unseen)
                } else {
                    raw_kid_lift
                };
                if is_remote_task || is_local_sub {
                    unseen_set.remove(&kid_idx);
                }
                let child_settled = is_remote_task || is_local_sub || kid.is_settled;
                if stays_folded_under_launcher(
                    effective_lift,
                    child_settled,
                    node.is_snoozed,
                    node.is_settled,
                ) {
                    parent_by_child.insert(kid_idx, idx);
                    folded_children_by_parent
                        .entry(idx)
                        .or_default()
                        .push(kid_idx);
                    below = more_urgent_lift(below, effective_lift);
                }
            }
        }
        if let Some(b) = below {
            lift_by_parent_idx.insert(idx, b);
        }
        let own = own_lift(node, candidate_parent.contains_key(&idx));
        if own == Some(LaunchLift::Unseen) {
            unseen_set.insert(idx);
        }
        let combined = more_urgent_lift(own, below);
        combined_lift.insert(idx, combined);
        state_by_idx.insert(idx, state_of_lift(combined));
    }

    // Pass 5: sort siblings within each parent group (Attention -> Working -> Finished, newest first).
    for siblings in folded_children_by_parent.values_mut() {
        siblings.sort_by(|&a, &b| {
            let sa = state_by_idx
                .get(&a)
                .copied()
                .unwrap_or(LaunchChildState::Finished);
            let sb = state_by_idx
                .get(&b)
                .copied()
                .unwrap_or(LaunchChildState::Finished);
            child_state_sort_rank(sa)
                .cmp(&child_state_sort_rank(sb))
                .then_with(|| nodes[b].updated_at_ms.cmp(&nodes[a].updated_at_ms))
                .then_with(|| a.cmp(&b))
                .then_with(|| nodes[a].scoped_id.cmp(&nodes[b].scoped_id))
        });
    }

    // Pass 6: collect roots, iterative pre-order nested children, and per-parent mixed summaries.
    let mut root_scoped_ids = Vec::new();
    let mut nested_children = Vec::new();
    let mut direct_folded_by_parent: BTreeMap<String, Vec<FoldedNestedChild>> = BTreeMap::new();

    for &idx in &visible_indices {
        if parent_by_child.contains_key(&idx) {
            continue;
        }
        let root_id = nodes[idx].scoped_id.clone();
        root_scoped_ids.push(root_id.clone());

        // Iterative pre-order walk of this root's folded subtree.
        let mut stack: Vec<(usize, usize, u32)> = Vec::new();
        if let Some(kids) = folded_children_by_parent.get(&idx) {
            for &kid in kids.iter().rev() {
                stack.push((kid, idx, 1));
            }
        }
        while let Some((child_idx, parent_idx, depth)) = stack.pop() {
            let child = &nodes[child_idx];
            let class = &classifications[child_idx];
            let state = state_by_idx
                .get(&child_idx)
                .copied()
                .unwrap_or(LaunchChildState::Finished);
            let raw_lift = combined_lift.get(&child_idx).copied().flatten();
            let is_manual =
                child.classification.organized_parent_mode != OrganizedParentMode::Unspecified;
            let suppress_unseen = !is_manual
                && (class.is_remote_delegated
                    || (class.kind == ThreadChildKind::Subagent
                        && class.subagent_origin == Some(SubagentOrigin::LocalParent)));
            let lift = if suppress_unseen {
                raw_lift.filter(|l| *l != LaunchLift::Unseen)
            } else {
                raw_lift
            };
            let entry = FoldedNestedChild {
                scoped_id: child.scoped_id.clone(),
                parent_scoped_id: nodes[parent_idx].scoped_id.clone(),
                root_scoped_id: root_id.clone(),
                kind: class.kind,
                subagent_origin: class.subagent_origin,
                depth,
                visual_indent_depth: depth.min(max_indent),
                state,
                lift,
            };
            direct_folded_by_parent
                .entry(entry.parent_scoped_id.clone())
                .or_default()
                .push(entry.clone());
            nested_children.push(entry);

            if let Some(grandkids) = folded_children_by_parent.get(&child_idx) {
                for &gk in grandkids.iter().rev() {
                    stack.push((gk, child_idx, depth.saturating_add(1)));
                }
            }
        }
    }

    let summaries: Vec<MixedFoldSummary> = direct_folded_by_parent
        .iter()
        .map(|(parent_id, kids)| summarize_mixed_fold(parent_id, kids))
        .collect();

    // Pass 7: children that keep a row of their own, by the launcher whose counts still hold them.
    let mut unfolded: BTreeMap<String, LaunchUnfoldedSummary> = BTreeMap::new();
    let mut unfolded_escaped: BTreeMap<String, LaunchUnfoldedSummary> = BTreeMap::new();
    let mut escaped_children = Vec::new();
    for &idx in &visible_indices {
        if parent_by_child.contains_key(&idx) {
            continue;
        }
        let state = state_by_idx
            .get(&idx)
            .copied()
            .unwrap_or(LaunchChildState::Finished);
        if let Some(parent) = natural_parent(&index, nodes, &classifications, idx, options) {
            count_unfolded(&mut unfolded, &nodes[parent].scoped_id, state);
        }
        if let Some(&parent) = candidate_parent.get(&idx) {
            let parent_scoped_id = &nodes[parent].scoped_id;
            count_unfolded(&mut unfolded_escaped, parent_scoped_id, state);
            escaped_children.push(EscapedLaunchChild {
                scoped_id: nodes[idx].scoped_id.clone(),
                parent_scoped_id: parent_scoped_id.clone(),
                kind: classifications[idx].kind,
                state,
                lift: combined_lift.get(&idx).copied().flatten(),
            });
        }
    }

    let state_by_id: BTreeMap<String, LaunchChildState> = visible_indices
        .iter()
        .map(|&idx| {
            (
                nodes[idx].scoped_id.clone(),
                state_by_idx
                    .get(&idx)
                    .copied()
                    .unwrap_or(LaunchChildState::Finished),
            )
        })
        .collect();

    let lift_by_parent_id: BTreeMap<String, LaunchLift> = lift_by_parent_idx
        .into_iter()
        .map(|(idx, lift)| (nodes[idx].scoped_id.clone(), lift))
        .collect();

    let folded_unseen_ids: Vec<String> = unseen_set
        .into_iter()
        .filter(|idx| parent_by_child.contains_key(idx))
        .map(|idx| nodes[idx].scoped_id.clone())
        .collect();

    ThreadFoldResult {
        root_scoped_ids,
        nested_children,
        summaries,
        state_by_id,
        lift_by_parent_id,
        folded_unseen_ids,
        hidden_subagent_ids,
        excluded_ids,
        unfolded_by_parent: unfolded.into_values().collect(),
        unfolded_escaped_by_parent: unfolded_escaped.into_values().collect(),
        escaped_children,
    }
}
