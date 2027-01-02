//! [ChromeExtensionEngine]: [ExternalTabEngine] backed by `ChromeBridgeBrokerHandle` (E2),
//! `NativeMessagingCdpTransport` + `ChromeExtensionLifecycle` (E1), and the Chrome MV3 extension
//! (`apps/chrome-extension`, E3).
//!
//! Strict engine pinning (PRD Part 6 §7.4):
//! - Once a tab is opened or claimed in Chrome, every subsequent op stays on that profile's
//!   `DirectCdpTabPort` backed by `NativeMessagingCdpTransport` — never silently moving to
//!   `builtin`.
//! - If the profile disconnects mid-session, read ops return `refused(disconnected)` and
//!   effecting ops return `unknown(lost_channel)`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::Utc;
use goat2_contracts::blocked_browser_hosts::url_is_blocked;
use goat2_contracts::screen_relay::{
    ScreenBrowserPolicy, ScreenRelayTabId, ScreenRelayThreadKey, ScreenRelayValue,
    ScreenTabOutcome, ScreenTabRef, ScreenTabRefusalReason, ScreenTabRequest,
    ScreenTabUnknownReason,
};
use goat2_contracts::{BrowserEngine, EngineDiagnosis, EngineDiagnosisState, ThreadId};
use goat2_host_secrets::state_seal::{SealedBrowserStateEnvelope, StateSealKey};
use serde_json::{Value, json};
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::chrome_bridge::broker::{
    ChromeBridgeBrokerHandle, ChromeBridgeError, ChromeBridgeEvent, ChromeDetachReason,
    ConnectedProfileInfo,
};
use crate::chrome_bridge::event_bus::BridgeDelivery;
use crate::direct_cdp::browser::Browser;
use crate::direct_cdp::egress::AgentPolicy;
use crate::direct_cdp::lifecycle::{
    ChromeExtensionLifecycle, ExternalTabSummary, LifecycleError, TabLifecycleAdapter,
};
use crate::direct_cdp::port::{DirectCdpConfig, DirectCdpTabPort};
use crate::direct_cdp::presence_lease::PRESENCE_LEASE_CONFLICT_CODE;
use crate::direct_cdp::script_effect::looking;
use crate::direct_cdp::state_handoff::StateHandoffConsentRegistry;
use crate::direct_cdp::transport::{
    CdpTarget, CdpTransport, NativeMessagingCdpTransport, TransportDetachReason, TransportEvent,
};
use crate::screen::engines::port::ExternalTabEngine;
use crate::screen::headless_browser::request_tab_owned;
use crate::screen::relay::TabSend;

#[path = "chrome_family.rs"]
pub(super) mod family;
pub(crate) use family::{external_tab_id_engine, parse_external_tab_id};
use family::{format_tab_id_for_profile, is_effecting_request};
#[path = "chrome_handoff.rs"]
mod handoff;
#[path = "chrome_live.rs"]
mod live;

const MAX_TABS_PER_THREAD: usize = 8;
const MAX_TABS_TOTAL: usize = 32;

struct ProfileRuntime {
    transport: Arc<NativeMessagingCdpTransport>,
    lifecycle: Arc<ChromeExtensionLifecycle>,
    browser: Arc<Browser>,
    port: DirectCdpTabPort,
    event_bridge: JoinHandle<()>,
}

impl Drop for ProfileRuntime {
    fn drop(&mut self) {
        self.event_bridge.abort();
    }
}

/// External browser engine driving the user's signed-in Chrome/Chromium via the MV3 extension.
pub struct ChromeExtensionEngine {
    device: String,
    broker: Option<ChromeBridgeBrokerHandle>,
    data_dir: Option<PathBuf>,
    policy: Arc<StdMutex<ScreenBrowserPolicy>>,
    runtimes: AsyncMutex<HashMap<String, Arc<ProfileRuntime>>>,
    /// Maps minted `tab_id` -> `profile_key` so subsequent ops route directly to the right profile.
    tab_profiles: StdMutex<HashMap<String, String>>,
    live: live::LiveTabs,
}

impl std::fmt::Debug for ChromeExtensionEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ChromeExtensionEngine")
            .field("device", &self.device)
            .field("has_broker", &self.broker.is_some())
            .finish_non_exhaustive()
    }
}

impl ChromeExtensionEngine {
    pub fn new(
        device: impl Into<String>,
        broker: Option<ChromeBridgeBrokerHandle>,
        data_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            device: device.into(),
            broker,
            data_dir,
            policy: Arc::new(StdMutex::new(ScreenBrowserPolicy {
                generation: 0,
                agent_access: true,
                blocked_browser_hosts: Vec::new(),
                capture_redaction: None,
            })),
            runtimes: AsyncMutex::new(HashMap::new()),
            tab_profiles: StdMutex::new(HashMap::new()),
            live: live::LiveTabs::default(),
        }
    }

    async fn runtime_for_profile(
        &self,
        broker: &ChromeBridgeBrokerHandle,
        profile: &ConnectedProfileInfo,
    ) -> Arc<ProfileRuntime> {
        let mut guard = self.runtimes.lock().await;
        if let Some(existing) = guard.get(&profile.profile_key)
            && !existing.transport.is_closed()
        {
            return existing.clone();
        }
        let profile_key = profile.profile_key.clone();
        let transport = Arc::new(NativeMessagingCdpTransport::new(
            broker.clone(),
            profile_key.clone(),
        ));
        let lifecycle = Arc::new(ChromeExtensionLifecycle::new(
            broker.clone(),
            profile_key.clone(),
        ));
        let (events_tx, events_rx) = mpsc::unbounded_channel();
        let mut deliveries = broker.subscribe_reconciled(&profile_key);
        let bridge_profile = profile_key.clone();
        let event_bridge = tokio::spawn(async move {
            while let Some(delivery) = deliveries.next().await {
                if !forward_delivery(&bridge_profile, delivery, &events_tx) {
                    break;
                }
            }
        });
        let policy_arc = self.policy.clone();
        let policy_fn = Arc::new(move || {
            let p = policy_arc.lock().unwrap_or_else(|e| e.into_inner());
            AgentPolicy {
                agent_access: p.agent_access,
                blocked_hosts: p.blocked_browser_hosts.clone(),
                capture_redaction: p.capture_redaction,
            }
        });
        let browser = Browser::from_external_transport_shared(
            transport.clone(),
            lifecycle.clone(),
            events_rx,
            policy_fn,
            false,
            "chrome".to_owned(),
            (MAX_TABS_PER_THREAD, MAX_TABS_TOTAL),
            broker.origin_grants().clone(),
            Some(profile_key.clone()),
            Some(broker.state_seal_key_arc()),
            broker.state_consents().clone(),
        );
        let current_policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let port = DirectCdpTabPort::from_browser(
            browser.clone(),
            DirectCdpConfig::for_host(None, None),
            current_policy,
        )
        .await;
        let runtime = Arc::new(ProfileRuntime {
            transport,
            lifecycle,
            browser,
            port,
            event_bridge,
        });
        self.live.connected(&profile_key, &runtime.browser);
        guard.insert(profile_key, runtime.clone());
        drop(guard);
        let blocked_hosts = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .blocked_browser_hosts
            .clone();
        if !blocked_hosts.is_empty() {
            let _ = runtime
                .lifecycle
                .sync_blocked_hosts(&blocked_hosts, Instant::now() + Duration::from_secs(2))
                .await;
        }
        runtime
    }

    async fn resolve_and_get_runtime(
        &self,
        profile: Option<&str>,
    ) -> Result<(ConnectedProfileInfo, Arc<ProfileRuntime>), TabSend> {
        let Some(broker) = &self.broker else {
            return Err(refused_reason(
                ScreenTabRefusalReason::ExtensionNotConnected,
            ));
        };
        let info = broker.resolve_profile(profile).map_err(|err| match err {
            ChromeBridgeError::ExtensionNotConnected => {
                refused_reason(ScreenTabRefusalReason::ExtensionNotConnected)
            }
            ChromeBridgeError::ProfileSelectionRequired { .. }
            | ChromeBridgeError::ProfileNotFound(_) => {
                refused_reason(ScreenTabRefusalReason::ProfileSelectionRequired)
            }
            ChromeBridgeError::Disconnected => refused_reason(ScreenTabRefusalReason::Disconnected),
            ChromeBridgeError::Timeout => refused_reason(ScreenTabRefusalReason::Expired),
            other => refused_reason(map_wire_code(other.wire_code())),
        })?;
        let runtime = self.runtime_for_profile(broker, &info).await;
        Ok((info, runtime))
    }

    async fn handle_open(
        &self,
        thread_key: &ScreenRelayThreadKey,
        url: &str,
        profile: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        let current_policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !current_policy.agent_access
            || url_is_blocked(url, &current_policy.blocked_browser_hosts)
        {
            return refused_reason(ScreenTabRefusalReason::BlockedHost);
        }
        let (info, runtime) = match self.resolve_and_get_runtime(profile).await {
            Ok(pair) => pair,
            Err(send) => return send,
        };
        if !runtime.browser.has_room_for_tab(thread_key.as_str()) {
            return refused_reason(ScreenTabRefusalReason::TabLimit);
        }
        // From here on a page may be open, so no answer may read as "nothing happened".
        let maybe_opened = || {
            TabSend::Answered(ScreenTabOutcome::Unknown {
                reason: ScreenTabUnknownReason::LostChannel,
            })
        };
        let summary = match runtime
            .lifecycle
            .open_tab(thread_key.as_str(), url, deadline)
            .await
        {
            Ok(summary) => summary,
            Err(LifecycleError::Protocol(_) | LifecycleError::Timeout) => return maybe_opened(),
            Err(err) => return map_lifecycle_error(err, true),
        };
        let post_policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !post_policy.agent_access
            || url_is_blocked(&summary.url, &post_policy.blocked_browser_hosts)
            || summary
                .pending_url
                .as_deref()
                .is_some_and(|u| url_is_blocked(u, &post_policy.blocked_browser_hosts))
        {
            let closed = runtime
                .lifecycle
                .close_tab(
                    summary.external_tab_id,
                    Instant::now() + Duration::from_secs(2),
                )
                .await;
            if closed.is_err() {
                return maybe_opened();
            }
            return refused_reason(ScreenTabRefusalReason::BlockedHost);
        }
        let external_tab_id = summary.external_tab_id;
        let registered = self
            .register_and_reply(thread_key, &info, &runtime, summary, Some(url), true)
            .await;
        if matches!(registered, TabSend::Answered(ScreenTabOutcome::Ok { .. })) {
            return registered;
        }
        let _ = runtime
            .lifecycle
            .close_tab(external_tab_id, Instant::now() + Duration::from_secs(2))
            .await;
        maybe_opened()
    }

    async fn handle_list_tabs(&self, profile: Option<&str>, deadline: Instant) -> TabSend {
        let current_policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !current_policy.agent_access {
            return refused_reason(ScreenTabRefusalReason::BlockedHost);
        }
        let (info, runtime) = match self.resolve_and_get_runtime(profile).await {
            Ok(pair) => pair,
            Err(send) => return send,
        };
        let tabs = match runtime.lifecycle.list_tabs(deadline).await {
            Ok(tabs) => tabs,
            Err(err) => return map_lifecycle_error(err, false),
        };
        let shown_engine = family::engine_for_profile(&info);
        // PRD Part 6 §7.4: non-incognito, non-blocked tabs only; omit untrusted page title to
        // mitigate prompt injection through tab listings.
        let items: Vec<Value> =
            tabs.into_iter()
                .filter(|t| {
                    !t.incognito
                        && !url_is_blocked(&t.url, &current_policy.blocked_browser_hosts)
                        && !t.pending_url.as_deref().is_some_and(|u| {
                            url_is_blocked(u, &current_policy.blocked_browser_hosts)
                        })
                })
                .map(|t| {
                    let origin = url::Url::parse(&t.url)
                        .ok()
                        .filter(|u| matches!(u.scheme(), "http" | "https"))
                        .or_else(|| {
                            t.pending_url
                                .as_deref()
                                .and_then(|u| url::Url::parse(u).ok())
                        })
                        .map(|u| u.origin().ascii_serialization())
                        .unwrap_or_default();
                    let mut tab = json!({
                        "tabId": format_tab_id_for_profile(&info, t.external_tab_id),
                        "externalTabId": t.external_tab_id,
                        "origin": origin,
                        "isActive": t.active,
                        "pinned": t.pinned,
                        "agentOwned": t.agent_owned,
                        "engine": shown_engine.as_str(),
                        "profile": info.profile_label,
                    });
                    if let Some(minimized) = t.window_minimized {
                        tab["windowMinimized"] = json!(minimized);
                    }
                    tab
                })
                .collect();
        let value = ScreenRelayValue::new(json!({ "tabs": items }));
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: None,
            value,
            truncated: false,
            receipt: None,
        })
    }

    async fn handle_claim_external(
        &self,
        thread_key: &ScreenRelayThreadKey,
        raw_tab_id: &str,
        profile: Option<&str>,
        expected_origin: Option<&str>,
        expected_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        let current_policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !current_policy.agent_access
            || expected_url
                .is_some_and(|u| url_is_blocked(u, &current_policy.blocked_browser_hosts))
            || expected_origin
                .is_some_and(|u| url_is_blocked(u, &current_policy.blocked_browser_hosts))
        {
            return refused_reason(ScreenTabRefusalReason::BlockedHost);
        }
        let Some(external_tab_id) = parse_external_tab_id(raw_tab_id) else {
            return refused_reason(ScreenTabRefusalReason::ParamsNotAllowed);
        };
        let (info, runtime) = match self.resolve_and_get_runtime(profile).await {
            Ok(pair) => pair,
            Err(send) => return send,
        };
        // One Chrome tab has one tab id whichever thread claims it: another thread that is driving
        // it right now keeps it until it stops (its lease ends with its turn or runs out).
        let leases = runtime.port.presence_leases();
        let minted_tab_id = format_tab_id_for_profile(&info, external_tab_id);
        let (already_ours, held_by_person) = runtime
            .browser
            .with_tab(&minted_tab_id, |t| {
                (t.thread_key == thread_key.as_str(), t.live.active)
            })
            .unwrap_or_default();
        // A person's lease runs out while they only watch; their hold on the tab does not.
        if held_by_person && !already_ours {
            return refused_reason(ScreenTabRefusalReason::UserInControl);
        }
        let lease = match leases.acquire_shared_tab(thread_key.as_str(), &minted_tab_id, None) {
            Ok(lease) => lease,
            Err(conflict) => return refused_reason(map_wire_code(conflict.wire_code())),
        };
        let give_back = || {
            if !already_ours {
                let _ = leases.release(
                    thread_key.as_str(),
                    &minted_tab_id,
                    lease.lease_id,
                    thread_key.as_str(),
                );
            }
        };
        let summary = match runtime
            .lifecycle
            .claim_user_tab_with_origin(
                thread_key.as_str(),
                external_tab_id,
                expected_url,
                expected_origin,
                None,
                deadline,
            )
            .await
        {
            Ok(summary) => summary,
            Err(err) => {
                give_back();
                return map_lifecycle_error(err, true);
            }
        };
        // Defense-in-depth: even if claimTab omitted expectedUrl/expectedOrigin (or raced a
        // navigation), check summary.url against blocked_browser_hosts BEFORE registering or
        // returning its URL/origin/tabRef. Detach (never close!) user-owned tabs.
        let post_policy = self
            .policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !post_policy.agent_access
            || url_is_blocked(&summary.url, &post_policy.blocked_browser_hosts)
            || summary
                .pending_url
                .as_deref()
                .is_some_and(|u| url_is_blocked(u, &post_policy.blocked_browser_hosts))
        {
            let _ = runtime
                .lifecycle
                .detach_tab(
                    summary.external_tab_id,
                    Instant::now() + Duration::from_secs(2),
                )
                .await;
            give_back();
            return refused_reason(ScreenTabRefusalReason::BlockedHost);
        }
        let registered = self
            .register_and_reply(thread_key, &info, &runtime, summary, None, false)
            .await;
        if !matches!(registered, TabSend::Answered(ScreenTabOutcome::Ok { .. })) {
            give_back();
        }
        registered
    }

    async fn register_and_reply(
        &self,
        thread_key: &ScreenRelayThreadKey,
        info: &ConnectedProfileInfo,
        runtime: &Arc<ProfileRuntime>,
        summary: ExternalTabSummary,
        requested_url: Option<&str>,
        agent_owned: bool,
    ) -> TabSend {
        if let Some(broker) = &self.broker {
            let record_url = if summary.url.trim().is_empty()
                || summary.url.eq_ignore_ascii_case("about:blank")
            {
                summary.pending_url.as_deref().unwrap_or(&summary.url)
            } else {
                &summary.url
            };
            broker.record_tab_url(&info.profile_key, summary.external_tab_id, record_url);
        }
        let minted_tab_id = format_tab_id_for_profile(info, summary.external_tab_id);
        let (generation, tab_id) = match runtime.browser.register_external_tab(
            thread_key.as_str(),
            minted_tab_id,
            &summary,
            requested_url,
            agent_owned,
        ) {
            Ok(pair) => pair,
            Err("tab_limit") => return refused_reason(ScreenTabRefusalReason::TabLimit),
            Err("user_in_control") => {
                return refused_reason(ScreenTabRefusalReason::UserInControl);
            }
            Err(_) => return refused_reason(ScreenTabRefusalReason::Unavailable),
        };
        if let Ok(mut guard) = self.tab_profiles.lock() {
            guard.insert(tab_id.clone(), info.profile_key.clone());
        }
        let Some(relay_tab_id) = ScreenRelayTabId::new(&tab_id) else {
            return refused_reason(ScreenTabRefusalReason::Unavailable);
        };
        let tab_ref = ScreenTabRef {
            thread_id: ThreadId::new(thread_key.as_str()),
            tab_id: relay_tab_id,
            generation,
        };
        let shown_engine = family::engine_for_profile(info);
        let origin = url::Url::parse(&summary.url)
            .ok()
            .filter(|u| matches!(u.scheme(), "http" | "https"))
            .map(|u| u.origin().ascii_serialization())
            .unwrap_or_default();
        let mut payload = json!({
            "url": summary.url,
            "origin": origin,
            "externalTabId": summary.external_tab_id,
            "agentOwned": agent_owned,
            "engine": shown_engine.as_str(),
            "profile": info.profile_label,
        });
        if let Some(pending_url) = &summary.pending_url {
            payload["pendingUrl"] = json!(pending_url);
        }
        if let Some(status) = &summary.status {
            payload["status"] = json!(status);
        }
        let value = ScreenRelayValue::new(payload);
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref),
            value,
            truncated: false,
            receipt: None,
        })
    }

    async fn runtime_for_tab(&self, tab_id: &str) -> Option<Arc<ProfileRuntime>> {
        let profile_key = self
            .tab_profiles
            .lock()
            .ok()
            .and_then(|g| g.get(tab_id).cloned())?;
        let guard = self.runtimes.lock().await;
        guard.get(&profile_key).cloned()
    }
}

#[async_trait]
impl ExternalTabEngine for ChromeExtensionEngine {
    fn engine(&self) -> BrowserEngine {
        BrowserEngine::Chrome
    }

    fn tab_profile(&self, tab_id: &str) -> Option<String> {
        self.tab_profiles.lock().ok()?.get(tab_id).cloned()
    }

    fn chrome_bridge_broker(
        &self,
    ) -> Option<crate::chrome_bridge::broker::ChromeBridgeBrokerHandle> {
        self.broker.clone()
    }

    fn state_consents(&self) -> Option<&StateHandoffConsentRegistry> {
        ChromeExtensionEngine::state_consents(self)
    }

    fn state_seal_key(&self) -> Option<Arc<StateSealKey>> {
        self.state_seal_key_arc()
    }

    async fn export_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        deadline: Instant,
    ) -> TabSend {
        Self::export_browser_state(self, thread_key, tab_ref, consent_id, deadline).await
    }

    async fn import_browser_state(
        &self,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: ScreenTabRef,
        consent_id: &str,
        sealed: SealedBrowserStateEnvelope,
        navigate_url: Option<&str>,
        deadline: Instant,
    ) -> TabSend {
        Self::import_browser_state(
            self,
            thread_key,
            tab_ref,
            consent_id,
            sealed,
            navigate_url,
            deadline,
        )
        .await
    }

    async fn diagnose(&self) -> EngineDiagnosis {
        self.diagnose_for_profile(None).await
    }

    async fn diagnose_profile(&self, profile: Option<&str>) -> EngineDiagnosis {
        self.diagnose_for_profile(profile).await
    }

    async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread_key, request, deadline, &[])
            .await
    }

    async fn send_with_upload_roots(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        match &request {
            ScreenTabRequest::Open { url } => {
                self.handle_open(thread_key, url.as_str(), None, deadline)
                    .await
            }
            ScreenTabRequest::OpenInEngine { url, profile, .. } => {
                self.handle_open(
                    thread_key,
                    url.as_str(),
                    profile.as_ref().map(|p| p.as_str()),
                    deadline,
                )
                .await
            }
            ScreenTabRequest::ListTabs {} => self.handle_list_tabs(None, deadline).await,
            ScreenTabRequest::ListEngineTabs { profile, .. } => {
                self.handle_list_tabs(profile.as_ref().map(|p| p.as_str()), deadline)
                    .await
            }
            ScreenTabRequest::ClaimExternalTab {
                tab_id,
                profile,
                expected_origin,
                expected_url,
                ..
            } => {
                self.handle_claim_external(
                    thread_key,
                    tab_id.as_str(),
                    profile.as_ref().map(|p| p.as_str()),
                    expected_origin.as_ref().map(|u| u.as_str()),
                    expected_url.as_ref().map(|u| u.as_str()),
                    deadline,
                )
                .await
            }
            _ => {
                // Selecting finds the tab again among those the profile's port tracks for this thread. It never
                // activates the tab or its window.
                let named = match &request {
                    ScreenTabRequest::SelectTab { tab_id, .. } => tab_id.clone(),
                    _ => request_tab_owned(&request).map(|tab| tab.tab_id),
                };
                let Some(tab_id) = named.map(|id| id.as_str().to_owned()) else {
                    return refused_reason(ScreenTabRefusalReason::UnsupportedOp);
                };
                let selects_by_url =
                    matches!(request, ScreenTabRequest::SelectTab { url: Some(_), .. });
                let is_close = matches!(request, ScreenTabRequest::Close { .. });
                let effecting = is_effecting_request(&request);
                let Some(runtime) = self.runtime_for_tab(&tab_id).await else {
                    return refused_reason(ScreenTabRefusalReason::TabClosed);
                };
                if runtime.transport.is_closed() {
                    return if effecting {
                        TabSend::Answered(ScreenTabOutcome::Unknown {
                            reason: ScreenTabUnknownReason::LostChannel,
                        })
                    } else {
                        refused_reason(ScreenTabRefusalReason::Disconnected)
                    };
                }
                let looks = matches!(
                    request,
                    ScreenTabRequest::Observe { .. } | ScreenTabRequest::ReadPage { .. }
                );
                let send = runtime
                    .port
                    .send(thread_key, request, deadline, upload_roots);
                let sent = if looks {
                    looking(send).await
                } else {
                    send.await
                };
                if is_close
                    && matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. }))
                    && let Ok(mut guard) = self.tab_profiles.lock()
                {
                    guard.remove(&tab_id);
                }
                // The port says "closed" for a tab at another address too, which would make the router forget
                // a tab that is still open.
                let is_closed = matches!(
                    sent,
                    TabSend::Answered(ScreenTabOutcome::Refused {
                        reason: ScreenTabRefusalReason::TabClosed,
                        ..
                    })
                );
                if selects_by_url
                    && is_closed
                    && runtime
                        .browser
                        .with_tab(&tab_id, |t| t.thread_key == thread_key.as_str())
                        .unwrap_or_default()
                {
                    return refused_reason(ScreenTabRefusalReason::StaleTabMention);
                }
                sent
            }
        }
    }

    async fn apply_browser_policy(&self, policy: ScreenBrowserPolicy) {
        *self.policy.lock().unwrap_or_else(|e| e.into_inner()) = policy.clone();
        let runtimes: Vec<Arc<ProfileRuntime>> = {
            let guard = self.runtimes.lock().await;
            guard.values().cloned().collect()
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        for rt in runtimes {
            if !rt.transport.is_closed() {
                let _ = rt
                    .lifecycle
                    .sync_blocked_hosts(&policy.blocked_browser_hosts, deadline)
                    .await;
                for (tab_id, ext_id, tab_url, agent_owned) in rt.browser.tracked_tabs_for_policy() {
                    let disallowed = !policy.agent_access
                        || url_is_blocked(&tab_url, &policy.blocked_browser_hosts);
                    if !disallowed {
                        continue;
                    }
                    if let Some(ext_id) = ext_id {
                        if agent_owned {
                            let _ = rt.lifecycle.close_tab(ext_id, deadline).await;
                        } else {
                            let _ = rt.lifecycle.detach_tab(ext_id, deadline).await;
                        }
                    }
                    rt.browser.drop_tracked_tab(&tab_id);
                    if let Ok(mut guard) = self.tab_profiles.lock() {
                        guard.remove(&tab_id);
                    }
                }
            }
            rt.port.set_browser_policy(policy.clone()).await;
        }
    }

    async fn notify_turn_ended(&self, thread_key: &ScreenRelayThreadKey) {
        self.live.turn_ended(thread_key.as_str());
        let runtimes: Vec<Arc<ProfileRuntime>> = {
            let guard = self.runtimes.lock().await;
            guard.values().cloned().collect()
        };
        let deadline = Instant::now() + Duration::from_secs(2);
        for rt in runtimes {
            rt.port
                .presence_leases()
                .release_agent_thread(thread_key.as_str());
            if !rt.transport.is_closed() {
                let _ = rt
                    .lifecycle
                    .notify_turn_ended(thread_key.as_str(), deadline)
                    .await;
            }
        }
    }
}

#[cfg(test)]
fn format_tab_id(profile_key: &str, external_tab_id: i64) -> String {
    let engine = if profile_key.starts_with("aside:") {
        BrowserEngine::Aside
    } else {
        BrowserEngine::Chrome
    };
    family::format_tab_id_for_engine(&engine, profile_key, external_tab_id)
}

/// Hands one delivery to the profile's browser; false once that browser is gone. After a gap the
/// browser first learns that events were lost, then the latest state of each tab among them.
fn forward_delivery(
    profile_key: &str,
    delivery: BridgeDelivery,
    events: &mpsc::UnboundedSender<TransportEvent>,
) -> bool {
    let missed_states = match delivery {
        BridgeDelivery::Event(event) => {
            return map_broker_event(profile_key, event)
                .is_none_or(|mapped| events.send(mapped).is_ok());
        }
        BridgeDelivery::Gap { missed, replay } => {
            if events.send(TransportEvent::EventsLost { missed }).is_err() {
                return false;
            }
            replay
        }
    };
    missed_states
        .into_iter()
        .filter_map(|event| map_broker_event(profile_key, event))
        .all(|mapped| events.send(mapped).is_ok())
}

fn map_broker_event(profile_key: &str, event: ChromeBridgeEvent) -> Option<TransportEvent> {
    match event {
        ChromeBridgeEvent::CdpEvent {
            profile_key: pk,
            tab_id,
            session_id,
            method,
            params,
        } if pk == profile_key => Some(TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(tab_id, session_id),
            method,
            params,
        }),
        ChromeBridgeEvent::CdpDetach {
            profile_key: pk,
            tab_id,
            reason,
        } if pk == profile_key => Some(TransportEvent::Detached {
            external_tab_id: Some(tab_id),
            session_id: None,
            reason: match reason {
                ChromeDetachReason::CanceledByUser => TransportDetachReason::CanceledByUser,
                ChromeDetachReason::ReplacedWithDevtools => {
                    TransportDetachReason::ReplacedWithDevtools
                }
                ChromeDetachReason::TargetClosed => TransportDetachReason::TargetClosed,
                ChromeDetachReason::TransportLost => TransportDetachReason::TransportLost,
            },
        }),
        ChromeBridgeEvent::HumanYield {
            profile_key: pk,
            tab_id,
            reason,
            ..
        } if pk == profile_key => Some(TransportEvent::HumanYield {
            external_tab_id: tab_id,
            reason,
        }),
        ChromeBridgeEvent::HumanResume {
            profile_key: pk,
            tab_id,
        } if pk == profile_key => Some(TransportEvent::HumanResume {
            external_tab_id: tab_id,
        }),
        ChromeBridgeEvent::TabUpdated {
            profile_key: pk,
            tab_id,
            url,
            title,
            status,
            discarded,
            minimized,
        } if pk == profile_key => Some(TransportEvent::TabUpdated {
            external_tab_id: tab_id,
            url,
            title,
            status,
            discarded,
            minimized,
        }),
        ChromeBridgeEvent::TabRemoved {
            profile_key: pk,
            tab_id,
        } if pk == profile_key => Some(TransportEvent::TabRemoved {
            external_tab_id: tab_id,
        }),
        ChromeBridgeEvent::DownloadEvent {
            profile_key: pk,
            tab_id,
            download_id,
            filename,
            state,
            mime,
            total_bytes,
        } if pk == profile_key => Some(TransportEvent::DownloadObserved {
            external_tab_id: tab_id,
            download_id,
            filename,
            state,
            mime,
            total_bytes,
        }),
        _ => None,
    }
}

fn refused_reason(reason: ScreenTabRefusalReason) -> TabSend {
    TabSend::Answered(ScreenTabOutcome::Refused {
        reason,
        receipt: None,
        diagnostic: None,
    })
}

fn map_wire_code(code: &str) -> ScreenTabRefusalReason {
    match code {
        "extension_not_connected" => ScreenTabRefusalReason::ExtensionNotConnected,
        "profile_selection_required" => ScreenTabRefusalReason::ProfileSelectionRequired,
        "version_mismatch" | "extension_update_required" | "host_update_required" => {
            ScreenTabRefusalReason::VersionMismatch
        }
        "restricted_url" => ScreenTabRefusalReason::RestrictedUrl,
        "blocked_host" => ScreenTabRefusalReason::BlockedHost,
        "tab_discarded" => ScreenTabRefusalReason::TabDiscarded,
        "user_owned_tab" => ScreenTabRefusalReason::UserOwnedTab,
        "stale_tab_mention" => ScreenTabRefusalReason::StaleTabMention,
        "user_in_control" => ScreenTabRefusalReason::UserInControl,
        "devtools_open" => ScreenTabRefusalReason::DevtoolsOpen,
        "tab_closed" => ScreenTabRefusalReason::TabClosed,
        "tab_limit" => ScreenTabRefusalReason::TabLimit,
        PRESENCE_LEASE_CONFLICT_CODE => ScreenTabRefusalReason::Unknown(code.to_owned()),
        "disconnected" => ScreenTabRefusalReason::Disconnected,
        "timeout" | "expired" => ScreenTabRefusalReason::Expired,
        "file_access_not_enabled" => ScreenTabRefusalReason::FileAccessNotEnabled,
        "unsupported_oopif_upload" => ScreenTabRefusalReason::UnsupportedOopifUpload,
        _ => ScreenTabRefusalReason::Unavailable,
    }
}

fn map_lifecycle_error(err: LifecycleError, effecting: bool) -> TabSend {
    match err {
        LifecycleError::NotConnected if effecting => TabSend::Answered(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        }),
        LifecycleError::NotConnected => refused_reason(ScreenTabRefusalReason::Disconnected),
        other => refused_reason(map_wire_code(other.wire_code())),
    }
}

#[cfg(test)]
#[path = "chrome_tests.rs"]
mod tests;
