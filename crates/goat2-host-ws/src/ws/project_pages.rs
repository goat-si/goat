//! Project windows are projections of a fresh card index, independent of feed cursors.
//! The same ordering and eligibility rules apply to bootstrap, resets and terminal reads.

use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::{
    ProjectCardPage, ProjectCardRequest, SettledOverride, ThreadCard, ThreadKind, ThreadStatus,
};
use std::{cmp::Reverse, sync::Mutex};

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
        URL_SAFE_NO_PAD.encode(serde_json::to_vec(self).expect("serializable project key"))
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

fn ordinary(card: &ThreadCard) -> bool {
    card.project_id.is_some()
        && card.kind == ThreadKind::User
        && card.bot_id.is_none()
        && card.bot_work_kind.is_none()
        && card.parent.is_none()
        && card.launched_by.is_none()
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
        Anchor(
            order,
            node_id.clone(),
            project_id.clone(),
            rows[limit - 1].clone(),
        )
        .encode()
    });
    (
        rows,
        ProjectCardPage {
            node_id,
            project_id,
            before,
            total_count,
            remaining,
        },
    )
}

fn initial(
    cards: &[&ThreadCard],
    order: Order,
    node: Option<&str>,
) -> (HashSet<ThreadId>, Vec<ProjectCardPage>) {
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    let mut hidden = HashSet::new();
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
pub(super) struct Hidden(Arc<Mutex<Coverage>>);

#[derive(Default)]
struct Coverage {
    ids: HashSet<ThreadId>,
    // The historical scanner may discover every old answer after boot.
    // Bound unread-only promotions too, without ever hiding a new live turn.
    unread: HashMap<String, usize>,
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

    pub(super) fn refresh(&self, card: &ThreadCard) -> bool {
        let mut coverage = self.coverage();
        if !coverage.ids.contains(&card.id) {
            return true;
        }
        if ordinary(card) {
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
    pub(super) hidden: Hidden,
    pending: Option<Vec<ProjectCardPage>>,
    scoped: BTreeMap<String, Vec<ProjectCardPage>>,
}

impl ProjectFeed {
    pub(super) fn new(sort: Option<&str>) -> Result<Self, &'static str> {
        Ok(Self {
            order: Order::parse(sort)?,
            hidden: Hidden::default(),
            pending: None,
            scoped: BTreeMap::new(),
        })
    }

    pub(super) fn local(&mut self, cards: &mut Vec<ThreadCard>) {
        let (hidden, pages) = initial(&cards.iter().collect::<Vec<_>>(), self.order, None);
        cards.retain(|card| !hidden.contains(&card.id));
        let mut coverage = Coverage {
            ids: hidden,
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
    }

    pub(super) fn remote(&mut self, node: &str, changes: &mut Vec<CardChange>) {
        let cards: Vec<_> = changes.iter().filter_map(changed).collect();
        let (hidden, pages) = initial(&cards, self.order, Some(node));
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
    let (node, search) = match &request {
        ProjectCardRequest::Lookup { node_id, .. } | ProjectCardRequest::Next { node_id, .. } => {
            (node_id.as_deref(), false)
        }
        ProjectCardRequest::Search { .. } => (None, true),
        ProjectCardRequest::Initial { .. } => return Err("expected terminal project request"),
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
                ProjectCardRequest::Lookup { thread_ids, .. } => thread_ids.contains(&card.id.0),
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
    } else if search && let Some(hub) = hub {
        hub.answer(None).machines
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
                .filter(|c| c.project_id.as_ref().map(|id| id.as_str()) == project_id.as_deref())
                .map(|card| order.key(card))
                .collect();
            let (shown, page) = window(keys, order, node_id, project_id, key.as_ref(), STEP);
            pages.push(page);
            let by_id: HashMap<_, _> = cards.iter().map(|card| (&card.id, *card)).collect();
            cards = shown.iter().map(|(_, _, id)| by_id[id]).collect();
        }
        ProjectCardRequest::Lookup { thread_ids, .. } => {
            cards.retain(|card| thread_ids.contains(&card.id.0));
        }
        ProjectCardRequest::Search {
            query,
            scopes,
            before,
        } => {
            let query = query.trim().to_lowercase();
            if query.is_empty() {
                return Err("empty project search");
            }
            let selected: HashSet<_> = scopes
                .iter()
                .map(|scope| (scope.node_id.as_deref(), scope.project_id.as_str()))
                .collect();
            cards.retain(|card| {
                (selected.is_empty()
                    || card.project_id.as_ref().is_some_and(|id| {
                        selected.contains(&(
                            card.machine.as_ref().map(|m| m.node_id.as_str()),
                            id.as_str(),
                        ))
                    }))
                    && card.title.to_lowercase().contains(&query)
            });
            // Title coverage belongs to this one-shot only. Equal timestamps
            // and thread ids on different machines need a third tiebreaker.
            let key = |card: &ThreadCard| {
                (
                    Order::Updated.key(card),
                    card.machine.as_ref().map(|m| m.node_id.clone()),
                )
            };
            let total_count = cards.len() as u32;
            if let Some(before) = before {
                let raw = URL_SAFE_NO_PAD
                    .decode(before)
                    .map_err(|_| "invalid title cursor")?;
                let anchor: (Key, Option<String>) =
                    serde_json::from_slice(&raw).map_err(|_| "invalid title cursor")?;
                cards.retain(|c| key(c) > anchor);
            }
            cards.sort_by_cached_key(|c| key(c));
            if cards.len() > STEP {
                let raw = serde_json::to_vec(&key(cards[STEP - 1]))
                    .map_err(|_| "invalid title anchor")?;
                pages.push(ProjectCardPage {
                    project_id: None,
                    node_id: None,
                    before: Some(URL_SAFE_NO_PAD.encode(raw)),
                    remaining: (cards.len() - STEP) as u32,
                    total_count,
                });
            }
        }
        ProjectCardRequest::Initial { .. } => unreachable!(),
    }
    for card in cards.into_iter().take(STEP) {
        if card.machine.is_none() {
            for hidden in subs.values().filter_map(|s| s.hidden.as_ref()) {
                hidden.reveal(&card.id);
            }
        }
        send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new(card.clone()),
            },
        );
    }
    ack(tx, sub_id, pages, None);
    if !deferred.is_empty() {
        host.refresh_snapshot_cards(deferred);
    }
    Ok(())
}
