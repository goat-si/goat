//! The public [BrowserHelperClient], its generation state machine types and its call API.

use super::*;

/// Lazily spawned client supervising a single `@goat2/browser-helper` Node process at a time.
pub struct BrowserHelperClient {
    pub(super) inner: Arc<Inner>,
}

impl std::fmt::Debug for BrowserHelperClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserHelperClient")
            .field("readiness", &self.readiness())
            .finish_non_exhaustive()
    }
}

pub(super) struct InitBackoff {
    pub(super) failed_until: Option<Instant>,
    pub(super) duration: Duration,
}

pub(super) struct BrowserProbeCache {
    pub(super) readiness: Option<BrowserHelperReadiness>,
    pub(super) verified: bool,
    pub(super) checked_at: Instant,
    pub(super) ttl: Duration,
}

pub(super) struct Inner {
    pub(super) config: BrowserHelperConfig,
    /// Random per client instance (16 lowercase hex, not secret): request ids name it so a
    /// restarted host never reuses an id in the helper's receipt ledger.
    pub(super) start: String,
    pub(super) closed: AtomicBool,
    pub(super) machine: Mutex<Machine>,
    pub(super) gen_counter: AtomicU64,
    pub(super) changed: watch::Sender<u64>,
    pub(super) init_backoff: Mutex<InitBackoff>,
    pub(super) browser_probe: Mutex<BrowserProbeCache>,
    pub(super) surface_icon_store: OnceLock<crate::screen::supervisor::SurfaceIconStoreFn>,
    pub(super) tab_favicons: Mutex<HashMap<String, (String, String)>>,
    /// The person's agent browser policy (Track 6A-2), stamped on every tab_request; see
    /// [BrowserHelperClient::set_browser_policy].
    pub(super) browser_policy: Mutex<goat2_contracts::screen_relay::ScreenBrowserPolicy>,
    /// The one-time headless browser install on first use (lazy_install.rs).
    pub(super) lazy_install: LazyInstall,
    /// The direct CDP backend serving every call instead of a Node child (the default of real hosts;
    /// `GOAT2_HEADLESS_CDP_DIRECT=0` picks the Node child).
    pub(super) direct: Option<crate::direct_cdp::DirectCdpTabPort>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        if let Ok(machine) = self.machine.get_mut()
            && let Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) = machine
        {
            g.retire();
        }
    }
}

pub(super) enum Machine {
    Stopped,
    Starting(Arc<Generation>),
    Ready(Arc<Generation>),
    Stopping(Arc<Generation>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GenStatus {
    Starting,
    Ready,
    Dead,
}

pub(super) enum ReadyError {
    Deadline,
    Unavailable,
}

pub(super) enum PendingReply {
    Rpc(Result<Value, RpcError>),
    NotSent,
}

pub(super) enum RpcError {
    BrowserNotInstalled,
    Remote,
}

pub(super) struct CancelNotice {
    pub(super) wire_id: u64,
    pub(super) request_id: Option<ScreenRelayRequestId>,
}

pub(super) struct PendingCall {
    pub(super) answer: oneshot::Sender<PendingReply>,
    pub(super) deadline: Instant,
    pub(super) written: bool,
    pub(super) is_shutdown: bool,
    pub(super) request_id: Option<ScreenRelayRequestId>,
}

pub(super) enum OutboundPayload {
    Raw {
        method: &'static str,
        params: Value,
    },
    TabRequest {
        request_id: ScreenRelayRequestId,
        thread_key: ScreenRelayThreadKey,
        request: Box<ScreenTabRequest>,
        allowed_upload_roots: Vec<String>,
        /// The person's agent browser policy (Track 6A-2), sent on every tab_request.
        browser_policy: goat2_contracts::screen_relay::ScreenBrowserPolicy,
    },
}

pub(super) struct OutboundFrame {
    pub(super) wire_id: u64,
    pub(super) deadline: Instant,
    pub(super) payload: OutboundPayload,
}

pub(super) struct Generation {
    pub(super) owner: Weak<Inner>,
    pub(super) gen_seq: u64,
    pub(super) epoch: OnceLock<ScreenRelayEpoch>,
    pub(super) next_wire_id: AtomicU64,
    pub(super) next_req_seq: AtomicU64,
    pub(super) pending: Mutex<HashMap<u64, PendingCall>>,
    pub(super) writer: mpsc::Sender<OutboundFrame>,
    pub(super) cancel_writer: mpsc::UnboundedSender<CancelNotice>,
    pub(super) status: watch::Sender<GenStatus>,
    pub(super) stop: watch::Sender<bool>,
    pub(super) reader_done: watch::Sender<bool>,
    pub(super) retired: AtomicBool,
    pub(super) closing: AtomicBool,
    /// initialize listed "blocked_browser_hosts" (Track 6A-2).
    pub(super) blocked_hosts: AtomicBool,
}

pub(super) struct PendingGuard<'a> {
    pub(super) generation: &'a Generation,
    pub(super) wire_id: u64,
}

impl PendingGuard<'_> {
    pub(super) fn take_with_cancel(&self, cancel_if_written: bool) -> Option<bool> {
        let removed = {
            let mut pending = self
                .generation
                .pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.remove(&self.wire_id)
        };
        let call = removed?;
        if call.written
            && cancel_if_written
            && call.request_id.is_some()
            && !self.generation.retired.load(Ordering::SeqCst)
        {
            let _ = self.generation.cancel_writer.send(CancelNotice {
                wire_id: self.wire_id,
                request_id: call.request_id,
            });
        }
        Some(call.written)
    }
}

impl Drop for PendingGuard<'_> {
    fn drop(&mut self) {
        let _ = self.take_with_cancel(true);
    }
}

pub(super) type SpawnedGeneration = (
    Arc<Generation>,
    (Child, goat2_engine_api::spawn_guard::ProcessTree),
    ChildStdin,
    ChildStdout,
    mpsc::Receiver<OutboundFrame>,
    mpsc::UnboundedReceiver<CancelNotice>,
);

impl BrowserHelperClient {
    /// Creates a browser helper client; no child process is started until the first [Self::send]
    /// or [Self::probe].
    pub fn new(config: BrowserHelperConfig) -> Self {
        Self::build(config, None)
    }

    /// A client whose calls the direct CDP backend serves: no Node child is ever started; the browser
    /// is found (or installed once) from the same settings as the helper's.
    pub fn new_direct(config: BrowserHelperConfig) -> Self {
        let direct =
            crate::direct_cdp::DirectCdpTabPort::new(crate::direct_cdp::DirectCdpConfig::for_host(
                config.executable_path.clone(),
                config.chrome_headless_shell_dir.clone(),
            ));
        Self::build(config, Some(direct))
    }

    /// Whether the direct CDP backend serves this client.
    pub fn is_direct(&self) -> bool {
        self.inner.direct.is_some()
    }

    fn build(
        config: BrowserHelperConfig,
        direct: Option<crate::direct_cdp::DirectCdpTabPort>,
    ) -> Self {
        use rand::RngCore;
        let start = format!("{:016x}", rand::rng().next_u64());
        let (changed, _) = watch::channel(0);
        Self {
            inner: Arc::new(Inner {
                config,
                start,
                closed: AtomicBool::new(false),
                machine: Mutex::new(Machine::Stopped),
                gen_counter: AtomicU64::new(0),
                changed,
                init_backoff: Mutex::new(InitBackoff {
                    failed_until: None,
                    duration: INIT_FAILURE_BACKOFF,
                }),
                browser_probe: Mutex::new(BrowserProbeCache {
                    readiness: None,
                    verified: false,
                    checked_at: Instant::now(),
                    ttl: BINARY_PROBE_TTL,
                }),
                surface_icon_store: OnceLock::new(),
                tab_favicons: Mutex::new(HashMap::new()),
                browser_policy: Mutex::new(goat2_contracts::screen_relay::ScreenBrowserPolicy {
                    generation: 0,
                    agent_access: true,
                    blocked_browser_hosts: Vec::new(),
                }),
                lazy_install: LazyInstall::new(),
                direct,
            }),
        }
    }

    pub fn set_surface_icon_store(&self, store: crate::screen::supervisor::SurfaceIconStoreFn) {
        let _ = self.inner.surface_icon_store.set(store);
    }

    pub(super) fn record_tab_favicon_inner(
        inner: &Inner,
        tab_id: &str,
        origin: &str,
        data_url: &str,
    ) {
        let Some(clean_origin) = crate::screen::supervisor::safe_http_origin(origin) else {
            return;
        };
        let Some(store) = inner.surface_icon_store.get() else {
            return;
        };
        let Some(hash) = store(data_url) else {
            return;
        };
        let mut map = inner.tab_favicons.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() >= 512 && !map.contains_key(tab_id) {
            map.clear();
        }
        map.insert(tab_id.to_owned(), (clean_origin, hash));
    }

    pub fn favicon_hash_for_tab(&self, tab_id: &str, url: &str) -> Option<String> {
        let origin = crate::screen::supervisor::safe_http_origin(url)?;
        let map = self
            .inner
            .tab_favicons
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (stored_origin, hash) = map.get(tab_id)?;
        (stored_origin == &origin).then(|| hash.clone())
    }

    /// The agent browser policy tab requests carry now (Track 6A-2).
    pub fn browser_policy(&self) -> goat2_contracts::screen_relay::ScreenBrowserPolicy {
        self.inner
            .browser_policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Installs a new agent browser policy (Track 6A-2) and applies it to a running helper at once: set_policy to a
    /// helper that listed "blocked_browser_hosts" (it closes the pages the policy no longer allows), and retirement
    /// (the process and every page end) when it cannot confirm the policy or cannot enforce a restrictive one. A helper
    /// that is not running gets the policy with its first tab_request.
    pub async fn set_browser_policy(
        &self,
        policy: goat2_contracts::screen_relay::ScreenBrowserPolicy,
    ) {
        *self
            .inner
            .browser_policy
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = policy.clone();
        if let Some(direct) = &self.inner.direct {
            direct.set_browser_policy(policy).await;
            return;
        }
        let generation = match &*self.inner.machine.lock().unwrap_or_else(|e| e.into_inner()) {
            Machine::Starting(g) | Machine::Ready(g) => g.clone(),
            Machine::Stopping(_) | Machine::Stopped => return,
        };
        if !generation.blocked_hosts.load(Ordering::SeqCst) {
            // Starting: initialize has not answered yet; its first tab_request carries the policy, and one that turns
            // out not to list the capability is refused there. Ready without the capability: tear down.
            if policy.is_restrictive() && generation.epoch.get().is_some() {
                generation.retire();
            }
            return;
        }
        let params = serde_json::to_value(&policy).unwrap_or(Value::Null);
        let outcome = generation
            .call_payload(
                OutboundPayload::Raw {
                    method: "set_policy",
                    params,
                },
                Instant::now() + POLICY_PUSH_TIMEOUT,
                false,
            )
            .await;
        if !matches!(outcome, CallOutcome::Answered(_)) {
            generation.retire();
        }
    }

    /// Returns whether [Self::shutdown] has permanently closed this client.
    pub fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(super) fn set_init_failure_backoff(&self, duration: Duration) {
        self.inner
            .init_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .duration = duration;
    }

    #[cfg(test)]
    pub(super) fn set_init_backoff_deadline_for_test(&self, until: Instant) {
        self.inner
            .init_backoff
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .failed_until = Some(until);
    }

    #[cfg(test)]
    pub(super) fn set_binary_probe_ttl(&self, ttl: Duration) {
        self.inner
            .browser_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .ttl = ttl;
    }

    /// Fast synchronous readiness check for truthful `tabs_ready` reporting.
    ///
    /// Returns `HelperUnavailable` if shut down or backed off after a spawn/`initialize` failure.
    /// Otherwise returns the cached authoritative or disk-probed status, re-checking disk once the
    /// probe TTL expires (including after a previous `BrowserNotInstalled` result so a newly
    /// installed Chromium binary is picked up without restarting the host).
    pub fn readiness(&self) -> BrowserHelperReadiness {
        if self.inner.closed.load(Ordering::SeqCst) {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        if let Some(direct) = &self.inner.direct {
            return direct.readiness();
        }
        if self.inner.is_init_backed_off() {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        let now = Instant::now();
        {
            let cache = self
                .inner
                .browser_probe
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if let Some(readiness) = cache.readiness {
                let still_fresh = (cache.verified && readiness == BrowserHelperReadiness::Ready)
                    || now.saturating_duration_since(cache.checked_at) < cache.ttl;
                if still_fresh {
                    return readiness;
                }
            }
        }
        let probed = if !self.inner.config.helper_files_present() {
            BrowserHelperReadiness::HelperUnavailable
        } else if self.inner.browser_present() {
            BrowserHelperReadiness::Ready
        } else {
            BrowserHelperReadiness::BrowserNotInstalled
        };
        let mut cache = self
            .inner
            .browser_probe
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if !(cache.verified && cache.checked_at > now) {
            cache.readiness = Some(probed);
            cache.verified = false;
            cache.checked_at = Instant::now();
        }
        probed
    }

    /// Sends one tab request to the headless browser helper, lazily spawning it if needed.
    pub async fn send(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
    ) -> TabSend {
        self.send_with_upload_roots(thread_key, request, deadline, &[])
            .await
    }

    /// Sends one tab request with authorized local upload roots for defense-in-depth containment.
    pub async fn send_with_upload_roots(
        &self,
        thread_key: &ScreenRelayThreadKey,
        request: ScreenTabRequest,
        deadline: Instant,
        upload_roots: &[PathBuf],
    ) -> TabSend {
        if self.inner.closed.load(Ordering::SeqCst) {
            return TabSend::Unavailable;
        }
        if Instant::now() >= deadline {
            return TabSend::NotSent;
        }
        // First use on a host without a browser: install GOAT's headless browser once, then open.
        if matches!(request, ScreenTabRequest::Open { .. })
            && matches!(
                self.inner.ensure_browser(deadline).await,
                EnsureBrowser::Missing
            )
        {
            return TabSend::Unavailable;
        }
        if let Some(direct) = &self.inner.direct {
            return direct
                .send(thread_key, request, deadline, upload_roots)
                .await;
        }
        let generation = match self.inner.ready(deadline).await {
            Ok(gen_arc) => gen_arc,
            Err(ReadyError::Deadline) => return TabSend::NotSent,
            Err(ReadyError::Unavailable) => return TabSend::Unavailable,
        };
        let Some(epoch) = generation.epoch.get() else {
            return TabSend::Unavailable;
        };
        // Track 6A-2: a restrictive policy never goes to a helper that cannot enforce it.
        let browser_policy = self.browser_policy();
        if browser_policy.is_restrictive()
            && !generation.blocked_hosts.load(Ordering::SeqCst)
            && !matches!(request, ScreenTabRequest::Close { .. })
        {
            return TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::BlockedHostsUnsupported,
                receipt: None,
            });
        }
        let req_seq = generation.next_req_seq.fetch_add(1, Ordering::Relaxed);
        if req_seq == 0 || req_seq > SEQ_MAX {
            return TabSend::Unavailable;
        }
        let Some(req_id) = ScreenRelayRequestId::new(format!(
            "{}.host{}-{}:{}",
            epoch.as_str(),
            self.inner.start,
            generation.gen_seq,
            req_seq
        )) else {
            return TabSend::Unavailable;
        };
        let expected_receipt_for = match &request {
            ScreenTabRequest::Receipt { request_id } => request_id.as_str().to_owned(),
            _ => req_id.as_str().to_owned(),
        };
        let allowed_upload_roots: Vec<String> = upload_roots
            .iter()
            .filter_map(|p| p.to_str().filter(|s| !s.is_empty()).map(str::to_owned))
            .collect();
        let payload = OutboundPayload::TabRequest {
            request_id: req_id,
            thread_key: thread_key.clone(),
            request: Box::new(request),
            allowed_upload_roots,
            browser_policy,
        };
        match generation.call_payload(payload, deadline, false).await {
            CallOutcome::NotSent => TabSend::NotSent,
            CallOutcome::NoAnswer => TabSend::NoAnswer,
            CallOutcome::BrowserNotInstalled => {
                self.inner.record_verified_browser(false);
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::Unavailable,
                    receipt: None,
                })
            }
            CallOutcome::Answered(result) => {
                let Some(outcome_value) = result.get("outcome") else {
                    generation.retire();
                    return TabSend::NoAnswer;
                };
                let Ok(outcome) = serde_json::from_value::<ScreenTabOutcome>(outcome_value.clone())
                else {
                    generation.retire();
                    return TabSend::NoAnswer;
                };
                let receipt = match &outcome {
                    ScreenTabOutcome::Ok { receipt, .. }
                    | ScreenTabOutcome::Refused { receipt, .. } => receipt.as_ref(),
                    _ => None,
                };
                let outcome =
                    if receipt.is_some_and(|r| r.request_id.as_str() != expected_receipt_for) {
                        ScreenTabOutcome::Unknown {
                            reason: ScreenTabUnknownReason::NotInLedger,
                        }
                    } else {
                        outcome
                    };
                TabSend::Answered(outcome)
            }
        }
    }

    /// Queries the helper's `probe` method and refreshes cached browser availability.
    pub async fn probe(&self, deadline: Instant) -> BrowserHelperReadiness {
        if self.inner.closed.load(Ordering::SeqCst) {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        if Instant::now() >= deadline {
            return BrowserHelperReadiness::HelperUnavailable;
        }
        if let Some(direct) = &self.inner.direct {
            return direct.readiness();
        }
        let Ok(generation) = self.inner.ready(deadline).await else {
            return BrowserHelperReadiness::HelperUnavailable;
        };
        match generation
            .call_payload(
                OutboundPayload::Raw {
                    method: "probe",
                    params: json!({}),
                },
                deadline,
                false,
            )
            .await
        {
            CallOutcome::Answered(result) => {
                let Some(available) = result.get("browserAvailable").and_then(Value::as_bool)
                else {
                    generation.retire();
                    return BrowserHelperReadiness::HelperUnavailable;
                };
                self.inner.record_verified_browser(available);
                if available {
                    BrowserHelperReadiness::Ready
                } else {
                    BrowserHelperReadiness::BrowserNotInstalled
                }
            }
            CallOutcome::BrowserNotInstalled => {
                self.inner.record_verified_browser(false);
                BrowserHelperReadiness::BrowserNotInstalled
            }
            CallOutcome::NotSent | CallOutcome::NoAnswer => {
                BrowserHelperReadiness::HelperUnavailable
            }
        }
    }

    /// Gracefully shuts down any running helper generation, closing stdin and reaping the child
    /// process group. Permanently closes the client so no subsequent request can respawn a child.
    pub async fn shutdown(&self) {
        self.inner.closed.store(true, Ordering::SeqCst);
        if let Some(direct) = &self.inner.direct {
            direct.shutdown().await;
            return;
        }
        let generation = {
            let mut machine = self.inner.machine.lock().unwrap_or_else(|e| e.into_inner());
            let generation = match &*machine {
                Machine::Starting(g) | Machine::Ready(g) | Machine::Stopping(g) => Some(g.clone()),
                Machine::Stopped => None,
            };
            if let Some(g) = &generation {
                g.closing.store(true, Ordering::SeqCst);
                *machine = Machine::Stopping(g.clone());
            }
            self.inner.notify();
            generation
        };
        let Some(generation) = generation else {
            return;
        };
        let deadline = Instant::now() + SHUTDOWN_TIMEOUT;
        if !generation.retired.load(Ordering::SeqCst) {
            let _ = generation
                .call_payload(
                    OutboundPayload::Raw {
                        method: "shutdown",
                        params: json!({}),
                    },
                    deadline,
                    true,
                )
                .await;
        }
        generation.retire();
        let mut changed = self.inner.changed.subscribe();
        let _ = tokio::time::timeout_at(deadline, async {
            loop {
                if matches!(
                    *self.inner.machine.lock().unwrap_or_else(|e| e.into_inner()),
                    Machine::Stopped
                ) {
                    break;
                }
                if changed.changed().await.is_err() {
                    break;
                }
            }
        })
        .await;
    }
}
