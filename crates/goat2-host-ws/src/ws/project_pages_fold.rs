//! Descendants a `foldDescendants` subscription holds back (`launch_pages/3`): finished subagents and
//! quiet launched threads, the pages that count them, and the changes that send them.

use super::archived::ArchivedFold;
use super::cross_machine::resolve_launcher_target;
use super::*;
use goat2_contracts::{
    DESCENDANT_PAGE_STEP, LatestRunOutcome, LaunchLineageKind, LaunchLineageVia,
    WorktreePreparation,
};
use std::collections::BTreeSet;

/// The thread a group hangs under, and whether the group holds its subagents or its launches.
type GroupKey = (LauncherKey, bool);
type FleetCards<'a> = [(Option<&'a str>, &'a ThreadCard)];

/// Page updates are sent at most this often (one frame for a burst of read-state refreshes).
pub(in crate::ws) const PAGE_UPDATE_EVERY: std::time::Duration =
    std::time::Duration::from_millis(100);
/// Longest owner chain followed: held cards form no loop, so this only bounds a broken one.
const MAX_CHAIN: usize = 64;

struct Held {
    group: GroupKey,
    key: CrossLaunchKey,
    unread: bool,
    settled: bool,
    names: Vec<LauncherKey>,
    place: Arc<Place>,
}

/// What a project view files a thread by: its project, its repository and, without a project, its folder.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Place(Option<String>, Option<String>, Option<String>);

impl Place {
    fn of(card: &ThreadCard) -> Self {
        let project = card.project_id.as_ref().map(|id| id.0.clone());
        let folder = project.is_none().then(|| card.resolved_cwd().to_owned());
        Self(project, card.repository_key.clone(), folder)
    }

    fn intern(card: &ThreadCard, pool: &mut HashMap<Self, Arc<Self>>) -> Arc<Self> {
        let place = Self::of(card);
        if let Some(existing) = pool.get(&place) {
            return Arc::clone(existing);
        }
        let shared = Arc::new(place.clone());
        pool.insert(place, Arc::clone(&shared));
        shared
    }

    /// Whether every project view that lists this thread also lists the row it folds under. A view of
    /// one project filters before it folds, so a thread of another project is a row of its own there.
    fn shares(&self, row: &Self, same_machine: bool) -> bool {
        let same_repository = self.1.is_some() && self.1 == row.1;
        if same_machine {
            self.0 == row.0 && (self.0.is_some() || same_repository || self == row)
        } else {
            same_repository
        }
    }
}

#[derive(Default)]
struct Group {
    /// Threads of this group, held or not, as of the last full projection.
    total: u32,
    held: BTreeSet<CrossLaunchKey>,
    /// Threads a page read already answered: a client that lost that answer can ask again.
    read: BTreeSet<CrossLaunchKey>,
    before: Option<CrossLaunchKey>,
    /// Where the owner's row is filed; a move sends its launches.
    place: Option<Arc<Place>>,
}

/// What one subscription has not been sent. Every change keeps the counts of its pages current.
#[derive(Default)]
pub(in crate::ws) struct Fold {
    order: Order,
    local_node: Option<String>,
    omitted: u32,
    held: HashMap<LauncherKey, Held>,
    groups: HashMap<GroupKey, Group>,
    snoozed: HashSet<LauncherKey>,
    changed: HashSet<GroupKey>,
    pages: HashMap<GroupKey, ProjectCardPage>,
    /// Everything sent outside a projection since the last reset of its machine. The client has it, so
    /// it is not held again, and an overflow that dropped it sends it again.
    released: HashSet<LauncherKey>,
    /// `archivedPages`: archived cards this subscription leaves out. The held set never contains one.
    pub(super) archived: ArchivedFold,
}

/// One answered `children` read: its cards, the held cards those name, and its page.
pub(super) struct FoldRead {
    pub(super) rows: Vec<ChildKey>,
    pub(super) named: Vec<ChildKey>,
    pub(super) page: ProjectCardPage,
}

/// Nothing runs in this thread, nothing waits for anyone, and no list places it on its own.
pub(super) fn at_rest(card: &ThreadCard) -> bool {
    card.bot_id.is_none()
        && card.bot_work_kind.is_none()
        && card.side_chat_of.is_none()
        && card.forked_from.is_none()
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

/// An unread failure is a red dot of its group: it stays a card, so clients count it from there.
fn unread_failure(card: &ThreadCard) -> bool {
    card.unread
        && (card.status == ThreadStatus::Failed
            || card.latest_run_outcome == Some(LatestRunOutcome::Failed)
            || card
                .workspace
                .as_ref()
                .is_some_and(|w| w.preparation == Some(WorktreePreparation::Failed)))
}

/// The part of the hold rule that reads this card alone.
fn may_hold(card: &ThreadCard) -> bool {
    at_rest(card)
        && card.children.running == 0
        && card.children.needs_you == 0
        && card.organized_parent_thread_id.is_none()
        && !unread_failure(card)
}

fn key_of(node: Option<&str>, id: &ThreadId) -> LauncherKey {
    (node.map(str::to_owned), id.0.clone())
}

fn child_key(key: LauncherKey) -> ChildKey {
    (key.0, ThreadId::from(key.1))
}

/// Every thread a client may need beside this card: its parent, launcher, fork source, side chat
/// owner and organized parent.
fn names(node: Option<&str>, card: &ThreadCard, local_node: Option<&str>) -> Vec<LauncherKey> {
    let own = |id: &ThreadId| key_of(node, id);
    [
        card.parent.as_ref().map(|p| own(&p.thread_id)),
        card.launched_by
            .as_ref()
            .map(|launch| resolve_launcher_target(node, launch, local_node)),
        card.forked_from.as_ref().map(|p| own(&p.thread_id)),
        card.side_chat_of.as_ref().map(own),
        card.organized_parent_thread_id
            .as_ref()
            .and_then(Option::as_ref)
            .map(own),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// The group a client shows this card in when it is at rest, or None: the card has a place of its own.
fn group_of(
    node: Option<&str>,
    card: &ThreadCard,
    cards: &HashMap<LauncherKey, &ThreadCard>,
    local_node: Option<&str>,
) -> Option<GroupKey> {
    if !may_hold(card) {
        return None;
    }
    if let Some(parent) = &card.parent {
        let owner = key_of(node, &parent.thread_id);
        let known = matches!(card.kind, ThreadKind::User | ThreadKind::Worker);
        // A bot's own workers are listed on its pages, which read the cards.
        return (known && cards.get(&owner)?.kind != ThreadKind::Bot).then_some((owner, true));
    }
    let launch = card.launched_by.as_ref()?;
    if card.kind != ThreadKind::User
        || launch.kind != LaunchLineageKind::Launch
        || launch.via == Some(LaunchLineageVia::DelegateTask)
    {
        return None;
    }
    let owner = resolve_launcher_target(node, launch, local_node);
    let row = cards.get(&owner)?;
    // A subagent's launches show under its owner's row, but its own details list them too: they stay cards.
    (row.archived_at.is_none()
        && row.parent.is_none()
        && row.kind != ThreadKind::Bot
        && row.side_chat_of.is_none()
        && owner != key_of(node, &card.id)
        && Place::of(card).shares(&Place::of(row), owner.0.as_deref() == node)
        && folds_under(card, row))
    .then_some((owner, false))
}

impl Fold {
    pub(super) fn new(order: Order, local_node: Option<String>) -> Self {
        Self {
            order,
            local_node,
            ..Self::default()
        }
    }

    pub(super) fn is_held(&self, node: Option<&str>, id: &ThreadId) -> bool {
        self.held.contains_key(&key_of(node, id))
    }

    /// Projects the whole fleet. `fresh`: None starts a new answer. Some(node) answers one machine
    /// again (Some(None): one left), when every card of another machine that is not held was sent
    /// already and stays sent. Returns the cards of other machines that must go out now.
    pub(super) fn project(
        &mut self,
        cards: &FleetCards<'_>,
        fresh: Option<Option<&str>>,
        omitted: u32,
    ) -> Vec<ChildKey> {
        let old = std::mem::take(&mut self.held);
        self.groups.clear();
        self.omitted = omitted;
        let local_node = self.local_node.clone();
        let local_node = local_node.as_deref();
        let by_key: HashMap<LauncherKey, &ThreadCard> = cards
            .iter()
            .map(|(node, card)| (key_of(*node, &card.id), *card))
            .collect();
        self.snoozed = by_key
            .iter()
            .filter(|(_, card)| card.snoozed_until.is_some())
            .map(|(key, _)| key.clone())
            .collect();
        let mut group_by_key: HashMap<LauncherKey, GroupKey> = by_key
            .iter()
            .filter_map(|(key, card)| {
                Some((
                    key.clone(),
                    group_of(key.0.as_deref(), card, &by_key, local_node)?,
                ))
            })
            .collect();
        // Clients keep unread work out of a snoozed launcher's group, however deep it sits.
        let woken: Vec<LauncherKey> = group_by_key
            .iter()
            .filter(|(key, group)| {
                by_key[*key].unread
                    && self.under_snooze((*group).clone(), |k| group_by_key.get(k).cloned())
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in woken {
            group_by_key.remove(&key);
        }
        let mut place_pool: HashMap<Place, Arc<Place>> = HashMap::new();
        let mut members: HashMap<GroupKey, Vec<CrossLaunchKey>> = HashMap::new();
        for (key, group) in group_by_key {
            let card = by_key[&key];
            let node = key.0.as_deref();
            let sort = cross_launch_key(self.order, node, card);
            members.entry(group.clone()).or_default().push(sort.clone());
            let sent = self.released.contains(&key)
                || fresh.is_some_and(|node| {
                    !old.contains_key(&key) && (node.is_none() || key.0.as_deref() != node)
                });
            if !sent {
                let held = Held {
                    group,
                    key: sort,
                    unread: card.unread,
                    settled: card.settled_override == Some(SettledOverride::Settled),
                    names: names(node, card, local_node),
                    place: Place::intern(card, &mut place_pool),
                };
                self.held.insert(key, held);
            }
        }
        // A card that is sent keeps everything it names, all the way up.
        for (node, card) in cards {
            if !self.is_held(*node, &card.id) {
                self.drop_named(names(*node, card, local_node));
            }
        }
        for key in self.unreachable() {
            if let Some(held) = self.held.remove(&key) {
                self.drop_named(held.names);
            }
        }
        // Rows of the list keep their newest launches. A group inside another only gets its page.
        let mut windows: Vec<(GroupKey, Vec<CrossLaunchKey>)> = members
            .iter()
            .filter(|((owner, subagents), _)| !subagents && !self.held.contains_key(owner))
            .map(|(group, keys)| (group.clone(), keys.clone()))
            .collect();
        for (group, mut keys) in windows.drain(..) {
            keys.sort_unstable();
            keys.truncate(LAUNCH_PAGE_INITIAL);
            for (_, _, node, id) in &keys {
                if let Some(held) = self.held.remove(&(node.clone(), id.0.clone())) {
                    self.drop_named(held.names);
                }
            }
            self.groups.entry(group).or_default().before = keys.pop();
        }
        for (group, keys) in members {
            let place = by_key
                .get(&group.0)
                .map(|row| Place::intern(row, &mut place_pool));
            let state = self.groups.entry(group).or_default();
            state.total = keys.len() as u32;
            state.place = place;
        }
        self.held.shrink_to_fit();
        self.groups.shrink_to_fit();
        for held in self.held.values() {
            if let Some(group) = self.groups.get_mut(&held.group) {
                group.held.insert(held.key.clone());
            }
        }
        self.changed.extend(self.groups.keys().cloned());
        self.changed.extend(self.pages.keys().cloned());
        if fresh.is_none() {
            self.pages.clear();
            return Vec::new();
        }
        let mut revealed = Vec::new();
        for (key, held) in old {
            if !self.held.contains_key(&key)
                && by_key.contains_key(&key)
                && fresh != Some(key.0.as_deref()).filter(|n| n.is_some())
            {
                revealed.push(key);
                let mut named = held.names;
                named.retain(|key| self.withholds(key));
                revealed.extend(named);
            }
        }
        self.released.extend(revealed.iter().cloned());
        revealed.into_iter().map(child_key).collect()
    }

    /// The client drops the cards of one machine, or of all: none of them counts as sent any more.
    pub(super) fn reset(&mut self, node: Option<&str>) {
        self.released
            .retain(|key| node.is_some() && key.0.as_deref() != node);
    }

    /// These cards went out on another path.
    pub(super) fn note(&mut self, keys: &[ChildKey]) {
        let keys = keys.iter().map(|(node, id)| key_of(node.as_deref(), id));
        self.released.extend(keys);
    }

    fn drop_named(&mut self, mut named: Vec<LauncherKey>) {
        while let Some(key) = named.pop() {
            if let Some(held) = self.held.remove(&key) {
                named.extend(held.names);
            }
        }
    }

    /// Held cards whose owners form a loop: no visible row would ever lead to them.
    fn unreachable(&self) -> Vec<LauncherKey> {
        let mut safe: HashSet<&LauncherKey> = HashSet::new();
        let mut lost = Vec::new();
        for start in self.held.keys() {
            let mut path = Vec::new();
            let mut seen = HashSet::new();
            let mut at = start;
            let found = loop {
                let Some(held) = self.held.get(at) else {
                    break true;
                };
                if safe.contains(at) {
                    break true;
                }
                if !seen.insert(at) {
                    break false;
                }
                path.push(at);
                at = &held.group.0;
            };
            if found {
                safe.extend(path);
            } else {
                lost.push(start.clone());
            }
        }
        lost
    }

    fn under_snooze(
        &self,
        mut group: GroupKey,
        group_of: impl Fn(&LauncherKey) -> Option<GroupKey>,
    ) -> bool {
        for _ in 0..MAX_CHAIN {
            if self.snoozed.contains(&group.0) {
                return true;
            }
            match group_of(&group.0) {
                Some(next) => group = next,
                None => return false,
            }
        }
        true
    }

    /// Marks a group and every group around it that counts it.
    fn touch(&mut self, group: &GroupKey) {
        let mut at = group.clone();
        for _ in 0..MAX_CHAIN {
            let next = self.held.get(&at.0).map(|held| held.group.clone());
            self.changed.insert(at);
            match next {
                Some(next) => at = next,
                None => return,
            }
        }
    }

    /// Takes one card out of the held set. Its own groups become pages a client can use.
    fn take(&mut self, key: &LauncherKey) -> Option<Held> {
        self.touch_group_of(key);
        let held = self.held.remove(key)?;
        if let Some(group) = self.groups.get_mut(&held.group) {
            group.held.remove(&held.key);
        }
        for subagents in [false, true] {
            let own = (key.clone(), subagents);
            if self.groups.contains_key(&own) {
                self.changed.insert(own);
            }
        }
        self.released.insert(key.clone());
        Some(held)
    }

    fn touch_group_of(&mut self, key: &LauncherKey) {
        if let Some(group) = self.held.get(key).map(|held| held.group.clone()) {
            self.touch(&group);
        }
    }

    /// An archived card the client was never sent.
    fn withholds(&self, key: &LauncherKey) -> bool {
        self.archived.withheld(key.0.as_deref(), &key.1)
    }

    /// Takes the held cards among `named` and everything those name, archived owners included. Owners come first.
    fn take_named(&mut self, mut named: Vec<LauncherKey>) -> Vec<ChildKey> {
        let mut out = Vec::new();
        while let Some(key) = named.pop() {
            if let Some(held) = self.take(&key) {
                named.extend(held.names);
                out.push(child_key(key));
            } else if self.withholds(&key) {
                self.released.insert(key.clone());
                out.push(child_key(key));
            }
        }
        out.reverse();
        out
    }

    /// Takes held cards and what they name.
    fn take_all(&mut self, keys: Vec<LauncherKey>) -> Vec<ChildKey> {
        keys.into_iter()
            .flat_map(|key| self.take_named(vec![key]))
            .collect()
    }

    fn members(&self, group: &GroupKey, keep: impl Fn(&Held) -> bool) -> Vec<LauncherKey> {
        let Some(group) = self.groups.get(group) else {
            return Vec::new();
        };
        group
            .held
            .iter()
            .map(|(_, _, node, id)| (node.clone(), id.0.clone()))
            .filter(|key| self.held.get(key).is_some_and(&keep))
            .collect()
    }

    /// The unread threads held anywhere under a launcher, newest first within each group.
    fn unread_under(&self, owner: &LauncherKey) -> Vec<LauncherKey> {
        let mut out = Vec::new();
        let mut owners = vec![owner.clone()];
        while let Some(owner) = owners.pop() {
            for key in self.members(&(owner, false), |_| true) {
                if self.held[&key].unread {
                    out.push(key.clone());
                }
                owners.push(key);
            }
        }
        out
    }

    /// Whether a launcher's row left the project its held launches were filed under.
    fn moved(&self, key: &LauncherKey, card: &ThreadCard) -> bool {
        self.groups
            .get(&(key.clone(), false))
            .and_then(|group| group.place.as_deref())
            .is_some_and(|place| *place != Place::of(card))
    }

    /// A card changed or was refreshed. None: it stays held and only its count moved. Some: these
    /// held cards go out, then the card itself.
    pub(super) fn card(&mut self, node: Option<&str>, card: &ThreadCard) -> Option<Vec<ChildKey>> {
        let key = key_of(node, &card.id);
        let settled = card.settled_override == Some(SettledOverride::Settled);
        let named = names(node, card, self.local_node.as_deref());
        if let Some(held) = self.held.get(&key)
            && may_hold(card)
            && held.names == named
            && *held.place == Place::of(card)
            && !self.moved(&key, card)
            && (settled == held.settled
                || settled
                    && self
                        .members(&(key.clone(), false), |held| !held.settled)
                        .is_empty())
            && !(card.unread
                && self.under_snooze(held.group.clone(), |k| {
                    self.held.get(k).map(|h| h.group.clone())
                }))
        {
            if held.unread != card.unread {
                self.touch_group_of(&key);
            }
            if let Some(held) = self.held.get_mut(&key) {
                held.unread = card.unread;
                held.settled = settled;
            }
            return None;
        }
        self.take(&key);
        let mut out = self.take_named(named);
        let group = (key.clone(), false);
        if card.archived_at.is_some() || self.moved(&key, card) {
            let gone = self.members(&group, |_| true);
            out.extend(self.take_all(gone));
        } else if settled {
            let gone = self.members(&group, |held| !held.settled);
            out.extend(self.take_all(gone));
        }
        if card.snoozed_until.is_some() {
            self.snoozed.insert(key.clone());
            let gone = self.unread_under(&key);
            out.extend(self.take_all(gone));
        } else {
            self.snoozed.remove(&key);
        }
        Some(out)
    }

    /// A card was removed: what it held has no place left and goes out.
    pub(super) fn removed(&mut self, node: Option<&str>, id: &ThreadId) -> Vec<ChildKey> {
        let key = key_of(node, id);
        if let Some(held) = self.take(&key)
            && let Some(group) = self.groups.get_mut(&held.group)
        {
            group.total = group.total.saturating_sub(1);
        }
        self.snoozed.remove(&key);
        self.released.remove(&key);
        let mut gone: Vec<LauncherKey> = self
            .held
            .iter()
            .filter(|(_, held)| held.group.0 == key)
            .map(|(key, _)| key.clone())
            .collect();
        gone.sort_unstable();
        self.take_all(gone)
    }

    /// Cards that go out on another path (a lookup or a search hit): the held cards they name.
    pub(super) fn sent(&mut self, node: Option<&str>, card: &ThreadCard) -> Vec<ChildKey> {
        let key = key_of(node, &card.id);
        self.take(&key);
        self.released.insert(key);
        let named = names(node, card, self.local_node.as_deref());
        self.take_named(named)
    }

    /// Answers one `children` read from the held set.
    pub(super) fn read(
        &mut self,
        owner: LauncherKey,
        subagents: bool,
        unread_only: bool,
        before: Option<&str>,
    ) -> Result<FoldRead, &'static str> {
        let group = (owner, subagents);
        let rows: Vec<LauncherKey> = if unread_only {
            self.unread_under(&group.0)
        } else {
            let after = before
                .map(|token| self.decode(token, &group))
                .transpose()?
                .flatten();
            let limit = if subagents {
                DESCENDANT_PAGE_STEP
            } else {
                LAUNCH_PAGE_STEP
            };
            let Some(state) = self.groups.get_mut(&group) else {
                return Ok(FoldRead {
                    rows: Vec::new(),
                    named: Vec::new(),
                    page: self.page(&group),
                });
            };
            let below = |key: &&CrossLaunchKey| after.as_ref().is_none_or(|after| *key > after);
            let mut keys: Vec<CrossLaunchKey> = state
                .held
                .union(&state.read)
                .filter(below)
                .take(limit)
                .cloned()
                .collect();
            // A machine that synced later can hold cards above this client's cursor.
            if keys.is_empty() {
                keys = state.held.iter().take(limit).cloned().collect();
            }
            if let Some(last) = keys.last() {
                state.before = Some(last.clone());
            }
            state.read.extend(keys.iter().cloned());
            keys.into_iter()
                .map(|(_, _, node, id)| (node, id.0))
                .collect()
        };
        let wanted: HashSet<LauncherKey> = rows.iter().cloned().collect();
        let mut named = Vec::new();
        for key in &rows {
            if let Some(held) = self.take(key) {
                named.extend(self.take_named(held.names));
            }
        }
        named.retain(|(node, id)| !wanted.contains(&(node.clone(), id.0.clone())));
        self.released.extend(wanted);
        let page = self.page(&group);
        self.changed.remove(&group);
        self.pages.insert(group, page.clone());
        Ok(FoldRead {
            rows: rows.into_iter().map(child_key).collect(),
            named,
            page,
        })
    }

    fn encode(&self, group: &GroupKey, before: &Option<CrossLaunchKey>) -> String {
        encode_cursor(&("fold", self.order, &group.0.0, &group.0.1, group.1, before))
    }

    fn decode(
        &self,
        token: &str,
        group: &GroupKey,
    ) -> Result<Option<CrossLaunchKey>, &'static str> {
        let invalid = "invalid launch cursor";
        let raw = URL_SAFE_NO_PAD.decode(token).map_err(|_| invalid)?;
        let (kind, order, node, owner, subagents, before): (
            String,
            Order,
            Option<String>,
            String,
            bool,
            Option<CrossLaunchKey>,
        ) = serde_json::from_slice(&raw).map_err(|_| invalid)?;
        if kind != "fold" || order != self.order || ((node, owner), subagents) != *group {
            return Err(invalid);
        }
        Ok(before)
    }

    fn page(&self, group: &GroupKey) -> ProjectCardPage {
        let none = Group::default();
        let state = self.groups.get(group).unwrap_or(&none);
        let remaining = state.held.len() as u32;
        let ((node_id, owner), subagents) = group.clone();
        ProjectCardPage {
            node_id,
            project_id: None,
            parent_thread_id: Some(owner),
            group_key: None,
            before: (remaining > 0).then(|| self.encode(group, &state.before)),
            total_count: state.total,
            remaining,
            omitted_count: if subagents { 0 } else { self.omitted },
            archived: false,
            subagents,
            unread_count: if subagents {
                0
            } else {
                self.unread_under(&group.0).len() as u32
            },
        }
    }

    /// Every page a client can use, or those of one machine's threads. They replace what it had.
    pub(super) fn all_pages(&mut self, node: Option<&str>) -> Vec<ProjectCardPage> {
        let in_scope = |group: &GroupKey| node.is_none() || group.0.0.as_deref() == node;
        self.pages.retain(|group, _| !in_scope(group));
        self.changed.retain(|group| !in_scope(group));
        let mut groups: Vec<GroupKey> = self
            .groups
            .iter()
            .filter(|(group, state)| {
                in_scope(group)
                    && !state.held.is_empty()
                    && !self.held.contains_key(&group.0)
                    && !self.withholds(&group.0)
            })
            .map(|(group, _)| group.clone())
            .collect();
        groups.sort_unstable();
        groups
            .into_iter()
            .map(|group| {
                let page = self.page(&group);
                self.pages.insert(group, page.clone());
                page
            })
            .collect()
    }

    pub(super) fn has_updates(&self) -> bool {
        !self.changed.is_empty() || self.archived.has_arrivals()
    }

    /// The pages that changed since they were last sent.
    pub(super) fn updates(&mut self) -> Vec<ProjectCardPage> {
        for owner in self.archived.arrivals() {
            let own = [(owner.clone(), false), (owner, true)];
            let own = own.into_iter().filter(|g| self.groups.contains_key(g));
            self.changed.extend(own);
        }
        let mut changed: Vec<GroupKey> = self.changed.drain().collect();
        changed.sort_unstable();
        let mut out = Vec::new();
        for group in changed {
            // Its owner's arrival marks the group again.
            if self.held.contains_key(&group.0) || self.withholds(&group.0) {
                continue;
            }
            let page = self.page(&group);
            let sent = self.pages.get(&group);
            if sent == Some(&page) || sent.is_none() && page.remaining == 0 {
                continue;
            }
            self.pages.insert(group, page.clone());
            out.push(page);
        }
        out
    }

    /// After frames were dropped: every page counts as unsent, and these cards go out again.
    pub(super) fn resend(&mut self) -> Vec<ChildKey> {
        for (group, page) in &mut self.pages {
            page.total_count = u32::MAX;
            self.changed.insert(group.clone());
        }
        self.released.iter().cloned().map(child_key).collect()
    }
}

#[cfg(test)]
#[path = "project_pages_fold_tests.rs"]
mod tests;
