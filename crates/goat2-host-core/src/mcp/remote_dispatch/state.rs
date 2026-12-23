//! Persisted dispatch state: origin and launch bindings, launch, organize and UI receipts, and the
//! remote cancel queue.
//!
//! Split out of `remote_dispatch.rs` (PART_HOT W3 slice 6); items keep their `remote_dispatch::` paths.

use super::*;

pub use goat2_host_peer::framing::{
    CANCEL_RETRY_FIRST_MS, CANCEL_RETRY_MAX_MS, CANCEL_RETRY_TICK, DispatchedThread, LaunchReceipt,
    LocalLaunchBinding, PendingCancel, RemoteOriginBinding, cancel_retry_at, receipt_pending,
};

/// The sender's receipt of a keyed launch on another machine (lane AT, PR 2 review r2). Its
/// fingerprint is every argument but the key, attachment paths included: a retry with other
/// arguments (other paths, or none) is a mismatch, and a finished launch answers again before its
/// files are read, so a file changed or gone since does not matter. The owner checks the bytes it
/// staged against its own receipt.
pub struct SentLaunch {
    pub(super) key: String,
    pub(super) fingerprint: String,
    pub(super) _guard: crate::mcp::agent_attachments::KeyGuard,
}

impl SentLaunch {
    /// `Ok(None)` without a key; `Err` is the answer: a mismatch, a busy key or the first answer.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub fn check(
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
    pub fn check_in(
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
    pub fn pending(&self, host: &Host) -> bool {
        let receipts = &host.inner.mesh.remote_dispatch().state;
        let state = receipts.lock().unwrap_or_else(|p| p.into_inner());
        state.persisted.launch_receipts.contains_key(&self.key)
    }

    /// Reserved on disk before anything leaves for the peer; storage that cannot be written
    /// refuses the call.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub fn reserve(&self, host: &Host) -> Result<(), SurfaceResult> {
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
    pub fn record(&self, host: &Host, result: &SurfaceResult) {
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
    pub fn pinned(
        sent: Option<&Self>,
        host: &Host,
        selection: Option<goat2_contracts::ModelSelection>,
    ) -> Result<Option<goat2_contracts::ModelSelection>, SurfaceResult> {
        Self::pin_field(sent, host, "modelSelection", selection)
    }

    /// Pins whether this launch left the account to the peer, and the provider it named. Decided after the handshake,
    /// because only then it is known whether the peer can choose; a retry sends what the first attempt sent.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub fn pin_account_choice(
        sent: Option<&Self>,
        host: &Host,
        selector: Option<goat2_contracts::AccountSelector>,
    ) -> Result<Option<goat2_contracts::AccountSelector>, SurfaceResult> {
        #[derive(Serialize, serde::Deserialize)]
        struct Choice {
            selector: Option<goat2_contracts::AccountSelector>,
        }
        let choice = Self::pin_field(sent, host, "accountChoice", Some(Choice { selector }))?;
        Ok(choice.and_then(|choice| choice.selector))
    }

    /// Returns any `workspaceStrategy` already pinned on this pending keyed launch reservation.
    pub fn pinned_workspace_strategy(&self, host: &Host) -> Option<WorkspaceStrategy> {
        let state = host
            .inner
            .mesh
            .remote_dispatch()
            .state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        state
            .persisted
            .launch_receipts
            .get(&self.key)
            .filter(|r| receipt_pending(r))
            .and_then(|r| r.response.get("workspaceStrategy"))
            .and_then(|v| serde_json::from_value(v.clone()).ok())
    }

    /// Pins the resolved (possibly auto-inferred) `workspaceStrategy` on a pending keyed launch
    /// so retries with the same `clientRequestId` replay identical arguments even if the caller's
    /// local branch or remotes change.
    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    pub fn pin_workspace_strategy(
        sent: Option<&Self>,
        host: &Host,
        strategy: Option<WorkspaceStrategy>,
    ) -> Result<Option<WorkspaceStrategy>, SurfaceResult> {
        Self::pin_field(sent, host, "workspaceStrategy", strategy)
    }

    #[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
    fn pin_field<T: Serialize + serde::de::DeserializeOwned>(
        sent: Option<&Self>,
        host: &Host,
        field: &str,
        value: Option<T>,
    ) -> Result<Option<T>, SurfaceResult> {
        let dispatch = host.inner.mesh.remote_dispatch();
        let mut state = dispatch.state.lock().unwrap_or_else(|p| p.into_inner());
        let key = sent.map(|s| s.key.as_str()).unwrap_or_default();
        let Some(pending) =
            (state.persisted.launch_receipts.get_mut(key)).filter(|r| receipt_pending(r))
        else {
            return Ok(value);
        };
        let before = pending.response.clone();
        let pinned = (before.get(field)).and_then(|v| serde_json::from_value(v.clone()).ok());
        match (pinned, &value) {
            (Some(pinned), _) => return Ok(Some(pinned)),
            (None, None) => return Ok(None),
            (None, Some(chosen)) => pending.response[field] = json!(chosen),
        }
        let Err(error) = dispatch.persist_checked(&state.persisted) else {
            return Ok(value);
        };
        if let Some(receipt) = state.persisted.launch_receipts.get_mut(key) {
            receipt.response = before;
        }
        tracing::warn!(%error, field, "keyed remote launch field not pinned");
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
    pub fn pin_digest(&self, host: &Host, digest: &str) -> Result<(), SurfaceResult> {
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
