//! Cross-machine launch rollup helpers (`launch_pages/2`).

use super::*;

pub(super) type CrossLaunchKey = (Reverse<i64>, Reverse<i64>, Option<String>, ThreadId);
pub(in crate::ws) type LauncherKey = (Option<String>, String);
pub(in crate::ws) type ChildKey = (Option<String>, ThreadId);

pub(super) fn cross_launch_key(
    order: Order,
    node: Option<&str>,
    card: &ThreadCard,
) -> CrossLaunchKey {
    let (primary, secondary, id) = order.key(card);
    (primary, secondary, node.map(str::to_owned), id)
}

pub(super) fn resolve_launcher_target(
    child_node: Option<&str>,
    launch: &goat2_contracts::LaunchLineage,
    local_node_id: Option<&str>,
) -> LauncherKey {
    let launcher_node = match launch
        .environment_id
        .as_ref()
        .map(|id| id.as_str().trim())
        .filter(|s| !s.is_empty())
    {
        None => child_node.map(str::to_owned),
        Some(env_id) if local_node_id == Some(env_id) => None,
        Some(env_id) => Some(env_id.to_owned()),
    };
    (launcher_node, launch.thread_id.as_str().to_owned())
}

pub(super) fn fleet_family_ids(
    cards: &[(Option<&str>, &ThreadCard)],
    local_node_id: Option<&str>,
) -> HashSet<LauncherKey> {
    let mut family = HashSet::new();
    for (node, card) in cards {
        let own_node = node.map(str::to_owned);
        if let Some(launch) = &card.launched_by {
            family.insert(resolve_launcher_target(*node, launch, local_node_id));
        }
        if let Some(p) = &card.parent {
            family.insert((own_node.clone(), p.thread_id.0.clone()));
        }
        if let Some(p) = &card.forked_from {
            family.insert((own_node.clone(), p.thread_id.0.clone()));
        }
        if let Some(p) = &card.side_chat_of {
            family.insert((own_node, p.0.clone()));
        }
    }
    family
}

pub(super) fn fleet_live_launchers<'a>(
    cards: &[(Option<&str>, &'a ThreadCard)],
) -> HashMap<LauncherKey, &'a ThreadCard> {
    cards
        .iter()
        .filter(|(_, c)| c.archived_at.is_none())
        .map(|(node, c)| ((node.map(str::to_owned), c.id.0.clone()), *c))
        .collect()
}

pub(super) fn folded_launcher_cross_machine(
    child_node: Option<&str>,
    card: &ThreadCard,
    launchers: &HashMap<LauncherKey, &ThreadCard>,
    family: &HashSet<LauncherKey>,
    local_node_id: Option<&str>,
) -> Option<LauncherKey> {
    let launch = card.launched_by.as_ref()?;
    if launch.kind != goat2_contracts::LaunchLineageKind::Launch
        || launch.via == Some(goat2_contracts::LaunchLineageVia::DelegateTask)
        || card.organized_parent_thread_id.is_some()
        || card.unread
        || !quiet(card)
        || family.contains(&(child_node.map(str::to_owned), card.id.0.clone()))
    {
        return None;
    }
    let target = resolve_launcher_target(child_node, launch, local_node_id);
    launchers
        .get(&target)
        .is_some_and(|launcher| folds_under(card, launcher))
        .then_some(target)
}

pub(super) fn window_cross_launch(
    mut rows: Vec<CrossLaunchKey>,
    order: Order,
    node_id: Option<String>,
    parent: String,
    before: Option<&CrossLaunchKey>,
    limit: usize,
    omitted_count: u32,
) -> (Vec<CrossLaunchKey>, ProjectCardPage) {
    let total_count = rows.len() as u32;
    if let Some(key) = before {
        rows.retain(|row| row > key);
    }
    let remaining = rows.len().saturating_sub(limit) as u32;
    if remaining > 0 {
        rows.select_nth_unstable(limit);
    }
    rows.truncate(limit);
    rows.sort_unstable();
    let before = (remaining > 0)
        .then(|| encode_cursor(&("launch_x", order, &node_id, &parent, &rows[limit - 1])));
    (
        rows,
        ProjectCardPage {
            node_id,
            project_id: None,
            parent_thread_id: Some(parent),
            group_key: None,
            before,
            total_count,
            remaining,
            omitted_count,
            archived: false,
            subagents: false,
            unread_count: 0,
        },
    )
}
