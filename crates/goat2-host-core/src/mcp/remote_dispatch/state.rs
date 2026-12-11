//! Persisted dispatch state: origin and launch bindings, launch, organize and UI receipts, and the
//! remote cancel queue.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteOriginBinding {
    pub thread_id: ThreadId,
    /// Authenticated Pen node id of the launching peer (from `ws/peer.rs` `Peer`).
    pub origin_peer_node_id: String,
    pub origin_peer_name: String,
    pub origin_thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_thread_title: Option<String>,
    pub correlation_id: String,
    pub notify_on_completion: bool,
    pub report_delivery: ReportDeliveryMode,
    pub work_kind: RemoteWorkKind,
    pub runtime_mode_ceiling: RuntimeMode,
    pub next_report_seq: u64,
    #[serde(default)]
    pub report_receipts: HashMap<String, OriginReportReceipt>,
    pub created_at: String,
    /// Log seq of the remote thread through which every question and `RunFinished` has been handled (its
    /// wake delivered, refused by the origin, or given up after
    /// [COMPLETION_WAKE_DEADLINE]). A restart resumes the watcher here, so a completion the origin
    /// never received is delivered again (the origin dedupes on `remote-complete:{corr}:{run}`).
    #[serde(default)]
    pub completion_seq: Option<u64>,
    /// The launching peer vouched that the launch came from its person's own unrestricted
    /// thread (`launch_thread.personalOrigin`, [goat2_host_peer::peer::MESH_CAP_REMOTE_DISPATCH_PERSONAL_ORIGIN]).
    /// Absent (older peers, bindings written before it existed) = false: the person's composer
    /// `@mention`s never reach the thread
    /// ([crate::bot::capabilities::remote_launch_is_the_only_context_boundary]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub personal_origin: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalLaunchBinding {
    pub thread_id: ThreadId,
    pub launcher_thread_id: ThreadId,
    pub correlation_id: String,
    pub notify_on_completion: bool,
    pub report_delivery: ReportDeliveryMode,
    pub next_report_seq: u64,
    #[serde(default)]
    pub report_receipts: HashMap<String, OriginReportReceipt>,
    pub created_at: String,
    /// Log seq of the launched thread through which every `RunFinished` has been handled (its
    /// wake appended to the launcher, or the launcher gone). A restart resumes the watcher here,
    /// as [RemoteOriginBinding::completion_seq] does, so a run that ended while this host was
    /// stopping (or that the restart settled) still wakes the launcher once.
    #[serde(default)]
    pub completion_seq: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DispatchedThread {
    pub correlation_id: String,
    pub origin_thread_id: ThreadId,
    pub remote_peer_node_id: String,
    pub remote_peer_name: String,
    pub remote_thread_id: Option<ThreadId>,
    /// The device id the peer's verified mesh hello named at launch (absent on records written
    /// before it existed: those map their Pen node through the bindings).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_device_id: Option<String>,
    pub work_kind: RemoteWorkKind,
    pub notify_on_completion: bool,
    pub report_delivery: ReportDeliveryMode,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchReceipt {
    pub fingerprint: String,
    pub response: Value,
    /// Digest of the launch's attachment manifest (lane AT): a retry with other files is a mismatch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<String>,
}

/// A digest of an ordered attachment manifest (name, size, SHA-256); `None` without files.
pub fn manifest_digest(
    manifest: &[goat2_host_peer::rpc::AgentAttachmentManifestEntry],
) -> Option<String> {
    if manifest.is_empty() {
        return None;
    }
    let mut text = String::new();
    for m in manifest {
        text.push_str(&format!(
            "{}
{}
{}
",
            m.name, m.size_bytes, m.sha256
        ));
    }
    Some(
        Sha256::digest(text.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// Whether a stored launch receipt is only a reservation (its launch may not have finished).
pub fn receipt_pending(receipt: &LaunchReceipt) -> bool {
    receipt.response.get("pending").is_some()
}

/// The fingerprint of a launch's arguments, the key left out (attachment paths are in it).
pub fn args_fingerprint<T: Serialize>(unkeyed: &T) -> String {
    let json = serde_json::to_string(unkeyed).unwrap_or_default();
    Sha256::digest(json.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The sender's receipt of a keyed launch on another machine (lane AT, PR 2 review r2). Its
/// fingerprint is every argument but the key, attachment paths included: a retry with other
/// arguments (other paths, or none) is a mismatch, and a finished launch answers again before its
/// files are read, so a file changed or gone since does not matter. The owner checks the bytes it
/// staged against its own receipt.
pub(super) struct SentLaunch {
    pub(super) key: String,
    pub(super) fingerprint: String,
    pub(super) _guard: crate::mcp::agent_attachments::KeyGuard,
}

impl SentLaunch {
    /// `Ok(None)` without a key; `Err` is the answer: a mismatch, a busy key or the first answer.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub(super) fn check(
        host: &Host,
        caller: &Caller,
        client_request_id: Option<&str>,
        fingerprint: String,
    ) -> Result<Option<Self>, SurfaceResult> {
        Self::check_in(host, "sent", caller, client_request_id, fingerprint)
    }

    /// [SentLaunch::check] for another keyed call of this machine to another (`namespace` keeps
    /// their keys apart: `pull`, `push` for artifacts).
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub(crate) fn check_in(
        host: &Host,
        namespace: &str,
        caller: &Caller,
        client_request_id: Option<&str>,
        fingerprint: String,
    ) -> Result<Option<Self>, SurfaceResult> {
        let Some(k) = client_request_id else {
            return Ok(None);
        };
        let key = format!("{namespace}:{}:{k}", caller.thread_id);
        let guard = crate::mcp::agent_attachments::guard(host, &key)?;
        let state = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(existing) = state.persisted.launch_receipts.get(&key) {
            if existing.fingerprint != fingerprint {
                return Err(SurfaceResult::err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId already used with different launch arguments",
                    false,
                ));
            }
            if !receipt_pending(existing) {
                let mut value = existing.response.clone();
                if let Some(obj) = value.as_object_mut() {
                    obj.insert("deduplicated".to_owned(), json!(true));
                }
                return Err(SurfaceResult::ok(value));
            }
        }
        Ok(Some(Self {
            key,
            fingerprint,
            _guard: guard,
        }))
    }

    /// An earlier attempt's reservation (its answer was lost): a retry finishes it as it was sent.
    pub(super) fn pending(&self, host: &Host) -> bool {
        let receipts = &host.inner.mesh.remote_dispatch().state;
        let state = receipts.lock().unwrap_or_else(|p| p.into_inner());
        state.persisted.launch_receipts.contains_key(&self.key)
    }

    /// Reserved on disk before anything leaves for the peer; storage that cannot be written
    /// refuses the call.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub(super) fn reserve(&self, host: &Host) -> Result<(), SurfaceResult> {
        let mut state = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if state.persisted.launch_receipts.contains_key(&self.key) {
            return Ok(());
        }
        state.persisted.launch_receipts.insert(
            self.key.clone(),
            LaunchReceipt {
                fingerprint: self.fingerprint.clone(),
                response: json!({ "pending": true }),
                attachments: None,
            },
        );
        if let Err(error) = host
            .inner
            .mesh
            .remote_dispatch()
            .persist_checked(&state.persisted)
        {
            state.persisted.launch_receipts.remove(&self.key);
            tracing::warn!(%error, "keyed remote launch not recorded");
            return Err(SurfaceResult::err(
                ErrorCode::Unavailable,
                "not_available",
                "This machine could not record the launch, so nothing was sent; try again.",
                true,
            ));
        }
        Ok(())
    }

    /// A launch that went through is final; any other answer leaves the reservation, so only the
    /// same arguments may try again.
    pub(super) fn record(&self, host: &Host, result: &SurfaceResult) {
        let SurfaceResult::Ok { value, .. } = result else {
            return;
        };
        let mut response = value.clone();
        if let Some(obj) = response.as_object_mut() {
            obj.remove("deduplicated");
        }
        let mut state = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state.persisted.launch_receipts.insert(
            self.key.clone(),
            LaunchReceipt {
                fingerprint: self.fingerprint.clone(),
                response,
                attachments: None,
            },
        );
        if let Err(error) = host
            .inner
            .mesh
            .remote_dispatch()
            .persist_checked(&state.persisted)
        {
            tracing::warn!(%error, "keyed remote launch answer not recorded");
        }
    }

    /// The selection a keyed launch sends (P4-F review r1, r2): the first attempt's is pinned on disk
    /// with the reservation and every retry resends it; one that cannot be written sends nothing.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub(super) fn pinned(
        sent: Option<&Self>,
        host: &Host,
        selection: Option<goat2_contracts::ModelSelection>,
    ) -> Result<Option<goat2_contracts::ModelSelection>, SurfaceResult> {
        let dispatch = host.inner.mesh.remote_dispatch();
        let mut state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let key = sent.map(|s| s.key.as_str()).unwrap_or_default();
        let Some(pending) =
            (state.persisted.launch_receipts.get_mut(key)).filter(|r| receipt_pending(r))
        else {
            return Ok(selection);
        };
        let before = pending.response.clone();
        let pinned =
            (before.get("modelSelection")).and_then(|v| serde_json::from_value(v.clone()).ok());
        match (pinned, &selection) {
            (Some(pinned), _) => return Ok(Some(pinned)),
            (None, None) => return Ok(None),
            (None, Some(chosen)) => pending.response["modelSelection"] = json!(chosen),
        }
        let Err(error) = dispatch.persist_checked(&state.persisted) else {
            return Ok(selection);
        };
        if let Some(receipt) = state.persisted.launch_receipts.get_mut(key) {
            receipt.response = before;
        }
        tracing::warn!(%error, "keyed remote launch selection not pinned");
        Err(SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "This machine could not record the launch, so nothing was sent; try again.",
            true,
        ))
    }

    /// Pins the content a reserved transfer moves (artifacts, PR 4 review r1): the first attempt's
    /// digest is kept with the reservation, and a retry of the key whose file now holds other bytes
    /// is refused rather than moving them.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub(crate) fn pin_digest(&self, host: &Host, digest: &str) -> Result<(), SurfaceResult> {
        let mut state = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let Some(receipt) = state
            .persisted
            .launch_receipts
            .get_mut(&self.key)
            .filter(|r| receipt_pending(r))
        else {
            return Ok(());
        };
        match receipt.attachments.as_deref() {
            Some(pinned) if pinned == digest => Ok(()),
            Some(_) => Err(SurfaceResult::err(
                ErrorCode::Conflict,
                "idempotency_conflict",
                "the file changed since this clientRequestId was first used; use a new clientRequestId",
                false,
            )),
            None => {
                receipt.attachments = Some(digest.to_owned());
                // Only a pin on disk counts: one that could not be written is taken back, so a
                // retry pins again (PR 4 review r2).
                match host
                    .inner
                    .mesh
                    .remote_dispatch()
                    .persist_checked(&state.persisted)
                {
                    Ok(()) => Ok(()),
                    Err(error) => {
                        if let Some(receipt) = state.persisted.launch_receipts.get_mut(&self.key) {
                            receipt.attachments = None;
                        }
                        tracing::warn!(%error, "keyed transfer not recorded");
                        Err(SurfaceResult::err(
                            ErrorCode::Unavailable,
                            "not_available",
                            "This machine could not record the transfer, so nothing was moved; try again.",
                            true,
                        ))
                    }
                }
            }
        }
    }
}

/// A cancel of a dispatched thread waiting to reach its machine ([PersistedState::pending_cancels]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingCancel {
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_by: Option<goat2_contracts::StoppedBy>,
    #[serde(default)]
    pub attempts: u32,
    /// Not tried again before this time (Unix ms).
    #[serde(default)]
    pub next_attempt_at_ms: i64,
}

/// How often the host looks at pending remote cancels.
pub const CANCEL_RETRY_TICK: Duration = Duration::from_secs(30);
pub(super) const CANCEL_RETRY_FIRST_MS: i64 = 30_000;
pub(super) const CANCEL_RETRY_MAX_MS: i64 = 30 * 60_000;

pub(super) fn cancel_retry_at(now_ms: i64, attempts: u32) -> i64 {
    let doubled = CANCEL_RETRY_FIRST_MS.saturating_mul(1_i64 << attempts.saturating_sub(1).min(16));
    now_ms.saturating_add(doubled.min(CANCEL_RETRY_MAX_MS))
}

/// A peer's `thread.organize` that changed (or confirmed) a thread here, kept under
/// `<peer node>:<caller thread>:organize:<clientRequestId>` so the same key answers the same
/// result across the hop and never applies twice (an unarchive in between stays).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeReceipt {
    pub(super) fingerprint: String,
    /// None while pending: reserved before the change, not yet recorded as done.
    #[serde(default)]
    pub(super) response: Option<Value>,
    /// Unix seconds when it was recorded.
    pub(super) at: i64,
}

/// Organize receipts are kept this long, and at most [MAX_ORGANIZE_RECEIPTS] of them (oldest go
/// first): the caller's own key store keeps a key for good, this only covers the hop.
pub(super) const ORGANIZE_RECEIPT_HOLD_SECS: i64 = 7 * 24 * 60 * 60;
pub(super) const MAX_ORGANIZE_RECEIPTS: usize = 2048;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PersistedState {
    #[serde(default)]
    pub origin_bindings: HashMap<String, RemoteOriginBinding>,
    #[serde(default)]
    pub local_launches: HashMap<String, LocalLaunchBinding>,
    #[serde(default)]
    pub dispatched: HashMap<String, DispatchedThread>,
    /// Cancels of dispatched threads still to reach their machine, by correlation id (a bot whose
    /// tools narrowed, lane goat2_p7_host_events S1b): retried with backoff until the peer answers.
    #[serde(default)]
    pub pending_cancels: HashMap<String, PendingCancel>,
    #[serde(default)]
    pub launch_receipts: HashMap<String, LaunchReceipt>,
    #[serde(default)]
    pub ui_launch_receipts: HashMap<String, UiLaunchReceipt>,
    #[serde(default)]
    pub organize_receipts: HashMap<String, OrganizeReceipt>,
    /// Device id -> last launch time, in Unix seconds. Independent of UI connections.
    #[serde(default)]
    pub remote_card_holds: HashMap<String, i64>,
    /// Watched thread id -> its held run end and last self-reported run ([completion_gate]).
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub completion_gates: HashMap<String, CompletionGate>,
    /// Correlation id -> the thread that waits on that launch's or dispatch's result.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub awaited_results: HashMap<String, AwaitedResult>,
    /// Dispatches whose launcher unwatched them (`thread.unwatch` with host), by correlation id:
    /// the other machine still sends their run ends, and a completed one is dropped here.
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub unwatched_dispatches: HashSet<String>,
    /// Artifact pushes this host published, by `<peer>:<caller thread>:<clientRequestId>` (lane AT
    /// PR 4 review r2): a retry of the key answers the file it published.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub artifact_puts: HashMap<String, artifact_transfer::PutReceipt>,
}

impl PersistedState {
    /// Records `entry` in the dispatch ledger. A dispatch its launcher unwatched stays unwatched
    /// when it is recorded again (a launch replayed under the same correlation).
    pub(super) fn record_dispatch(&mut self, mut entry: DispatchedThread) {
        if self.unwatched_dispatches.contains(&entry.correlation_id) {
            entry.notify_on_completion = false;
        }
        self.dispatched.insert(entry.correlation_id.clone(), entry);
    }

    /// Drops a dispatch from the ledger together with its unwatched mark.
    pub(super) fn forget_dispatch(&mut self, correlation_id: &str) {
        self.dispatched.remove(correlation_id);
        self.unwatched_dispatches.remove(correlation_id);
    }

    /// Drops unwatched marks whose dispatch the ledger no longer has.
    pub(super) fn prune_unwatched(&mut self) {
        let dispatched = &self.dispatched;
        self.unwatched_dispatches
            .retain(|correlation_id| dispatched.contains_key(correlation_id));
    }

    /// A dispatch kept under a new correlation id (the peer answered with its own): its wait on
    /// the result follows, replacing one already kept there.
    pub(super) fn rename_wait(&mut self, from: &str, to: &str) {
        if let Some(wait) = self.awaited_results.remove(from) {
            self.awaited_results.insert(to.to_owned(), wait);
        }
    }

    /// An unwatched dispatch has no wait on its result: one it holds is settled at the waiting
    /// thread's log position `seq`.
    pub(super) fn settle_unwatched_wait(&mut self, correlation_id: &str, seq: u64) {
        if self.unwatched_dispatches.contains(correlation_id)
            && let Some(wait) = self.awaited_results.get_mut(correlation_id)
            && wait.settled_seq.is_none()
        {
            wait.settled_seq = Some(seq);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiLaunchReceipt {
    pub(super) fingerprint: String,
    pub(super) reply: Option<crate::api::CommandReply>,
}
