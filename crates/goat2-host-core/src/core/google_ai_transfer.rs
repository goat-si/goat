//! The Google Workspace AI-transfer policy as this host's threads meet it. The policy itself is in
//! [goat2_host_ports::core::google_ai_transfer].

use goat2_contracts::{GoogleAiTransferPolicyState, ModelSelection, ThreadId};
use goat2_host_ports::api::{TransferCommandError, TransferStates};
use goat2_host_ports::connectors::google_ai_transfer::WORKSPACE_CONNECTORS;
use goat2_host_ports::core::google_ai_transfer::TransferPolicy;
pub use goat2_host_ports::core::google_ai_transfer::{TransferReceiver, TransferRefusal};
use goat2_host_speech::realtime::byok_vault::{parse_provider_slug, resolve_byok_api_key};
use serde_json::Value;

use super::Host;
use super::workspace_taint::WorkspaceSet;

/// The reason of a turn the policy stopped at the provider write.
pub(crate) const REFUSED_AT_SEND: &str = "Google Workspace data is no longer allowed for this AI account. Review it in Settings > Connectors, then try again.";

fn unnamed_model(receiver: &str) -> ModelSelection {
    ModelSelection {
        instance_id: receiver.into(),
        model: String::new(),
        options: None,
    }
}

impl Host {
    /// None when the host has no connector records to check against.
    fn with_transfer_policy<T>(&self, ask: impl FnOnce(&TransferPolicy<'_>) -> T) -> Option<T> {
        let keys = self.keys();
        let policy = TransferPolicy {
            connectors: self.inner.mcp.connectors()?,
            providers: &self.inner.providers,
            digest: &|value: &Value| keys.durable().map(|store| store.digest(value)),
            vendor_key: &|vendor| {
                let key =
                    resolve_byok_api_key(&self.inner.opts.data_dir, parse_provider_slug(vendor)?);
                Some(key.ok()?.expose().to_owned())
            },
        };
        Some(ask(&policy))
    }

    /// Whether every send is checked against stored consent. Without the connector records nothing can
    /// be checked: transfers are refused, and new Google connections stay closed.
    pub(super) fn enforces_google_ai_transfer(&self) -> bool {
        self.with_transfer_policy(|_| ()).is_some()
    }

    /// The AI-transfer policy of a provider instance now. None when the host cannot check it: no such
    /// instance, or no connector records.
    pub fn google_ai_transfer_state(
        &self,
        instance_id: &str,
        model: Option<&str>,
    ) -> Option<GoogleAiTransferPolicyState> {
        self.with_transfer_policy(|policy| policy.state(instance_id, model))?
    }

    /// Whether what this thread holds may go to a receiver other than its own model: a background
    /// model, or a voice or media vendor by its reserved id.
    pub fn may_send_thread_to(&self, id: &ThreadId, receiver: &ModelSelection) -> bool {
        self.thread_transfer_refusal(id, receiver).is_none()
    }

    /// [Self::may_send_thread_to] for a receiver without a model name.
    pub fn may_send_thread_to_id(&self, id: &ThreadId, receiver: &str) -> bool {
        self.may_send_thread_to(id, &unnamed_model(receiver))
    }

    /// Whether data of every Workspace app may go to a receiver, for chats whose marks are not known here.
    pub fn may_send_every_workspace_app_to_id(&self, receiver: &str) -> bool {
        let every = WORKSPACE_CONNECTORS.map(str::to_owned).into();
        let receiver = unnamed_model(receiver);
        goat2_thread_store::off_async_workers(|| {
            self.transfer_refusal_for(&every, &receiver).is_none()
        })
    }

    /// Whether what any chat here holds may go to a receiver, for text that can quote each of them.
    /// `linked` also counts the chats of other machines, whose marks are not known here.
    pub fn may_send_any_thread_to_id(&self, receiver: &str, linked: bool) -> bool {
        if self.may_send_every_workspace_app_to_id(receiver) {
            return true;
        }
        let receiver = unnamed_model(receiver);
        let allowed = |data: &WorkspaceSet| self.transfer_refusal_for(data, &receiver).is_none();
        goat2_thread_store::off_async_workers(|| {
            if linked && !crate::mcp::remote_dispatch::all_hosts_peers(self).is_empty() {
                return false;
            }
            let mut held = WorkspaceSet::new();
            self.inner.store.cards().iter().all(|card| {
                if card.machine.is_some() {
                    return true;
                }
                let Ok(data) = self.workspace_data_of(&card.id) else {
                    return false;
                };
                if data.is_subset(&held) {
                    return true;
                }
                held.extend(data);
                allowed(&held)
            })
        })
    }

    /// Differs once the answer of [Self::may_send_any_thread_to_id] can have changed. A chat restored
    /// from a Hub brings its data without a change to note, so the number of chats counts too.
    pub fn workspace_data_changes(&self) -> (u64, usize) {
        let noted = (self.inner.mcp.connectors()).map_or(0, |svc| svc.transfer_consents.changes());
        (noted, self.inner.store.card_count())
    }

    /// Forgets the consent for the apps of a server on a host whose sign-in store did not open.
    pub(crate) fn forget_server_consent(&self, server: &str) -> Result<(), String> {
        let Some(svc) = self.inner.mcp.connectors() else {
            return Ok(());
        };
        let apps = self.connectors_of_server(server).into_iter().collect();
        (svc.transfer_consents.forget_consents(&apps)).map_err(|e| e.to_string())?;
        self.stop_refused_runs();
        Ok(())
    }

    /// Whether a connector call's arguments may go to the background model that reviews it.
    pub(crate) fn may_review_call(
        &self,
        id: &ThreadId,
        server: &str,
        receiver: &ModelSelection,
    ) -> bool {
        goat2_thread_store::off_async_workers(|| {
            let Ok(mut data) = self.workspace_data_of(id) else {
                return false;
            };
            data.extend(self.connectors_of_server(server));
            self.transfer_refusal_for(&data, receiver).is_none()
        })
    }

    /// Why an app with data of these connectors may not be connected now.
    pub(super) fn connect_refusal(&self, data: &WorkspaceSet) -> Option<TransferRefusal> {
        if data.is_empty() {
            return None;
        }
        goat2_thread_store::off_async_workers(|| {
            let bots = goat2_host_ports::api::WsHost::bots(self);
            self.with_transfer_policy(|policy| policy.connect_refusal(data, &bots))
                .unwrap_or(Some(TransferRefusal::Unavailable))
        })
    }

    pub(super) fn google_ai_transfer_all(&self) -> TransferStates {
        let bots = goat2_host_ports::api::WsHost::bots(self);
        self.with_transfer_policy(|policy| policy.states(&bots))
            .unwrap_or_default()
    }

    /// Why data of these connectors may not go to the selected provider now. Ordinary content (an
    /// empty set) is never refused and reads nothing.
    pub fn transfer_refusal_for(
        &self,
        data: &WorkspaceSet,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        if data.is_empty() {
            return None;
        }
        self.with_transfer_policy(|policy| policy.refusal(data, selection))
            .unwrap_or(Some(TransferRefusal::Unavailable))
    }

    /// Why the thread's content may not go to the selected provider now. A side chat also sends its
    /// parent's text on every turn, so the parent's data counts and is recorded once allowed.
    pub(crate) fn thread_transfer_refusal(
        &self,
        id: &ThreadId,
        selection: &ModelSelection,
    ) -> Option<TransferRefusal> {
        goat2_thread_store::off_async_workers(|| {
            let Ok(own) = self.workspace_data_of(id) else {
                return Some(TransferRefusal::Unavailable);
            };
            let parent = self.inner.store.card(id).and_then(|card| card.side_chat_of);
            let Ok(incoming) = self.inherited_workspace_data(&parent) else {
                return Some(TransferRefusal::Unavailable);
            };
            let incoming: WorkspaceSet = incoming.into_iter().collect();
            let all = own.union(&incoming).cloned().collect();
            self.transfer_refusal_for(&all, selection).or_else(|| {
                self.note_workspace_data(id, &incoming)
                    .is_err()
                    .then_some(TransferRefusal::Unavailable)
            })
        })
    }

    /// Why data of these connectors may not go to the model a thread's live session runs now. Asks
    /// about the recorded receiver, never the card. With `record` an allowed answer first marks the
    /// thread durably.
    pub(crate) fn running_model_refusal(
        &self,
        id: &ThreadId,
        incoming: &WorkspaceSet,
        record: bool,
    ) -> Option<TransferRefusal> {
        let live = self.runtime_of(id).and_then(|rt| {
            rt.transfer_receiver
                .filter(|r| rt.session_alive && r.process_generation == rt.process_generation)
        });
        let Some(receiver) = live else {
            return Some(TransferRefusal::Unavailable);
        };
        goat2_thread_store::off_async_workers(|| {
            let Ok(own) = self.workspace_data_of(id) else {
                return Some(TransferRefusal::Unavailable);
            };
            let all = own.union(incoming).cloned().collect();
            // Policy first, so a blocked account is reported as blocked.
            if let Some(refusal) = self.transfer_refusal_for(&all, &receiver.selection) {
                return Some(refusal);
            }
            let now = self.transfer_fingerprint(receiver.selection.instance_id.as_str());
            if now.is_none() || now != receiver.fingerprint {
                self.runtime_update(id, |rt| rt.transfer_session_stale = true);
                return Some(TransferRefusal::Unavailable);
            }
            (record && self.note_workspace_data(id, incoming).is_err())
                .then_some(TransferRefusal::Unavailable)
        })
    }

    pub(crate) fn transfer_fingerprint(&self, instance_id: &str) -> Option<String> {
        // It reads the engine's key files.
        goat2_thread_store::off_async_workers(|| {
            self.google_ai_transfer_state(instance_id, None)?
                .fingerprint
        })
    }

    /// After a stricter answer was saved: ends the runs whose thread holds data that the model they
    /// run on may no longer get. A new turn is refused by its own check.
    pub(super) fn stop_refused_runs(&self) {
        let host = self.clone();
        self.track(&tokio::spawn(async move {
            let live = host
                .inner
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .keys()
                .cloned()
                .collect();
            let live: Vec<ThreadId> = live;
            for id in live {
                let running = host.runtime_of(&id).filter(|rt| rt.active_run.is_some());
                let refused = running
                    .and_then(|rt| rt.transfer_receiver)
                    .is_some_and(|to| {
                        goat2_thread_store::off_async_workers(|| {
                            host.workspace_data_of(&id).map_or(true, |data| {
                                host.transfer_refusal_for(&data, &to.selection).is_some()
                            })
                        })
                    });
                if refused {
                    let _ = host.stop_thread(&id, false).await;
                }
            }
        }));
    }

    pub(super) fn google_ai_transfer_consent(
        &self,
        connector_id: &str,
        fingerprint: &str,
        consented: bool,
    ) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
        let state = self
            .with_transfer_policy(|policy| policy.consent(connector_id, fingerprint, consented))
            .unwrap_or(Err(TransferCommandError::Unavailable))?;
        self.stop_refused_runs();
        Ok(state)
    }

    pub(super) fn google_ai_transfer_paid_key(
        &self,
        instance_id: &str,
        fingerprint: &str,
        attested: bool,
    ) -> Result<GoogleAiTransferPolicyState, TransferCommandError> {
        let state = self
            .with_transfer_policy(|p| p.attest_paid_key(instance_id, fingerprint, attested))
            .unwrap_or(Err(TransferCommandError::Unavailable))?;
        self.stop_refused_runs();
        Ok(state)
    }
}
