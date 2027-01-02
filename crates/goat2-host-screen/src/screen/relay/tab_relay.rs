//! The inherent [`TabRelay`] methods: attachment, owners, replies, permission guides and events.
use super::*;

impl TabRelay {
    /// The host's relay, switched by GOAT2_SCREEN_RELAY ([relay_switch]).
    pub fn new() -> Self {
        let mut relay = Self::with_credential(new_credential());
        relay.enabled = std::sync::atomic::AtomicBool::new(relay_switch(
            std::env::var("GOAT2_SCREEN_RELAY").ok().as_deref(),
            is_supported_relay_os(std::env::consts::OS),
        ));
        relay
    }

    /// Called whenever a desktop attaches or its attachment ends (the host wakes host_status).
    pub fn set_on_change(&self, on_change: Box<dyn Fn() + Send + Sync>) {
        let _ = self.on_change.set(on_change);
    }

    pub(super) fn changed(&self) {
        if let Some(on_change) = self.on_change.get() {
            on_change();
        }
    }

    /// Shared turn-less co-browsing coordinator for tabs on this relay.
    pub fn cobrowsing(&self) -> &Arc<super::super::cobrowsing::CobrowsingHub> {
        &self.cobrowsing
    }

    /// Attaches the browser live-frames synchronous gate signal (called by [BrowserLiveFramesHub]).
    pub fn set_live_frames_signal(&self, signal: Arc<super::super::live_frames::LiveStateSignal>) {
        let _ = self.live_frames_signal.set(signal);
    }

    /// Attaches the bounded host PNG surface-icon store callback (called once at host startup).
    pub fn set_surface_icon_store(&self, store: super::super::supervisor::SurfaceIconStoreFn) {
        let _ = self.surface_icon_store.set(store);
    }

    /// Stores a side-channel desktop tab favicon PNG by SHA-256 hash and remembers `(origin, hash)`
    /// for `(thread_key, tab_id)`. Never retains raw base64 bytes in memory.
    pub fn record_tab_favicon(&self, thread_key: &str, tab_id: &str, origin: &str, data_url: &str) {
        let Some(clean_origin) = super::super::supervisor::safe_http_origin(origin) else {
            return;
        };
        let Some(store) = self.surface_icon_store.get() else {
            return;
        };
        let Some(hash) = store(data_url) else {
            return;
        };
        let mut map = self.tab_favicons.lock().unwrap_or_else(|e| e.into_inner());
        let key = (thread_key.to_owned(), tab_id.to_owned());
        if map.len() >= 512 && !map.contains_key(&key) {
            map.clear();
        }
        map.insert(key, (clean_origin, hash));
    }

    /// The agent browser policy requests carry now (Track 6A-2).
    pub fn browser_policy(&self) -> goat2_contracts::screen_relay::ScreenBrowserPolicy {
        self.browser_policy
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Installs a new agent browser policy (Track 6A-2) and pushes it to the attachment if it listed
    /// [BLOCKED_HOSTS_CAPABILITY]. Returns false when the attachment cannot enforce a restrictive policy: the caller
    /// tears its agent tabs down ([Self::open_tabs] and Close requests, which an older desktop still serves).
    pub fn set_browser_policy(
        &self,
        policy: goat2_contracts::screen_relay::ScreenBrowserPolicy,
    ) -> bool {
        *self
            .browser_policy
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = policy.clone();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = state.current.as_ref() else {
            return true;
        };
        if !current.caps.blocked_hosts {
            return !policy.is_restrictive();
        }
        if !self.queue_policy(current, policy) {
            drop(state.current.take());
            self.unknown_owners(&mut state);
            drop(state);
            self.changed();
        }
        true
    }

    /// Tabs the attached desktop has shown open (newest generation not closed), for a policy teardown.
    pub fn open_tabs(&self) -> Vec<ScreenTabRef> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state
            .tabs
            .iter()
            .filter(|(_, (_, closed))| !closed)
            .filter_map(|((thread, tab), (generation, _))| {
                Some(ScreenTabRef {
                    thread_id: ThreadId::new(thread),
                    tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new(tab)?,
                    generation: *generation,
                })
            })
            .collect()
    }

    /// Wakes on every attach ([Self::attach_with_caps]); a permit is kept when nobody waits.
    pub fn attach_signal(&self) -> Arc<tokio::sync::Notify> {
        self.attach_signal.clone()
    }

    /// False while the attached desktop did not list [BLOCKED_HOSTS_CAPABILITY] and the policy is restrictive: its
    /// agent tabs must be closed. No attachment, a capable one or a permissive policy is true.
    pub fn enforces_policy(&self) -> bool {
        let restrictive = self.browser_policy().is_restrictive();
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        !restrictive || state.current.as_ref().is_none_or(|a| a.caps.blocked_hosts)
    }

    /// The thread a relay thread key ("<environmentId>:<threadId>") names on this host.
    pub fn thread_of(&self, thread_key: &str) -> Option<ThreadId> {
        let environment = self.environment.get()?;
        thread_key
            .strip_prefix(environment.as_str())?
            .strip_prefix(':')
            .map(ThreadId::new)
    }

    /// Queues one ScreenBrowserPolicy frame for the attachment (called under the state lock).
    pub(super) fn queue_policy(
        &self,
        current: &Attachment,
        mut policy: goat2_contracts::screen_relay::ScreenBrowserPolicy,
    ) -> bool {
        if !current.caps.capture_redaction {
            policy.capture_redaction = None;
        }
        let gate = WriteGate {
            state: Arc::downgrade(&self.state),
            seq: current.seq,
            id: None,
        };
        (current.sink)(HostFrame::ScreenBrowserPolicy { policy }, gate)
    }

    /// A relay that takes attachments (tests, and the switch on).
    pub fn with_credential(credential: String) -> Self {
        Self {
            credential,
            start: {
                use rand::RngCore;
                format!("{:016x}", rand::rng().next_u64())
            },
            enabled: std::sync::atomic::AtomicBool::new(true),
            guide_platform: std::sync::atomic::AtomicBool::new(is_supported_relay_os(
                std::env::consts::OS,
            )),
            on_change: OnceLock::new(),
            environment: OnceLock::new(),
            state: Arc::default(),
            owners_tx: tokio::sync::broadcast::channel(4096).0,
            list_changed: tokio::sync::watch::channel(0).0,
            started_at: Instant::now(),
            live_frames_signal: OnceLock::new(),
            surface_icon_store: OnceLock::new(),
            tab_favicons: Mutex::new(HashMap::new()),
            browser_policy: Mutex::new(goat2_contracts::screen_relay::ScreenBrowserPolicy {
                generation: 0,
                agent_access: true,
                blocked_browser_hosts: Vec::new(),
                capture_redaction: None,
            }),
            attach_signal: Arc::new(tokio::sync::Notify::new()),
            cobrowsing: super::super::cobrowsing::CobrowsingHub::new(),
        }
    }

    /// Whether this host serves the relay (host_status.screenRelay; the GOAT2_SCREEN_RELAY switch).
    pub fn serves(&self) -> bool {
        self.enabled.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Turns attaching off (the switch, and its tests).
    pub fn disabled(self) -> Self {
        self.enabled
            .store(false, std::sync::atomic::Ordering::SeqCst);
        self
    }

    /// Tests on a platform where the relay is off by default turn it on.
    #[cfg(any(test, feature = "test-support"))]
    pub fn serve_for_tests(&self) {
        self.enabled
            .store(true, std::sync::atomic::Ordering::SeqCst);
        self.guide_platform
            .store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// host_status.computerUsePermissionGuide (lane G and P3-U, 2026-12-01): true only while
    /// this host serves the relay on a guide platform (macOS) AND the attached desktop listed
    /// "permission_guide", like screenRelayReady. The desktop lists it from its own platform
    /// and packaging, without waiting for this flag. Attach and detach wake host_status.
    pub fn serves_permission_guide(&self) -> bool {
        self.serves()
            && self
                .guide_platform
                .load(std::sync::atomic::Ordering::SeqCst)
            && self
                .state
                .lock()
                .unwrap()
                .current
                .as_ref()
                .is_some_and(|a| a.caps.guide)
    }

    /// The credential, for host.json only.
    pub fn credential_for_host_json(&self) -> &str {
        &self.credential
    }

    /// This machine's environment id (its device id), once known.
    pub fn set_environment(&self, environment: String) {
        let _ = self.environment.set(environment);
    }

    /// Checks an attach frame as it arrived, before it is parsed: the credential first (a
    /// missing, malformed or wrong one is not_authorized, so nothing else is told to a caller
    /// without it), then the version (anything but 1 is version_unsupported).
    pub fn check_attach(&self, frame: &serde_json::Value) -> Result<(), AttachRefusal> {
        if !self.serves() {
            return Err(AttachRefusal::Disabled);
        }
        let authorized = frame
            .get("relayCredential")
            .and_then(serde_json::Value::as_str)
            .and_then(goat2_contracts::screen_relay::ScreenRelayCredential::new)
            .is_some_and(|c| c.verify(&self.credential));
        if !authorized {
            return Err(AttachRefusal::NotAuthorized);
        }
        if frame.get("version").and_then(serde_json::Value::as_u64)
            != Some(u64::from(SCREEN_RELAY_VERSION))
        {
            return Err(AttachRefusal::VersionUnsupported);
        }
        Ok(())
    }

    /// Makes this connection the attached relay (after [Self::check_attach] and a full parse);
    /// an older attachment is replaced (see [Attachment]'s drop). Returns this attachment's
    /// number, which the connection passes back with replies, events and its detach.
    pub fn attach(&self, epoch: ScreenRelayEpoch, sink: RelaySink) -> u64 {
        self.attach_with(epoch, sink, false)
    }

    /// [Self::attach], recording whether the desktop listed "permission_guide" (C5-44); a guide
    /// is only ever sent to an attachment that did.
    pub fn attach_with(&self, epoch: ScreenRelayEpoch, sink: RelaySink, guide: bool) -> u64 {
        self.attach_with_caps(epoch, sink, guide, false)
    }

    /// [Self::attach_with], also recording whether the desktop listed [BLOCKED_HOSTS_CAPABILITY].
    pub fn attach_with_caps(
        &self,
        epoch: ScreenRelayEpoch,
        sink: RelaySink,
        guide: bool,
        blocked_hosts: bool,
    ) -> u64 {
        self.attach_with_tab_availability(epoch, sink, guide, blocked_hosts, true)
    }

    /// [Self::attach_with_caps], also recording whether the desktop can currently host or bootstrap browser tabs (#7090).
    pub fn attach_with_tab_availability(
        &self,
        epoch: ScreenRelayEpoch,
        sink: RelaySink,
        guide: bool,
        blocked_hosts: bool,
        tabs_available: bool,
    ) -> u64 {
        self.attach_desktop(
            epoch,
            sink,
            DesktopCaps {
                guide,
                blocked_hosts,
                tabs_available,
                tab_list: false,
                tabs_listed: false,
                capture_redaction: false,
                field_writes: false,
                holds: false,
            },
        )
    }

    /// [Self::attach] with everything the attach listed. A new desktop process closes the tabs of the one before it,
    /// and a desktop that lists its tabs starts doing so ([tab_list]).
    pub fn attach_desktop(
        &self,
        epoch: ScreenRelayEpoch,
        sink: RelaySink,
        caps: DesktopCaps,
    ) -> u64 {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        self.begin_list(&mut state, &epoch, caps.tab_list);
        if state.current.is_some() {
            self.unknown_owners(&mut state);
        }
        state.attach_count += 1;
        let seq = state.attach_count;
        // Settled under the lock (Attachment's drop): a deadline racing this replacement sees
        // either the request still pending or its NotSent already sent.
        drop(state.current.replace(Attachment {
            seq,
            epoch,
            next_request: 0,
            sink,
            pending: HashMap::new(),
            caps,
            open_guides: VecDeque::new(),
        }));
        // Track 6A-2: a capable desktop gets the current policy before any request (its floor reset with this attach).
        if caps.blocked_hosts
            && let Some(current) = state.current.as_ref()
            && !self.queue_policy(current, self.browser_policy())
        {
            drop(state.current.take());
            self.unknown_owners(&mut state);
        }
        drop(state);
        self.attach_signal.notify_one();
        self.changed();
        seq
    }

    /// Updates capabilities on the existing attachment `seq` in place when the same desktop process
    /// re-announces capabilities on the same connection (`epoch` matches), preserving pending requests,
    /// live tab owners and open permission guides without tearing down or poisoning the attachment (#7090).
    /// Returns `false` if `seq` is no longer the current attachment or `epoch` differs.
    pub fn update_attachment_caps(
        &self,
        seq: u64,
        epoch: &ScreenRelayEpoch,
        guide: bool,
        blocked_hosts: bool,
        tabs_available: bool,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = state
            .current
            .as_mut()
            .filter(|a| a.seq == seq && a.epoch == *epoch)
        else {
            return false;
        };
        let became_policy_capable = !current.caps.blocked_hosts && blocked_hosts;
        let updated = DesktopCaps {
            guide,
            blocked_hosts,
            tabs_available,
            ..current.caps
        };
        let changed = current.caps != updated;
        current.caps = updated;
        if became_policy_capable
            && let Some(live) = state.current.as_ref()
            && !self.queue_policy(live, self.browser_policy())
        {
            drop(state.current.take());
            self.unknown_owners(&mut state);
        }
        drop(state);
        if changed {
            if !blocked_hosts {
                self.attach_signal.notify_one();
            }
            self.changed();
        }
        true
    }

    /// The connection with this attachment closed.
    pub fn detach(&self, seq: u64) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.current.as_ref().is_some_and(|a| a.seq == seq) {
            // Settled under the lock, like a replacement.
            drop(state.current.take());
            self.unknown_owners(&mut state);
            drop(state);
            self.changed();
        }
    }

    pub fn is_attached(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .current
            .is_some()
    }

    /// True while a desktop is attached AND has not advertised [TABS_UNAVAILABLE_CAPABILITY] (#7090).
    pub fn tabs_available(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .current
            .as_ref()
            .is_some_and(|a| a.caps.tabs_available)
    }

    /// This relay's owner sequence lifetime, stable across desktop reattachments.
    pub fn owner_epoch(&self) -> &str {
        &self.start
    }

    pub(super) fn publish_owner(
        &self,
        state: &mut State,
        tab_ref: ScreenTabRef,
        owner: BrowserTabOwner,
        closed: bool,
        controller: Option<&ScreenTabController>,
        _metadata: Option<(&str, &str)>,
    ) {
        let key = tab_key(&tab_ref);
        if !closed && !state.owners.contains_key(&key) && state.owners.len() >= TABS_KEPT {
            // Once a live record can no longer be retained, the host cannot attest to the
            // complete set. Fence all records for this host lifetime rather than guess.
            state.owners_poisoned = true;
            self.unknown_owners(state);
            let (tabs, headless) = (&state.tabs, &state.list.headless);
            state
                .owners
                .retain(|key, _| tabs.contains_key(key) || headless.contains(key));
        }
        let owner = if state.owners_poisoned {
            BrowserTabOwner::Indeterminate
        } else {
            owner
        };
        // Future controller strings are not retained (they can be arbitrarily large); every
        // such report advances the sequence while remaining fail-closed.
        let future = matches!(controller, Some(ScreenTabController::Unknown(_)));
        let human_report = matches!(controller, Some(ScreenTabController::Human));
        let controller = controller
            .filter(|value| !matches!(value, ScreenTabController::Unknown(_)))
            .cloned();
        // Never retain page metadata: the desktop cannot yet prove all frame secrets were read.
        let (title, url) = (None, None);
        if let Some(old) = state.owners.get(&key) {
            if tab_ref.generation < old.tab_ref.generation
                || (old.closed && tab_ref.generation == old.tab_ref.generation)
            {
                return;
            }
            if old.tab_ref.generation == tab_ref.generation
                && old.owner == owner
                && old.closed == closed
                && old.controller == controller
                && old.title == title
                && old.url == url
                && !future
                && !human_report
            {
                return;
            }
        }
        state.owner_sequence += 1;
        let record = TabOwner {
            tab_ref,
            owner,
            sequence: state.owner_sequence,
            closed,
            controller,
            title,
            url,
        };
        if (closed
            || matches!(
                record.owner,
                BrowserTabOwner::Person | BrowserTabOwner::Indeterminate
            ))
            && let Some(signal) = self.live_frames_signal.get()
        {
            signal.bump();
        }
        if closed {
            let _ = self.owners_tx.send(record);
            state.owners.remove(&key);
            state.list.headless.remove(&key);
        } else {
            state.owners.insert(key, record.clone());
            let _ = self.owners_tx.send(record);
        }
    }

    pub(super) fn unknown_owners(&self, state: &mut State) {
        // A headless tab is in another browser: a desktop that goes away changes nothing about it.
        let live: Vec<_> = state
            .owners
            .iter()
            .filter(|(key, entry)| !entry.closed && !state.list.headless.contains(*key))
            .map(|(_, entry)| entry.tab_ref.clone())
            .collect();
        for tab in live {
            self.publish_owner(
                state,
                tab,
                BrowserTabOwner::Indeterminate,
                false,
                None,
                None,
            );
        }
    }

    /// Subscribes to all desktop tab ownership/close transitions host-wide.
    pub fn subscribe_owners(&self) -> tokio::sync::broadcast::Receiver<TabOwner> {
        self.owners_tx.subscribe()
    }

    /// Atomically subscribe and get the current records for a thread.
    pub fn watch_owners(
        &self,
        thread: &ThreadId,
    ) -> (Vec<TabOwner>, tokio::sync::broadcast::Receiver<TabOwner>) {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let rx = self.owners_tx.subscribe();
        (self.thread_records(&state, thread, |_| true), rx)
    }

    /// An answer from the connection with attachment seq. An answer from another connection, for
    /// an id never written or already settled, or after the request's deadline is dropped.
    /// Returns whether it was taken.
    pub fn reply(&self, seq: u64, id: &ScreenRelayRequestId, outcome: ScreenTabOutcome) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = state.current.as_mut().filter(|a| a.seq == seq) else {
            return false;
        };
        match current.pending.get(id.as_str()) {
            Some(p) if p.kind == Kind::Tab && p.written && Instant::now() < p.deadline => {}
            _ => return false,
        }
        let Some(pending) = current.pending.remove(id.as_str()) else {
            return false;
        };

        // A receipt for another request id cannot vouch for this one: treat the answer as
        // unknown (possibly landed).
        let receipt = match &outcome {
            ScreenTabOutcome::Ok { receipt, .. } | ScreenTabOutcome::Refused { receipt, .. } => {
                receipt.as_ref()
            }
            _ => None,
        };
        let outcome = if receipt.is_some_and(|r| r.request_id.as_str() != pending.receipt_for) {
            ScreenTabOutcome::Unknown {
                reason: goat2_contracts::screen_relay::ScreenTabUnknownReason::NotInLedger,
            }
        } else {
            outcome
        };
        pending.answer.send(Answer::Outcome(outcome)).is_ok()
    }

    /// A permission guide answer from the connection with attachment seq; the same rules as
    /// [Self::reply] (another connection, an id never written, settled, past its deadline, or
    /// a tab request's id: dropped).
    pub fn guide_reply(
        &self,
        seq: u64,
        id: &ScreenRelayRequestId,
        outcome: PermissionGuideOutcome,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = state.current.as_mut().filter(|a| a.seq == seq) else {
            return false;
        };
        match current.pending.get(id.as_str()) {
            Some(p) if p.kind == Kind::Guide && p.written && Instant::now() < p.deadline => {}
            _ => return false,
        }
        let Some(pending) = current.pending.remove(id.as_str()) else {
            return false;
        };
        pending.answer.send(Answer::Guide(outcome)).is_ok()
    }

    /// Ask the attached desktop to show the macOS permission guide (C5-44). Only an attachment
    /// that listed "permission_guide" gets the frame; it carries budgetMs and deadlineAtMs and
    /// follows the tab requests' send rules ([WriteGate]). A guide that may be open (see
    /// [GuideSend::open_id]) is remembered so [Self::close_permission_guide] can close it.
    pub async fn show_permission_guide(
        &self,
        permission: PermissionGuidePermission,
        target: PermissionGuideTarget,
        deadline: Instant,
    ) -> GuideSend {
        // Only a host that serves the guide (macOS, relay on; v1 cua.ts:48 gated on macOS too).
        if !self.serves()
            || !self
                .guide_platform
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return GuideSend::Unavailable;
        }
        let mut minted = None;
        let queued = self
            .queue_and_wait(
                deadline,
                None,
                None,
                Kind::Guide,
                |state| {
                    state
                        .current
                        .as_ref()
                        .is_some_and(|c| !c.caps.guide)
                        .then_some(())
                },
                |id, seq| {
                    minted = Some((id.as_str().to_owned(), seq));
                    HostFrame::ShowPermissionGuide {
                        id,
                        budget_ms: 0,
                        deadline_at_ms: 0,
                        permission,
                        target,
                    }
                },
            )
            .await;
        let seq = minted.as_ref().map(|(_, seq)| *seq);
        let sent = match (queued, minted.map(|(id, _)| id)) {
            (Err(()), _) | (Ok(Queued::Unavailable), _) | (_, None) => GuideSend::Unavailable,
            (Ok(Queued::NotSent | Queued::Answer(Answer::NotSent)), _) => GuideSend::NotSent,
            (Ok(Queued::Answer(Answer::Guide(outcome))), Some(id)) => {
                GuideSend::Answered { id, outcome }
            }
            // A tab answer never settles a guide (guide_reply checks the kind).
            (Ok(Queued::NoAnswer | Queued::Answer(Answer::Outcome(_))), Some(id)) => {
                GuideSend::NoAnswer { id }
            }
        };
        if let (Some(id), Some(seq)) = (sent.open_id(), seq) {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let mut failed = false;
            if let Some(current) = state.current.as_mut().filter(|a| a.seq == seq) {
                current.open_guides.push_back(id.to_owned());
                // Past the bound the oldest is closed, never just forgotten.
                while current.open_guides.len() > GUIDES_KEPT {
                    if let Some(oldest) = current.open_guides.pop_front()
                        && !self.queue_close(current, &oldest)
                    {
                        failed = true;
                        break;
                    }
                }
            }
            if failed {
                drop(state.current.take());
                self.unknown_owners(&mut state);
                drop(state);
                self.changed();
            }
        }
        sent
    }

    /// Close a guide [Self::show_permission_guide] may have opened (ClosePermissionGuide; no
    /// answer). Sent only to the attachment that showed it and only once; a guide whose
    /// attachment is gone, or an id it never showed, sends nothing.
    pub fn close_permission_guide(&self, id: &str) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some(current) = state.current.as_mut() else {
            return;
        };
        let Some(at) = current.open_guides.iter().position(|open| open == id) else {
            return;
        };
        current.open_guides.remove(at);
        if !self.queue_close(current, id) {
            drop(state.current.take());
            self.unknown_owners(&mut state);
            drop(state);
            self.changed();
        }
    }

    /// The id of an attachment's request number `n`.
    pub(super) fn request_id(&self, current: &Attachment, n: u64) -> Option<ScreenRelayRequestId> {
        ScreenRelayRequestId::new(format!(
            "{}.host{}-{}:{n}",
            current.epoch.as_str(),
            self.start,
            current.seq,
        ))
    }

    /// Queues one ClosePermissionGuide for the attachment (called under the state lock).
    pub(super) fn queue_close(&self, current: &Attachment, id: &str) -> bool {
        let Some(id) = ScreenRelayRequestId::new(id.to_owned()) else {
            return true;
        };
        let gate = WriteGate {
            state: Arc::downgrade(&self.state),
            seq: current.seq,
            id: None,
        };
        (current.sink)(HostFrame::ClosePermissionGuide { id }, gate)
    }

    /// Queue one request frame for the attached desktop and wait for its answer until
    /// deadline. refuse runs under the lock that admits the send and may refuse it before
    /// anything is queued (Err). make builds the frame from the minted id; the gate stamps its
    /// budget when the writer admits it.
    #[allow(clippy::too_many_arguments)] // reason: one request deadline, tab, receipt, kind and its refuse and make closures
    pub(super) async fn queue_and_wait<E>(
        &self,
        deadline: Instant,
        tab: Option<ScreenTabRef>,
        receipt_for: Option<String>,
        kind: Kind,
        refuse: impl FnOnce(&mut State) -> Option<E>,
        make: impl FnOnce(ScreenRelayRequestId, u64) -> HostFrame,
    ) -> Result<Queued, E> {
        let (mut answer, guard) = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(refused) = refuse(&mut state) {
                return Err(refused);
            }
            if Instant::now() >= deadline {
                return Ok(Queued::NotSent);
            }
            let Some(current) = state.current.as_mut() else {
                return Ok(Queued::Unavailable);
            };
            if current.next_request >= SEQ_MAX {
                return Ok(Queued::Unavailable);
            }
            current.next_request += 1;
            let Some(id) = self.request_id(current, current.next_request) else {
                return Ok(Queued::Unavailable);
            };
            let (tx, rx) = oneshot::channel();
            current.pending.insert(
                id.as_str().to_owned(),
                Pending {
                    kind,
                    answer: tx,
                    deadline,
                    written: false,
                    tab,
                    receipt_for: receipt_for.unwrap_or_else(|| id.as_str().to_owned()),
                    grant: super::super::admission::current(),
                },
            );
            let gate = WriteGate {
                state: Arc::downgrade(&self.state),
                seq: current.seq,
                id: Some(id.as_str().to_owned()),
            };
            let key = id.as_str().to_owned();
            if !(current.sink)(make(id, current.seq), gate) {
                // The connection is gone before the frame was queued: nothing was sent.
                current.pending.remove(&key);
                // Settled under the lock, like a replacement.
                drop(state.current.take());
                self.unknown_owners(&mut state);
                drop(state);
                self.changed();
                return Ok(Queued::Unavailable);
            }
            let guard = PendingGuard {
                relay: self,
                seq: current.seq,
                id: key,
            };
            (rx, guard)
        };
        let settled: Result<Answer, ()> = match tokio::time::timeout_at(deadline, &mut answer).await
        {
            Ok(answered) => answered.map_err(|_| ()),
            // Deadline: take the request off the attachment. If it was already gone, whoever
            // removed it (a replacement, the gate, a reply) settled it under the same lock.
            Err(_) => match guard.take() {
                Some(false) => return Ok(Queued::NotSent),
                Some(true) => return Ok(Queued::NoAnswer),
                None => answer.try_recv().map_err(|_| ()),
            },
        };
        Ok(match settled {
            Ok(answer) => Queued::Answer(answer),
            // Replaced or closed after it was written.
            Err(()) => Queued::NoAnswer,
        })
    }

    /// A tab event from the connection with attachment seq. An event whose tab is not the
    /// named thread's is dropped; otherwise the relay learns the tab's newest generation and
    /// whether it closed, so later requests for an older or closed one are refused before
    /// anything is sent.
    pub fn event(
        &self,
        seq: u64,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: &ScreenTabRef,
        kind: &ScreenTabEventKind,
        reset: Option<&ScreenTabReset>,
    ) -> bool {
        self.event_with_controller(seq, thread_key, tab_ref, kind, reset, None)
    }

    pub fn event_with_controller(
        &self,
        seq: u64,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: &ScreenTabRef,
        kind: &ScreenTabEventKind,
        reset: Option<&ScreenTabReset>,
        controller: Option<&ScreenTabController>,
    ) -> bool {
        self.event_with_metadata(seq, thread_key, tab_ref, kind, reset, controller, None)
    }

    #[allow(clippy::too_many_arguments)] // reason: the fields of one tab event as its relay frame carries them
    pub fn event_with_metadata(
        &self,
        seq: u64,
        thread_key: &ScreenRelayThreadKey,
        tab_ref: &ScreenTabRef,
        kind: &ScreenTabEventKind,
        reset: Option<&ScreenTabReset>,
        controller: Option<&ScreenTabController>,
        metadata: Option<(&str, &str)>,
    ) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.current.as_ref().is_none_or(|a| a.seq != seq)
            || tab_ref.thread_id.as_str() != thread_key.as_str()
        {
            return false;
        }
        if matches!(kind, ScreenTabEventKind::State) {
            // Closed generations and stale events must not resurrect an owner after its
            // closing record was removed from the live owner table.
            if state.refusal(tab_ref).is_some() {
                return true;
            }
            let closed = matches!(reset, Some(ScreenTabReset::Closed));
            state.learn(tab_ref, closed);
            state.name_tab(tab_ref);
            let owner = match controller {
                Some(ScreenTabController::Agent) if !closed => BrowserTabOwner::Agent,
                Some(ScreenTabController::Human) if !closed => BrowserTabOwner::Person,
                _ => BrowserTabOwner::Indeterminate,
            };
            self.publish_owner(
                &mut state,
                tab_ref.clone(),
                owner,
                closed,
                controller,
                metadata,
            );
        }
        true
    }
}
