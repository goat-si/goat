//! What a person's live view needs of [ChromeExtensionEngine]: the tabs a thread holds, active-tab
//! follow state for local-owner sidebar mirroring, and paced pictures / screencasts of them.

use super::*;
use crate::direct_cdp::lifecycle::ActiveTabSnapshot;
use crate::direct_cdp::ops_live::attached::is_internal_or_private_url;
use crate::direct_cdp::ops_live::cast::{self, CastFeed};
use crate::direct_cdp::script_effect::{is_local_owner_view, local_owner_view, watching};
use crate::direct_cdp::tab::TabLifecycleState;
use crate::screen::live_frames::{FOLLOW_ACTIVE_TAB_ID, LiveStateSignal};
use std::collections::HashSet;
use std::sync::{
    Weak,
    atomic::{AtomicU64, Ordering},
};
use tokio::sync::{Mutex as AsyncMutex, Notify};

/// The owner's consent is read from the whole thread log, so an answer counts this long. The end of a turn ends it at once.
const CONSENT_KEPT: Duration = Duration::from_secs(2);
/// How long a tab rests after a masked picture for remote viewers (~10 CDP calls).
const PICTURE_EVERY: Duration = Duration::from_millis(500);
/// Lighter polling floor for authenticated local-owner self-views (single CDP capture fallback).
const LOCAL_OWNER_PICTURE_EVERY: Duration = Duration::from_millis(100);

type TabKey = (String, String);

/// Resolution result for an authenticated local-owner sidebar preview subscription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LocalOwnerTabResolution {
    Tab(ScreenTabRef),
    Private,
    None,
}

#[derive(Default)]
struct PreviewViewerCounts {
    follow_active: usize,
    pinned_by_tab: HashMap<String, usize>,
}

#[derive(Clone)]
struct HubHooks {
    signal: Arc<LiveStateSignal>,
    wake: Arc<Notify>,
}

#[derive(Default)]
pub(super) struct LiveTabs {
    browsers: StdMutex<HashMap<String, Weak<Browser>>>,
    /// Until when each (thread key, tab id) may be shown without asking again (remote/agent-gated views).
    consents: StdMutex<HashMap<TabKey, Instant>>,
    /// Turns that ended, of any thread. Changed only under the lock of `consents`.
    turns_ended: AtomicU64,
    next_picture: StdMutex<HashMap<String, Instant>>,
    /// Latest redacted active tab reported per connected profile via `active_tab.changed` or `preview.follow_active`.
    active_tabs: StdMutex<HashMap<String, ActiveTabSnapshot>>,
    /// Immediate private-URL / sensitive-flag fence keyed by `(profile_key, external_tab_id)`,
    /// kept separate from `browser.state.tabs` so `events_transport` still sees URL transitions.
    private_tabs: StdMutex<HashSet<(String, i64)>>,
    /// Immediate DevTools-open fence keyed by `(profile_key, external_tab_id)`.
    devtools_tabs: StdMutex<HashSet<(String, i64)>>,
    viewers: StdMutex<PreviewViewerCounts>,
    /// Serializes `preview.follow_active` / `preview.start` / `preview.stop` RPCs so an older
    /// enable can never overtake a newer disable.
    preview_sync: AsyncMutex<()>,
    hooks: StdMutex<Option<HubHooks>>,
}

impl LiveTabs {
    pub(super) fn connected(&self, profile_key: &str, browser: &Arc<Browser>) {
        let mut browsers = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
        browsers.insert(profile_key.to_owned(), Arc::downgrade(browser));
    }

    pub(super) fn set_hub_hooks(&self, signal: Arc<LiveStateSignal>, wake: Arc<Notify>) {
        *self.hooks.lock().unwrap_or_else(|e| e.into_inner()) = Some(HubHooks { signal, wake });
    }

    pub(super) fn bump_and_wake(&self, bump_signal: bool) {
        let hooks = self.hooks.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(hooks) = hooks {
            if bump_signal {
                hooks.signal.bump();
            }
            hooks.wake.notify_one();
        }
    }

    pub(super) fn record_active_tab(
        &self,
        profile_key: &str,
        snapshot: ActiveTabSnapshot,
        browser: &Arc<Browser>,
        tab_profiles: &StdMutex<HashMap<String, String>>,
        policy: &ScreenBrowserPolicy,
    ) {
        let is_private = snapshot.incognito
            || snapshot.sensitive
            || snapshot.url.as_deref().is_some_and(|u| {
                is_internal_or_private_url(u) || url_is_blocked(u, &policy.blocked_browser_hosts)
            });
        self.set_tab_private(profile_key, snapshot.tab_id, is_private);
        {
            let mut active = self.active_tabs.lock().unwrap_or_else(|e| e.into_inner());
            active.insert(profile_key.to_owned(), snapshot.clone());
        }
        if !is_private {
            let pinned_ids = self.pinned_external_ids();
            let minted = format_tab_id(profile_key, snapshot.tab_id);
            let summary = ExternalTabSummary {
                external_tab_id: snapshot.tab_id,
                window_id: snapshot.window_id,
                url: snapshot.url.unwrap_or_default(),
                title: String::new(),
                active: true,
                pinned: false,
                incognito: false,
                discarded: false,
                window_minimized: None,
                group_id: None,
                agent_owned: false,
            };
            let (maybe_ref, dropped) =
                browser.ensure_passive_mirror_tab(minted, &summary, &pinned_ids);
            if let Ok(mut guard) = tab_profiles.lock() {
                for id in dropped {
                    guard.remove(&id);
                }
                if let Some(tab_ref) = maybe_ref {
                    guard.insert(tab_ref.tab_id.as_str().to_owned(), profile_key.to_owned());
                }
            }
        }
        self.bump_and_wake(true);
    }

    pub(super) fn pinned_external_ids(&self) -> Vec<i64> {
        let counts = self.viewers.lock().unwrap_or_else(|e| e.into_inner());
        counts
            .pinned_by_tab
            .keys()
            .filter_map(|id| parse_external_tab_id(id))
            .collect()
    }

    pub(super) fn prune_unused_passive_tabs(
        &self,
        tab_profiles: &StdMutex<HashMap<String, String>>,
    ) {
        let mut keep = self.pinned_external_ids();
        if self.has_follow_active_viewers() {
            let active = self.active_tabs.lock().unwrap_or_else(|e| e.into_inner());
            keep.extend(active.values().map(|s| s.tab_id));
        }
        let browsers: Vec<Arc<Browser>> = {
            let held = self.browsers.lock().unwrap_or_else(|e| e.into_inner());
            held.values().filter_map(Weak::upgrade).collect()
        };
        let mut dropped = Vec::new();
        for browser in browsers {
            dropped.extend(browser.prune_passive_mirror_tabs(&keep));
        }
        if !dropped.is_empty()
            && let Ok(mut guard) = tab_profiles.lock()
        {
            for id in dropped {
                guard.remove(&id);
            }
        }
    }

    pub(super) fn set_tab_private(&self, profile_key: &str, tab_id: i64, private: bool) -> bool {
        let mut set = self.private_tabs.lock().unwrap_or_else(|e| e.into_inner());
        if private {
            set.insert((profile_key.to_owned(), tab_id))
        } else {
            set.remove(&(profile_key.to_owned(), tab_id))
        }
    }

    pub(super) fn set_tab_devtools(&self, profile_key: &str, tab_id: i64, open: bool) -> bool {
        let mut set = self.devtools_tabs.lock().unwrap_or_else(|e| e.into_inner());
        if open {
            set.insert((profile_key.to_owned(), tab_id))
        } else {
            set.remove(&(profile_key.to_owned(), tab_id))
        }
    }

    pub(super) fn is_tab_marked_private(
        &self,
        profile_key: &str,
        external_tab_id: Option<i64>,
    ) -> bool {
        let Some(ext_id) = external_tab_id else {
            return false;
        };
        let key = (profile_key.to_owned(), ext_id);
        self.private_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(&key)
            || self
                .devtools_tabs
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&key)
    }

    pub(super) fn handle_profile_disconnected(&self, profile_key: &str) {
        self.active_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(profile_key);
        self.private_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(pk, _)| pk != profile_key);
        self.devtools_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(pk, _)| pk != profile_key);
        self.bump_and_wake(true);
    }

    pub(super) fn handle_tab_removed(&self, profile_key: &str, tab_id: i64) {
        let key = (profile_key.to_owned(), tab_id);
        self.private_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        self.devtools_tabs
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&key);
        let removed_active = {
            let mut active = self.active_tabs.lock().unwrap_or_else(|e| e.into_inner());
            if active.get(profile_key).is_some_and(|a| a.tab_id == tab_id) {
                active.remove(profile_key);
                true
            } else {
                false
            }
        };
        if removed_active {
            self.bump_and_wake(false);
        }
    }

    pub(super) fn turn_ended(&self, thread_key: &str) {
        let mut consents = self.consents.lock().unwrap_or_else(|e| e.into_inner());
        self.turns_ended.fetch_add(1, Ordering::Relaxed);
        consents.retain(|(thread, _), _| thread != thread_key);
    }

    /// Whether the tab may be shown, by `ask` unless that was answered a moment ago. An answer from before a turn ended
    /// may be out of date, so it is asked for again.
    fn consented(&self, key: TabKey, ask: impl Fn() -> bool) -> bool {
        loop {
            let now = Instant::now();
            let consents = || self.consents.lock().unwrap_or_else(|e| e.into_inner());
            let ended = {
                let consents = consents();
                if consents.get(&key).is_some_and(|until| *until > now) {
                    return true;
                }
                self.turns_ended.load(Ordering::Relaxed)
            };
            if !ask() {
                return false;
            }
            let mut consents = consents();
            if self.turns_ended.load(Ordering::Relaxed) == ended {
                consents.retain(|_, until| *until > now);
                consents.insert(key, now + CONSENT_KEPT);
                return true;
            }
        }
    }

    /// When the next picture of the tab may be taken. That time is then taken, unless it is too late for `deadline`.
    fn reserve(&self, tab_id: &str, deadline: Instant, step: Duration) -> Option<Instant> {
        let now = Instant::now();
        let mut next = self.next_picture.lock().unwrap_or_else(|e| e.into_inner());
        next.retain(|_, at| *at > now);
        let at = next.get(tab_id).copied().unwrap_or(now);
        if at >= deadline {
            return None;
        }
        next.insert(tab_id.to_owned(), at + step);
        Some(at)
    }

    fn rest(&self, tab_id: &str, step: Duration) {
        let from_now = Instant::now() + step;
        let mut next = self.next_picture.lock().unwrap_or_else(|e| e.into_inner());
        let at = next.entry(tab_id.to_owned()).or_insert(from_now);
        *at = from_now.max(*at);
    }

    pub(super) fn has_follow_active_viewers(&self) -> bool {
        self.viewers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .follow_active
            > 0
    }
}

pub(super) fn observe_delivery_for_live(
    profile_key: &str,
    delivery: &BridgeDelivery,
    live: &LiveTabs,
    browser: &Arc<Browser>,
    tab_profiles: &StdMutex<HashMap<String, String>>,
    policy: &StdMutex<ScreenBrowserPolicy>,
) {
    let inspect = |event: &ChromeBridgeEvent| match event {
        ChromeBridgeEvent::ActiveTabChanged {
            profile_key: pk,
            tab_id,
            window_id,
            url,
            status,
            sensitive,
            incognito,
        } if pk == profile_key => {
            let current_policy = policy.lock().unwrap_or_else(|e| e.into_inner()).clone();
            live.record_active_tab(
                profile_key,
                ActiveTabSnapshot {
                    tab_id: *tab_id,
                    window_id: *window_id,
                    url: url.clone(),
                    status: status.clone(),
                    sensitive: *sensitive,
                    incognito: *incognito,
                },
                browser,
                tab_profiles,
                &current_policy,
            );
        }
        ChromeBridgeEvent::TabUpdated {
            profile_key: pk,
            tab_id,
            url,
            sensitive,
            ..
        } if pk == profile_key => {
            let blocked_or_private = *sensitive
                || url.as_deref().is_some_and(|u| {
                    let p = policy.lock().unwrap_or_else(|e| e.into_inner());
                    is_internal_or_private_url(u) || url_is_blocked(u, &p.blocked_browser_hosts)
                });
            if blocked_or_private {
                live.set_tab_private(profile_key, *tab_id, true);
                live.bump_and_wake(true);
            } else if url.is_some() && live.set_tab_private(profile_key, *tab_id, false) {
                live.bump_and_wake(true);
            }
        }
        ChromeBridgeEvent::CdpDetach {
            profile_key: pk,
            tab_id,
            reason: ChromeDetachReason::ReplacedWithDevtools,
            ..
        } if pk == profile_key => {
            live.set_tab_devtools(profile_key, *tab_id, true);
            live.bump_and_wake(true);
        }
        ChromeBridgeEvent::CdpEvent {
            profile_key: pk,
            tab_id,
            ..
        } if pk == profile_key && live.set_tab_devtools(profile_key, *tab_id, false) => {
            live.bump_and_wake(true);
        }
        ChromeBridgeEvent::TabRemoved {
            profile_key: pk,
            tab_id,
        } if pk == profile_key => {
            live.handle_tab_removed(profile_key, *tab_id);
        }
        ChromeBridgeEvent::ProfileDisconnected {
            profile_key: pk, ..
        } if pk == profile_key => {
            live.handle_profile_disconnected(profile_key);
        }
        _ => {}
    };
    match delivery {
        BridgeDelivery::Event(event) => inspect(event),
        BridgeDelivery::Gap { replay, .. } => {
            for event in replay {
                inspect(event);
            }
        }
    }
}

impl ChromeExtensionEngine {
    pub(crate) fn set_live_frames_hooks(&self, signal: Arc<LiveStateSignal>, wake: Arc<Notify>) {
        self.live.set_hub_hooks(signal, wake);
    }

    /// Registers a local-owner sidebar preview subscriber and starts the matching passive mirror
    /// lease on connected extension profile(s). Serializes RPCs behind `preview_sync` and rechecks
    /// live viewer counts inside the lock so subscribe/unsubscribe can never race out of order.
    pub(crate) fn on_local_preview_subscribe(self: &Arc<Self>, tab_id: Option<&str>) {
        let is_follow = tab_id == Some(FOLLOW_ACTIVE_TAB_ID);
        let pinned_tab =
            tab_id.filter(|id| *id != FOLLOW_ACTIVE_TAB_ID && id.starts_with("chrome:"));
        if !is_follow && pinned_tab.is_none() {
            return;
        }
        {
            let mut counts = self.live.viewers.lock().unwrap_or_else(|e| e.into_inner());
            if is_follow {
                counts.follow_active += 1;
            } else if let Some(id) = pinned_tab {
                *counts.pinned_by_tab.entry(id.to_owned()).or_insert(0) += 1;
            }
        }
        self.spawn_preview_sync(is_follow, pinned_tab.map(str::to_owned));
    }

    /// Unregisters a local-owner sidebar preview subscriber and immediately detaches the passive
    /// mirror lease when the last viewer closes.
    pub(crate) fn on_local_preview_unsubscribe(self: &Arc<Self>, tab_id: Option<&str>) {
        let is_follow = tab_id == Some(FOLLOW_ACTIVE_TAB_ID);
        let pinned_tab =
            tab_id.filter(|id| *id != FOLLOW_ACTIVE_TAB_ID && id.starts_with("chrome:"));
        if !is_follow && pinned_tab.is_none() {
            return;
        }
        {
            let mut counts = self.live.viewers.lock().unwrap_or_else(|e| e.into_inner());
            if is_follow {
                counts.follow_active = counts.follow_active.saturating_sub(1);
            } else if let Some(id) = pinned_tab
                && let Some(count) = counts.pinned_by_tab.get_mut(id)
            {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    counts.pinned_by_tab.remove(id);
                }
            }
        }
        self.live.prune_unused_passive_tabs(&self.tab_profiles);
        self.spawn_preview_sync(is_follow, pinned_tab.map(str::to_owned));
    }

    fn spawn_preview_sync(self: &Arc<Self>, sync_follow: bool, sync_tab: Option<String>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let engine = Arc::clone(self);
        rt.spawn(async move {
            let _serial = engine.live.preview_sync.lock().await;
            let Some(broker) = &engine.broker else {
                return;
            };
            let deadline = Instant::now() + Duration::from_secs(3);
            if sync_follow {
                let want_follow = engine.live.has_follow_active_viewers();
                if want_follow {
                    for profile in broker.connected_profiles() {
                        let runtime = engine.runtime_for_profile(broker, &profile).await;
                        if let Ok(Some(active)) = runtime
                            .lifecycle
                            .preview_follow_active(true, deadline)
                            .await
                        {
                            // Recheck after await before recording active tab.
                            if engine.live.has_follow_active_viewers() {
                                let policy = engine
                                    .policy
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone();
                                engine.live.record_active_tab(
                                    &profile.profile_key,
                                    active,
                                    &runtime.browser,
                                    &engine.tab_profiles,
                                    &policy,
                                );
                            }
                        }
                    }
                } else {
                    engine
                        .live
                        .active_tabs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .clear();
                    let runtimes: Vec<Arc<ProfileRuntime>> = {
                        let guard = engine.runtimes.lock().await;
                        guard.values().cloned().collect()
                    };
                    for runtime in runtimes {
                        if !runtime.transport.is_closed() {
                            let _ = runtime
                                .lifecycle
                                .preview_follow_active(false, deadline)
                                .await;
                        }
                    }
                    engine.live.prune_unused_passive_tabs(&engine.tab_profiles);
                }
            } else if let Some(tab_id) = sync_tab
                && let Some(ext_id) = parse_external_tab_id(&tab_id)
            {
                let want_pinned = engine
                    .live
                    .viewers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pinned_by_tab
                    .get(&tab_id)
                    .copied()
                    .unwrap_or(0)
                    > 0;
                if want_pinned {
                    let profile_key = engine.tab_profile(&tab_id);
                    let profiles = broker.connected_profiles();
                    let target = profile_key
                        .as_deref()
                        .and_then(|pk| profiles.iter().find(|p| p.profile_key == pk))
                        .or_else(|| (profiles.len() == 1).then(|| profiles.first()).flatten());
                    if let Some(profile) = target {
                        let runtime = engine.runtime_for_profile(broker, profile).await;
                        let _ = runtime.lifecycle.preview_start(ext_id, deadline).await;
                        engine.live.bump_and_wake(false);
                    }
                } else if let Some(runtime) = engine.runtime_for_tab(&tab_id).await
                    && !runtime.transport.is_closed()
                {
                    let _ = runtime.lifecycle.preview_stop(Some(ext_id), deadline).await;
                    engine.live.prune_unused_passive_tabs(&engine.tab_profiles);
                }
            }
        });
    }

    /// The open tabs `thread_key` holds now. One that another thread took over is no longer among them.
    pub(crate) fn live_tabs(&self, thread_key: &str) -> Vec<ScreenTabRef> {
        let browsers: Vec<Arc<Browser>> = {
            let held = self.live.browsers.lock().unwrap_or_else(|e| e.into_inner());
            held.values().filter_map(Weak::upgrade).collect()
        };
        let mut tabs = Vec::new();
        for browser in browsers.iter().filter(|browser| !browser.is_closed()) {
            let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            let own = state.tabs.values().filter(|t| t.thread_key == thread_key);
            tabs.extend(own.filter_map(|t| {
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(thread_key),
                    tab_id: ScreenRelayTabId::new(&t.tab_id)?,
                    generation: t.generation,
                })
            }));
        }
        tabs
    }

    /// Resolves a pinned external tab or Follow-Active tab for an authenticated local-owner sidebar
    /// subscription across idle periods (decoupled from `active_run`), strictly preserving
    /// payment/OAuth/incognito/internal URL and `devtools_open` `Private` wipes.
    pub(crate) fn resolve_local_owner_tab(
        &self,
        thread_key: &str,
        wanted_tab_id: Option<&str>,
    ) -> LocalOwnerTabResolution {
        let policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let browsers: Vec<(String, Arc<Browser>)> = {
            let held = self.live.browsers.lock().unwrap_or_else(|e| e.into_inner());
            held.iter()
                .filter_map(|(pk, weak)| weak.upgrade().map(|b| (pk.clone(), b)))
                .filter(|(_, b)| !b.is_closed())
                .collect()
        };
        let is_tab_private =
            |pk: &str, ext_id: Option<i64>, url: &str, state: &TabLifecycleState| -> bool {
                self.live.is_tab_marked_private(pk, ext_id)
                    || matches!(state, TabLifecycleState::DevtoolsOpen)
                    || is_internal_or_private_url(url)
                    || url_is_blocked(url, &policy.blocked_browser_hosts)
            };

        if let Some(wanted) = wanted_tab_id
            && wanted != FOLLOW_ACTIVE_TAB_ID
        {
            for (pk, browser) in &browsers {
                let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(entry) = state.tabs.get(wanted) {
                    if is_tab_private(
                        pk,
                        entry.external_tab_id,
                        &entry.url,
                        &entry.lifecycle_state,
                    ) {
                        return LocalOwnerTabResolution::Private;
                    }
                    if let Some(relay_id) = ScreenRelayTabId::new(&entry.tab_id) {
                        return LocalOwnerTabResolution::Tab(ScreenTabRef {
                            thread_id: ThreadId::new(&entry.thread_key),
                            tab_id: relay_id,
                            generation: entry.generation,
                        });
                    }
                }
            }
            return LocalOwnerTabResolution::None;
        }

        // Follow-Active (`chrome:follow-active` ONLY): resolve the extension's live active tab report.
        // Unscoped subscriptions (`None`) never hijack the user's unrelated active Chrome tab.
        if wanted_tab_id == Some(FOLLOW_ACTIVE_TAB_ID) {
            let active_snapshot = {
                let active = self
                    .live
                    .active_tabs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                browsers
                    .iter()
                    .find_map(|(pk, _)| active.get(pk).map(|snap| (pk.clone(), snap.clone())))
            };
            if let Some((profile_key, snap)) = active_snapshot {
                let snap_private = snap.incognito
                    || snap.sensitive
                    || snap.url.as_deref().is_some_and(|u| {
                        is_internal_or_private_url(u)
                            || url_is_blocked(u, &policy.blocked_browser_hosts)
                    });
                if snap_private {
                    return LocalOwnerTabResolution::Private;
                }
                if let Some((pk, browser)) = browsers.iter().find(|(pk, _)| *pk == profile_key) {
                    let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(entry) = state
                        .tabs
                        .values()
                        .find(|t| t.external_tab_id == Some(snap.tab_id))
                    {
                        if is_tab_private(
                            pk,
                            entry.external_tab_id,
                            &entry.url,
                            &entry.lifecycle_state,
                        ) {
                            return LocalOwnerTabResolution::Private;
                        }
                        if let Some(relay_id) = ScreenRelayTabId::new(&entry.tab_id) {
                            return LocalOwnerTabResolution::Tab(ScreenTabRef {
                                thread_id: ThreadId::new(&entry.thread_key),
                                tab_id: relay_id,
                                generation: entry.generation,
                            });
                        }
                    }
                }
            }
            return LocalOwnerTabResolution::None;
        }

        // Unscoped (`None`): resolve only a tab already owned by this thread.
        for (pk, browser) in &browsers {
            let state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(entry) = state.tabs.values().find(|t| t.thread_key == thread_key) {
                if is_tab_private(
                    pk,
                    entry.external_tab_id,
                    &entry.url,
                    &entry.lifecycle_state,
                ) {
                    return LocalOwnerTabResolution::Private;
                }
                if let Some(relay_id) = ScreenRelayTabId::new(&entry.tab_id) {
                    return LocalOwnerTabResolution::Tab(ScreenTabRef {
                        thread_id: ThreadId::new(&entry.thread_key),
                        tab_id: relay_id,
                        generation: entry.generation,
                    });
                }
            }
        }
        LocalOwnerTabResolution::None
    }

    /// Whether the owner lets the tab's thread use it, by `ask` unless that was answered a moment ago.
    pub(crate) fn has_live_consent(&self, tab: &ScreenTabRef, ask: impl Fn() -> bool) -> bool {
        let key = (
            tab.thread_id.as_str().to_owned(),
            tab.tab_id.as_str().to_owned(),
        );
        self.live.consented(key, ask)
    }

    /// Opens a `Page.startScreencast` feed on an external tab for an authenticated local owner.
    pub(crate) async fn live_cast(
        &self,
        tab: &ScreenTabRef,
        width: u32,
        local_owner: bool,
    ) -> Option<CastFeed> {
        if !local_owner {
            return None;
        }
        let runtime = self.runtime_for_tab(tab.tab_id.as_str()).await?;
        if runtime.transport.is_closed() {
            return None;
        }
        // If a pinned preview originally failed on a sensitive page and has now navigated away,
        // re-establish the passive mirror lease before starting the screencast.
        if let Some(ext_id) = parse_external_tab_id(tab.tab_id.as_str()) {
            let _serial = self.live.preview_sync.lock().await;
            let want_pinned = self
                .live
                .viewers
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pinned_by_tab
                .get(tab.tab_id.as_str())
                .copied()
                .unwrap_or(0)
                > 0;
            if want_pinned {
                let deadline = Instant::now() + Duration::from_secs(2);
                if runtime
                    .lifecycle
                    .preview_start(ext_id, deadline)
                    .await
                    .is_err()
                {
                    return None;
                }
                let still_pinned = self
                    .live
                    .viewers
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .pinned_by_tab
                    .get(tab.tab_id.as_str())
                    .copied()
                    .unwrap_or(0)
                    > 0;
                if !still_pinned {
                    let _ = runtime.lifecycle.preview_stop(Some(ext_id), deadline).await;
                    return None;
                }
            }
        }
        cast::open_with_options(&runtime.browser, tab, width, true)
    }

    /// One picture of a tab for its owner's live view.
    pub(crate) async fn live_frame(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab: &ScreenTabRef,
        request: ScreenTabRequest,
        deadline: Instant,
        local_owner: bool,
    ) -> TabSend {
        let step = if local_owner {
            LOCAL_OWNER_PICTURE_EVERY
        } else {
            PICTURE_EVERY
        };
        let Some(at) = self.live.reserve(tab.tab_id.as_str(), deadline, step) else {
            return TabSend::NotSent;
        };
        tokio::time::sleep_until(at).await;
        let send = watching(self.send(thread_key, request, deadline));
        let sent = if local_owner || is_local_owner_view() {
            local_owner_view(send).await
        } else {
            send.await
        };
        self.live.rest(tab.tab_id.as_str(), step);
        sent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_that_would_come_too_late_takes_no_time_from_the_next_one() {
        let live = LiveTabs::default();
        let now = Instant::now();
        let taken = live
            .reserve("7", now + PICTURE_EVERY, PICTURE_EVERY)
            .expect("free");
        for _ in 0..20 {
            assert_eq!(live.reserve("7", now + PICTURE_EVERY, PICTURE_EVERY), None);
        }
        let later = live.reserve("7", now + 10 * PICTURE_EVERY, PICTURE_EVERY);
        assert_eq!(later, Some(taken + PICTURE_EVERY));
    }

    #[test]
    fn a_consent_read_while_a_turn_ended_is_asked_for_again() {
        let live = LiveTabs::default();
        let key = || ("thread".to_owned(), "chrome:work:7".to_owned());
        let consent = std::cell::Cell::new(true);
        let ends_meanwhile = || {
            let answer = consent.replace(false);
            live.turn_ended("thread");
            answer
        };
        assert!(
            !live.consented(key(), ends_meanwhile),
            "the first answer is from before the turn ended"
        );
        assert!(!live.consented(key(), || false), "it was kept anyway");

        // Another thread's turn costs one more question and hides nothing.
        let asked = std::cell::Cell::new(0);
        let other_ends = || {
            asked.set(asked.get() + 1);
            if asked.get() == 1 {
                live.turn_ended("other");
            }
            true
        };
        assert!(live.consented(key(), other_ends));
        assert_eq!(asked.get(), 2);
        live.turn_ended("other");
        assert!(live.consented(key(), || false));
    }
}
