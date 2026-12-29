//! Archived threads on demand (`archived_pages/1`).
//!
//! A subscription that opts in gets no archived thread in an answer. The feed remembers which cards it held back
//! ([ArchivedFold]) and keeps their later changes back too, until one is unarchived, a card the client gets needs it, or
//! a read delivers it ([deliver]). Every other archived card is sent, so a card held back is always one that [list] or a
//! lookup reaches.

use super::fleet_list::{FleetCard, FleetKey, TerminalCtx, TopKSelector, search_scope_digest};
use super::*;
use goat2_contracts::{
    ARCHIVED_PAGE_STEP, FLEET_LIST_PAGE_MAX, LaunchLineageVia, ProjectCardScope,
};

/// How many owners up an archived side chat or subagent is followed. A longer chain is sent like any other card.
const OWNER_DEPTH: usize = 16;

/// The key of this host's own cards. A node id is never empty.
const LOCAL: &str = "";

/// How far a card that the first answer left out got since.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Sent {
    No,
    /// In the answer of a read. The client drops that answer when its list closed or its search was replaced, so it may
    /// not have the card.
    Read,
    /// On the live feed, which the client always takes.
    Live,
}

/// An archived card that the first answer left out.
struct Held {
    sent: Sent,
    /// A change was held back too, so a version that a read took from the index before it is old.
    changed: bool,
    /// A thread of its own, which the counts name. Side chats and subagents are not.
    thread: bool,
    /// The cards of the same machine this one names ([references]).
    references: Box<[ThreadId]>,
}

/// The archived cards of one machine that the first answer left out.
#[derive(Default)]
struct Machine {
    cards: HashMap<ThreadId, Held>,
    /// Side chats and subagents left out, by the thread they belong to.
    owned: HashMap<ThreadId, Vec<ThreadId>>,
    /// The machine's bots. A thread one of them launched is the bot's work, also on another machine.
    bots: HashSet<String>,
    /// Cards that went to the client since [ArchivedFold::arrivals]: the pages of what they own can follow.
    arrived: Vec<ThreadId>,
}

impl Machine {
    fn hold(&mut self, node: Option<&str>, local: Option<&str>, card: &ThreadCard) {
        if let Some(owner) = owner(card) {
            let owned = self.owned.entry(owner.into()).or_default();
            owned.push(card.id.clone());
        }
        self.cards.insert(
            card.id.clone(),
            Held {
                sent: Sent::No,
                changed: false,
                thread: owner(card).is_none(),
                references: references(node, local, card).into_boxed_slice(),
            },
        );
    }

    /// What goes with a card the client gets: the side chats and subagents of `below`, and the threads `above` that it
    /// names. Each brings its own in turn. The live feed leaves out what it sent before, a read never does.
    fn take(&mut self, below: &ThreadId, above: Vec<ThreadId>, by: Sent) -> Vec<ThreadId> {
        let mut taken = Vec::new();
        let mut seen: HashSet<ThreadId> = HashSet::from([below.clone()]);
        let mut next: Vec<(ThreadId, bool)> = above.into_iter().map(|id| (id, true)).collect();
        next.extend(self.owned_by(below));
        while let Some((id, named)) = next.pop() {
            let new = |held: &&mut Held| by == Sent::Read || held.sent != Sent::Live;
            let Some(held) = self.cards.get_mut(&id).filter(new) else {
                continue;
            };
            if !seen.insert(id.clone()) {
                continue;
            }
            if held.sent == Sent::No {
                self.arrived.push(id.clone());
            }
            if held.sent != Sent::Live {
                held.sent = by;
            }
            if named {
                let names = held.references.iter().cloned();
                next.extend(names.map(|id| (id, true)));
            }
            next.extend(self.owned_by(&id));
            taken.push(id);
        }
        taken
    }

    fn owned_by(&self, id: &ThreadId) -> Vec<(ThreadId, bool)> {
        let owned = self.owned.get(id).into_iter().flatten();
        owned.map(|id| (id.clone(), false)).collect()
    }
}

type Machines = BTreeMap<String, Machine>;

/// The archived cards one subscription has not sent, by machine. Shared with the connection's reads.
#[derive(Clone, Default)]
pub(in crate::ws) struct ArchivedFold {
    machines: Option<Arc<Mutex<Machines>>>,
    local_node: Option<Arc<str>>,
}

fn owner(card: &ThreadCard) -> Option<&str> {
    card.side_chat_of
        .as_ref()
        .map(ThreadId::as_str)
        .or_else(|| card.parent.as_ref().map(|p| p.thread_id.as_str()))
}

/// The cards of the same machine that a client looks up for this one: who owns, launched or was forked into it, and
/// where a person put it. A launcher on another machine is named with its title in the card itself.
fn references(node: Option<&str>, local: Option<&str>, card: &ThreadCard) -> Vec<ThreadId> {
    let launcher = card.launched_by.as_ref().filter(|launch| {
        launch
            .environment_id
            .as_ref()
            .map(|id| id.as_str().trim())
            .filter(|id| !id.is_empty())
            .is_none_or(|id| Some(id) == node.or(local))
    });
    [
        card.side_chat_of.as_ref(),
        card.parent.as_ref().map(|parent| &parent.thread_id),
        card.forked_from.as_ref().map(|source| &source.thread_id),
        card.organized_parent_thread_id
            .as_ref()
            .and_then(Option::as_ref),
    ]
    .into_iter()
    .flatten()
    .cloned()
    .chain(launcher.map(|launch| launch.thread_id.as_str().into()))
    .collect()
}

/// A thread the archived lists show.
fn listed(card: &ThreadCard) -> bool {
    card.archived_at.is_some() && card.kind != ThreadKind::Bot && owner(card).is_none()
}

/// Cards that other lists read while they are archived are always sent. An archived bot worker's card takes its row out
/// of the bot's Tasks list, and the Agents panel lists the tasks a thread delegated to another machine.
fn always_sent(card: &ThreadCard, bot: impl Fn(&str) -> bool) -> bool {
    card.kind == ThreadKind::Bot
        || card.bot_id.is_some()
        || card.bot_work_kind.is_some()
        || card.launched_by.as_ref().is_some_and(|launch| {
            launch.via == Some(LaunchLineageVia::DelegateTask) || bot(launch.thread_id.as_str())
        })
}

/// Whether the chain of owners of an archived card ends at a listed thread, archived all the way. If not, an open thread
/// shows the card, or no list would.
fn reachable(
    card: &ThreadCard,
    archived: &HashMap<&str, &ThreadCard>,
    bot: impl Fn(&str) -> bool,
) -> bool {
    let mut at = card;
    for _ in 0..OWNER_DEPTH {
        if always_sent(at, &bot) {
            return false;
        }
        match owner(at).map(|id| archived.get(id)) {
            None => return true,
            Some(None) => return false,
            Some(Some(next)) => at = next,
        }
    }
    false
}

fn bots<'a>(cards: impl Iterator<Item = &'a ThreadCard>) -> HashSet<String> {
    cards
        .filter(|card| card.kind == ThreadKind::Bot)
        .map(|card| card.id.0.clone())
        .collect()
}

impl ArchivedFold {
    fn machines(&self) -> Option<std::sync::MutexGuard<'_, Machines>> {
        self.machines.as_ref().map(|machines| {
            machines
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
    }

    /// Runs `f` on what is held back of one machine, and names the ids it returns with that machine.
    fn on(
        &self,
        node: Option<&str>,
        f: impl FnOnce(&mut Machine) -> Vec<ThreadId>,
    ) -> Vec<ChildKey> {
        let Some(mut machines) = self.machines() else {
            return Vec::new();
        };
        let Some(machine) = machines.get_mut(node.unwrap_or(LOCAL)) else {
            return Vec::new();
        };
        f(machine)
            .into_iter()
            .map(|id| (node.map(str::to_owned), id))
            .collect()
    }

    /// Reads the bots of every linked machine before a first answer, because a bot launches threads on other machines and
    /// the machines are answered one after another.
    pub(in crate::ws) fn learn_bots(&self, hub: &goat2_mesh::remote::RemoteCards) {
        let Some(mut machines) = self.machines() else {
            return;
        };
        hub.visit_cards(None, |machine, card| {
            if card.kind == ThreadKind::Bot {
                let machine = machines.entry(machine.node_id.clone()).or_default();
                machine.bots.insert(card.id.0.clone());
            }
        });
    }

    /// Takes the archived threads out of one machine's full answer. It replaces what was held back of that machine.
    pub(super) fn hold_back<T>(
        &self,
        node: Option<&str>,
        cards: &mut Vec<T>,
        card_of: impl Fn(&T) -> Option<&ThreadCard>,
    ) {
        let Some(mut machines) = self.machines() else {
            return;
        };
        let local = self.local_node.as_deref();
        let mut machine = Machine::default();
        {
            let all: Vec<&ThreadCard> = cards.iter().filter_map(&card_of).collect();
            machine.bots = bots(all.iter().copied());
            let bots = &machine.bots;
            let bot = |id: &str| {
                bots.contains(id) || machines.values().any(|machine| machine.bots.contains(id))
            };
            let archived: HashMap<&str, &ThreadCard> = all
                .iter()
                .filter(|card| card.archived_at.is_some())
                .map(|card| (card.id.as_str(), *card))
                .collect();
            let (held, sent): (Vec<&ThreadCard>, Vec<&ThreadCard>) = all
                .into_iter()
                .partition(|card| card.archived_at.is_some() && reachable(card, &archived, bot));
            for card in held {
                machine.hold(node, local, card);
            }
            for card in sent {
                for id in machine.take(&card.id, references(node, local, card), Sent::Live) {
                    machine.cards.remove(&id);
                }
            }
            machine.arrived.clear();
            machine.arrived.shrink_to_fit();
            let remaining = &machine.cards;
            machine.owned.retain(|_, children| {
                children.retain(|id| remaining.contains_key(id));
                if children.is_empty() {
                    false
                } else {
                    children.shrink_to_fit();
                    true
                }
            });
            machine.cards.shrink_to_fit();
            machine.owned.shrink_to_fit();
        }
        cards.retain(|card| card_of(card).is_none_or(|c| !machine.cards.contains_key(&c.id)));
        machines.insert(node.unwrap_or(LOCAL).to_owned(), machine);
    }

    /// Whether the client was never sent this archived card. A `foldDescendants` subscription asks before it counts what
    /// the card owns, or sends a card that names it.
    pub(super) fn withheld(&self, node: Option<&str>, id: &str) -> bool {
        self.machines().is_some_and(|machines| {
            machines
                .get(node.unwrap_or(LOCAL))
                .and_then(|machine| machine.cards.get(&ThreadId::from(id)))
                .is_some_and(|held| held.sent == Sent::No)
        })
    }

    pub(super) fn has_arrivals(&self) -> bool {
        self.machines()
            .is_some_and(|machines| machines.values().any(|m| !m.arrived.is_empty()))
    }

    /// The archived cards the client got since the last call.
    pub(super) fn arrivals(&self) -> Vec<LauncherKey> {
        let Some(mut machines) = self.machines() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for (node, machine) in machines.iter_mut() {
            let node = (node != LOCAL).then_some(node);
            let ids = std::mem::take(&mut machine.arrived);
            out.extend(ids.into_iter().map(|id| (node.cloned(), id.0)));
        }
        out
    }

    /// These cards go out live next. Adds what goes with the archived ones among them.
    pub(super) fn bring(&self, keys: Vec<ChildKey>) -> Vec<ChildKey> {
        if self.machines.is_none() || keys.is_empty() {
            return keys;
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for key in keys {
            let with = self.on(key.0.as_deref(), |machine| {
                machine.take(&ThreadId::from(""), vec![key.1.clone()], Sent::Live)
            });
            out.extend(
                std::iter::once(key)
                    .chain(with)
                    .filter(|key| seen.insert(key.clone())),
            );
        }
        out
    }

    pub(super) fn forget(&self, node: &str) {
        if let Some(mut machines) = self.machines() {
            machines.remove(node);
        }
    }

    /// Whether this change of a card stays back: the client does not have the card and it is still archived.
    pub(in crate::ws) fn keeps_back(&self, node: Option<&str>, card: &ThreadCard) -> bool {
        let Some(mut machines) = self.machines() else {
            return false;
        };
        let Some(machine) = machines.get_mut(node.unwrap_or(LOCAL)) else {
            return false;
        };
        match machine.cards.get_mut(&card.id) {
            Some(held) if held.sent == Sent::No && card.archived_at.is_some() => {
                held.changed = true;
                true
            }
            _ => false,
        }
    }

    /// What was left out and goes with a card that the live feed just sent. The caller sends it too. That is a card that
    /// is not archived, or one that a read brought first: this may be the first time that the client takes it.
    pub(in crate::ws) fn release(&self, node: Option<&str>, card: &ThreadCard) -> Vec<ChildKey> {
        if self.machines.is_none() {
            return Vec::new();
        }
        let local = self.local_node.as_deref();
        self.on(node, |machine| {
            if card.archived_at.is_none() {
                if let Some(held) = machine.cards.remove(&card.id)
                    && held.sent == Sent::No
                {
                    machine.arrived.push(card.id.clone());
                }
            } else {
                match machine.cards.get_mut(&card.id) {
                    Some(held) if held.sent == Sent::Read => held.sent = Sent::Live,
                    _ => return Vec::new(),
                }
            }
            machine.take(&card.id, references(node, local, card), Sent::Live)
        })
    }

    /// The card is gone. What it owned has no thread of its own to be listed under any more.
    pub(in crate::ws) fn release_removed(
        &self,
        node: Option<&str>,
        id: &ThreadId,
    ) -> Vec<ChildKey> {
        self.on(node, |machine| {
            machine.cards.remove(id);
            machine.take(id, Vec::new(), Sent::Live)
        })
    }

    pub(in crate::ws) fn release_after(
        &self,
        node: Option<&str>,
        change: &CardChange,
    ) -> Vec<ChildKey> {
        match change {
            CardChange::Changed(card) => self.release(node, card),
            CardChange::Removed { thread_id, .. } => self.release_removed(node, thread_id),
        }
    }

    /// Takes what stays back out of the changes after a client's cursor, and returns the archived cards to send after
    /// them. What a dropped frame had released is no longer known here, so this looks in the index itself.
    pub(in crate::ws) fn recover<T>(
        &self,
        node: Option<&str>,
        changes: &mut Vec<T>,
        card_of: impl Fn(&T) -> Result<&ThreadCard, &ThreadId>,
        index: impl FnOnce() -> Vec<ThreadCard>,
    ) -> Vec<ThreadCard> {
        if self.machines.is_none() || changes.is_empty() {
            return Vec::new();
        }
        changes.retain(|change| card_of(change).map_or(true, |card| !self.keeps_back(node, card)));
        let local = self.local_node.as_deref();
        let index = index();
        let mut archived = Machine::default();
        for card in index.iter().filter(|card| card.archived_at.is_some()) {
            archived.hold(node, local, card);
        }
        let mut with: HashSet<ThreadId> = HashSet::new();
        let mut unarchived: HashSet<ThreadId> = HashSet::new();
        for change in changes.iter() {
            let (id, named) = match card_of(change) {
                Ok(card) if card.archived_at.is_some() => (&card.id, Vec::new()),
                Ok(card) => {
                    unarchived.insert(card.id.clone());
                    (&card.id, references(node, local, card))
                }
                Err(removed) => {
                    unarchived.insert(removed.clone());
                    (removed, Vec::new())
                }
            };
            with.extend(archived.take(id, named, Sent::Read));
        }
        self.on(node, |machine| {
            for id in with.iter().chain(&unarchived) {
                if let Some(held) = machine.cards.get_mut(id) {
                    if held.sent == Sent::No {
                        machine.arrived.push(id.clone());
                    }
                    held.sent = Sent::Live;
                }
            }
            machine.cards.retain(|id, _| !unarchived.contains(id));
            Vec::new()
        });
        for card in changes.iter().filter_map(|change| card_of(change).ok()) {
            with.remove(&card.id);
        }
        index
            .into_iter()
            .filter(|card| with.contains(&card.id))
            .collect()
    }

    /// The card is on its way to the client. True: it changed after the read took this version from the index.
    fn delivered(&self, node: Option<&str>, id: &ThreadId) -> bool {
        self.machines().is_some_and(|mut machines| {
            let Some(machine) = machines.get_mut(node.unwrap_or(LOCAL)) else {
                return false;
            };
            machine.cards.get_mut(id).is_some_and(|held| {
                if held.sent == Sent::No {
                    held.sent = Sent::Read;
                    machine.arrived.push(id.clone());
                }
                std::mem::take(&mut held.changed)
            })
        })
    }

    /// One page per machine that counts its archived threads, for the `card_page` of a full answer.
    pub(super) fn counts(&self, only: Option<&str>) -> Vec<ProjectCardPage> {
        let Some(machines) = self.machines() else {
            return Vec::new();
        };
        machines
            .iter()
            .filter(|(node, _)| only.is_none_or(|only| only == node.as_str()))
            .filter_map(|(node, machine)| {
                let threads = machine.cards.values().filter(|held| held.thread).count();
                let threads = u32::try_from(threads).unwrap_or(u32::MAX);
                (threads > 0).then(|| ProjectCardPage {
                    project_id: None,
                    node_id: (node != LOCAL).then(|| node.clone()),
                    parent_thread_id: None,
                    group_key: None,
                    before: None,
                    total_count: threads,
                    remaining: threads,
                    omitted_count: 0,
                    archived: true,
                    subagents: false,
                    unread_count: 0,
                })
            })
            .collect()
    }
}

impl ProjectFeed {
    /// Leaves archived threads to pages, when the client asked for it.
    pub(in crate::ws) fn with_archived_pages(mut self, on: bool) -> Self {
        self.hidden.archived = ArchivedFold {
            machines: on.then(Arc::default),
            local_node: self.local_node_id.as_deref().map(Arc::from),
        };
        if let Some(mut fold) = self.hidden.fold() {
            fold.archived = self.hidden.archived.clone();
        }
        self
    }

    /// Takes the archived threads out of a first answer whose windows are made. The windows count them, as later page
    /// reads do.
    pub(in crate::ws) fn hold_back_archived(
        &self,
        local: &mut Vec<ThreadCard>,
        remote: &mut [goat2_mesh::remote::MachineAnswer],
    ) {
        let archived = &self.hidden.archived;
        archived.hold_back(None, local, |card| Some(card));
        for m in remote {
            archived.hold_back(Some(&m.cursor.node_id), &mut m.changes, changed);
        }
    }

    /// [ArchivedFold::recover] for the changes of one linked machine after the client's cursor.
    pub(in crate::ws) fn recover_archived(
        &self,
        hub: &goat2_mesh::remote::RemoteCards,
        node: &str,
        changes: &mut Vec<CardChange>,
    ) {
        let index = || {
            let held = hub.answer_one(node).map(|held| held.changes);
            let cards = held.iter().flatten().filter_map(changed);
            cards.cloned().collect()
        };
        let with = (self.hidden.archived).recover(Some(node), changes, card_of, index);
        changes.extend(with.into_iter().map(|c| CardChange::Changed(Arc::new(c))));
    }

    /// The page metadata of every machine, with the counts of their archived threads.
    pub(super) fn ack_all(&self, tx: &Tx, sub_id: &str, mut pages: Vec<ProjectCardPage>) {
        pages.extend(self.hidden.archived.counts(None));
        ack(tx, sub_id, pages, None);
    }

    /// One machine's page metadata, with the count of its archived threads.
    pub(super) fn ack_machine(
        &self,
        tx: &Tx,
        sub_id: &str,
        mut pages: Vec<ProjectCardPage>,
        node: String,
    ) {
        pages.extend(self.hidden.archived.counts(Some(&node)));
        ack(tx, sub_id, pages, Some(node));
    }
}

/// The changed card, or the id of the removed one.
fn card_of(change: &CardChange) -> Result<&ThreadCard, &ThreadId> {
    match change {
        CardChange::Changed(card) => Ok(card),
        CardChange::Removed { thread_id, .. } => Err(thread_id),
    }
}

fn node_of(card: &ThreadCard) -> Option<&str> {
    card.machine.as_ref().map(|m| m.node_id.as_str())
}

fn folds(subs: &HashMap<String, Sub>) -> Vec<&ArchivedFold> {
    subs.values()
        .filter_map(|sub| sub.hidden.as_ref())
        .map(|hidden| &hidden.archived)
        .filter(|fold| fold.machines.is_some())
        .collect()
}

/// The current index versions of `keys`, without the ones that are gone. `deferred` gets the ones whose history is still
/// unread, for the background scan.
fn read_again(
    host: &dyn WsHost,
    keys: &HashSet<ChildKey>,
    deferred: &mut Vec<ThreadId>,
) -> Vec<ThreadCard> {
    let mut cards = Vec::new();
    if keys.iter().any(|(node, _)| node.is_none()) {
        let local = host.store().cards().into_iter();
        for card in local.filter(|card| keys.contains(&(None, card.id.clone()))) {
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id.clone());
            }
            cards.push(card);
        }
    }
    if keys.iter().any(|(node, _)| node.is_some())
        && let Some(hub) = host.remote_cards()
    {
        hub.visit_cards(None, |machine, card| {
            if keys.contains(&(Some(machine.node_id.clone()), card.id.clone())) {
                cards.push((**card).clone());
            }
        });
    }
    cards
}

/// Marks the cards of a read as delivered, so their later changes are live. The live feed runs in a task of its own: a
/// change it held back after this read took its version from the index would be lost, so that card is read again.
pub(super) fn deliver(
    host: &dyn WsHost,
    subs: &HashMap<String, Sub>,
    cards: impl IntoIterator<Item = ThreadCard>,
    deferred: &mut Vec<ThreadId>,
) -> Vec<ThreadCard> {
    let cards: Vec<ThreadCard> = cards.into_iter().collect();
    let old = outdated(&folds(subs), &cards);
    if old.is_empty() {
        return cards;
    }
    replaced(cards, &old, read_again(host, &old, deferred))
}

fn key(card: &ThreadCard) -> ChildKey {
    (node_of(card).map(str::to_owned), card.id.clone())
}

/// `cards` with the `old` ones as they are now. One that is gone by now is left out.
fn replaced(
    cards: Vec<ThreadCard>,
    old: &HashSet<ChildKey>,
    now: Vec<ThreadCard>,
) -> Vec<ThreadCard> {
    let mut now: HashMap<ChildKey, ThreadCard> = now.into_iter().map(|c| (key(&c), c)).collect();
    cards
        .into_iter()
        .filter_map(|card| {
            let key = key(&card);
            if old.contains(&key) {
                now.remove(&key)
            } else {
                Some(card)
            }
        })
        .collect()
}

fn outdated(folds: &[&ArchivedFold], cards: &[ThreadCard]) -> HashSet<ChildKey> {
    let mut old = HashSet::new();
    for card in cards {
        let node = node_of(card);
        for fold in folds {
            if fold.delivered(node, &card.id) {
                old.insert(key(card));
            }
        }
    }
    old
}

/// Adds what the first answer left out and goes with these cards, so an opened thread is complete: side chats and
/// subagents, and the archived threads that a live one names. A read adds them each time, because the client drops the
/// answer of a list that closed.
pub(super) fn with_owned(
    host: &dyn WsHost,
    subs: &HashMap<String, Sub>,
    cards: impl IntoIterator<Item = ThreadCard>,
    deferred: &mut Vec<ThreadId>,
) -> Vec<ThreadCard> {
    let mut cards: Vec<ThreadCard> = cards.into_iter().collect();
    let mut owned: HashSet<ChildKey> = HashSet::new();
    for fold in folds(subs) {
        for card in &cards {
            let node = node_of(card);
            let named = match card.archived_at {
                Some(_) => Vec::new(),
                None => references(node, fold.local_node.as_deref(), card),
            };
            owned.extend(fold.on(node, |machine| machine.take(&card.id, named, Sent::Read)));
        }
    }
    for card in &cards {
        owned.remove(&key(card));
    }
    if !owned.is_empty() {
        cards.extend(read_again(host, &owned, deferred));
    }
    cards
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, Deserialize)]
enum ArchivedOrder {
    Archived,
    Created,
}

impl ArchivedOrder {
    fn parse(sort: Option<&str>) -> Result<Self, &'static str> {
        match sort {
            None | Some("archived_at") => Ok(Self::Archived),
            Some("created_at") => Ok(Self::Created),
            _ => Err("unsupported archived sort"),
        }
    }

    fn key(self, card: &ThreadCard) -> FleetKey {
        let (created, updated, id) = Order::Created.key(card);
        let first = match self {
            Self::Created => created,
            Self::Archived => card
                .archived_at
                .as_deref()
                .and_then(crate::search::parse_ms)
                .map_or(updated, Reverse),
        };
        ((first, updated, id), node_of(card).map(str::to_owned))
    }
}

pub(super) struct ArchivedParams {
    pub(super) query: Option<String>,
    pub(super) sort: Option<String>,
    pub(super) scopes: Vec<ProjectCardScope>,
    pub(super) limit: Option<u32>,
    pub(super) before: Option<String>,
}

/// One page of the archived threads of this host and, with `includeRemote`, its linked machines.
pub(super) fn list(ctx: TerminalCtx<'_>, params: ArchivedParams) -> Result<(), &'static str> {
    let TerminalCtx {
        host,
        tx,
        sub_id,
        include_remote,
        subs,
    } = ctx;
    let invalid = "invalid archived cursor";
    let order = ArchivedOrder::parse(params.sort.as_deref())?;
    let query = params
        .query
        .as_deref()
        .map(|query| query.trim().to_lowercase())
        .unwrap_or_default();
    let mut scopes: Vec<(Option<&str>, &str)> = params
        .scopes
        .iter()
        .map(|scope| (scope.node_id.as_deref(), scope.project_id.as_str()))
        .collect();
    scopes.sort_unstable();
    scopes.dedup();
    let digest = search_scope_digest(&query, &scopes, include_remote)?;
    let anchor: Option<FleetKey> = match params.before {
        None => None,
        Some(token) => {
            let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
            let (kind, sort, of, key): (String, ArchivedOrder, String, FleetKey) =
                serde_json::from_slice(&raw).map_err(|_| invalid)?;
            if kind != "archived" || sort != order || of != digest {
                return Err(invalid);
            }
            Some(key)
        }
    };
    let selected: HashSet<(Option<&str>, &str)> = scopes.iter().copied().collect();
    let matches = |card: &ThreadCard| {
        listed(card)
            && (selected.is_empty()
                || card
                    .project_id
                    .as_ref()
                    .is_some_and(|id| selected.contains(&(node_of(card), id.as_str()))))
            && card.title.to_lowercase().contains(&query)
    };
    let limit = params
        .limit
        .map_or(ARCHIVED_PAGE_STEP, |limit| limit as usize)
        .clamp(1, FLEET_LIST_PAGE_MAX);
    let mut top = TopKSelector::new(limit);
    for card in host.store().cards() {
        if matches(&card) {
            let key = order.key(&card);
            top.offer(key, anchor.as_ref(), || FleetCard::Owned(Box::new(card)));
        }
    }
    let mut omitted_count = 0;
    if include_remote && let Some(hub) = host.remote_cards() {
        omitted_count = hub
            .visit_cards_with_omitted(None, None, |_, card| {
                if matches(card) {
                    let key = order.key(card);
                    top.offer(key, anchor.as_ref(), || FleetCard::Shared(Arc::clone(card)));
                }
            })
            .unwrap_or(0);
    }
    let (shown, total_count, remaining) = top.finish();
    let before = shown
        .last()
        .filter(|_| remaining > 0)
        .map(|last| encode_cursor(&("archived", order, &digest, &last.key)));
    // Only this host's cards need its overlays (unread, fences). Their history may still be unread after a start.
    let mut deferred = Vec::new();
    let cards: Vec<ThreadCard> = shown
        .into_iter()
        .map(|entry| {
            let card = entry.card.into_card();
            if card.machine.is_some() {
                return card;
            }
            let (card, unknown) = host.serve_snapshot_card(card);
            if unknown {
                deferred.push(card.id.clone());
            }
            card
        })
        .collect();
    let page = ProjectCardPage {
        project_id: None,
        node_id: None,
        parent_thread_id: None,
        group_key: None,
        before,
        total_count,
        remaining,
        omitted_count,
        archived: true,
        subagents: false,
        unread_count: 0,
    };
    let cards = with_owned(host, subs, cards, &mut deferred);
    send_terminal_cards(host, tx, sub_id, subs, cards, vec![page], deferred);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archived_card(id: &str, seq: u64) -> ThreadCard {
        let fixture =
            include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");
        let mut card: ThreadCard = serde_json::from_str(fixture).unwrap();
        card.id = id.into();
        card.card_seq = seq;
        card.kind = ThreadKind::User;
        card.parent = None;
        card.launched_by = None;
        card.archived_at = Some("2026-12-20T00:00:00Z".into());
        card
    }

    /// A read took a card from the index, then the live feed held back a change of it, then the read delivers.
    #[test]
    fn a_change_held_back_during_a_read_is_read_again() {
        let fold = ArchivedFold {
            machines: Some(Arc::default()),
            local_node: None,
        };
        let taken = archived_card("a", 5);
        let other = archived_card("b", 6);
        let mut answer = vec![taken.clone(), other.clone()];
        fold.hold_back(None, &mut answer, |card| Some(card));
        assert!(answer.is_empty());
        // Same cardSeq, as an unread refresh is.
        let mut refreshed = taken.clone();
        refreshed.unread = true;
        assert!(fold.keeps_back(None, &refreshed));

        let read = vec![taken.clone(), other.clone()];
        let old = outdated(&[&fold], &read);
        assert_eq!(old, HashSet::from([(None, ThreadId::from("a"))]));
        let sent = replaced(read.clone(), &old, vec![refreshed]);
        assert_eq!(sent.len(), 2);
        assert!(sent.iter().any(|card| card.id == taken.id && card.unread));
        // Deleted meanwhile: the feed sent the removal, so the read must not bring the card back.
        assert_eq!(replaced(read.clone(), &old, Vec::new()), [other]);
        // From the mark on, the feed sends the changes itself.
        assert!(!fold.keeps_back(None, &archived_card("a", 7)));
        assert!(outdated(&[&fold], &read).is_empty());
    }
}
