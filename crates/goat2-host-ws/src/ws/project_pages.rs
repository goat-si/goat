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
pub(super) struct Hidden(Arc<Mutex<Coverage>>, Arc<Mutex<HashMap<String, Hidden>>>);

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
    fn coverage(&self) -> std::sync::MutexGuard<'_, Coverage> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn reveal(&self, id: &ThreadId) {
        self.coverage().ids.remove(id);
    }

    fn remote_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Hidden>> {
        self.1
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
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
    pub(super) hidden: Hidden,
    pending: Option<Vec<ProjectCardPage>>,
    scoped: BTreeMap<String, Vec<ProjectCardPage>>,
}

impl ProjectFeed {
    pub(super) fn new(sort: Option<&str>, launch_children: bool) -> Result<Self, &'static str> {
        Ok(Self {
            order: Order::parse(sort)?,
            launch_children,
            hidden: Hidden::default(),
            pending: None,
            scoped: BTreeMap::new(),
        })
    }

    pub(super) fn local(&mut self, cards: &mut Vec<ThreadCard>) {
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

    pub(super) fn forget(&mut self, node: &str) {
        self.scoped.remove(node);
        self.hidden.remote_map().remove(node);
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
        ProjectCardRequest::Initial { .. } => Err("expected terminal project request"),
        request => {
            let node = match &request {
                ProjectCardRequest::Lookup { node_id, .. }
                | ProjectCardRequest::Next { node_id, .. }
                | ProjectCardRequest::Children { node_id, .. } => node_id.as_deref(),
                ProjectCardRequest::Initial { .. }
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
                    hub.and_then(|h| h.answer_one(node))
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
                    let keys = roots(&cards)
                        .filter(|c| {
                            c.project_id.as_ref().map(|id| id.as_str()) == project_id.as_deref()
                        })
                        .map(|card| order.key(card))
                        .collect();
                    let (shown, page) =
                        window(keys, order, node_id, project_id, key.as_ref(), STEP, None);
                    pages.push(page);
                    let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
                    cards = shown.iter().map(|(_, _, id)| by_id[id]).collect();
                }
                ProjectCardRequest::Lookup { thread_ids, .. } => {
                    cards.retain(|card| thread_ids.contains(&card.id.0));
                }
                ProjectCardRequest::Children {
                    parent_thread_id,
                    node_id,
                    before,
                } => {
                    let invalid = "invalid launch cursor";
                    let (order, key) = if let Some(token) = before {
                        let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
                        let (kind, order, node, parent, key): (
                            String,
                            Order,
                            Option<String>,
                            String,
                            Key,
                        ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
                        if kind != "launch" || node != node_id || parent != parent_thread_id {
                            return Err(invalid);
                        }
                        (order, Some(key))
                    } else {
                        (Order::Updated, None)
                    };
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
                    pages.push(page);
                    let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
                    cards = shown.iter().map(|(_, _, id)| by_id[id]).collect();
                }
                ProjectCardRequest::Initial { .. }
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
