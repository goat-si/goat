//! The `foldDescendants` side of a project feed: full and per-machine projections, its page
//! frames and the `children` reads answered from the held set.

use super::*;

/// One `children` read of a `foldDescendants` subscription.
pub(super) struct ChildrenRead<'a> {
    pub(super) owner: LauncherKey,
    pub(super) subagents: bool,
    pub(super) unread_only: bool,
    pub(super) before: Option<&'a str>,
}

/// The connection's `foldDescendants` subscription and its id.
pub(super) fn folded(subs: &HashMap<String, Sub>) -> Option<(&str, &Hidden)> {
    subs.iter()
        .filter_map(|(id, sub)| Some((id.as_str(), sub.hidden.as_ref()?)))
        .find(|(_, hidden)| hidden.folds())
}

fn saturating_omitted(machines: impl Iterator<Item = u64>) -> u32 {
    u32::try_from(machines.fold(0u64, u64::saturating_add)).unwrap_or(u32::MAX)
}

/// The cards named by `keys` in that order, as a snapshot serves them, and the local ones whose
/// read state is not known yet.
fn cards_of(host: &dyn WsHost, keys: &[ChildKey]) -> (Vec<ThreadCard>, Vec<ThreadId>) {
    let mut found: HashMap<ChildKey, ThreadCard> = HashMap::new();
    let mut deferred = Vec::new();
    let local: HashSet<&ThreadId> = keys
        .iter()
        .filter(|(node, _)| node.is_none())
        .map(|(_, id)| id)
        .collect();
    if !local.is_empty() {
        for card in host.store().cards() {
            if local.contains(&card.id) {
                let (card, unknown) = host.serve_snapshot_card(card);
                if unknown {
                    deferred.push(card.id.clone());
                }
                found.insert((None, card.id.clone()), card);
            }
        }
    }
    let nodes: HashSet<&str> = keys
        .iter()
        .filter_map(|(node, _)| node.as_deref())
        .collect();
    if let Some(hub) = (!nodes.is_empty()).then(|| host.remote_cards()).flatten() {
        let wanted: HashSet<&ChildKey> = keys.iter().collect();
        for node in nodes {
            let Some(answer) = hub.answer_one(node) else {
                continue;
            };
            for card in answer.changes.iter().filter_map(changed) {
                let key = (Some(node.to_owned()), card.id.clone());
                if wanted.contains(&key) {
                    found.insert(key, card.clone());
                }
            }
        }
    }
    let cards = keys.iter().filter_map(|key| found.remove(key)).collect();
    (cards, deferred)
}

/// The local cards as a snapshot serves them: read state from memory, no log is opened.
pub(super) fn snapshot_cards(host: &dyn WsHost) -> Vec<ThreadCard> {
    let cards = host.store().cards().into_iter();
    cards.map(|c| host.serve_snapshot_card(c).0).collect()
}

fn send_cards(tx: &Tx, sub_id: &str, cards: Vec<ThreadCard>) {
    for card in cards {
        send(
            tx,
            HostFrame::CardChanged {
                sub_id: sub_id.to_owned(),
                card: Box::new(card),
            },
        );
    }
}

/// Answers a read from the held set. Cards that the rows name and the client lacks go out on the
/// live subscription first, and the counts of other groups follow the answer.
pub(super) fn children(
    host: &dyn WsHost,
    tx: &Tx,
    sub_id: &str,
    live: (&str, &Hidden),
    read: ChildrenRead<'_>,
) -> Result<(), &'static str> {
    let (live_id, hidden) = live;
    let mut deferred = Vec::new();
    // Every unread thread of a group can come in one answer: it counts as one burst.
    let room = tx.has_burst_room();
    {
        let Some(mut fold) = hidden.fold() else {
            return Err("descendant pages need a foldDescendants subscription");
        };
        let answer = fold.read(read.owner, read.subagents, read.unread_only, read.before)?;
        let named = hidden.archived.bring(answer.named);
        for (id, keys) in [(live_id, named), (sub_id, answer.rows)] {
            let (cards, unknown) = cards_of(host, &keys);
            deferred.extend(unknown);
            send_cards(tx, id, cards);
        }
        ack(tx, sub_id, vec![answer.page], None);
    }
    hidden.send_page_updates(tx, live_id);
    if room {
        tx.burst_done();
    }
    if !deferred.is_empty() {
        host.refresh_snapshot_cards(deferred);
    }
    Ok(())
}

/// Cards of any other one-shot read (lookup, search, list, next) leave the held set with the held
/// cards they name. Those go out on the live subscription, so the read's own size does not change.
/// `queue` queues the read's own frames, under the same lock as its cards leave the set.
pub(super) fn sent(
    host: &dyn WsHost,
    tx: &Tx,
    subs: &HashMap<String, Sub>,
    cards: &[ThreadCard],
    queue: impl FnOnce(),
) {
    let Some((id, hidden)) = folded(subs) else {
        return queue();
    };
    if let Some(mut fold) = hidden.fold() {
        let mut named = Vec::new();
        for card in cards {
            let node = card.machine.as_ref().map(|m| m.node_id.as_str());
            named.extend(fold.sent(node, card));
        }
        let named = hidden.archived.bring(named);
        send_cards(tx, id, cards_of(host, &named).0);
        queue();
    }
    hidden.send_page_updates(tx, id);
}

impl ProjectFeed {
    /// Sends the hidden local roots another machine's cards name, and the roots that now fill their
    /// project's first window. Returns whether the local project pages changed.
    pub(super) fn reveal_local_launchers(
        &mut self,
        local_cards: &[ThreadCard],
        family: &HashSet<LauncherKey>,
        revealed: &mut Vec<ChildKey>,
    ) -> bool {
        let named = revealed.len();
        for card in local_cards {
            if family.contains(&(None, card.id.0.clone()))
                && self.hidden.take_hidden(None, &card.id)
            {
                revealed.push((None, card.id.clone()));
            }
        }
        if revealed.len() == named {
            return false;
        }
        let refs: Vec<&ThreadCard> = local_cards.iter().collect();
        let (hidden, pages) = project_root_pages(&refs, self.order, None, family, self.fold_jobs);
        for card in &refs {
            if ordinary(card)
                && card.project_id.is_some()
                && !family.contains(&(None, card.id.0.clone()))
                && !hidden.contains(&card.id)
                && self.hidden.take_hidden(None, &card.id)
            {
                revealed.push((None, card.id.clone()));
            }
        }
        self.local_project_pages = pages;
        true
    }

    pub(super) fn bootstrap_fold(
        &mut self,
        local_cards: &mut Vec<ThreadCard>,
        remote_machines: &mut [goat2_mesh::remote::MachineAnswer],
    ) {
        let omitted = saturating_omitted(remote_machines.iter().map(|m| m.omitted));
        let mut all: Vec<(Option<&str>, &ThreadCard)> =
            local_cards.iter().map(|card| (None, card)).collect();
        for m in remote_machines.iter() {
            let cards = m.changes.iter().filter_map(changed);
            all.extend(cards.map(|card| (Some(m.cursor.node_id.as_str()), card)));
        }
        let family = fleet_family_ids(&all, self.local_node_id.as_deref());
        let refs: Vec<&ThreadCard> = local_cards.iter().collect();
        let (local_hidden, local_pages) =
            project_root_pages(&refs, self.order, None, &family, self.fold_jobs);
        let mut remote_hidden: HashMap<String, HashSet<ThreadId>> = HashMap::new();
        self.remote_project_pages.clear();
        for m in remote_machines.iter() {
            let node = m.cursor.node_id.clone();
            let refs: Vec<&ThreadCard> = m.changes.iter().filter_map(changed).collect();
            let (hidden, pages) =
                project_root_pages(&refs, self.order, Some(&node), &family, self.fold_jobs);
            self.remote_project_pages.insert(node.clone(), pages);
            remote_hidden.insert(node, hidden);
        }
        if let Some(mut fold) = self.hidden.fold() {
            fold.project(&all, None, omitted);
            local_cards
                .retain(|card| !local_hidden.contains(&card.id) && !fold.is_held(None, &card.id));
            for m in remote_machines.iter_mut() {
                let node = m.cursor.node_id.as_str();
                let roots = remote_hidden.get(node);
                m.changes.retain(|change| {
                    changed(change).is_none_or(|card| {
                        !roots.is_some_and(|ids| ids.contains(&card.id))
                            && !fold.is_held(Some(node), &card.id)
                    })
                });
            }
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
        self.local_project_pages = local_pages;
        self.scoped.clear();
        self.pending = None;
        self.full_flush = true;
    }

    /// The other linked machines' cards as this feed last saw them connected, without `node`.
    fn other_machines(
        &self,
        node: &str,
        hub: &RemoteCards,
    ) -> Vec<goat2_mesh::remote::MachineAnswer> {
        self.remote_project_pages
            .keys()
            .filter(|other| other.as_str() != node)
            .filter_map(|other| hub.answer_one(other))
            .collect()
    }

    /// Projects one machine's fresh cards over what this subscription still holds back.
    pub(super) fn remote_fold(
        &mut self,
        node: &str,
        changes: &mut Vec<CardChange>,
        node_omitted: u64,
        host: &dyn WsHost,
        hub: &RemoteCards,
    ) -> Vec<ChildKey> {
        let local_cards = snapshot_cards(host);
        let others = self.other_machines(node, hub);
        let omitted = saturating_omitted(others.iter().map(|m| m.omitted).chain([node_omitted]));
        let mut all: Vec<(Option<&str>, &ThreadCard)> =
            local_cards.iter().map(|card| (None, card)).collect();
        for m in &others {
            let cards = m.changes.iter().filter_map(changed);
            all.extend(cards.map(|card| (Some(m.cursor.node_id.as_str()), card)));
        }
        let refs: Vec<&ThreadCard> = changes.iter().filter_map(changed).collect();
        all.extend(refs.iter().map(|card| (Some(node), *card)));
        let family = fleet_family_ids(&all, self.local_node_id.as_deref());
        let (roots, pages) =
            project_root_pages(&refs, self.order, Some(node), &family, self.fold_jobs);
        let mut revealed = Vec::new();
        if let Some(mut fold) = self.hidden.fold() {
            revealed = fold.project(&all, Some(Some(node)), omitted);
            changes.retain(|change| {
                changed(change).is_none_or(|card| {
                    !roots.contains(&card.id) && !fold.is_held(Some(node), &card.id)
                })
            });
        }
        self.remote_project_pages
            .insert(node.to_owned(), pages.clone());
        if self.reveal_local_launchers(&local_cards, &family, &mut revealed) {
            self.full_flush = true;
            if let Some(mut fold) = self.hidden.fold() {
                fold.note(&revealed);
            }
        }
        self.scoped.insert(node.to_owned(), pages);
        let archived = &self.hidden.archived;
        archived.hold_back(Some(node), changes, changed);
        archived.bring(revealed)
    }

    pub(super) fn forget_fold(
        &mut self,
        node: &str,
        host: &dyn WsHost,
        hub: &RemoteCards,
    ) -> Vec<ChildKey> {
        let local_cards = snapshot_cards(host);
        let others = self.other_machines(node, hub);
        let omitted = saturating_omitted(others.iter().map(|m| m.omitted));
        let mut all: Vec<(Option<&str>, &ThreadCard)> =
            local_cards.iter().map(|card| (None, card)).collect();
        for m in &others {
            let cards = m.changes.iter().filter_map(changed);
            all.extend(cards.map(|card| (Some(m.cursor.node_id.as_str()), card)));
        }
        let revealed = (self.hidden.fold()).map(|mut f| f.project(&all, Some(None), omitted));
        self.hidden.archived.bring(revealed.unwrap_or_default())
    }

    /// Drops a machine's changes that only move a count. Returns the held cards the others name.
    pub(in crate::ws) fn keep_folded(
        &self,
        node: &str,
        changes: &mut Vec<CardChange>,
    ) -> Vec<ChildKey> {
        let mut named = Vec::new();
        if self.hidden.folds() {
            changes.retain(|change| match change {
                CardChange::Changed(card) => match self.hidden.remote_changed(node, card) {
                    Some(keys) => {
                        named.extend(keys);
                        true
                    }
                    None => false,
                },
                CardChange::Removed { thread_id, .. } => {
                    named.extend(self.hidden.removed(Some(node), thread_id));
                    true
                }
            });
        }
        named
    }

    /// After an overflow: the cards to send again, unless a full answer is on its way.
    pub(in crate::ws) fn resend(&self) -> Vec<ChildKey> {
        if self.has_pending_flush() {
            return Vec::new();
        }
        self.hidden.resend()
    }

    /// The pages before a `cards_caught_up`: all of them, or those of the machines answered again.
    pub(super) fn flush_fold(&mut self, tx: &Tx, sub_id: &str) {
        let scoped = std::mem::take(&mut self.scoped);
        let full = std::mem::take(&mut self.full_flush);
        if let Some(mut fold) = self.hidden.fold() {
            if full {
                let mut pages = self.local_project_pages.clone();
                pages.extend(self.remote_project_pages.values().flatten().cloned());
                pages.extend(fold.all_pages(None));
                self.ack_all(tx, sub_id, pages);
            } else {
                for (node, mut pages) in scoped {
                    pages.extend(fold.all_pages(Some(&node)));
                    self.ack_machine(tx, sub_id, pages, node);
                }
            }
        }
        self.hidden.send_page_updates(tx, sub_id);
    }
}
