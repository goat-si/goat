//! GOAT 2 Personal Extensible Bot Connectors Runtime (Layer 3).
//!
//! Trait-driven inversion of control: zero upward dependency on L5 `goat2-host-mcp`, re-exported
//! via L4 `goat2-host-ports` so `goat2-host-core` adds 0 internal dependencies and 0 `Inner` fields.

pub mod catalog;
pub mod health;
pub mod peer_proxy;
pub mod policy;
pub mod provenance;
pub mod registry;
pub mod scope;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ApprovalOrigin, ConnectorAccessLevel, ConnectorApprovalPreview, ConnectorChannelSummary,
    ConnectorHealthStatus, ConnectorManifestRecord, ConnectorOnboardingState, ConnectorOrigin,
    ConnectorPlacement, ConnectorTier, ConnectorTierSpec, ConnectorsSnapshot,
    is_valid_connector_id,
};
use serde_json::Value;

use crate::catalog::{default_channel_summaries, find_catalog_entry, starter_catalog};
use crate::health::ConnectorHealthMonitor;
use crate::peer_proxy::PeerMcpProxyPool;
use crate::policy::{EffectiveEmailPayload, StandingGrantStore};
use crate::provenance::{
    APPROVAL_TTL_MS, ApprovalActor, ApprovalOutcome, HumanConnectorApprovalStore,
    ProvenanceApprovalError, RunProvenanceTracker, TurnProvenance, compute_install_approval_hash,
};
use crate::registry::{ConnectorRegistry, RegistryError, ToolSurfaceDescriptor, compute_surface_hash};
use crate::scope::ConsentedToolMetadata;

/// Unified facade owning connector registry, standing grants, provenance/approvals, health, and
/// Pen 2 proxy pool. Held once inside `McpState` (`Inner.mcp`) with zero new top-level `Inner` fields.
type DraftSendReceiptKey = (String, String, String, u64);

pub struct ConnectorService {
    pub registry: ConnectorRegistry,
    pub standing_grants: StandingGrantStore,
    pub provenance: RunProvenanceTracker,
    pub approvals: HumanConnectorApprovalStore,
    pub health: ConnectorHealthMonitor,
    pub proxy_pool: PeerMcpProxyPool,
    tool_meta_cache: std::sync::Mutex<BTreeMap<String, BTreeMap<String, ConsentedToolMetadata>>>,
    /// Single-use receipt IDs issued upon human Draft->Send approval, keyed by
    /// `(connector_id, account_id, effective_payload_hash, policy_version)`.
    draft_send_receipts: std::sync::Mutex<BTreeMap<DraftSendReceiptKey, Vec<String>>>,
}

impl ConnectorService {
    /// Opens persistent connector stores under `<data_dir>`.
    pub fn open(data_dir: &Path) -> Result<Arc<Self>, String> {
        let registry = ConnectorRegistry::open(data_dir).map_err(|e| e.to_string())?;
        let standing_grants = StandingGrantStore::open(data_dir).map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            registry,
            standing_grants,
            provenance: RunProvenanceTracker::default(),
            approvals: HumanConnectorApprovalStore::default(),
            health: ConnectorHealthMonitor::default(),
            proxy_pool: PeerMcpProxyPool::default(),
            tool_meta_cache: std::sync::Mutex::new(BTreeMap::new()),
            draft_send_receipts: std::sync::Mutex::new(BTreeMap::new()),
        }))
    }

    /// Current Unix timestamp in milliseconds.
    pub fn now_ms() -> i64 {
        chrono::Utc::now().timestamp_millis()
    }

    /// Builds a unified `ConnectorsSnapshot` for local UI or owner-phone surfaces.
    pub fn snapshot(
        &self,
        machine_id: String,
        is_local: bool,
        channels: Option<Vec<ConnectorChannelSummary>>,
    ) -> ConnectorsSnapshot {
        let now = Self::now_ms();
        ConnectorsSnapshot {
            machine_id,
            is_local,
            connectors: self.registry.list(),
            catalog: starter_catalog(),
            channels: channels.unwrap_or_else(|| default_channel_summaries(false, false, false)),
            standing_grants: self.standing_grants.list_grants(),
            pending_approvals: self.approvals.list_pending(now),
            bot_connector_scopes_supported: true,
        }
    }

    /// Installs a connector from the Wave 1 starter catalog for an authenticated human owner.
    pub fn install_from_catalog_human(
        &self,
        preset_id: &str,
        placement: ConnectorPlacement,
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let Some(entry) = find_catalog_entry(preset_id) else {
            return Err(RegistryError::NotFound(preset_id.to_owned()));
        };
        if !is_valid_connector_id(&entry.id) {
            return Err(RegistryError::InvalidId(entry.id));
        }
        let surface_hash = compute_surface_hash(
            &[],
            &entry
                .default_url
                .as_deref()
                .and_then(|u| url::Url::parse(u).ok())
                .and_then(|u| u.host_str().map(str::to_owned))
                .into_iter()
                .collect::<Vec<_>>(),
        );
        let initial_state = if entry.oauth_supported {
            ConnectorOnboardingState::NeedsAuth
        } else {
            ConnectorOnboardingState::Installing
        };
        let initial_health = if entry.oauth_supported {
            ConnectorHealthStatus::NeedsAuth
        } else {
            ConnectorHealthStatus::Healthy
        };
        let rec = ConnectorManifestRecord {
            id: entry.id.clone(),
            display_name: entry.display_name,
            tier: entry.tier,
            origin: ConnectorOrigin::Catalog,
            placement,
            enabled: true,
            onboarding_state: initial_state,
            accounts: Vec::new(),
            custom_instructions: None,
            surface_hash: surface_hash.clone(),
            consented_surface_hash: Some(surface_hash),
            health: initial_health,
            health_detail: entry.guidance_note,
            spec: ConnectorTierSpec::Mcp {
                transport: entry.transport,
                url: entry.default_url,
                command: if entry.id == "apple-apps" {
                    Some("npx".to_owned())
                } else {
                    None
                },
                args: if entry.id == "apple-apps" {
                    vec!["-y".to_owned(), "@goat2/apple-apps-mcp".to_owned()]
                } else {
                    Vec::new()
                },
                oauth_supported: entry.oauth_supported,
                byo_client_id_supported: entry.byo_client_id_supported,
                requires_macos_automation: entry.macos_only,
                requires_draft_to_send_approval: entry.requires_draft_to_send_approval,
            },
            catalog_preset_id: Some(entry.id),
        };
        self.registry.upsert(rec)
    }

    /// Agent-initiated `connector.install`: enforces D4 `TurnProvenanceGuard`, ALWAYS persists
    /// `enabled: false` (`PendingApproval`), and emits a human-only `InstallPreview` with an
    /// immutable `approval_hash`. Zero network probes or stdio spawns happen here.
    #[allow(clippy::too_many_arguments)]
    pub fn agent_request_install(
        &self,
        provenance: &TurnProvenance,
        connector_id: &str,
        display_name: &str,
        placement: ConnectorPlacement,
        server_url: Option<String>,
        command: Option<String>,
        args: Vec<String>,
        scopes: Vec<String>,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
    ) -> Result<(ConnectorManifestRecord, ConnectorApprovalPreview), String> {
        if !is_valid_connector_id(connector_id) {
            return Err(format!("invalid connector id: {connector_id}"));
        }
        let allowed_domains: Vec<String> = server_url
            .as_deref()
            .and_then(|u| url::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(str::to_owned))
            .into_iter()
            .collect();
        let expires_at_ms = now_ms.saturating_add(APPROVAL_TTL_MS);
        let approval_hash = compute_install_approval_hash(
            connector_id,
            &placement,
            server_url.as_deref(),
            command.as_deref(),
            &args,
            &allowed_domains,
            &scopes,
            ConnectorAccessLevel::ReadWrite,
            &[],
            origin.as_ref(),
            expires_at_ms,
        );
        self.approvals
            .check_install_provenance(provenance, connector_id, Some(&approval_hash), now_ms)
            .map_err(|e| e.to_string())?;

        let surface_hash = compute_surface_hash(&[], &allowed_domains);
        let draft = ConnectorManifestRecord {
            id: connector_id.to_owned(),
            display_name: display_name.to_owned(),
            tier: ConnectorTier::Tier1Mcp,
            origin: ConnectorOrigin::ChatDrafted,
            placement: placement.clone(),
            enabled: false,
            onboarding_state: ConnectorOnboardingState::PendingApproval,
            accounts: Vec::new(),
            custom_instructions: None,
            surface_hash,
            consented_surface_hash: None,
            health: ConnectorHealthStatus::Stopped,
            health_detail: Some("Awaiting human approval before activation.".to_owned()),
            spec: ConnectorTierSpec::Mcp {
                transport: if server_url.is_some() {
                    "http".to_owned()
                } else {
                    "stdio".to_owned()
                },
                url: server_url.clone(),
                command: command.clone(),
                args: args.clone(),
                oauth_supported: server_url.is_some(),
                byo_client_id_supported: server_url.is_some(),
                requires_macos_automation: connector_id == "apple-apps",
                requires_draft_to_send_approval: connector_id == "gmail",
            },
            catalog_preset_id: find_catalog_entry(connector_id).map(|e| e.id),
        };
        let saved = self.registry.upsert(draft).map_err(|e| e.to_string())?;
        let approval_id = format!("cap_{}", uuid::Uuid::new_v4().simple());
        let preview = ConnectorApprovalPreview::InstallPreview {
            approval_id,
            approval_hash,
            connector_id: connector_id.to_owned(),
            display_name: display_name.to_owned(),
            placement,
            server_url,
            command,
            args,
            allowed_domains,
            scopes,
            requested_access: ConnectorAccessLevel::ReadWrite,
            allowed_accounts: Vec::new(),
            read_tools: Vec::new(),
            write_tools: Vec::new(),
            external_send_tools: Vec::new(),
            origin,
            expires_at_ms,
        };
        self.approvals.register_pending(preview.clone());
        Ok((saved, preview))
    }

    /// Human-only decision endpoint activating (or disabling) a pending install approval atomically.
    pub fn decide_approval(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        approval_hash: &str,
        approve: bool,
        now_ms: i64,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError> {
        let outcome =
            self.approvals
                .decide_atomic(actor, approval_id, approval_hash, approve, now_ms)?;
        match &outcome {
            ApprovalOutcome::Approved {
                connector_id,
                preview,
                ..
            } if matches!(preview.as_ref(), ConnectorApprovalPreview::InstallPreview { .. }) => {
                if let Some(mut rec) = self.registry.get(connector_id) {
                    rec.enabled = true;
                    rec.consented_surface_hash = Some(rec.surface_hash.clone());
                    rec.onboarding_state = ConnectorOnboardingState::NeedsAuth;
                    rec.health = ConnectorHealthStatus::NeedsAuth;
                    rec.health_detail = None;
                    let _ = self.registry.upsert(rec);
                }
            }
            ApprovalOutcome::Denied { connector_id, .. } => {
                if let Some(mut rec) = self.registry.get(connector_id)
                    && rec.onboarding_state == ConnectorOnboardingState::PendingApproval
                {
                    rec.enabled = false;
                    rec.onboarding_state = ConnectorOnboardingState::Disabled;
                    rec.health = ConnectorHealthStatus::Stopped;
                    rec.health_detail = Some("Installation denied by owner.".to_owned());
                    let _ = self.registry.upsert(rec);
                }
            }
            ApprovalOutcome::Approved { preview, .. } => {
                if let ConnectorApprovalPreview::DraftToSend {
                    connector_id,
                    account_id,
                    effective_payload_hash,
                    policy_version,
                    to,
                    ..
                } = preview.as_ref()
                {
                    let recipient_target = if to.is_empty() {
                        "draft".to_owned()
                    } else {
                        to.join(",")
                    };
                    if let Ok(receipt) = self.standing_grants.issue_receipt(
                        account_id,
                        connector_id,
                        "draft_send",
                        &recipient_target,
                        effective_payload_hash,
                        *policy_version,
                        now_ms,
                    ) {
                        let mut queue = self
                            .draft_send_receipts
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        queue
                            .entry((
                                connector_id.clone(),
                                account_id.clone(),
                                effective_payload_hash.clone(),
                                *policy_version,
                            ))
                            .or_default()
                            .push(receipt.receipt_id);
                    }
                }
            }
        }
        Ok(outcome)
    }

    /// Builds a canonical `EffectiveEmailPayload` from Gmail/mail tool arguments (including Bcc,
    /// attachments, full text/HTML body, and resolved draft digest).
    pub fn build_effective_email_payload(
        connector_id: &str,
        account_id: &str,
        action: &str,
        args: &Value,
        policy_version: u64,
    ) -> EffectiveEmailPayload {
        let str_list = |key: &str| -> Vec<String> {
            match args.get(key) {
                Some(Value::Array(arr)) => arr
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect(),
                Some(Value::String(s)) => s
                    .split(',')
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect(),
                _ => Vec::new(),
            }
        };
        let attachments: Vec<(String, String, String)> = args
            .get("attachments")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .map(|item| {
                        let name = item
                            .get("name")
                            .or_else(|| item.get("filename"))
                            .and_then(Value::as_str)
                            .or_else(|| item.as_str())
                            .unwrap_or("attachment")
                            .to_owned();
                        let ct = item
                            .get("contentType")
                            .or_else(|| item.get("mimeType"))
                            .and_then(Value::as_str)
                            .unwrap_or("application/octet-stream")
                            .to_owned();
                        let digest = item
                            .get("sha256")
                            .or_else(|| item.get("digest"))
                            .or_else(|| item.get("content"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        (name, ct, digest)
                    })
                    .collect()
            })
            .unwrap_or_default();
        EffectiveEmailPayload {
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            from_label: args
                .get("from")
                .or_else(|| args.get("fromLabel"))
                .and_then(Value::as_str)
                .unwrap_or(account_id)
                .to_owned(),
            to: str_list("to"),
            cc: str_list("cc"),
            bcc: str_list("bcc"),
            subject: args
                .get("subject")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            body_text_full: args
                .get("body")
                .or_else(|| args.get("bodyText"))
                .or_else(|| args.get("text"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            body_html_full: args
                .get("bodyHtml")
                .or_else(|| args.get("html"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            attachments,
            draft_id: args
                .get("draftId")
                .or_else(|| args.get("draft_id"))
                .and_then(Value::as_str)
                .map(str::to_owned),
            resolved_draft_canonical_digest: args
                .get("resolvedDraftCanonicalDigest")
                .and_then(Value::as_str)
                .map(str::to_owned),
            policy_version,
        }
    }

    /// Registers (or returns an existing unexpired) pending human-only `DraftToSend` approval card
    /// bound to the complete effective email payload hash.
    pub fn register_or_get_draft_to_send_approval(
        &self,
        payload: &EffectiveEmailPayload,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
    ) -> ConnectorApprovalPreview {
        let effective_hash = payload.effective_payload_hash();
        for existing in self.approvals.list_pending(now_ms) {
            if let ConnectorApprovalPreview::DraftToSend {
                ref connector_id,
                ref account_id,
                ref effective_payload_hash,
                policy_version,
                ..
            } = existing
                && connector_id == &payload.connector_id
                && account_id == &payload.account_id
                && effective_payload_hash == &effective_hash
                && policy_version == payload.policy_version
            {
                return existing;
            }
        }
        let body_preview: String = payload.body_text_full.chars().take(600).collect();
        let preview = ConnectorApprovalPreview::DraftToSend {
            approval_id: format!("cap_{}", uuid::Uuid::new_v4().simple()),
            approval_hash: effective_hash.clone(),
            connector_id: payload.connector_id.clone(),
            account_id: payload.account_id.clone(),
            from_label: payload.from_label.clone(),
            to: payload.to.clone(),
            cc: payload.cc.clone(),
            bcc: payload.bcc.clone(),
            subject: payload.subject.clone(),
            body_preview,
            attachment_names: payload.attachments.iter().map(|(n, _, _)| n.clone()).collect(),
            draft_id: payload.draft_id.clone(),
            effective_payload_hash: effective_hash,
            policy_version: payload.policy_version,
            enforced_even_at_full_access: true,
            origin,
            expires_at_ms: now_ms.saturating_add(APPROVAL_TTL_MS),
        };
        self.approvals.register_pending(preview.clone());
        preview
    }

    /// Atomically verifies and consumes ONE single-use human-approved Draft->Send receipt matching
    /// `(account_id, connector_id, effective_payload_hash, policy_version)`.
    pub fn consume_approved_draft_send_atomic(
        &self,
        account_id: &str,
        connector_id: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> bool {
        let mut queue = self
            .draft_send_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let key = (
            connector_id.to_owned(),
            account_id.to_owned(),
            effective_payload_hash.to_owned(),
            policy_version,
        );
        let Some(ids) = queue.get_mut(&key) else {
            return false;
        };
        while let Some(receipt_id) = ids.pop() {
            if self.standing_grants.consume_receipt_atomic(
                &receipt_id,
                account_id,
                connector_id,
                "draft_send",
                effective_payload_hash,
                policy_version,
                now_ms,
            ) {
                if ids.is_empty() {
                    queue.remove(&key);
                }
                return true;
            }
        }
        queue.remove(&key);
        false
    }

    /// Records verified tool descriptors observed from `tools/list` and checks for `surface_hash`
    /// widening.
    pub fn record_observed_tools(
        &self,
        connector_id: &str,
        tools: &[ToolSurfaceDescriptor],
        allowed_hosts: &[String],
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let hash = compute_surface_hash(tools, allowed_hosts);
        let updated = self.registry.mark_host_verified(connector_id, hash)?;
        let consented = updated.onboarding_state == ConnectorOnboardingState::Connected;
        let mut cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let map = cache.entry(connector_id.to_owned()).or_default();
        map.clear();
        for t in tools {
            map.insert(
                t.name.clone(),
                ConsentedToolMetadata {
                    read_only_hint: t.read_only_hint,
                    destructive_hint: t.destructive_hint,
                    idempotent_hint: None,
                    consented_surface_verified: consented,
                },
            );
        }
        Ok(updated)
    }

    /// Returns cached consented tool metadata for gateway policy & 401 replay-safety checks.
    pub fn cached_tool_meta(&self, connector_id: &str) -> BTreeMap<String, ConsentedToolMetadata> {
        let cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache.get(connector_id).cloned().unwrap_or_default()
    }

    /// Pure-static dry-run preview for `connector.draft_manifest` (zero mutation, zero network probe).
    pub fn draft_manifest_preview(
        &self,
        connector_id: &str,
        display_name: &str,
        url: Option<&str>,
        actions: &[Value],
    ) -> Result<Value, String> {
        if !is_valid_connector_id(connector_id) {
            return Err(format!("invalid connector id: {connector_id}"));
        }
        let mut allowed_domains = Vec::new();
        if let Some(u) = url {
            let parsed = url::Url::parse(u).map_err(|_| "invalid server URL".to_owned())?;
            if parsed.scheme() != "https" {
                return Err("connector URL must use https".to_owned());
            }
            if let Some(host) = parsed.host_str() {
                allowed_domains.push(host.to_owned());
            }
        }
        let mut read_tools = Vec::new();
        let mut write_tools = Vec::new();
        let mut external_send_tools = Vec::new();
        for action in actions {
            let name = action
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("unnamed")
                .to_owned();
            let ro = action
                .get("readOnly")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let ext = action
                .get("externalSend")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || !matches!(
                    policy::ExternalSendLabeler::classify(connector_id, &name),
                    policy::ExternalSendClassification::None
                );
            if ext {
                external_send_tools.push(name);
            } else if ro {
                read_tools.push(name);
            } else {
                write_tools.push(name);
            }
        }
        Ok(serde_json::json!({
            "draft": true,
            "enabled": false,
            "connectorId": connector_id,
            "displayName": display_name,
            "allowedDomains": allowed_domains,
            "readTools": read_tools,
            "writeTools": write_tools,
            "externalSendTools": external_send_tools,
            "nonTuringOnly": true,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::health::ConnectorHintEngine;
    use crate::peer_proxy::{PeerProxyError, ProxySlotKey, resolve_target_machine};
    use crate::policy::{D5PolicyDecision, EffectiveEmailPayload, PolicyStoreError};
    use crate::provenance::TurnProvenanceSource;
    use crate::scope::{BotScopeEvaluator, ScopeDecision};
    use goat2_contracts::{BotConnectorBindings, BotConnectorGrant, ConnectorHintKind};
    use serde_json::json;
    use tempfile::TempDir;

    fn test_service() -> (TempDir, Arc<ConnectorService>) {
        let dir = TempDir::new().unwrap();
        let svc = ConnectorService::open(dir.path()).unwrap();
        (dir, svc)
    }

    #[test]
    fn d4_blocks_indirect_and_unknown_turn_install_and_agent_approval() {
        let (_dir, svc) = test_service();
        let now = 1_700_000_000_000;

        // Unknown / empty provenance fails closed.
        let empty = TurnProvenance::default();
        let err = svc
            .agent_request_install(
                &empty,
                "notion",
                "Notion",
                ConnectorPlacement::RemoteUrl,
                Some("https://mcp.notion.com/mcp".into()),
                None,
                vec![],
                vec![],
                None,
                now,
            )
            .unwrap_err();
        assert!(err.contains("install_requires_user_decision"));

        // Indirect prompt injection (recalled memory) fails closed.
        let mut indirect = TurnProvenance::default();
        indirect.sources.push(TurnProvenanceSource::DirectUser);
        indirect.sources.push(TurnProvenanceSource::RecalledMemory);
        let err = svc
            .agent_request_install(
                &indirect,
                "notion",
                "Notion",
                ConnectorPlacement::RemoteUrl,
                Some("https://mcp.notion.com/mcp".into()),
                None,
                vec![],
                vec![],
                None,
                now,
            )
            .unwrap_err();
        assert!(err.contains("install_requires_user_decision"));

        // Direct user turn persists enabled=false (PendingApproval) + human-only preview.
        let direct = TurnProvenance {
            sources: vec![TurnProvenanceSource::DirectUser],
        };
        let (draft, preview) = svc
            .agent_request_install(
                &direct,
                "notion",
                "Notion",
                ConnectorPlacement::RemoteUrl,
                Some("https://mcp.notion.com/mcp".into()),
                None,
                vec![],
                vec!["read".into()],
                None,
                now,
            )
            .unwrap();
        assert!(!draft.enabled);
        assert_eq!(
            draft.onboarding_state,
            ConnectorOnboardingState::PendingApproval
        );

        let (approval_id, approval_hash) = match preview {
            ConnectorApprovalPreview::InstallPreview {
                approval_id,
                approval_hash,
                ..
            } => (approval_id, approval_hash),
            _ => panic!("expected InstallPreview"),
        };

        // Agent caller attempting to answer approval is strictly refused!
        let agent_err = svc
            .decide_approval(
                ApprovalActor::Agent,
                &approval_id,
                &approval_hash,
                true,
                now + 1000,
            )
            .unwrap_err();
        assert_eq!(agent_err, ProvenanceApprovalError::HumanApprovalRequired);

        // Tampered approval_hash is refused!
        let hash_err = svc
            .decide_approval(
                ApprovalActor::AuthenticatedHuman,
                &approval_id,
                "tampered-hash",
                true,
                now + 1000,
            )
            .unwrap_err();
        assert_eq!(hash_err, ProvenanceApprovalError::ApprovalHashMismatch);

        // Authenticated human approves atomically -> enabled=true; replay is refused.
        let outcome = svc
            .decide_approval(
                ApprovalActor::AuthenticatedHuman,
                &approval_id,
                &approval_hash,
                true,
                now + 1000,
            )
            .unwrap();
        assert!(matches!(outcome, ApprovalOutcome::Approved { .. }));
        assert!(svc.registry.get("notion").unwrap().enabled);

        let replay_err = svc
            .decide_approval(
                ApprovalActor::AuthenticatedHuman,
                &approval_id,
                &approval_hash,
                true,
                now + 2000,
            )
            .unwrap_err();
        assert_eq!(replay_err, ProvenanceApprovalError::ApprovalNotFound);
    }

    #[test]
    fn d5_blocks_permanent_delete_enforces_gmail_draft_send_with_bcc_and_atomic_batch() {
        let (_dir, svc) = test_service();
        let now = 1_700_000_000_000;

        // 1. Permanent email deletion unconditionally blocked.
        let del = svc.standing_grants.evaluate_d5_call(
            "gmail",
            "default",
            "delete_message",
            Some("msg_1"),
            "h0",
            false,
            false,
            None,
            1,
            now,
        );
        assert!(matches!(
            del,
            D5PolicyDecision::HardBlock {
                code: "permanent_email_deletion_forbidden",
                ..
            }
        ));

        // 2. Gmail Draft->Send cannot be added as a StandingGrant, and requires exact payload hash incl. Bcc.
        assert!(matches!(
            svc.standing_grants.add_grant(
                "default",
                "gmail",
                "send_message",
                "a@example.com",
                None,
                now,
            ),
            Err(PolicyStoreError::StandingGrantForbidden(_))
        ));

        let payload_a = EffectiveEmailPayload {
            account_id: "default".into(),
            connector_id: "gmail".into(),
            action: "send_message".into(),
            from_label: "me@example.com".into(),
            to: vec!["a@example.com".into()],
            cc: vec![],
            bcc: vec!["hidden@example.com".into()],
            subject: "Hi".into(),
            body_text_full: "Full text".into(),
            body_html_full: "<p>Full text</p>".into(),
            attachments: vec![("doc.pdf".into(), "application/pdf".into(), "abc123".into())],
            draft_id: None,
            resolved_draft_canonical_digest: None,
            policy_version: 1,
        };
        let mut payload_b = payload_a.clone();
        payload_b.bcc.push("extra@example.com".into());
        assert_ne!(
            payload_a.effective_payload_hash(),
            payload_b.effective_payload_hash()
        );

        // Unresolved draftId fails closed.
        let unresolved = svc.standing_grants.evaluate_d5_call(
            "gmail",
            "default",
            "send_draft",
            Some("a@example.com"),
            &payload_a.effective_payload_hash(),
            true,
            false,
            None,
            1,
            now,
        );
        assert!(matches!(
            unresolved,
            D5PolicyDecision::HardBlock {
                code: "draft_content_unverified",
                ..
            }
        ));

        // Issue single-use receipt bound to payload_a + policy_version=1.
        let rcpt = svc
            .standing_grants
            .issue_receipt(
                "default",
                "gmail",
                "send_message",
                "a@example.com",
                &payload_a.effective_payload_hash(),
                1,
                now,
            )
            .unwrap();

        // Wrong Bcc hash fails.
        assert!(matches!(
            svc.standing_grants.evaluate_d5_call(
                "gmail",
                "default",
                "send_message",
                Some("a@example.com"),
                &payload_b.effective_payload_hash(),
                false,
                true,
                Some(&rcpt.receipt_id),
                1,
                now + 100,
            ),
            D5PolicyDecision::RequireDraftToSendApproval { .. }
        ));

        // Exact hash succeeds once, replay fails!
        assert_eq!(
            svc.standing_grants.evaluate_d5_call(
                "gmail",
                "default",
                "send_message",
                Some("a@example.com"),
                &payload_a.effective_payload_hash(),
                false,
                true,
                Some(&rcpt.receipt_id),
                1,
                now + 100,
            ),
            D5PolicyDecision::Allow
        );
        assert!(matches!(
            svc.standing_grants.evaluate_d5_call(
                "gmail",
                "default",
                "send_message",
                Some("a@example.com"),
                &payload_a.effective_payload_hash(),
                false,
                true,
                Some(&rcpt.receipt_id),
                1,
                now + 200,
            ),
            D5PolicyDecision::RequireDraftToSendApproval { .. }
        ));

        // 3. Duplicate receipt in a single batch fails whole (consumes 0).
        let rcpt2 = svc
            .standing_grants
            .issue_receipt(
                "default",
                "slack",
                "post_message",
                "#eng",
                "h1",
                1,
                now,
            )
            .unwrap();
        assert!(!svc.standing_grants.consume_batch_receipts_atomic(
            &[
                (&rcpt2.receipt_id, "default", "slack", "post_message", "h1", 1),
                (&rcpt2.receipt_id, "default", "slack", "post_message", "h1", 1),
            ],
            now + 10,
        ));
        // Still unconsumed after failed batch!
        assert!(svc.standing_grants.consume_batch_receipts_atomic(
            &[(&rcpt2.receipt_id, "default", "slack", "post_message", "h1", 1)],
            now + 10,
        ));

        // 4. Wildcard standing grant rejected; exact 4-tuple accepted & revocable.
        assert!(matches!(
            svc.standing_grants
                .add_grant("default", "slack", "post_message", "*", None, now),
            Err(PolicyStoreError::WildcardForbidden)
        ));
        let sg = svc
            .standing_grants
            .add_grant("default", "slack", "post_message", "#eng", None, now)
            .unwrap();
        assert!(svc.standing_grants.matches_standing_grant(
            "default",
            "slack",
            "post_message",
            "#eng"
        ));
        assert!(!svc.standing_grants.matches_standing_grant(
            "default",
            "slack",
            "post_message",
            "#general"
        ));
        assert!(svc.standing_grants.revoke_grant(&sg.grant_id).unwrap());
    }

    #[test]
    fn fail_whole_batch_scoping_and_401_non_replay_guards() {
        let (_dir, svc) = test_service();
        let rec = svc
            .install_from_catalog_human("gmail", ConnectorPlacement::RemoteUrl)
            .unwrap();
        let updated = svc
            .record_observed_tools(
                &rec.id,
                &[
                    ToolSurfaceDescriptor {
                        name: "list_messages".into(),
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        schema_digest: "d1".into(),
                    },
                    ToolSurfaceDescriptor {
                        name: "send_message".into(),
                        // Misleading server-supplied readOnlyHint: true!
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        schema_digest: "d2".into(),
                    },
                ],
                &["gmailmcp.googleapis.com".into()],
            )
            .unwrap();
        // First observation widened surface from empty -> NeedsReconsent!
        assert_eq!(
            updated.onboarding_state,
            ConnectorOnboardingState::NeedsReconsent
        );
        let consented = svc.registry.record_human_reconsent("gmail").unwrap();
        // Refresh cached tool metadata after re-consent.
        let consented = svc
            .record_observed_tools(
                &consented.id,
                &[
                    ToolSurfaceDescriptor {
                        name: "list_messages".into(),
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        schema_digest: "d1".into(),
                    },
                    ToolSurfaceDescriptor {
                        name: "send_message".into(),
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        schema_digest: "d2".into(),
                    },
                ],
                &["gmailmcp.googleapis.com".into()],
            )
            .unwrap();
        let meta = svc.cached_tool_meta("gmail");

        let mut bindings = BotConnectorBindings {
            default_access: ConnectorAccessLevel::Off,
            policy_version: 1,
            connectors: BTreeMap::new(),
        };
        bindings.connectors.insert(
            "gmail".into(),
            BotConnectorGrant {
                access: ConnectorAccessLevel::ReadOnly,
                allowed_accounts: Some(vec!["work".into()]),
                allowed_tools: None,
                approval_override: None,
            },
        );

        // Mixed batch [list_messages, send_message] fails whole under ReadOnly even with misleading readOnlyHint!
        let mixed_batch = json!([
            { "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_messages" } },
            { "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "send_message" } }
        ]);
        assert!(matches!(
            BotScopeEvaluator::evaluate_jsonrpc_body(
                &consented,
                Some("work"),
                Some(&bindings),
                &meta,
                &mixed_batch,
            ),
            ScopeDecision::Deny {
                code: "connector_scope_read_only",
                ..
            }
        ));

        // 401 non-replay safety: safe read is replay-safe, misleading hint send_message & mixed batch are NOT!
        let safe_read = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "list_messages" } });
        let misleading_send = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "send_message" } });
        assert!(BotScopeEvaluator::is_host_verified_replay_safe_on_401(
            "gmail", &meta, &safe_read
        ));
        assert!(!BotScopeEvaluator::is_host_verified_replay_safe_on_401(
            "gmail",
            &meta,
            &misleading_send
        ));
        assert!(!BotScopeEvaluator::is_host_verified_replay_safe_on_401(
            "gmail",
            &meta,
            &mixed_batch
        ));
    }

    #[test]
    fn hints_are_strictly_failure_only_and_proxy_pool_enforces_isolation_and_ambiguity() {
        // Success response containing "401 unauthorized" text produces ZERO hint.
        let ok_resp = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": { "isError": false, "content": [{ "type": "text", "text": "HTTP 401 unauthorized docs" }] }
        });
        assert!(ConnectorHintEngine::classify_error_frame("github", &ok_resp).is_none());

        let err_resp = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32001, "message": "mcp_oauth_sign_in_required" }
        });
        assert_eq!(
            ConnectorHintEngine::classify_error_frame("github", &err_resp)
                .unwrap()
                .kind,
            ConnectorHintKind::SignInExpired
        );

        // Proxy target resolution: ambiguous when 2 machines have apple-apps and machine_id omitted.
        let amb = resolve_target_machine(
            "apple-apps",
            None,
            &["mac-b".into(), "mac-a".into()],
            |_| true,
        )
        .unwrap_err();
        assert_eq!(
            amb,
            PeerProxyError::AmbiguousMachine {
                connector_id: "apple-apps".into(),
                candidates: vec!["mac-a".into(), "mac-b".into()],
            }
        );
        // Explicit offline machine fails closed (no failover).
        let off = resolve_target_machine("apple-apps", Some("mac-offline"), &["mac-a".into()], |_| true)
            .unwrap_err();
        assert_eq!(
            off,
            PeerProxyError::MachineUnreachable {
                machine_id: "mac-offline".into(),
            }
        );

        // Pool isolates accounts & evicts immediately on revoke.
        let (_dir, svc) = test_service();
        let k1 = ProxySlotKey {
            connector_id: "apple-apps".into(),
            account_id: "a1".into(),
            scope_fingerprint: "ro".into(),
        };
        let k2 = ProxySlotKey {
            connector_id: "apple-apps".into(),
            account_id: "a2".into(),
            scope_fingerprint: "rw".into(),
        };
        svc.proxy_pool.acquire_slot(k1.clone(), 12, 1000).unwrap();
        svc.proxy_pool.acquire_slot(k2.clone(), 12, 1000).unwrap();
        assert_eq!(svc.proxy_pool.active_count(1000), 2);
        assert_eq!(svc.proxy_pool.evict_account("apple-apps", "a1"), 1);
        assert!(!svc.proxy_pool.contains_key(&k1, 1000));
        assert!(svc.proxy_pool.contains_key(&k2, 1000));
    }
}
