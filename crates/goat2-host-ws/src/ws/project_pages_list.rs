//! Bounded O(limit) cross-fleet Search and List paging over local + remote cards.
//!
//! Uses a size-bounded max-heap (`TopKSelector`) and `RemoteCards::visit_cards` so paging or
//! searching across 100 machines × 200 threads (20,000+ cards) clones only the returned page
//! (at most `FLEET_LIST_PAGE_MAX` = 100 cards) instead of cloning and sorting the whole fleet.

use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::{
    FLEET_LIST_PAGE_MAX, FLEET_LIST_PAGE_STEP, ProjectCardPage, ProjectCardScope, ThreadCard,
};

use super::super::{Sub, Tx, WsHost};
use super::{Key, Order, STEP, encode_cursor, send_terminal_cards};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum ListStatus {
    #[default]
    All,
    NeedsYou,
    Active,
    Quiet,
}

impl ListStatus {
    fn parse(status: Option<&str>) -> Result<Self, &'static str> {
        match status {
            None | Some("all") => Ok(Self::All),
            Some("needs_you") => Ok(Self::NeedsYou),
            Some("active") => Ok(Self::Active),
            Some("quiet") => Ok(Self::Quiet),
            _ => Err("unsupported list status"),
        }
    }

    fn matches(self, card: &ThreadCard) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => goat2_mesh::cards::is_inbox_card(card),
            Self::Active => goat2_mesh::cards::is_protected_card(card),
            Self::Quiet => !goat2_mesh::cards::is_protected_card(card),
        }
    }
}

type FleetKey = (Key, Option<String>);

fn fleet_key(order: Order, card: &ThreadCard) -> FleetKey {
    (
        order.key(card),
        card.machine.as_ref().map(|m| m.node_id.clone()),
    )
}

enum FleetCard {
    Owned(Box<ThreadCard>),
    Shared(Arc<ThreadCard>),
}

impl FleetCard {
    fn into_card(self) -> ThreadCard {
        match self {
            Self::Owned(card) => *card,
            Self::Shared(card) => (*card).clone(),
        }
    }
}

struct TopKEntry {
    key: FleetKey,
    card: FleetCard,
}

impl PartialEq for TopKEntry {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}

impl Eq for TopKEntry {}

impl PartialOrd for TopKEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for TopKEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.key.cmp(&other.key)
    }
}

struct TopKSelector {
    limit: usize,
    total_count: u32,
    after_cursor: usize,
    heap: BinaryHeap<TopKEntry>,
}

impl TopKSelector {
    fn new(limit: usize) -> Self {
        Self {
            limit: limit.max(1),
            total_count: 0,
            after_cursor: 0,
            heap: BinaryHeap::with_capacity(limit.max(1)),
        }
    }

    fn offer(
        &mut self,
        key: FleetKey,
        anchor: Option<&FleetKey>,
        card: impl FnOnce() -> FleetCard,
    ) {
        self.total_count = self.total_count.saturating_add(1);
        if anchor.is_some_and(|a| &key <= a) {
            return;
        }
        self.after_cursor += 1;
        if self.heap.len() < self.limit {
            self.heap.push(TopKEntry { key, card: card() });
        } else if self.heap.peek().is_some_and(|worst| key < worst.key) {
            self.heap.pop();
            self.heap.push(TopKEntry { key, card: card() });
        }
    }

    fn finish(self) -> (Vec<TopKEntry>, u32, u32) {
        let shown = self.heap.into_sorted_vec();
        let remaining =
            u32::try_from(self.after_cursor.saturating_sub(shown.len())).unwrap_or(u32::MAX);
        (shown, self.total_count, remaining)
    }
}

pub(super) struct TerminalCtx<'a> {
    pub(super) host: &'a dyn WsHost,
    pub(super) tx: &'a Tx,
    pub(super) sub_id: &'a str,
    pub(super) include_remote: bool,
    pub(super) subs: &'a HashMap<String, Sub>,
}

pub(super) struct ListParams {
    pub(super) node_id: Option<String>,
    pub(super) local_only: bool,
    pub(super) status: Option<String>,
    pub(super) query: Option<String>,
    pub(super) sort: Option<String>,
    pub(super) limit: Option<u32>,
    pub(super) before: Option<String>,
}

pub(super) fn search(
    ctx: TerminalCtx<'_>,
    query: String,
    scopes: Vec<ProjectCardScope>,
    before: Option<String>,
) -> Result<(), &'static str> {
    let TerminalCtx {
        host,
        tx,
        sub_id,
        include_remote,
        subs,
    } = ctx;
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Err("empty project search");
    }
    let mut canonical_scopes: Vec<(Option<&str>, &str)> = scopes
        .iter()
        .map(|scope| (scope.node_id.as_deref(), scope.project_id.as_str()))
        .collect();
    canonical_scopes.sort_unstable();
    canonical_scopes.dedup();
    type SearchCursorPayload = (
        String,
        u8,
        String,
        Vec<(Option<String>, String)>,
        bool,
        FleetKey,
    );
    let anchor: Option<FleetKey> = match before {
        Some(token) => {
            let invalid = "invalid title cursor";
            let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
            let (kind, ver, q, cur_scopes, cur_remote, key): SearchCursorPayload =
                serde_json::from_slice(&raw).map_err(|_| invalid)?;
            let cur_scope_refs: Vec<(Option<&str>, &str)> = cur_scopes
                .iter()
                .map(|(n, p)| (n.as_deref(), p.as_str()))
                .collect();
            if kind != "search"
                || ver != 1
                || q != query
                || cur_scope_refs != canonical_scopes
                || cur_remote != include_remote
            {
                return Err(invalid);
            }
            Some(key)
        }
        None => None,
    };
    let selected: HashSet<(Option<&str>, &str)> = canonical_scopes.iter().copied().collect();
    let matches = |card: &ThreadCard| {
        (selected.is_empty()
            || card.project_id.as_ref().is_some_and(|id| {
                selected.contains(&(
                    card.machine.as_ref().map(|m| m.node_id.as_str()),
                    id.as_str(),
                ))
            }))
            && card.title.to_lowercase().contains(&query)
    };
    let mut deferred = Vec::new();
    let mut top = TopKSelector::new(STEP);
    for card in host.store().cards() {
        let (card, unknown) = host.serve_snapshot_card(card);
        if unknown {
            deferred.push(card.id.clone());
        }
        if matches(&card) {
            let key = fleet_key(Order::Updated, &card);
            top.offer(key, anchor.as_ref(), || FleetCard::Owned(Box::new(card)));
        }
    }
    let mut omitted_count = 0u32;
    if include_remote && let Some(hub) = host.remote_cards() {
        omitted_count = hub.omitted_count(None);
        hub.visit_cards(None, |_, card| {
            if matches(card) {
                let key = fleet_key(Order::Updated, card);
                top.offer(key, anchor.as_ref(), || FleetCard::Shared(Arc::clone(card)));
            }
        });
    }
    let (shown, total_count, remaining) = top.finish();
    let mut pages = Vec::new();
    if remaining > 0 || omitted_count > 0 {
        let next_before = if remaining > 0
            && let Some(last) = shown.last()
        {
            let raw = serde_json::to_vec(&(
                "search",
                1u8,
                &query,
                &canonical_scopes,
                include_remote,
                &last.key,
            ))
            .map_err(|_| "invalid title anchor")?;
            Some(URL_SAFE_NO_PAD.encode(raw))
        } else {
            None
        };
        pages.push(ProjectCardPage {
            project_id: None,
            parent_thread_id: None,
            node_id: None,
            before: next_before,
            remaining,
            total_count,
            omitted_count,
        });
    }
    send_terminal_cards(
        host,
        tx,
        sub_id,
        subs,
        shown.into_iter().map(|entry| entry.card.into_card()),
        pages,
        deferred,
    );
    Ok(())
}

pub(super) fn list(ctx: TerminalCtx<'_>, params: ListParams) -> Result<(), &'static str> {
    let TerminalCtx {
        host,
        tx,
        sub_id,
        include_remote,
        subs,
    } = ctx;
    let ListParams {
        node_id,
        local_only,
        status,
        query,
        sort,
        limit,
        before,
    } = params;
    if node_id.is_some() && !include_remote {
        return Err("remote project reads require includeRemote");
    }
    let order = Order::parse(sort.as_deref())?;
    let list_status = ListStatus::parse(status.as_deref())?;
    let query_lc = query
        .as_deref()
        .map(|q| q.trim().to_lowercase())
        .filter(|q| !q.is_empty());
    let local_only = node_id.is_none() && local_only;
    let effective_include_remote = include_remote && !local_only;
    let page_limit = limit
        .map(|l| l as usize)
        .unwrap_or(FLEET_LIST_PAGE_STEP)
        .clamp(1, FLEET_LIST_PAGE_MAX);
    let anchor: Option<FleetKey> = match before {
        Some(token) => {
            let invalid = "invalid list cursor";
            let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
            let (kind, s, n, eff_remote, st, q, key): (
                String,
                Order,
                Option<String>,
                bool,
                ListStatus,
                Option<String>,
                FleetKey,
            ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
            if kind != "list"
                || s != order
                || n != node_id
                || eff_remote != effective_include_remote
                || st != list_status
                || q != query_lc
            {
                return Err(invalid);
            }
            Some(key)
        }
        None => None,
    };
    let hub = effective_include_remote
        .then(|| host.remote_cards())
        .flatten();
    if let Some(node) = node_id.as_deref()
        && !hub.as_ref().is_some_and(|h| h.has_machine(node))
    {
        return Err("unknown project machine");
    }
    let matches = |card: &ThreadCard| {
        list_status.matches(card)
            && query_lc
                .as_deref()
                .is_none_or(|q| card.title.to_lowercase().contains(q))
    };
    let mut deferred = Vec::new();
    let mut top = TopKSelector::new(page_limit);
    if node_id.is_none() {
        for card in host.store().cards() {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id.clone());
            }
            if matches(&card) {
                let key = fleet_key(order, &card);
                top.offer(key, anchor.as_ref(), || FleetCard::Owned(Box::new(card)));
            }
        }
    }
    let mut omitted_count = 0u32;
    if let Some(hub) = hub {
        omitted_count = hub.omitted_count(node_id.as_deref());
        hub.visit_cards(node_id.as_deref(), |_, card| {
            if matches(card) {
                let key = fleet_key(order, card);
                top.offer(key, anchor.as_ref(), || FleetCard::Shared(Arc::clone(card)));
            }
        });
    }
    let (shown, total_count, remaining) = top.finish();
    let next_before = (remaining > 0)
        .then(|| {
            shown.last().map(|last| {
                encode_cursor(&(
                    "list",
                    order,
                    &node_id,
                    effective_include_remote,
                    list_status,
                    &query_lc,
                    &last.key,
                ))
            })
        })
        .flatten();
    let pages = vec![ProjectCardPage {
        project_id: None,
        parent_thread_id: None,
        node_id,
        before: next_before,
        total_count,
        remaining,
        omitted_count,
    }];
    send_terminal_cards(
        host,
        tx,
        sub_id,
        subs,
        shown.into_iter().map(|entry| entry.card.into_card()),
        pages,
        deferred,
    );
    Ok(())
}
