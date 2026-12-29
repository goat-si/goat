//! Child waiters, wait-mode tracking, promoted waits, and per-parent concurrent child reservations.

use super::super::*;

impl Host {
    fn lock_waiters(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, Vec<Waiter>>> {
        self.inner.child_waits.waiters.lock().expect("waiters")
    }

    fn lock_wait_mode(&self) -> std::sync::MutexGuard<'_, HashMap<RunId, HashSet<ThreadId>>> {
        self.inner.child_waits.wait_mode.lock().expect("wait_mode")
    }

    fn lock_promoted_waits(&self) -> std::sync::MutexGuard<'_, HashMap<RunId, HashSet<ThreadId>>> {
        self.inner
            .child_waits
            .promoted_waits
            .lock()
            .expect("promoted_waits")
    }

    fn any_waiter(&self, child: &ThreadId, pred: impl Fn(&Waiter) -> bool) -> bool {
        self.lock_waiters()
            .get(child)
            .is_some_and(|ws| ws.iter().any(pred))
    }

    /// Busy children of a parent (the per-bot child cap counts these).
    pub(crate) fn busy_children(&self, parent: &ThreadId) -> usize {
        self.inner
            .runtime
            .lock()
            .expect("runtime")
            .values()
            .filter(|rt| rt.parent.as_ref() == Some(parent) && rt.busy)
            .count()
    }

    /// Children the given parent run is blocked on (live waits) or started in wait mode.
    pub fn wait_mode_children(&self, parent_run: &RunId) -> Vec<ThreadId> {
        let mut children: HashSet<ThreadId> = self
            .lock_waiters()
            .iter()
            .filter(|(_, ws)| {
                ws.iter().any(|w| {
                    &w.parent_run == parent_run
                        && !w.tx.is_closed()
                        && !w.detached.load(std::sync::atomic::Ordering::Acquire)
                })
            })
            .map(|(child, _)| child.clone())
            .collect();
        if let Some(owned) = self.lock_wait_mode().get(parent_run) {
            children.extend(owned.iter().cloned());
        }
        children.into_iter().collect()
    }

    pub fn record_wait_mode(&self, parent_run: &RunId, child: &ThreadId) {
        self.lock_wait_mode()
            .entry(parent_run.clone())
            .or_default()
            .insert(child.clone());
    }

    /// A promoted wait: the child leaves the run's wait mode (its wait call returned), and when
    /// it is the caller's own child (started in wait mode by this run, or a direct child it was
    /// waiting on) it stays in the run's Stop set. Peers and remote threads are never stopped.
    pub fn detach_wait_mode_child(&self, caller: &ThreadId, parent_run: &RunId, child: &ThreadId) {
        let started_in_wait_mode = self
            .lock_wait_mode()
            .get(parent_run)
            .is_some_and(|children| children.contains(child));
        let own_child = started_in_wait_mode
            || self
                .inner
                .store
                .card(child)
                .and_then(|card| card.parent)
                .is_some_and(|parent| &parent.thread_id == caller);
        self.forget_wait_mode_children(parent_run, std::slice::from_ref(child));
        if own_child {
            self.lock_promoted_waits()
                .entry(parent_run.clone())
                .or_default()
                .insert(child.clone());
        }
    }

    /// The run's promoted wait children (see `promoted_waits`), taken out for Stop.
    pub(crate) fn take_promoted_waits(&self, parent_run: &RunId) -> Vec<ThreadId> {
        self.lock_promoted_waits()
            .remove(parent_run)
            .map(|children| children.into_iter().collect())
            .unwrap_or_default()
    }

    pub(crate) fn forget_wait_mode(&self, parent_run: &RunId) {
        self.lock_wait_mode().remove(parent_run);
        self.lock_promoted_waits().remove(parent_run);
    }

    pub(crate) fn forget_wait_mode_children(&self, parent_run: &RunId, children: &[ThreadId]) {
        if children.is_empty() {
            return;
        }
        let mut wait_mode = self.lock_wait_mode();
        if let Some(list) = wait_mode.get_mut(parent_run) {
            list.retain(|id| !children.contains(id));
            if list.is_empty() {
                wait_mode.remove(parent_run);
            }
        }
    }

    /// Whether a wait call is blocked on this child now (diagnostics and tests).
    pub fn waiting_on(&self, child: &ThreadId) -> bool {
        self.has_live_waiter(child)
    }

    /// A wait call is still blocked on this child.
    pub(crate) fn has_live_waiter(&self, child: &ThreadId) -> bool {
        self.any_waiter(child, |w| {
            !w.tx.is_closed()
                && (!w.detached.load(std::sync::atomic::Ordering::Acquire) || w.deliver_if_detached)
        })
    }

    pub(crate) fn has_live_child_waiter(&self, child: &ThreadId, caller: &ThreadId) -> bool {
        self.any_waiter(child, |w| {
            &w.caller_thread == caller
                && !w.tx.is_closed()
                && !w.detached.load(std::sync::atomic::Ordering::Acquire)
        })
    }

    /// Drop waiters whose call already returned (timeout).
    pub fn prune_waiters(&self, child: &ThreadId) {
        let mut waiters = self.lock_waiters();
        if let Some(ws) = waiters.get_mut(child) {
            ws.retain(|w| !w.tx.is_closed());
            if ws.is_empty() {
                waiters.remove(child);
            }
        }
    }

    /// Refusal message when a parent hits its configured concurrent-child budget.
    pub fn child_budget_message(&self) -> String {
        self.inner.opts.child_budget_message()
    }

    /// Reserve one child slot under the parent's cap, atomically with the busy count. The slot
    /// is released when the guard drops (after the child's first input made it busy).
    pub fn reserve_child(&self, parent: &ThreadId) -> Option<ChildReservation> {
        let mut reserved = self
            .inner
            .child_waits
            .child_reservations
            .lock()
            .expect("reservations");
        let pending = reserved.get(parent).copied().unwrap_or(0);
        // The parent may have been deleted after child admission read its card. Deletion holds
        // this table's sentinel until the card is gone, so this check closes both sides of that race.
        if self.inner.store.card(parent).is_none()
            || pending >= self.inner.opts.max_children
            || self.busy_children(parent) >= self.inner.opts.max_children - pending
        {
            return None;
        }
        *reserved.entry(parent.clone()).or_default() += 1;
        Some(ChildReservation {
            host: self.clone(),
            parent: parent.clone(),
        })
    }

    /// Release every waiter of a parent run without a result (Stop / interrupt).
    pub(crate) fn drop_waiters_of(&self, parent_run: &RunId) {
        for ws in self.lock_waiters().values_mut() {
            ws.retain(|w| {
                &w.parent_run != parent_run || w.detached.load(std::sync::atomic::Ordering::Acquire)
            });
        }
    }

    /// Detach any live waiters and wait-mode ownership referencing a promoted child thread.
    pub fn detach_child_waiters(&self, child: &ThreadId) {
        self.lock_waiters().remove(child);
        for children in self.lock_wait_mode().values_mut() {
            children.remove(child);
        }
        for children in self.lock_promoted_waits().values_mut() {
            children.remove(child);
        }
    }

    pub fn add_waiter_with_detached(
        &self,
        child: &ThreadId,
        caller_thread: &ThreadId,
        parent_run: RunId,
        detached: Arc<std::sync::atomic::AtomicBool>,
        deliver_if_detached: bool,
    ) -> oneshot::Receiver<ChildOutcome> {
        let (tx, rx) = oneshot::channel();
        self.lock_waiters()
            .entry(child.clone())
            .or_default()
            .push(Waiter {
                caller_thread: caller_thread.clone(),
                parent_run,
                tx,
                detached,
                deliver_if_detached,
            });
        rx
    }

    /// Deliver a child outcome to its waiters. True if a wait received it.
    pub fn deliver_to_waiters(&self, outcome: &ChildOutcome) -> bool {
        self.deliver_to_waiters_for(outcome, None)
    }

    pub(crate) fn deliver_to_parent_waiters(
        &self,
        outcome: &ChildOutcome,
        caller: &ThreadId,
    ) -> bool {
        self.deliver_to_waiters_for(outcome, Some(caller))
    }

    pub(in crate::core) fn deliver_to_waiters_for(
        &self,
        outcome: &ChildOutcome,
        caller: Option<&ThreadId>,
    ) -> bool {
        let waiters = self
            .lock_waiters()
            .remove(&outcome.child_thread_id)
            .unwrap_or_default();
        let mut delivered = false;
        for w in waiters {
            if !w.detached.load(std::sync::atomic::Ordering::Acquire) || w.deliver_if_detached {
                let matches = caller.is_none_or(|id| &w.caller_thread == id);
                let sent = w.tx.send(outcome.clone()).is_ok();
                delivered |= matches && sent;
            }
        }
        delivered
    }
}
