//! Per-subscription hidden-card tracking for project and launched-child paging.

use super::*;

/// Terminal reads on the same connection make previously hidden local rows live
/// for same-sequence refreshes too. Each feed owns its own set, released on unsubscribe.
#[derive(Clone, Default)]
pub(in crate::ws) struct Hidden {
    pub(super) local: Arc<Mutex<Coverage>>,
    pub(super) remotes: Arc<Mutex<HashMap<String, Hidden>>>,
    pub(super) cross_machine_launch: bool,
    pub(super) cross_launched: Arc<Mutex<HashMap<LauncherKey, Vec<ChildKey>>>>,
    /// Archived cards left to pages (archived_pages/1), of every machine.
    pub(in crate::ws) archived: archived::ArchivedFold,
    /// `foldDescendants`: the held descendants. The sets above then hold only project roots.
    fold: Option<Arc<Mutex<fold::Fold>>>,
    /// A zero-idle subscription names what it was sent: the threads it was not sent are too many to name.
    shown: Option<Arc<Mutex<HashSet<ChildKey>>>>,
}

#[derive(Default)]
pub(super) struct Coverage {
    pub(super) ids: HashSet<ThreadId>,
    // The historical scanner may discover every old answer after boot.
    // Bound unread-only promotions too, without ever hiding a new live turn.
    pub(super) unread: HashMap<String, usize>,
    /// Hidden launched threads by launcher, released when the launcher stops holding them (unfolds_launched).
    pub(super) launched: HashMap<String, Vec<ThreadId>>,
}

impl Hidden {
    pub(super) fn new(cross_machine_launch: bool, fold: Option<fold::Fold>) -> Self {
        Self {
            cross_machine_launch,
            fold: fold.map(|fold| Arc::new(Mutex::new(fold))),
            ..Self::default()
        }
    }

    /// Of a zero-idle subscription. Every read on its connection adds its cards here too.
    pub(in crate::ws) fn shown_only() -> Self {
        Self {
            shown: Some(Arc::default()),
            ..Self::default()
        }
    }

    fn shown(&self) -> Option<std::sync::MutexGuard<'_, HashSet<ChildKey>>> {
        self.shown.as_ref().map(|shown| {
            shown
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
    }

    pub(in crate::ws) fn show(&self, node: Option<&str>, id: &ThreadId) {
        if let Some(mut shown) = self.shown() {
            shown.insert((node.map(str::to_owned), id.clone()));
        }
    }

    pub(in crate::ws) fn is_shown(&self, node: Option<&str>, id: &ThreadId) -> bool {
        self.shown()
            .is_some_and(|shown| shown.contains(&(node.map(str::to_owned), id.clone())))
    }

    /// Whether the client had been sent the thread.
    pub(in crate::ws) fn forget_shown(&self, node: Option<&str>, id: &ThreadId) -> bool {
        self.shown()
            .is_some_and(|mut shown| shown.remove(&(node.map(str::to_owned), id.clone())))
    }

    pub(in crate::ws) fn forget_machine(&self, node: &str) {
        if let Some(mut shown) = self.shown() {
            shown.retain(|(on, _)| on.as_deref() != Some(node));
        }
    }

    pub(in crate::ws) fn forget_all_shown(&self) {
        if let Some(mut shown) = self.shown() {
            shown.clear();
        }
    }

    pub(in crate::ws) fn shown_on(&self, node: &str) -> Vec<ThreadId> {
        self.shown()
            .map(|shown| {
                shown
                    .iter()
                    .filter(|(on, _)| on.as_deref() == Some(node))
                    .map(|(_, id)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    pub(in crate::ws) fn cross_machine_launch(&self) -> bool {
        self.cross_machine_launch
    }

    pub(in crate::ws) fn folds(&self) -> bool {
        self.fold.is_some()
    }

    /// Frames built from the held set go out under this lock, so an older count never follows a
    /// newer one. A read may use the store or the remote hub under it: neither ever takes it.
    pub(super) fn fold(&self) -> Option<std::sync::MutexGuard<'_, fold::Fold>> {
        self.fold.as_ref().map(|fold| {
            fold.lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
        })
    }

    /// Queues a reset of one machine, or of all, in step with the reads answered beside it: a card
    /// queued after the reset stays with the client.
    pub(in crate::ws) fn reset(&self, node: Option<&str>, queue: impl FnOnce()) {
        let mut fold = self.fold();
        if let Some(fold) = fold.as_mut() {
            fold.reset(node);
        }
        queue();
    }

    /// A changed card of this machine. None: it stays held. Some: these held cards go out first.
    pub(in crate::ws) fn local_changed(&self, card: &ThreadCard) -> Option<Vec<ChildKey>> {
        if self.archived.keeps_back(None, card) {
            return None;
        }
        self.folded(None, card, || self.reveal(&card.id))
    }

    /// A same-sequence refresh of a card of this machine, as [Hidden::local_changed] answers it.
    pub(in crate::ws) fn local_refreshed(&self, card: &ThreadCard) -> Option<Vec<ChildKey>> {
        if !self.refresh(card) {
            return None;
        }
        self.folded(None, card, || ())
    }

    /// A changed card of another machine, as [Hidden::local_changed] answers it.
    pub(in crate::ws) fn remote_changed(
        &self,
        node: &str,
        card: &ThreadCard,
    ) -> Option<Vec<ChildKey>> {
        if self.archived.keeps_back(Some(node), card) {
            return None;
        }
        if self.folds() {
            return self.folded(Some(node), card, || ());
        }
        self.remote_refresh(node, card).then(Vec::new)
    }

    /// A removed card: the held cards that lose their place with it.
    pub(in crate::ws) fn removed(&self, node: Option<&str>, id: &ThreadId) -> Vec<ChildKey> {
        match node {
            None => self.reveal(id),
            Some(node) => self.remote_reveal(node, id),
        }
        let released = self.fold().map(|mut fold| fold.removed(node, id));
        self.archived.bring(released.unwrap_or_default())
    }

    /// What the held set says about a changed card, with the archived cards that the ones it releases name.
    /// `reveal` runs in step with the reads answered beside it.
    fn folded(
        &self,
        node: Option<&str>,
        card: &ThreadCard,
        reveal: impl FnOnce(),
    ) -> Option<Vec<ChildKey>> {
        let mut fold = self.fold();
        reveal();
        let released = match fold.as_mut() {
            Some(fold) => fold.card(node, card)?,
            None => Vec::new(),
        };
        Some(self.archived.bring(released))
    }

    pub(in crate::ws) fn has_page_updates(&self) -> bool {
        self.fold().is_some_and(|fold| fold.has_updates())
    }

    /// Sends the pages whose held cards changed.
    pub(in crate::ws) fn send_page_updates(&self, tx: &Tx, sub_id: &str) {
        let Some(mut fold) = self.fold() else {
            return;
        };
        let pages = fold.updates();
        if !pages.is_empty() {
            send(
                tx,
                HostFrame::CardPage {
                    sub_id: sub_id.to_owned(),
                    pages,
                    update: true,
                    node_id: None,
                },
            );
        }
    }

    /// Frames of this subscription were dropped: the cards that had left the held set go out again
    /// (their `cardSeq` did not move, so no cursor covers them), and every page with them.
    pub(in crate::ws) fn resend(&self) -> Vec<ChildKey> {
        self.fold()
            .map(|mut fold| fold.resend())
            .unwrap_or_default()
    }

    pub(super) fn coverage(&self) -> std::sync::MutexGuard<'_, Coverage> {
        self.local
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(in crate::ws) fn reveal(&self, id: &ThreadId) {
        self.show(None, id);
        self.coverage().ids.remove(id);
    }

    pub(super) fn remote_map(&self) -> std::sync::MutexGuard<'_, HashMap<String, Hidden>> {
        self.remotes
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn forget(&self, node: &str) {
        self.remote_map().remove(node);
        self.archived.forget(node);
    }

    pub(super) fn cross_launched_map(
        &self,
    ) -> std::sync::MutexGuard<'_, HashMap<LauncherKey, Vec<ChildKey>>> {
        self.cross_launched
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn set_cross_launched(&self, map: HashMap<LauncherKey, Vec<ChildKey>>) {
        *self.cross_launched_map() = map;
    }

    pub(super) fn is_hidden(&self, node: Option<&str>, id: &ThreadId) -> bool {
        match node {
            None => self.coverage().ids.contains(id),
            Some(node) => self
                .remote_map()
                .get(node)
                .is_some_and(|hidden| hidden.coverage().ids.contains(id)),
        }
    }

    pub(super) fn take_hidden(&self, node: Option<&str>, id: &ThreadId) -> bool {
        match node {
            None => self.coverage().ids.remove(id),
            Some(node) => self
                .remote_map()
                .get(node)
                .is_some_and(|hidden| hidden.coverage().ids.remove(id)),
        }
    }

    pub(in crate::ws) fn remote_refresh(&self, node: &str, card: &ThreadCard) -> bool {
        self.remote_map()
            .get(node)
            .is_none_or(|hidden| hidden.refresh(card))
    }

    /// The hidden launched threads of `launcher` leave the hidden set; the caller sends them.
    pub(in crate::ws) fn release(&self, launcher: &str) -> Vec<ThreadId> {
        let mut coverage = self.coverage();
        let Some(ids) = coverage.launched.remove(launcher) else {
            return Vec::new();
        };
        ids.into_iter()
            .filter(|id| coverage.ids.remove(id))
            .collect()
    }

    pub(in crate::ws) fn remote_release(&self, node: &str, launcher: &str) -> Vec<ThreadId> {
        self.remote_map()
            .get(node)
            .map(|hidden| hidden.release(launcher))
            .unwrap_or_default()
    }

    /// Releases every hidden launched child of `(launcher_node, launcher)` across local and all
    /// remote machines (or same-machine only when `cross_machine_launch` is false).
    pub(in crate::ws) fn release_for_launcher(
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
    pub(in crate::ws) fn release_for_departed_node(&self, departed_node: &str) -> Vec<ChildKey> {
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

    pub(in crate::ws) fn remote_reveal(&self, node: &str, id: &ThreadId) {
        self.show(Some(node), id);
        if let Some(hidden) = self.remote_map().get(node) {
            hidden.reveal(id);
        }
    }

    pub(in crate::ws) fn refresh(&self, card: &ThreadCard) -> bool {
        if self.archived.keeps_back(None, card) {
            return false;
        }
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
