//! D4 Security Guard: Host-tracked `RunProvenanceTracker`, same-turn indirect prompt injection
//! hard block (`TurnProvenanceGuard`), and human-only `HumanConnectorApprovalStore` with immutable
//! `approval_hash` binding and atomic single-use activation.
//!
//! Security invariants:
//! - Missing or unknown turn provenance fails closed as untrusted.
//! - Any untrusted source in the active run (recalled memory, external skill/template, routine/
//!   webhook/email trigger, web/doc/tool output, subagent relay) hard-refuses `connector.install`
//!   (`install_requires_user_decision`) unless a prior completed human-only approval receipt exists.
//! - Connector approvals are human-only: agent `decision.answer` calls and remote agent RPCs are
//!   strictly refused (`human_approval_required`).
//! - Even on a `DirectUser` turn, `connector.install` ALWAYS persists `enabled: false`
//!   (`PendingApproval`) and requires matching `approval_hash` + unexpired timestamp for atomic
//!   single-use activation. Zero network probes or stdio spawns happen before human approval.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use goat2_contracts::{
    ApprovalOrigin, ConnectorAccessLevel, ConnectorApprovalPreview, ConnectorManifestRecord,
    ConnectorPlacement,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

/// Default TTL for pending human-only connector install / Draft->Send approvals (15 minutes).
pub const APPROVAL_TTL_MS: i64 = 15 * 60 * 1000;

/// Provenance sources accumulated by the host during an active run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TurnProvenanceSource {
    DirectUser,
    RecalledMemory,
    ExternalSkill,
    RoutineTrigger,
    WebhookTrigger,
    EmailTrigger,
    WebContent,
    ExternalToolOutput,
    SubagentRelay,
}

impl TurnProvenanceSource {
    /// Returns `true` for any source that could carry indirect prompt injection.
    pub const fn is_untrusted(self) -> bool {
        !matches!(self, Self::DirectUser)
    }
}

/// Host-accumulated provenance for one `(thread_id, run_id)`.
#[derive(Debug, Clone, Default)]
pub struct TurnProvenance {
    pub sources: Vec<TurnProvenanceSource>,
}

impl TurnProvenance {
    /// Fail-closed: empty/unknown provenance OR any untrusted source is treated as untrusted.
    pub fn has_untrusted_or_unknown(&self) -> bool {
        self.sources.is_empty() || self.sources.iter().any(|s| s.is_untrusted())
    }
}

/// Thread-safe host tracker accumulating provenance per `(thread_id, run_id)`.
#[derive(Default)]
pub struct RunProvenanceTracker {
    runs: Mutex<HashMap<(String, String), TurnProvenance>>,
}

impl RunProvenanceTracker {
    pub fn record_source(&self, thread_id: &str, run_id: &str, source: TurnProvenanceSource) {
        let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard
            .entry((thread_id.to_owned(), run_id.to_owned()))
            .or_default();
        if !entry.sources.contains(&source) {
            entry.sources.push(source);
        }
    }

    pub fn provenance(&self, thread_id: &str, run_id: &str) -> TurnProvenance {
        let guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get(&(thread_id.to_owned(), run_id.to_owned()))
            .cloned()
            .unwrap_or_default()
    }

    pub fn clear_run(&self, thread_id: &str, run_id: &str) {
        let mut guard = self.runs.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&(thread_id.to_owned(), run_id.to_owned()));
    }
}

/// Computes an immutable SHA-256 `approval_hash` binding all security-relevant install fields.
#[allow(clippy::too_many_arguments)] // -- SHA-256 approval hash binds every security-relevant install field explicitly
pub fn compute_install_approval_hash(
    connector_id: &str,
    placement: &ConnectorPlacement,
    server_url: Option<&str>,
    command: Option<&str>,
    args: &[String],
    allowed_domains: &[String],
    scopes: &[String],
    requested_access: ConnectorAccessLevel,
    allowed_accounts: &[String],
    origin: Option<&ApprovalOrigin>,
    expires_at_ms: i64,
) -> String {
    let mut domains = allowed_domains.to_vec();
    domains.sort();
    let mut sc = scopes.to_vec();
    sc.sort();
    let mut accts = allowed_accounts.to_vec();
    accts.sort();
    let payload = json!({
        "connectorId": connector_id,
        "placement": placement,
        "serverUrl": server_url,
        "command": command,
        "args": args,
        "allowedDomains": domains,
        "scopes": sc,
        "requestedAccess": requested_access,
        "allowedAccounts": accts,
        "origin": origin,
        "expiresAtMs": expires_at_ms,
    });
    let bytes = serde_json::to_vec(&payload).unwrap_or_default();
    let digest = Sha256::digest(&bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// Who attempted to answer a connector approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalActor {
    /// Authenticated local desktop/web UI (`ui_token`) or paired owner phone (`require_owner_phone_account_access`).
    AuthenticatedHuman,
    /// Any agent (`decision.answer` MCP tool or remote peer agent RPC) — ALWAYS refused.
    Agent,
}

/// Outcome of deciding a human-only connector approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Approved {
        approval_id: String,
        connector_id: String,
        approval_hash: String,
        preview: Box<ConnectorApprovalPreview>,
    },
    Denied {
        approval_id: String,
        connector_id: String,
    },
}

/// Errors returned by `HumanConnectorApprovalStore` and `TurnProvenanceGuard`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProvenanceApprovalError {
    #[error(
        "install_requires_user_decision: connector install refused during a turn with untrusted or unknown provenance"
    )]
    InstallRequiresUserDecision,
    #[error("human_approval_required: agent callers cannot answer human-only connector approvals")]
    HumanApprovalRequired,
    #[error(
        "approval_not_found: pending connector approval does not exist or was already consumed"
    )]
    ApprovalNotFound,
    #[error("approval_expired: connector approval expired before decision")]
    ApprovalExpired,
    #[error("approval_hash_mismatch: draft changed since approval preview was issued")]
    ApprovalHashMismatch,
    #[error("approval_persistence_failed: {0}")]
    PersistenceFailed(String),
}

/// Real host-persisted pending owner share request created by `connector.ask_owner_share`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingShareRequest {
    pub approval_id: String,
    pub connector_id: String,
    pub scope: String,
    pub reason: String,
    pub origin: Option<ApprovalOrigin>,
    pub expires_at_ms: i64,
}

#[derive(Debug, Clone)]
struct PendingEntry {
    preview: ConnectorApprovalPreview,
    connector_id: String,
    approval_hash: String,
    expires_at_ms: i64,
    /// Immutable frozen draft manifest captured when `agent_request_install` ran so subsequent
    /// drafts for the same `connector_id` can never alter what an earlier approval activates.
    frozen_install_manifest: Option<ConnectorManifestRecord>,
}

/// Store of human-only pending connector approvals and completed single-use receipts.
#[derive(Default)]
pub struct HumanConnectorApprovalStore {
    pending: Mutex<BTreeMap<String, PendingEntry>>,
    completed_install_receipts: Mutex<BTreeMap<String, (String, i64)>>,
    pending_shares: Mutex<BTreeMap<String, PendingShareRequest>>,
}

impl HumanConnectorApprovalStore {
    /// Enforces D4 same-turn indirect prompt injection guard before creating/activating an install.
    pub fn check_install_provenance(
        &self,
        provenance: &TurnProvenance,
        connector_id: &str,
        expected_approval_hash: Option<&str>,
        now_ms: i64,
    ) -> Result<(), ProvenanceApprovalError> {
        if !provenance.has_untrusted_or_unknown() {
            return Ok(());
        }
        // On an untrusted or unknown turn, ONLY a prior completed human-only approval receipt
        // bound to the exact connector_id and approval_hash (and unexpired) permits proceeding.
        let guard = self
            .completed_install_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let has_valid_receipt = expected_approval_hash.is_some_and(|hash| {
            guard
                .get(connector_id)
                .is_some_and(|(stored_hash, exp)| stored_hash == hash && *exp >= now_ms)
        });
        if has_valid_receipt {
            Ok(())
        } else {
            Err(ProvenanceApprovalError::InstallRequiresUserDecision)
        }
    }

    /// Registers a pending human-only approval preview (Draft->Send or generic preview).
    pub fn register_pending(&self, preview: ConnectorApprovalPreview) -> String {
        self.register_pending_with_manifest(preview, None)
    }

    /// Registers a pending human-only install approval together with its immutable frozen manifest.
    pub fn register_pending_with_manifest(
        &self,
        preview: ConnectorApprovalPreview,
        frozen_install_manifest: Option<ConnectorManifestRecord>,
    ) -> String {
        let (id, connector_id, approval_hash, expires_at_ms) = match &preview {
            ConnectorApprovalPreview::InstallPreview {
                approval_id,
                connector_id,
                approval_hash,
                expires_at_ms,
                ..
            } => (
                approval_id.clone(),
                connector_id.clone(),
                approval_hash.clone(),
                *expires_at_ms,
            ),
            ConnectorApprovalPreview::DraftToSend {
                approval_id,
                connector_id,
                approval_hash,
                expires_at_ms,
                ..
            } => (
                approval_id.clone(),
                connector_id.clone(),
                approval_hash.clone(),
                *expires_at_ms,
            ),
        };
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.insert(
            id.clone(),
            PendingEntry {
                preview,
                connector_id,
                approval_hash,
                expires_at_ms,
                frozen_install_manifest,
            },
        );
        id
    }

    /// Registers a real pending owner share request (for `connector.ask_owner_share`).
    pub fn register_share_request(
        &self,
        connector_id: String,
        scope: String,
        reason: String,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
    ) -> PendingShareRequest {
        let req = PendingShareRequest {
            approval_id: format!("cshr_{}", uuid::Uuid::new_v4().simple()),
            connector_id,
            scope,
            reason,
            origin,
            expires_at_ms: now_ms.saturating_add(APPROVAL_TTL_MS),
        };
        let mut guard = self
            .pending_shares
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| v.expires_at_ms >= now_ms);
        guard.insert(req.approval_id.clone(), req.clone());
        req
    }

    /// Lists non-expired pending owner share requests.
    pub fn list_pending_share_requests(&self, now_ms: i64) -> Vec<PendingShareRequest> {
        let mut guard = self
            .pending_shares
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| v.expires_at_ms >= now_ms);
        guard.values().cloned().collect()
    }

    /// Atomically decides a pending owner share request (human-only).
    pub fn decide_share_request(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        now_ms: i64,
    ) -> Result<PendingShareRequest, ProvenanceApprovalError> {
        if actor != ApprovalActor::AuthenticatedHuman {
            return Err(ProvenanceApprovalError::HumanApprovalRequired);
        }
        let mut guard = self
            .pending_shares
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get(approval_id) else {
            return Err(ProvenanceApprovalError::ApprovalNotFound);
        };
        if entry.expires_at_ms < now_ms {
            guard.remove(approval_id);
            return Err(ProvenanceApprovalError::ApprovalExpired);
        }
        guard
            .remove(approval_id)
            .ok_or(ProvenanceApprovalError::ApprovalNotFound)
    }

    /// Lists non-expired pending approvals for UI / owner-phone display.
    pub fn list_pending(&self, now_ms: i64) -> Vec<ConnectorApprovalPreview> {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.retain(|_, v| v.expires_at_ms >= now_ms);
        guard.values().map(|v| v.preview.clone()).collect()
    }

    /// Atomically decides a pending human-only approval, running `on_commit` BEFORE consuming the
    /// entry so a persistence failure leaves the approval intact instead of burning it.
    pub fn decide_atomic_with_effect<F>(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        expected_hash: &str,
        approve: bool,
        now_ms: i64,
        on_commit: F,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError>
    where
        F: FnOnce(
            &ConnectorApprovalPreview,
            Option<&ConnectorManifestRecord>,
            bool,
        ) -> Result<(), String>,
    {
        if actor != ApprovalActor::AuthenticatedHuman {
            return Err(ProvenanceApprovalError::HumanApprovalRequired);
        }
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        let Some(entry) = guard.get(approval_id) else {
            return Err(ProvenanceApprovalError::ApprovalNotFound);
        };
        if entry.expires_at_ms < now_ms {
            guard.remove(approval_id);
            return Err(ProvenanceApprovalError::ApprovalExpired);
        }
        if entry.approval_hash != expected_hash {
            return Err(ProvenanceApprovalError::ApprovalHashMismatch);
        }
        on_commit(
            &entry.preview,
            entry.frozen_install_manifest.as_ref(),
            approve,
        )
        .map_err(ProvenanceApprovalError::PersistenceFailed)?;
        let Some(entry) = guard.remove(approval_id) else {
            return Err(ProvenanceApprovalError::ApprovalNotFound);
        };
        if !approve {
            return Ok(ApprovalOutcome::Denied {
                approval_id: approval_id.to_owned(),
                connector_id: entry.connector_id,
            });
        }
        if matches!(
            entry.preview,
            ConnectorApprovalPreview::InstallPreview { .. }
        ) {
            let mut receipts = self
                .completed_install_receipts
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            receipts.insert(
                entry.connector_id.clone(),
                (entry.approval_hash.clone(), entry.expires_at_ms),
            );
        }
        Ok(ApprovalOutcome::Approved {
            approval_id: approval_id.to_owned(),
            connector_id: entry.connector_id,
            approval_hash: entry.approval_hash,
            preview: Box::new(entry.preview),
        })
    }

    /// Atomically decides and consumes a pending human-only approval.
    pub fn decide_atomic(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        expected_hash: &str,
        approve: bool,
        now_ms: i64,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError> {
        self.decide_atomic_with_effect(
            actor,
            approval_id,
            expected_hash,
            approve,
            now_ms,
            |_, _, _| Ok(()),
        )
    }

    /// Re-inserts a previously consumed pending install approval if an outer downstream step (e.g.
    /// MCP settings upsert) fails and needs to leave the approval retryable.
    pub fn restore_pending_install(
        &self,
        preview: ConnectorApprovalPreview,
        frozen_install_manifest: Option<ConnectorManifestRecord>,
    ) {
        self.register_pending_with_manifest(preview, frozen_install_manifest);
    }

    /// Consumes a completed install receipt atomically on activation (single-use).
    pub fn consume_install_receipt_atomic(
        &self,
        connector_id: &str,
        expected_hash: &str,
        now_ms: i64,
    ) -> bool {
        let mut guard = self
            .completed_install_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let ok = guard
            .get(connector_id)
            .is_some_and(|(h, exp)| h == expected_hash && *exp >= now_ms);
        if ok {
            guard.remove(connector_id);
        }
        ok
    }
}
