//! Which tabs the host lists as open: what a returning desktop still has, the headless browser's tabs, and
//! whether a list names every open tab.
//!
//! The records in `State::owners` are that list. A desktop that detaches keeps its records (their owner unknown),
//! because it usually comes back. What happens then depends on who comes back:
//! - Another desktop process (a new epoch) has none of the old one's tabs: they are closed at once.
//! - The same process, listing [TAB_LIST_CAPABILITY], sends a state event for each tab it still has and then
//!   [TABS_LISTED_CAPABILITY]: the records it did not name are closed. An older desktop, without the capability,
//!   keeps them until it reports them closed.
//!
//! Headless tabs are records of the same list. No desktop has them, so none of the above touches them.
use super::*;

/// The desktop lists its open agent tabs right after it attaches (one state event per tab) and then says so with
/// [TABS_LISTED_CAPABILITY].
pub const TAB_LIST_CAPABILITY: &str = "tab_list";

/// The end of that list: sent in an attach on the same connection (an in-place capability update, #7090), so it is
/// read after every event before it.
pub const TABS_LISTED_CAPABILITY: &str = "tabs_listed";

/// How long after this host's start a desktop from before the start may still come back with tabs the host does not
/// know. Until then a host without a desktop does not call its list complete. Well above the desktop's longest wait
/// between two connection attempts (30 s, ScreenRelay.ts).
const DESKTOP_RETURN_GRACE: std::time::Duration = std::time::Duration::from_secs(60);

/// What an attaching desktop can do, from the capabilities its attach listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DesktopCaps {
    /// [PERMISSION_GUIDE_CAPABILITY].
    pub guide: bool,
    /// [BLOCKED_HOSTS_CAPABILITY].
    pub blocked_hosts: bool,
    /// Not [TABS_UNAVAILABLE_CAPABILITY] (#7090).
    pub tabs_available: bool,
    /// [TAB_LIST_CAPABILITY].
    pub tab_list: bool,
    /// [TABS_LISTED_CAPABILITY].
    pub tabs_listed: bool,
    /// [CAPTURE_REDACTION_CAPABILITY]. Read when the desktop attaches: one process never changes it.
    pub capture_redaction: bool,
    /// [FIELD_WRITES_CAPABILITY], read when the desktop attaches.
    pub field_writes: bool,
    /// [HOLDS_CAPABILITY], read when the desktop attaches.
    pub holds: bool,
}

/// A thread's open tabs, and the changes after them.
pub struct TabList {
    pub owners: Vec<TabOwner>,
    /// The list names every open tab of the desktop and the headless browser: one it leaves out is closed.
    pub complete: bool,
    pub changes: tokio::sync::broadcast::Receiver<TabOwner>,
}

/// What the tab list needs to remember next to the records themselves.
#[derive(Default)]
pub(super) struct ListState {
    /// The desktop process that attached last.
    last_epoch: Option<ScreenRelayEpoch>,
    /// The tabs the attached desktop named so far; None when it is not listing.
    naming: Option<HashSet<TabKey>>,
    /// That desktop finished its list, so the records hold every tab it has.
    listed: bool,
    /// Records of the headless browser's tabs.
    pub(super) headless: HashSet<TabKey>,
}

impl State {
    /// A desktop tab's state event: part of the desktop's list while it is listing.
    pub(super) fn name_tab(&mut self, tab: &ScreenTabRef) {
        if let Some(naming) = self.list.naming.as_mut() {
            naming.insert(tab_key(tab));
        }
    }

    fn list_complete(&self, no_desktop_expected: bool) -> bool {
        let desktop_known = match self.list.last_epoch {
            Some(_) => self.list.listed,
            None => no_desktop_expected,
        };
        desktop_known && !self.owners_poisoned
    }

    /// The refs of the desktop records `gone` selects.
    fn desktop_records(&self, gone: impl Fn(&TabKey) -> bool) -> Vec<ScreenTabRef> {
        self.owners
            .iter()
            .filter(|(key, _)| !self.list.headless.contains(*key) && gone(key))
            .map(|(_, record)| record.tab_ref.clone())
            .collect()
    }
}

impl TabRelay {
    /// A desktop attaches (called under the lock, before it replaces the attachment). A new process has none of the
    /// tabs of the one before it.
    pub(super) fn begin_list(&self, state: &mut State, epoch: &ScreenRelayEpoch, tab_list: bool) {
        if state
            .list
            .last_epoch
            .as_ref()
            .is_some_and(|last| last != epoch)
        {
            for tab in state.desktop_records(|_| true) {
                self.publish_closed(state, tab);
            }
            // The new process answers for any id it never had, so nothing of the old one is refused or torn down here.
            state.tabs.clear();
            state.tab_order.clear();
        }
        state.list.last_epoch = Some(epoch.clone());
        state.list.naming = tab_list.then(HashSet::new);
        state.list.listed = false;
    }

    /// Applies the capabilities the same desktop process re-announced on its connection
    /// ([Self::update_attachment_caps]); [TABS_LISTED_CAPABILITY] ends its list, once per attachment.
    pub fn update_desktop(&self, seq: u64, epoch: &ScreenRelayEpoch, caps: DesktopCaps) -> bool {
        if !self.update_attachment_caps(
            seq,
            epoch,
            caps.guide,
            caps.blocked_hosts,
            caps.tabs_available,
        ) {
            return false;
        }
        if caps.tabs_listed {
            self.finish_list(seq);
        }
        true
    }

    fn finish_list(&self, seq: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.current.as_ref().is_none_or(|a| a.seq != seq) {
            return;
        }
        let Some(named) = state.list.naming.take() else {
            return;
        };
        for tab in state.desktop_records(|key| !named.contains(key)) {
            state.learn(&tab, true);
            self.publish_closed(&mut state, tab);
        }
        state.list.listed = true;
        drop(state);
        self.list_changed.send_modify(|n| *n = n.wrapping_add(1));
    }

    fn publish_closed(&self, state: &mut State, tab: ScreenTabRef) {
        self.publish_owner(state, tab, BrowserTabOwner::Indeterminate, true, None, None);
    }

    /// Atomically subscribes and gets the thread's current list.
    pub fn watch_list(&self, thread: &ThreadId) -> TabList {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        TabList {
            owners: self.thread_records(&state, thread, |_| true),
            complete: state
                .list_complete(!self.serves() || self.started_at.elapsed() >= DESKTOP_RETURN_GRACE),
            changes: self.owners_tx.subscribe(),
        }
    }

    /// Wakes when a desktop finished its list: an open subscription replays its thread's list then, because tabs that
    /// closed before this host knew them have no closed record of their own.
    pub fn list_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.list_changed.subscribe()
    }

    /// The open desktop tabs of `thread` (never a headless one).
    pub fn desktop_tabs(&self, thread: &ThreadId) -> Vec<TabOwner> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.thread_records(&state, thread, |key| !state.list.headless.contains(key))
    }

    /// The open headless tabs of `thread`.
    pub fn headless_tabs(&self, thread: &ThreadId) -> Vec<TabOwner> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.thread_records(&state, thread, |key| state.list.headless.contains(key))
    }

    /// Every open headless tab, with its thread key.
    pub fn all_headless_tabs(&self) -> Vec<ScreenTabRef> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let open = state.list.headless.iter();
        open.filter_map(|key| Some(state.owners.get(key)?.tab_ref.clone()))
            .collect()
    }

    /// Whether `tab` is listed open, and if so whether it is a headless one.
    pub fn listed_as_headless(&self, tab: &ScreenTabRef) -> Option<bool> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = tab_key(tab);
        state
            .owners
            .contains_key(&key)
            .then(|| state.list.headless.contains(&key))
    }

    /// The headless browser opened `tab`. A browser that was started again may reuse the id of a closed tab.
    pub fn headless_opened(&self, tab: &ScreenTabRef) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.record_headless(&mut state, tab);
    }

    /// The headless browser listed `tab` (a popup it opened by itself). One that closed since is not opened again.
    pub fn headless_seen(&self, tab: &ScreenTabRef) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.refusal(tab).is_none() {
            self.record_headless(&mut state, tab);
        }
    }

    fn record_headless(&self, state: &mut State, tab: &ScreenTabRef) {
        let key = tab_key(tab);
        if state.tabs.remove(&key).is_some() {
            state.tab_order.retain(|known| *known != key);
        }
        state.list.headless.insert(key);
        self.publish_owner(
            state,
            tab.clone(),
            BrowserTabOwner::Agent,
            false,
            Some(&ScreenTabController::Agent),
            None,
        );
    }

    /// `tab` is closed. Told to every client when it was listed, or always with `announce` (a person closed a tab that
    /// was gone, so some client still shows it). A newer page of the same tab stays.
    pub fn tab_closed(&self, tab: &ScreenTabRef, announce: bool) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let key = tab_key(tab);
        let newer = |generation: u64| generation > tab.generation;
        if state
            .owners
            .get(&key)
            .map_or(!announce, |record| newer(record.tab_ref.generation))
            || state
                .tabs
                .get(&key)
                .is_some_and(|(generation, _)| newer(*generation))
        {
            return;
        }
        state.learn(tab, true);
        self.publish_closed(&mut state, tab.clone());
    }

    /// Tells every client again that the tab of `thread` that `names` picks is closed, when this host remembers it.
    pub fn announce_closed(&self, thread: &ThreadId, names: impl Fn(&str) -> bool) {
        let Some(thread_key) = self.thread_key(thread) else {
            return;
        };
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let closed: Vec<ScreenTabRef> = state
            .tabs
            .iter()
            .filter(|((owner, id), (_, closed))| {
                *closed && owner.as_str() == thread_key.as_str() && names(id)
            })
            .filter_map(|((owner, id), (generation, _))| {
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(owner),
                    tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(id)?,
                    generation: *generation,
                })
            })
            .collect();
        for tab in closed {
            self.publish_closed(&mut state, tab);
        }
    }

    pub(super) fn thread_records(
        &self,
        state: &State,
        thread: &ThreadId,
        keep: impl Fn(&TabKey) -> bool,
    ) -> Vec<TabOwner> {
        let Some(thread_key) = self.thread_key(thread) else {
            return Vec::new();
        };
        state
            .owners
            .iter()
            .filter(|(key, entry)| {
                !entry.closed && key.0.as_str() == thread_key.as_str() && keep(key)
            })
            .map(|(_, entry)| entry.clone())
            .collect()
    }
}
