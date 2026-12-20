//! Project windows are projections of a fresh card index, independent of feed cursors.
//! The same ordering and eligibility rules apply to bootstrap, resets and terminal reads.

use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::{
    LAUNCH_PAGE_INITIAL, LAUNCH_PAGE_STEP, ProjectCardPage, ProjectCardRequest, SettledOverride,
    ThreadCard, ThreadKind, ThreadStatus,
};
use std::{cmp::Reverse, sync::Mutex};

#[path = "project_pages_list.rs"]
mod fleet_list;

const INITIAL: usize = 10;
const STEP: usize = 20;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, Deserialize)]
enum Order {
    #[default]
    Updated,
    Created,
    Settled,
}

type Key = (Reverse<i64>, Reverse<i64>, ThreadId);
type CrossLaunchKey = (Reverse<i64>, Reverse<i64>, Option<String>, ThreadId);
pub(super) type LauncherKey = (Option<String>, String);
pub(super) type ChildKey = (Option<String>, ThreadId);

fn cross_launch_key(order: Order, node: Option<&str>, card: &ThreadCard) -> CrossLaunchKey {
    let (primary, secondary, id) = order.key(card);
    (primary, secondary, node.map(str::to_owned), id)
}

fn resolve_launcher_target(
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

fn fleet_family_ids(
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

fn fleet_live_launchers<'a>(
    cards: &[(Option<&str>, &'a ThreadCard)],
) -> HashMap<LauncherKey, &'a ThreadCard> {
    cards
        .iter()
        .filter(|(_, c)| c.archived_at.is_none())
        .map(|(node, c)| ((node.map(str::to_owned), c.id.0.clone()), *c))
        .collect()
}

fn folded_launcher_cross_machine(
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

fn window_cross_launch(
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
            before,
            total_count,
            remaining,
            omitted_count,
        },
    )
}

impl Order {
    fn parse(sort: Option<&str>) -> Result<Self, &'static str> {
        match sort {
            None | Some("updated_at") => Ok(Self::Updated),
            Some("created_at") => Ok(Self::Created),
            Some("settled") => Ok(Self::Settled),
            _ => Err("unsupported project sort"),
        }
    }

    fn key(self, card: &ThreadCard) -> Key {
        use crate::search::parse_ms;
        let updated = parse_ms(&card.updated_at).unwrap_or_default();
        let (primary, secondary) = match self {
            Self::Updated => (updated, 0),
            Self::Created => (
                card.created_at
                    .as_ref()
                    .and_then(|t| parse_ms(&t.0))
                    .unwrap_or(updated),
                updated,
            ),
            Self::Settled => (
                card.settled_at
                    .as_deref()
                    .and_then(parse_ms)
                    .or_else(|| {
                        card.latest_user_message_at
                            .as_ref()
                            .and_then(|t| parse_ms(&t.0))
                    })
                    .or_else(|| card.last_activity_at.as_deref().and_then(parse_ms))
                    .unwrap_or(updated),
                0,
            ),
        };
        (Reverse(primary), Reverse(secondary), card.id.clone())
    }
}

// Include the scope so a stale cursor cannot skip a different machine, project or sort.
// The anchor itself need not still exist: deletions and moves do not invalidate the key.
#[derive(serde::Serialize, Deserialize)]
struct Anchor(Order, Option<String>, Option<String>, Key);

impl Anchor {
    fn encode(&self) -> String {
        encode_cursor(self)
    }

    fn decode(
        token: &str,
        order: Order,
        node: &Option<String>,
        project: &Option<String>,
    ) -> Result<Key, &'static str> {
        let invalid = "invalid project cursor";
        let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
        let Self(sort, n, p, key) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
        if sort != order || n != *node || p != *project {
            return Err(invalid);
        }
        Ok(key)
    }
}

/// An opaque page cursor: plain data (strings, integers, unit enums) that always serializes.
fn encode_cursor(value: &impl serde::Serialize) -> String {
    URL_SAFE_NO_PAD.encode(serde_json::to_vec(value).expect("serializable page cursor"))
}

fn ordinary(card: &ThreadCard) -> bool {
    card.project_id.is_some() && card.launched_by.is_none() && quiet(card)
}

fn quiet(card: &ThreadCard) -> bool {
    card.kind == ThreadKind::User
        && card.bot_id.is_none()
        && card.bot_work_kind.is_none()
        && card.parent.is_none()
        && card.side_chat_of.is_none()
        && card.forked_from.is_none()
        && card.children.total == 0
        && card.archived_at.is_none()
        && card.pinned_at.is_none()
        && card.snoozed_until.is_none()
        && card.woke_at.is_none()
        && card.settled_override != Some(SettledOverride::Active)
        && card.active_run_id.is_none()
        && card.fenced.is_none()
        && matches!(card.status, ThreadStatus::Idle | ThreadStatus::Failed)
        && card.needs_you.is_none()
        && card.open_asks == 0
        && card.open_resends.unwrap_or_default() == 0
        && !card.queue_held
        && card.run_stop.is_none()
        && card.start_hold.is_none()
        && card.provider_wait.is_none()
        && card
            .active_background_processes
            .as_ref()
            .is_none_or(Vec::is_empty)
}

/// Threads that launch, parent, fork or own a side chat of another card in \`cards\`.
fn family_ids<'a>(cards: &[&'a ThreadCard]) -> HashSet<&'a str> {
    cards
        .iter()
        .flat_map(|c| {
            [
                c.launched_by.as_ref().map(|p| p.thread_id.as_str()),
                c.parent.as_ref().map(|p| p.thread_id.as_str()),
                c.forked_from.as_ref().map(|p| p.thread_id.as_str()),
                c.side_chat_of.as_ref().map(ThreadId::as_str),
            ]
        })
        .flatten()
        .collect()
}

/// The launcher a quiet launched thread folds under on every client, when that launcher is in \`cards\` (the same
/// machine) and not archived. Clients fold only a plain launch (not a delegated task, a subagent, a pinned or a manually
/// organized thread) under a launcher of the same machine; anything else is a row of its own, which must never be
/// hidden. Unread threads stay out too, so a group's unseen state is exact.
fn folded_launcher<'a>(
    card: &'a ThreadCard,
    launchers: &HashMap<&str, &ThreadCard>,
    family: &HashSet<&str>,
) -> Option<&'a str> {
    let launch = card.launched_by.as_ref()?;
    (launch.kind == goat2_contracts::LaunchLineageKind::Launch
        && launch.via != Some(goat2_contracts::LaunchLineageVia::DelegateTask)
        && launch.environment_id.is_none()
        && card.organized_parent_thread_id.is_none()
        && !card.unread
        && quiet(card)
        && !family.contains(card.id.as_str())
        && launchers
            .get(launch.thread_id.as_str())
            .is_some_and(|launcher| folds_under(card, launcher)))
    .then(|| launch.thread_id.as_str())
}

/// Cards in \`cards\` that are not archived, by id: the launchers a launched thread can fold under.
fn live_ids<'a>(cards: &[&'a ThreadCard]) -> HashMap<&'a str, &'a ThreadCard> {
    cards
        .iter()
        .filter(|c| c.archived_at.is_none())
        .map(|c| (c.id.as_str(), *c))
        .collect()
}

/// Clients keep a finished thread you have not settled out of a settled launcher's group
/// (packages/shared/src/threadLaunchState.ts staysFoldedUnderLauncher).
fn folds_under(card: &ThreadCard, launcher: &ThreadCard) -> bool {
    launcher.settled_override != Some(SettledOverride::Settled)
        || card.settled_override == Some(SettledOverride::Settled)
}

/// A change to a launcher after which its hidden launched threads may no longer fold under its row: they are sent.
pub(super) fn unfolds_launched(card: &ThreadCard) -> bool {
    card.archived_at.is_some() || card.settled_override == Some(SettledOverride::Settled)
}

/// Preserve both sides of a family even when the parent's child counts are missing.
fn roots<'a>(cards: &'a [&'a ThreadCard]) -> impl Iterator<Item = &'a ThreadCard> {
    let mut family = HashSet::new();
    for card in cards {
        family.extend(card.side_chat_of.as_ref().map(ThreadId::as_str));
        family.extend(card.parent.as_ref().map(|p| p.thread_id.as_str()));
        family.extend(card.forked_from.as_ref().map(|p| p.thread_id.as_str()));
        family.extend(card.launched_by.as_ref().map(|p| p.thread_id.as_str()));
    }
    cards
        .iter()
        .copied()
        .filter(move |c| ordinary(c) && !family.contains(c.id.as_str()))
}

/// Partition first, sorting only the returned prefix. `remaining` always counts
/// eligible rows strictly below the new key in this snapshot.
fn window(
    mut rows: Vec<Key>,
    order: Order,
    node_id: Option<String>,
    project_id: Option<String>,
    before: Option<&Key>,
    limit: usize,
    parent: Option<String>,
) -> (Vec<Key>, ProjectCardPage) {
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
    let before = (remaining > 0).then(|| {
        if let Some(parent) = &parent {
            encode_cursor(&("launch", order, &node_id, parent, &rows[limit - 1]))
        } else {
            Anchor(
                order,
                node_id.clone(),
                project_id.clone(),
                rows[limit - 1].clone(),
            )
            .encode()
        }
    });
    (
        rows,
        ProjectCardPage {
            node_id,
            project_id,
            parent_thread_id: parent,
            before,
            total_count,
            remaining,
            omitted_count: 0,
        },
    )
}

/// What a paged answer leaves out: every hidden id, its pages, and the hidden launched threads by launcher.
type Initial = (
    HashSet<ThreadId>,
    Vec<ProjectCardPage>,
    HashMap<String, Vec<ThreadId>>,
);

fn initial(
    cards: &[&ThreadCard],
    order: Order,
    node: Option<&str>,
    launch_children: bool,
) -> Initial {
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut hidden = HashSet::new();
    let mut launched: HashMap<String, Vec<ThreadId>> = HashMap::new();
    for card in roots(cards) {
        let Some(project) = &card.project_id else {
            continue;
        };
        groups.entry(project).or_default().push(order.key(card));
        hidden.insert(card.id.clone());
    }
    let mut pages = Vec::new();
    for (project, keys) in groups {
        let (shown, page) = window(
            keys,
            order,
            node.map(str::to_owned),
            Some(project.to_string()),
            None,
            INITIAL,
            None,
        );
        for (_, _, id) in shown {
            hidden.remove(&id);
        }
        if page.remaining > 0 {
            pages.push(page);
        }
    }
    if launch_children {
        let family = family_ids(cards);
        let launchers = live_ids(cards);
        let mut groups: BTreeMap<&str, Vec<Key>> = BTreeMap::new();
        for card in cards {
            if let Some(parent) = folded_launcher(card, &launchers, &family) {
                groups.entry(parent).or_default().push(order.key(card));
                hidden.insert(card.id.clone());
            }
        }
        for (parent, keys) in &groups {
            let ids: Vec<ThreadId> = keys.iter().map(|(_, _, id)| id.clone()).collect();
            launched.insert((*parent).to_owned(), ids);
        }
        for (parent, keys) in groups {
            let (shown, page) = window(
                keys,
                order,
                node.map(str::to_owned),
                None,
                None,
                LAUNCH_PAGE_INITIAL,
                Some(parent.to_owned()),
            );
            for (_, _, id) in shown {
                hidden.remove(&id);
            }
            if page.remaining > 0 {
                pages.push(page);
            }
        }
    }
    for ids in launched.values_mut() {
        ids.retain(|id| hidden.contains(id));
    }
    launched.retain(|_, ids| !ids.is_empty());
    (hidden, pages, launched)
}

fn ack(tx: &Tx, sub_id: &str, pages: Vec<ProjectCardPage>, node_id: Option<String>) {
    send(
        tx,
        HostFrame::CardPage {
            sub_id: sub_id.to_owned(),
            pages,
            node_id,
        },
    );
}

/// Terminal reads on the same connection make previously hidden local rows live
/// for same-sequence refreshes too. Each feed owns its own set, released on unsubscribe.
#[derive(Clone, Default)]
pub(super) struct Hidden {
    local: Arc<Mutex<Coverage>>,
    remotes: Arc<Mutex<HashMap<String, Hidden>>>,
    cross_machine_launch: bool,
    cross_launched: Arc<Mutex<HashMap<LauncherKey, Vec<ChildKey>>>>,
}

#[derive(Default)]
struct Coverage {
    ids: HashSet<ThreadId>,
    // The historical scanner may discover every old answer after boot.
    // Bound unread-only promotions too, without ever hiding a new live turn.
    unread: HashMap<String, usize>,
    /// Hidden launched threads by launcher, released when the launcher stops holding them (unfolds_launched).
    launched: HashMap<String, Vec<ThreadId>>,
}

impl Hidden {
    fn new(cross_machine_launch: bool) -> Self {
        Self {
            cross_machine_launch,
            ..Self::default()
        }
    }

    pub(super) fn cross_machine_launch(&self) -> bool {
        self.cross_machine_launch
    }

    fn coverage(&self) -> std::sync::MutexGuard<'_, Coverage> {
        self.local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn reveal(&self, id: &ThreadId) {
        self.coverage().ids.remove(id);
    }

    fn remote_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Hidden>> {
        self.remotes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn cross_launched_map(&self) -> std::sync::MutexGuard<'_, HashMap<LauncherKey, Vec<ChildKey>>> {
        self.cross_launched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn set_cross_launched(&self, map: HashMap<LauncherKey, Vec<ChildKey>>) {
        *self.cross_launched_map() = map;
    }

    fn is_hidden(&self, node: Option<&str>, id: &ThreadId) -> bool {
        match node {
            None => self.coverage().ids.contains(id),
            Some(node) => self
                .remote_map()
                .get(node)
                .is_some_and(|hidden| hidden.coverage().ids.contains(id)),
        }
    }

    fn take_hidden(&self, node: Option<&str>, id: &ThreadId) -> bool {
        match node {
            None => self.coverage().ids.remove(id),
            Some(node) => self
                .remote_map()
                .get(node)
                .is_some_and(|hidden| hidden.coverage().ids.remove(id)),
        }
    }

    pub(super) fn remote_refresh(&self, node: &str, card: &ThreadCard) -> bool {
        self.remote_map()
            .get(node)
            .is_none_or(|hidden| hidden.refresh(card))
    }

    /// The hidden launched threads of \`launcher\` leave the hidden set; the caller sends them.
    pub(super) fn release(&self, launcher: &str) -> Vec<ThreadId> {
        let mut coverage = self.coverage();
        let Some(ids) = coverage.launched.remove(launcher) else {
            return Vec::new();
        };
        ids.into_iter()
            .filter(|id| coverage.ids.remove(id))
            .collect()
    }

    pub(super) fn remote_release(&self, node: &str, launcher: &str) -> Vec<ThreadId> {
        self.remote_map()
            .get(node)
            .map(|hidden| hidden.release(launcher))
            .unwrap_or_default()
    }

    /// Releases every hidden launched child of `(launcher_node, launcher)` across local and all
    /// remote machines (or same-machine only when `cross_machine_launch` is false).
    pub(super) fn release_for_launcher(
        &self,
        launcher_node: Option<&str>,
        launcher: &str,
    ) -> Vec<ChildKey> {
        if !self.cross_machine_launch {
            return match launcher_node {
                None => self
                    .release(launcher)
                    .into_iter()
                    .map(|id| (None, id))
                    .collect(),
                Some(node) => self
                    .remote_release(node, launcher)
                    .into_iter()
                    .map(|id| (Some(node.to_owned()), id))
                    .collect(),
            };
        }
        let Some(children) = self
            .cross_launched_map()
            .remove(&(launcher_node.map(str::to_owned), launcher.to_owned()))
        else {
            return Vec::new();
        };
        children
            .into_iter()
            .filter(|(child_node, id)| self.take_hidden(child_node.as_deref(), id))
            .collect()
    }

    /// Releases every hidden child on local or other remote machines whose launcher lived on
    /// `departed_node` so they are never stranded invisible after that machine leaves.
    pub(super) fn release_for_departed_node(&self, departed_node: &str) -> Vec<ChildKey> {
        if !self.cross_machine_launch {
            return Vec::new();
        }
        let children: Vec<ChildKey> = {
            let mut map = self.cross_launched_map();
            let keys: Vec<LauncherKey> = map
                .keys()
                .filter(|(node, _)| node.as_deref() == Some(departed_node))
                .cloned()
                .collect();
            let mut out = Vec::new();
            for key in keys {
                if let Some(ids) = map.remove(&key) {
                    out.extend(ids);
                }
            }
            out
        };
        children
            .into_iter()
            .filter(|(child_node, id)| {
                child_node.as_deref() != Some(departed_node)
                    && self.take_hidden(child_node.as_deref(), id)
            })
            .collect()
    }

    pub(super) fn remote_reveal(&self, node: &str, id: &ThreadId) {
        if let Some(hidden) = self.remote_map().get(node) {
            hidden.reveal(id);
        }
    }

    pub(super) fn refresh(&self, card: &ThreadCard) -> bool {
        let mut coverage = self.coverage();
        if !coverage.ids.contains(&card.id) {
            return true;
        }
        // Any change to a hidden launched thread goes out: its row may now sort above the launch cursor.
        if card.launched_by.is_none() && ordinary(card) {
            let Some(project) = card.project_id.as_ref().filter(|_| card.unread) else {
                return false;
            };
            let shown = coverage.unread.entry(project.to_string()).or_default();
            if *shown >= INITIAL {
                return false;
            }
            *shown += 1;
        }
        coverage.ids.remove(&card.id);
        true
    }
}

pub(super) struct ProjectFeed {
    order: Order,
    launch_children: bool,
    cross_machine_launch_children: bool,
    local_node_id: Option<String>,
    pub(super) hidden: Hidden,
    pending: Option<Vec<ProjectCardPage>>,
    scoped: BTreeMap<String, Vec<ProjectCardPage>>,
    local_project_pages: Vec<ProjectCardPage>,
    remote_project_pages: BTreeMap<String, Vec<ProjectCardPage>>,
    launch_pages: Vec<ProjectCardPage>,
    full_flush: bool,
}

fn project_root_pages(
    cards: &[&ThreadCard],
    order: Order,
    node: Option<&str>,
    family: &HashSet<LauncherKey>,
) -> (HashSet<ThreadId>, Vec<ProjectCardPage>) {
    let node_key = node.map(str::to_owned);
    let mut groups: BTreeMap<&str, Vec<Key>> = BTreeMap::new();
    let mut hidden = HashSet::new();
    for card in cards {
        if !ordinary(card) || family.contains(&(node_key.clone(), card.id.0.clone())) {
            continue;
        }
        let Some(project) = &card.project_id else {
            continue;
        };
        groups
            .entry(project.as_str())
            .or_default()
            .push(order.key(card));
        hidden.insert(card.id.clone());
    }
    let mut pages = Vec::new();
    for (project, keys) in groups {
        let (shown, page) = window(
            keys,
            order,
            node.map(str::to_owned),
            Some(project.to_owned()),
            None,
            INITIAL,
            None,
        );
        for (_, _, id) in shown {
            hidden.remove(&id);
        }
        if page.remaining > 0 {
            pages.push(page);
        }
    }
    (hidden, pages)
}

impl ProjectFeed {
    pub(super) fn new(
        sort: Option<&str>,
        launch_children: bool,
        cross_machine_launch_children: bool,
        local_node_id: Option<String>,
    ) -> Result<Self, &'static str> {
        let launch_children = launch_children || cross_machine_launch_children;
        Ok(Self {
            order: Order::parse(sort)?,
            launch_children,
            cross_machine_launch_children,
            local_node_id,
            hidden: Hidden::new(cross_machine_launch_children),
            pending: None,
            scoped: BTreeMap::new(),
            local_project_pages: Vec::new(),
            remote_project_pages: BTreeMap::new(),
            launch_pages: Vec::new(),
            full_flush: false,
        })
    }

    pub(super) fn cross_machine(&self) -> bool {
        self.cross_machine_launch_children
    }

    pub(super) fn has_pending_flush(&self) -> bool {
        self.pending.is_some() || self.full_flush || !self.scoped.is_empty()
    }

    fn all_pages(&self) -> Vec<ProjectCardPage> {
        let mut pages = self.local_project_pages.clone();
        pages.extend(self.remote_project_pages.values().flatten().cloned());
        pages.extend(self.launch_pages.iter().cloned());
        pages
    }

    pub(super) fn local(&mut self, cards: &mut Vec<ThreadCard>) {
        if self.cross_machine_launch_children {
            self.bootstrap_fleet(cards, &mut []);
            return;
        }
        let (hidden, pages, launched) = initial(
            &cards.iter().collect::<Vec<_>>(),
            self.order,
            None,
            self.launch_children,
        );
        cards.retain(|card| !hidden.contains(&card.id));
        let mut coverage = Coverage {
            ids: hidden,
            launched,
            ..Coverage::default()
        };
        for card in cards.iter().filter(|c| c.unread && ordinary(c)) {
            if let Some(project) = &card.project_id {
                *coverage.unread.entry(project.to_string()).or_default() += 1;
            }
        }
        *self.hidden.coverage() = coverage;
        self.scoped.clear();
        self.pending = Some(pages);
    }

    /// Unified local + remote bootstrap for `cross_machine_launch_children`: computes per-machine
    /// project root pages and fleet-wide cross-machine launch rollup in one pass.
    pub(super) fn bootstrap_fleet(
        &mut self,
        local_cards: &mut Vec<ThreadCard>,
        remote_machines: &mut [goat2_mesh::remote::MachineAnswer],
    ) {
        let total_remote_omitted = u32::try_from(
            remote_machines
                .iter()
                .map(|m| m.omitted)
                .fold(0u64, u64::saturating_add),
        )
        .unwrap_or(u32::MAX);
        let mut all_cards: Vec<(Option<&str>, &ThreadCard)> =
            local_cards.iter().map(|c| (None, c)).collect();
        for m in remote_machines.iter() {
            let node = m.cursor.node_id.as_str();
            for card in m.changes.iter().filter_map(changed) {
                all_cards.push((Some(node), card));
            }
        }
        let local_node = self.local_node_id.as_deref();
        let family = fleet_family_ids(&all_cards, local_node);
        let launchers = fleet_live_launchers(&all_cards);

        let local_refs: Vec<&ThreadCard> = local_cards.iter().collect();
        let (mut local_hidden, local_project_pages) =
            project_root_pages(&local_refs, self.order, None, &family);

        let mut remote_project_pages: BTreeMap<String, Vec<ProjectCardPage>> = BTreeMap::new();
        let mut remote_root_hidden: HashMap<String, HashSet<ThreadId>> = HashMap::new();
        for m in remote_machines.iter() {
            let node = m.cursor.node_id.as_str();
            let refs: Vec<&ThreadCard> = m.changes.iter().filter_map(changed).collect();
            let (hidden, pages) = project_root_pages(&refs, self.order, Some(node), &family);
            remote_project_pages.insert(node.to_owned(), pages);
            remote_root_hidden.insert(node.to_owned(), hidden);
        }

        let mut launch_groups: BTreeMap<LauncherKey, Vec<CrossLaunchKey>> = BTreeMap::new();
        for (child_node, card) in &all_cards {
            if let Some(target) =
                folded_launcher_cross_machine(*child_node, card, &launchers, &family, local_node)
            {
                launch_groups
                    .entry(target)
                    .or_default()
                    .push(cross_launch_key(self.order, *child_node, card));
            }
        }

        let mut remote_launch_hidden: HashMap<String, HashSet<ThreadId>> = HashMap::new();
        let mut cross_launched: HashMap<LauncherKey, Vec<ChildKey>> = HashMap::new();
        let mut launch_pages = Vec::new();
        for (launcher_key, keys) in launch_groups {
            let all_keys: Vec<ChildKey> = keys
                .iter()
                .map(|(_, _, child_node, child_id)| (child_node.clone(), child_id.clone()))
                .collect();
            let (shown, page) = window_cross_launch(
                keys,
                self.order,
                launcher_key.0.clone(),
                launcher_key.1.clone(),
                None,
                LAUNCH_PAGE_INITIAL,
                total_remote_omitted,
            );
            let shown_set: HashSet<ChildKey> = shown
                .into_iter()
                .map(|(_, _, child_node, child_id)| (child_node, child_id))
                .collect();
            let mut hidden_children = Vec::new();
            for child in all_keys {
                if shown_set.contains(&child) {
                    continue;
                }
                match &child.0 {
                    None => {
                        local_hidden.insert(child.1.clone());
                    }
                    Some(node) => {
                        remote_launch_hidden
                            .entry(node.clone())
                            .or_default()
                            .insert(child.1.clone());
                    }
                }
                hidden_children.push(child);
            }
            if !hidden_children.is_empty() {
                cross_launched.insert(launcher_key, hidden_children);
            }
            if page.remaining > 0 {
                launch_pages.push(page);
            }
        }

        local_cards.retain(|card| !local_hidden.contains(&card.id));
        for m in remote_machines.iter_mut() {
            let node = &m.cursor.node_id;
            let root_h = remote_root_hidden.get(node);
            let launch_h = remote_launch_hidden.get(node);
            m.changes.retain(|change| {
                changed(change).is_none_or(|c| {
                    !root_h.is_some_and(|s| s.contains(&c.id))
                        && !launch_h.is_some_and(|s| s.contains(&c.id))
                })
            });
        }

        let mut coverage = Coverage {
            ids: local_hidden,
            ..Coverage::default()
        };
        for card in local_cards.iter().filter(|c| c.unread && ordinary(c)) {
            if let Some(project) = &card.project_id {
                *coverage.unread.entry(project.to_string()).or_default() += 1;
            }
        }
        *self.hidden.coverage() = coverage;
        {
            let mut remotes = self.hidden.remote_map();
            remotes.clear();
            for m in remote_machines.iter() {
                let node = &m.cursor.node_id;
                let remote = Hidden::default();
                remote.coverage().ids = remote_launch_hidden.remove(node).unwrap_or_default();
                remotes.insert(node.clone(), remote);
            }
        }
        self.hidden.set_cross_launched(cross_launched);
        self.local_project_pages = local_project_pages;
        self.remote_project_pages = remote_project_pages;
        self.launch_pages = launch_pages;
        self.scoped.clear();
        self.pending = None;
        self.full_flush = true;
    }

    /// Reprojects a single remote peer `node` in cross-machine launch mode (cold-peer late sync,
    /// rejoin, or machine-scoped reset), updates fleet-wide launch pages, and returns any
    /// previously-hidden cards on local or other remote machines that must now be sent (released
    /// children, top-10 promoted children, or previously-hidden local roots that became launchers).
    pub(super) fn remote_cross_machine(
        &mut self,
        node: &str,
        changes: &mut Vec<CardChange>,
        node_omitted: u64,
        host: &dyn WsHost,
        hub: &RemoteCards,
    ) -> Vec<ChildKey> {
        let local_cards: Vec<ThreadCard> = host
            .store()
            .cards()
            .into_iter()
            .map(|card| host.serve_snapshot_card(card).0)
            .collect();
        let other_nodes: Vec<String> = self
            .remote_project_pages
            .keys()
            .filter(|n| n.as_str() != node)
            .cloned()
            .collect();
        let mut other_answers = Vec::new();
        let mut total_remote_omitted_u64 = node_omitted;
        for other in other_nodes {
            if let Some(answer) = hub.answer_one(&other) {
                total_remote_omitted_u64 = total_remote_omitted_u64.saturating_add(answer.omitted);
                other_answers.push(answer);
            }
        }
        let total_remote_omitted = u32::try_from(total_remote_omitted_u64).unwrap_or(u32::MAX);

        let mut all_cards: Vec<(Option<&str>, &ThreadCard)> =
            local_cards.iter().map(|c| (None, c)).collect();
        for other in &other_answers {
            let other_node = other.cursor.node_id.as_str();
            for card in other.changes.iter().filter_map(changed) {
                all_cards.push((Some(other_node), card));
            }
        }
        let node_refs: Vec<&ThreadCard> = changes.iter().filter_map(changed).collect();
        for card in &node_refs {
            all_cards.push((Some(node), card));
        }

        let local_node = self.local_node_id.as_deref();
        let family = fleet_family_ids(&all_cards, local_node);
        let launchers = fleet_live_launchers(&all_cards);

        let (node_root_hidden, node_project_pages) =
            project_root_pages(&node_refs, self.order, Some(node), &family);

        let mut launch_groups: BTreeMap<LauncherKey, Vec<CrossLaunchKey>> = BTreeMap::new();
        let mut folded_children: HashSet<ChildKey> = HashSet::new();
        for (child_node, card) in &all_cards {
            if let Some(target) =
                folded_launcher_cross_machine(*child_node, card, &launchers, &family, local_node)
            {
                folded_children.insert((child_node.map(str::to_owned), card.id.clone()));
                launch_groups
                    .entry(target)
                    .or_default()
                    .push(cross_launch_key(self.order, *child_node, card));
            }
        }

        let mut revealed: Vec<ChildKey> = Vec::new();

        // 1. Before overwriting `cross_launched`, release any previously-tracked child on local
        //    or another remote that is no longer folded under a live launcher.
        let prev_cross_launched: Vec<ChildKey> = self
            .hidden
            .cross_launched_map()
            .values()
            .flatten()
            .cloned()
            .collect();
        for child in prev_cross_launched {
            if child.0.as_deref() != Some(node)
                && !folded_children.contains(&child)
                && self.hidden.take_hidden(child.0.as_deref(), &child.1)
            {
                revealed.push(child);
            }
        }

        // 3. If any previously-hidden local card entered `family` / `launch_groups` (for example,
        //    an ordinary local root hidden on bootstrap before a cold peer synced its children),
        //    reveal it and recompute `local_project_pages` excluding the updated `family` while
        //    preserving already-sent cards.
        let mut local_family_revealed = false;
        for card in &local_cards {
            let key = (None, card.id.0.clone());
            if (family.contains(&key) || launch_groups.contains_key(&key))
                && self.hidden.take_hidden(None, &card.id)
            {
                revealed.push((None, card.id.clone()));
                local_family_revealed = true;
            }
        }
        if local_family_revealed {
            let local_refs: Vec<&ThreadCard> = local_cards.iter().collect();
            let (new_local_root_hidden, new_local_project_pages) =
                project_root_pages(&local_refs, self.order, None, &family);
            for card in &local_refs {
                if ordinary(card)
                    && card.project_id.is_some()
                    && !family.contains(&(None, card.id.0.clone()))
                    && !new_local_root_hidden.contains(&card.id)
                    && self.hidden.take_hidden(None, &card.id)
                {
                    revealed.push((None, card.id.clone()));
                }
            }
            self.local_project_pages = new_local_project_pages;
        }

        let mut node_launch_hidden = HashSet::new();
        let mut cross_launched: HashMap<LauncherKey, Vec<ChildKey>> = HashMap::new();
        let mut new_launch_pages = Vec::new();
        for (launcher_key, keys) in launch_groups {
            let all_keys: Vec<ChildKey> = keys
                .iter()
                .map(|(_, _, child_node, child_id)| (child_node.clone(), child_id.clone()))
                .collect();
            let (shown, page) = window_cross_launch(
                keys,
                self.order,
                launcher_key.0.clone(),
                launcher_key.1.clone(),
                None,
                LAUNCH_PAGE_INITIAL,
                total_remote_omitted,
            );
            let shown_set: HashSet<ChildKey> = shown
                .into_iter()
                .map(|(_, _, child_node, child_id)| (child_node, child_id))
                .collect();
            // 2. Promote any previously-hidden child on local or another remote that entered the
            //    top-10 initial launch window.
            for child in &shown_set {
                if child.0.as_deref() != Some(node)
                    && self.hidden.take_hidden(child.0.as_deref(), &child.1)
                {
                    revealed.push(child.clone());
                }
            }
            let mut hidden_children = Vec::new();
            for child in all_keys {
                if child.0.as_deref() == Some(node) {
                    if !shown_set.contains(&child) {
                        node_launch_hidden.insert(child.1.clone());
                        hidden_children.push(child);
                    }
                } else if !shown_set.contains(&child)
                    && self.hidden.is_hidden(child.0.as_deref(), &child.1)
                {
                    hidden_children.push(child);
                }
            }
            if !hidden_children.is_empty() {
                cross_launched.insert(launcher_key, hidden_children);
            }
            if page.remaining > 0 {
                new_launch_pages.push(page);
            }
        }

        changes.retain(|change| {
            changed(change).is_none_or(|c| {
                !node_root_hidden.contains(&c.id) && !node_launch_hidden.contains(&c.id)
            })
        });

        {
            let remote = Hidden::default();
            remote.coverage().ids = node_launch_hidden;
            self.hidden.remote_map().insert(node.to_owned(), remote);
        }
        self.hidden.set_cross_launched(cross_launched);

        let old_other_launches: Vec<&ProjectCardPage> = self
            .launch_pages
            .iter()
            .filter(|p| p.node_id.as_deref() != Some(node))
            .collect();
        let new_other_launches: Vec<&ProjectCardPage> = new_launch_pages
            .iter()
            .filter(|p| p.node_id.as_deref() != Some(node))
            .collect();
        let other_changed = old_other_launches != new_other_launches;

        self.remote_project_pages
            .insert(node.to_owned(), node_project_pages.clone());
        self.launch_pages = new_launch_pages;

        if self.full_flush || other_changed || local_family_revealed {
            self.full_flush = true;
        } else {
            let mut node_pages = node_project_pages;
            node_pages.extend(
                self.launch_pages
                    .iter()
                    .filter(|p| p.node_id.as_deref() == Some(node))
                    .cloned(),
            );
            self.scoped.insert(node.to_owned(), node_pages);
        }
        revealed
    }

    pub(super) fn forget(&mut self, node: &str) {
        self.scoped.remove(node);
        self.remote_project_pages.remove(node);
        self.hidden.remote_map().remove(node);
    }

    /// Forgets a remote peer in cross-machine launch mode, recomputing fleet launch pages and
    /// returning any previously hidden children on remaining machines that are now promoted into
    /// a launcher's initial top window.
    pub(super) fn forget_cross_machine(
        &mut self,
        node: &str,
        host: &dyn WsHost,
        hub: &RemoteCards,
    ) -> Vec<ChildKey> {
        self.scoped.remove(node);
        self.remote_project_pages.remove(node);
        self.hidden.remote_map().remove(node);

        let local_cards: Vec<ThreadCard> = host
            .store()
            .cards()
            .into_iter()
            .map(|card| host.serve_snapshot_card(card).0)
            .collect();
        let other_nodes: Vec<String> = self.remote_project_pages.keys().cloned().collect();
        let mut other_answers = Vec::new();
        let mut total_remote_omitted_u64 = 0u64;
        for other in other_nodes {
            if let Some(answer) = hub.answer_one(&other) {
                total_remote_omitted_u64 = total_remote_omitted_u64.saturating_add(answer.omitted);
                other_answers.push(answer);
            }
        }
        let total_remote_omitted = u32::try_from(total_remote_omitted_u64).unwrap_or(u32::MAX);

        let mut all_cards: Vec<(Option<&str>, &ThreadCard)> =
            local_cards.iter().map(|c| (None, c)).collect();
        for other in &other_answers {
            let other_node = other.cursor.node_id.as_str();
            for card in other.changes.iter().filter_map(changed) {
                all_cards.push((Some(other_node), card));
            }
        }
        let local_node = self.local_node_id.as_deref();
        let family = fleet_family_ids(&all_cards, local_node);
        let launchers = fleet_live_launchers(&all_cards);

        let mut launch_groups: BTreeMap<LauncherKey, Vec<CrossLaunchKey>> = BTreeMap::new();
        for (child_node, card) in &all_cards {
            if let Some(target) =
                folded_launcher_cross_machine(*child_node, card, &launchers, &family, local_node)
            {
                launch_groups
                    .entry(target)
                    .or_default()
                    .push(cross_launch_key(self.order, *child_node, card));
            }
        }

        let mut promoted = Vec::new();
        let mut cross_launched: HashMap<LauncherKey, Vec<ChildKey>> = HashMap::new();
        let mut new_launch_pages = Vec::new();
        for (launcher_key, keys) in launch_groups {
            let all_keys: Vec<ChildKey> = keys
                .iter()
                .map(|(_, _, child_node, child_id)| (child_node.clone(), child_id.clone()))
                .collect();
            let (shown, page) = window_cross_launch(
                keys,
                self.order,
                launcher_key.0.clone(),
                launcher_key.1.clone(),
                None,
                LAUNCH_PAGE_INITIAL,
                total_remote_omitted,
            );
            let shown_set: HashSet<ChildKey> = shown
                .into_iter()
                .map(|(_, _, child_node, child_id)| (child_node, child_id))
                .collect();
            for child in &shown_set {
                if self.hidden.take_hidden(child.0.as_deref(), &child.1) {
                    promoted.push(child.clone());
                }
            }
            let mut hidden_children = Vec::new();
            for child in all_keys {
                if !shown_set.contains(&child)
                    && self.hidden.is_hidden(child.0.as_deref(), &child.1)
                {
                    hidden_children.push(child);
                }
            }
            if !hidden_children.is_empty() {
                cross_launched.insert(launcher_key, hidden_children);
            }
            if page.remaining > 0 {
                new_launch_pages.push(page);
            }
        }

        self.hidden.set_cross_launched(cross_launched);
        let old_other_launches: Vec<&ProjectCardPage> = self
            .launch_pages
            .iter()
            .filter(|p| p.node_id.as_deref() != Some(node))
            .collect();
        let new_refs: Vec<&ProjectCardPage> = new_launch_pages.iter().collect();
        if old_other_launches != new_refs {
            self.full_flush = true;
        }
        self.launch_pages = new_launch_pages;
        promoted
    }

    pub(super) fn remote(&mut self, node: &str, changes: &mut Vec<CardChange>) {
        let cards: Vec<_> = changes.iter().filter_map(changed).collect();
        let (hidden, pages, launched) =
            initial(&cards, self.order, Some(node), self.launch_children);
        if self.launch_children {
            let remote = Hidden::default();
            {
                let mut coverage = remote.coverage();
                coverage.ids = launched.values().flatten().cloned().collect();
                coverage.launched = launched;
            }
            self.hidden.remote_map().insert(node.to_owned(), remote);
        }
        changes.retain(|change| changed(change).is_none_or(|c| !hidden.contains(&c.id)));
        self.scoped.insert(node.to_owned(), pages);
    }

    pub(super) fn flush(&mut self, tx: &Tx, sub_id: &str) {
        if self.cross_machine_launch_children {
            if self.full_flush {
                self.full_flush = false;
                self.scoped.clear();
                self.pending = None;
                ack(tx, sub_id, self.all_pages(), None);
            } else {
                for (node, pages) in std::mem::take(&mut self.scoped) {
                    ack(tx, sub_id, pages, Some(node));
                }
            }
            return;
        }
        let remote = std::mem::take(&mut self.scoped);
        if let Some(mut pages) = self.pending.take() {
            pages.extend(remote.into_values().flatten());
            ack(tx, sub_id, pages, None);
        } else {
            for (node, pages) in remote {
                ack(tx, sub_id, pages, Some(node));
            }
        }
    }
}

fn changed(change: &CardChange) -> Option<&ThreadCard> {
    match change {
        CardChange::Changed(card) => Some(card),
        CardChange::Removed { .. } => None,
    }
}

enum LaunchCursorKind {
    Single(Order, Option<Key>),
    Cross(Order, Option<CrossLaunchKey>),
}

/// One bounded read. No live receiver, bot replay, or advancement of CardsClient's cursor.
pub(super) fn terminal(
    host: &dyn WsHost,
    tx: &Tx,
    sub_id: &str,
    request: ProjectCardRequest,
    include_remote: bool,
    subs: &HashMap<String, Sub>,
) -> Result<(), &'static str> {
    match request {
        ProjectCardRequest::Search {
            query,
            scopes,
            before,
        } => fleet_list::search(
            fleet_list::TerminalCtx {
                host,
                tx,
                sub_id,
                include_remote,
                subs,
            },
            query,
            scopes,
            before,
        ),
        ProjectCardRequest::List {
            node_id,
            local_only,
            status,
            query,
            sort,
            limit,
            before,
        } => fleet_list::list(
            fleet_list::TerminalCtx {
                host,
                tx,
                sub_id,
                include_remote,
                subs,
            },
            fleet_list::ListParams {
                node_id,
                local_only,
                status,
                query,
                sort,
                limit,
                before,
            },
        ),
        ProjectCardRequest::Children {
            parent_thread_id,
            node_id,
            before,
        } => {
            if node_id.is_some() && !include_remote {
                return Err("remote project reads require includeRemote");
            }
            let invalid = "invalid launch cursor";
            let cursor_kind = if let Some(token) = before {
                let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
                let arr: Vec<serde_json::Value> =
                    serde_json::from_slice(&raw).map_err(|_| invalid)?;
                match arr.first().and_then(serde_json::Value::as_str) {
                    Some("launch") => {
                        let (_, order, node, parent, key): (
                            String,
                            Order,
                            Option<String>,
                            String,
                            Key,
                        ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
                        if node != node_id || parent != parent_thread_id {
                            return Err(invalid);
                        }
                        LaunchCursorKind::Single(order, Some(key))
                    }
                    Some("launch_x") => {
                        let (_, order, node, parent, key): (
                            String,
                            Order,
                            Option<String>,
                            String,
                            CrossLaunchKey,
                        ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
                        if node != node_id || parent != parent_thread_id {
                            return Err(invalid);
                        }
                        LaunchCursorKind::Cross(order, Some(key))
                    }
                    _ => return Err(invalid),
                }
            } else if include_remote
                && subs
                    .values()
                    .filter_map(|s| s.hidden.as_ref())
                    .any(Hidden::cross_machine_launch)
            {
                LaunchCursorKind::Cross(Order::Updated, None)
            } else {
                LaunchCursorKind::Single(Order::Updated, None)
            };

            match cursor_kind {
                LaunchCursorKind::Single(order, key) => {
                    let mut deferred = Vec::new();
                    let local = if node_id.is_none() {
                        host.store()
                            .cards()
                            .into_iter()
                            .map(|card| {
                                let (card, unknown) = host.serve_snapshot_card(card);
                                if unknown {
                                    deferred.push(card.id.clone());
                                }
                                card
                            })
                            .collect::<Vec<_>>()
                    } else {
                        Vec::new()
                    };
                    let hub = include_remote.then(|| host.remote_cards()).flatten();
                    let machines = if let Some(node) = node_id.as_deref() {
                        vec![
                            hub.and_then(|h| h.answer_one(node))
                                .ok_or("unknown project machine")?,
                        ]
                    } else {
                        Vec::new()
                    };
                    let cards: Vec<_> = local
                        .iter()
                        .chain(
                            machines
                                .iter()
                                .flat_map(|m| m.changes.iter().filter_map(changed)),
                        )
                        .collect();
                    let family = family_ids(&cards);
                    let launchers = live_ids(&cards);
                    let keys = cards
                        .iter()
                        .filter(|c| {
                            folded_launcher(c, &launchers, &family)
                                == Some(parent_thread_id.as_str())
                        })
                        .map(|c| order.key(c))
                        .collect();
                    let (shown, page) = window(
                        keys,
                        order,
                        node_id,
                        None,
                        key.as_ref(),
                        LAUNCH_PAGE_STEP,
                        Some(parent_thread_id),
                    );
                    let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
                    let result_cards = shown
                        .iter()
                        .take(LAUNCH_PAGE_STEP)
                        .map(|(_, _, id)| by_id[id].clone())
                        .collect::<Vec<_>>();
                    send_terminal_cards(host, tx, sub_id, subs, result_cards, vec![page], deferred);
                    Ok(())
                }
                LaunchCursorKind::Cross(order, key) => {
                    let mut deferred = Vec::new();
                    let local: Vec<ThreadCard> = host
                        .store()
                        .cards()
                        .into_iter()
                        .map(|card| {
                            let (card, unknown) = host.serve_snapshot_card(card);
                            if unknown {
                                deferred.push(card.id.clone());
                            }
                            card
                        })
                        .collect();
                    let hub = include_remote.then(|| host.remote_cards()).flatten();
                    let remote_machines = if let Some(hub) = hub {
                        let answer = hub.answer(None);
                        if let Some(req_node) = node_id.as_deref()
                            && !answer.machines.iter().any(|m| m.cursor.node_id == req_node)
                        {
                            return Err("unknown project machine");
                        }
                        answer.machines
                    } else {
                        if node_id.is_some() {
                            return Err("unknown project machine");
                        }
                        Vec::new()
                    };
                    let omitted_count = u32::try_from(
                        remote_machines
                            .iter()
                            .map(|m| m.omitted)
                            .fold(0u64, u64::saturating_add),
                    )
                    .unwrap_or(u32::MAX);
                    let mut all_cards: Vec<(Option<&str>, &ThreadCard)> =
                        local.iter().map(|c| (None, c)).collect();
                    for m in &remote_machines {
                        let node = m.cursor.node_id.as_str();
                        for card in m.changes.iter().filter_map(changed) {
                            all_cards.push((Some(node), card));
                        }
                    }
                    let local_node = host.this_machine().map(|m| m.node_id);
                    let family = fleet_family_ids(&all_cards, local_node.as_deref());
                    let launchers = fleet_live_launchers(&all_cards);
                    let target = (node_id.clone(), parent_thread_id.clone());
                    let keys: Vec<CrossLaunchKey> = all_cards
                        .iter()
                        .filter(|(child_node, card)| {
                            folded_launcher_cross_machine(
                                *child_node,
                                card,
                                &launchers,
                                &family,
                                local_node.as_deref(),
                            )
                            .as_ref()
                                == Some(&target)
                        })
                        .map(|(child_node, card)| cross_launch_key(order, *child_node, card))
                        .collect();
                    let (shown, page) = window_cross_launch(
                        keys,
                        order,
                        node_id,
                        parent_thread_id,
                        key.as_ref(),
                        LAUNCH_PAGE_STEP,
                        omitted_count,
                    );
                    let by_key: HashMap<(Option<&str>, &ThreadId), &ThreadCard> = all_cards
                        .iter()
                        .map(|(node, card)| ((*node, &card.id), *card))
                        .collect();
                    let result_cards: Vec<ThreadCard> = shown
                        .iter()
                        .take(LAUNCH_PAGE_STEP)
                        .filter_map(|(_, _, child_node, child_id)| {
                            by_key
                                .get(&(child_node.as_deref(), child_id))
                                .map(|card| (*card).clone())
                        })
                        .collect();
                    send_terminal_cards(host, tx, sub_id, subs, result_cards, vec![page], deferred);
                    Ok(())
                }
            }
        }
        ProjectCardRequest::Initial { .. } => Err("expected terminal project request"),
        request => {
            let node = match &request {
                ProjectCardRequest::Lookup { node_id, .. }
                | ProjectCardRequest::Next { node_id, .. } => node_id.as_deref(),
                ProjectCardRequest::Initial { .. }
                | ProjectCardRequest::Children { .. }
                | ProjectCardRequest::Search { .. }
                | ProjectCardRequest::List { .. } => unreachable!(),
            };
            if node.is_some() && !include_remote {
                return Err("remote project reads require includeRemote");
            }
            let mut deferred = Vec::new();
            let local = if node.is_none() {
                // Even lookup uses the index. ThreadStore::card can verify a cold
                // thread by refolding its log, which does not belong on the feed.
                host.store()
                    .cards()
                    .into_iter()
                    .filter(|card| match &request {
                        ProjectCardRequest::Lookup { thread_ids, .. } => {
                            thread_ids.contains(&card.id.0)
                        }
                        _ => true,
                    })
                    .map(|card| {
                        let (card, unknown) = host.serve_snapshot_card(card);
                        if unknown {
                            deferred.push(card.id.clone());
                        }
                        card
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            let hub = include_remote.then(|| host.remote_cards()).flatten();
            let machines = if let Some(node) = node {
                vec![
                    hub.as_ref()
                        .and_then(|h| h.answer_one(node))
                        .ok_or("unknown project machine")?,
                ]
            } else {
                Vec::new()
            };
            let mut cards: Vec<_> = local
                .iter()
                .chain(
                    machines
                        .iter()
                        .flat_map(|m| m.changes.iter().filter_map(changed)),
                )
                .collect();
            let mut pages = Vec::new();
            match request {
                ProjectCardRequest::Next {
                    sort,
                    node_id,
                    project_id,
                    before,
                } => {
                    let order = Order::parse(sort.as_deref())?;
                    let key = before
                        .as_deref()
                        .map(|token| Anchor::decode(token, order, &node_id, &project_id))
                        .transpose()?;
                    let cross_machine = include_remote
                        && subs
                            .values()
                            .filter_map(|s| s.hidden.as_ref())
                            .any(Hidden::cross_machine_launch);
                    let keys = if cross_machine {
                        let extra_local: Vec<ThreadCard> = if node_id.is_some() {
                            host.store().cards()
                        } else {
                            Vec::new()
                        };
                        let all_remotes = hub
                            .as_ref()
                            .map(|h| h.answer(None).machines)
                            .unwrap_or_default();
                        let mut fleet_cards: Vec<(Option<&str>, &ThreadCard)> = if node_id.is_none()
                        {
                            local.iter().map(|c| (None, c)).collect()
                        } else {
                            extra_local.iter().map(|c| (None, c)).collect()
                        };
                        for m in &machines {
                            let m_node = m.cursor.node_id.as_str();
                            for c in m.changes.iter().filter_map(changed) {
                                fleet_cards.push((Some(m_node), c));
                            }
                        }
                        for m in &all_remotes {
                            if node_id.as_deref() == Some(m.cursor.node_id.as_str()) {
                                continue;
                            }
                            let m_node = m.cursor.node_id.as_str();
                            for c in m.changes.iter().filter_map(changed) {
                                fleet_cards.push((Some(m_node), c));
                            }
                        }
                        let local_node = host.this_machine().map(|m| m.node_id);
                        let family = fleet_family_ids(&fleet_cards, local_node.as_deref());
                        cards
                            .iter()
                            .copied()
                            .filter(|c| {
                                ordinary(c)
                                    && !family.contains(&(node_id.clone(), c.id.0.clone()))
                                    && c.project_id.as_ref().map(|id| id.as_str())
                                        == project_id.as_deref()
                            })
                            .map(|card| order.key(card))
                            .collect()
                    } else {
                        roots(&cards)
                            .filter(|c| {
                                c.project_id.as_ref().map(|id| id.as_str()) == project_id.as_deref()
                            })
                            .map(|card| order.key(card))
                            .collect()
                    };
                    let (shown, page) =
                        window(keys, order, node_id, project_id, key.as_ref(), STEP, None);
                    pages.push(page);
                    let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
                    cards = shown.iter().map(|(_, _, id)| by_id[id]).collect();
                }
                ProjectCardRequest::Lookup { thread_ids, .. } => {
                    cards.retain(|card| thread_ids.contains(&card.id.0));
                }
                ProjectCardRequest::Initial { .. }
                | ProjectCardRequest::Children { .. }
                | ProjectCardRequest::Search { .. }
                | ProjectCardRequest::List { .. } => unreachable!(),
            }
            send_terminal_cards(
                host,
                tx,
                sub_id,
                subs,
                cards.into_iter().take(LAUNCH_PAGE_STEP).cloned(),
                pages,
                deferred,
            );
            Ok(())
        }
    }
}

fn send_terminal_cards(
    host: &dyn WsHost,
    tx: &Tx,
    sub_id: &str,
    subs: &HashMap<String, Sub>,
    cards: impl IntoIterator<Item = ThreadCard>,
    pages: Vec<ProjectCardPage>,
    deferred: Vec<ThreadId>,
) {
    for card in cards {
        for hidden in subs.values().filter_map(|s| s.hidden.as_ref()) {
            if let Some(machine) = &card.machine {
                hidden.remote_reveal(&machine.node_id, &card.id);
            } else {
                hidden.reveal(&card.id);
            }
        }
        send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new(card),
            },
        );
    }
    ack(tx, sub_id, pages, None);
    if !deferred.is_empty() {
        host.refresh_snapshot_cards(deferred);
    }
}
