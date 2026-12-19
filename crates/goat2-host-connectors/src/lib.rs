//! GOAT 2 Personal Extensible Bot Connectors Runtime (Layer 3).
//!
//! Trait-driven inversion of control: zero upward dependency on L5 `goat2-host-mcp`, re-exported
//! via L4 `goat2-host-ports` so `goat2-host-core` adds 0 internal dependencies and 0 `Inner` fields.

pub mod auto_review;
pub mod catalog;
pub mod health;
pub mod peer_proxy;
pub mod policy;
pub mod provenance;
pub mod registry;
pub mod scope;
pub mod tool_policy;

#[cfg(test)]
mod approval_scope_tests;

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ApprovalOrigin, ConnectorAccessLevel, ConnectorApprovalPreview, ConnectorCatalogCategory,
    ConnectorChannelSummary, ConnectorHealthStatus, ConnectorManifestRecord,
    ConnectorOnboardingState, ConnectorOrigin, ConnectorPlacement, ConnectorTier,
    ConnectorTierSpec, ConnectorsSnapshot, StarterCatalogAvailability, is_valid_connector_id,
};
use serde_json::Value;

use crate::catalog::{
    builtin_github_summary, default_channel_summaries, find_catalog_entry, starter_catalog,
};
use crate::health::ConnectorHealthMonitor;
use crate::peer_proxy::PeerMcpProxyPool;
use crate::policy::{EffectiveEmailPayload, StandingGrantStore};
use crate::provenance::{
    APPROVAL_TTL_MS, ApprovalActor, ApprovalOutcome, HumanConnectorApprovalStore,
    ProvenanceApprovalError, RunProvenanceTracker, TurnProvenance, compute_install_approval_hash,
};
use crate::registry::{
    ConnectorRegistry, RegistryError, ToolSurfaceDescriptor, compute_surface_hash,
};
use crate::scope::ConsentedToolMetadata;

/// Unified facade owning connector registry, standing grants, provenance/approvals, health, and
/// Pen 2 proxy pool. Held once inside `McpState` (`Inner.mcp`) with zero new top-level `Inner` fields.
type DraftSendReceiptKey = (String, String, String, u64);

/// Immutable pending Draft->Send request stored by the gateway so clicking "Approve & send"
/// executes the exact approved payload once without requiring the caller to re-post manually.
#[derive(Debug, Clone)]
pub struct PendingDraftSendDispatch {
    pub server: String,
    pub thread_id: String,
    pub account_id: Option<String>,
    pub explicit_account: bool,
    pub tool_name: String,
    pub draft_id: Option<String>,
    pub body_bytes: Vec<u8>,
    pub effective_payload_hash: String,
    pub policy_version: u64,
    pub expires_at_ms: i64,
}

/// Fail-closed validation errors when constructing a verified `EffectiveEmailPayload`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftEmailBuildError {
    /// Request referenced a `draftId`, but the host could not resolve the live draft contents.
    UnverifiableDraft(String),
    /// Request listed an attachment whose effective content bytes could not be verified.
    UnverifiableAttachment(String),
}

impl std::fmt::Display for DraftEmailBuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnverifiableDraft(m) => write!(f, "{m}"),
            Self::UnverifiableAttachment(m) => write!(f, "{m}"),
        }
    }
}

#[derive(Debug, Clone, Default)]
struct CachedAccountToolSurface {
    surface_hash: String,
    tools: BTreeMap<String, ConsentedToolMetadata>,
}

pub struct ConnectorService {
    data_dir: std::path::PathBuf,
    pub registry: ConnectorRegistry,
    pub standing_grants: StandingGrantStore,
    pub provenance: RunProvenanceTracker,
    pub approvals: HumanConnectorApprovalStore,
    pub health: ConnectorHealthMonitor,
    pub proxy_pool: PeerMcpProxyPool,
    /// Verified tool metadata + observed surface hash keyed strictly per `(connector_id, account_id)`.
    tool_meta_cache: std::sync::Mutex<BTreeMap<(String, String), CachedAccountToolSurface>>,
    /// Single-use receipt IDs issued upon human Draft->Send approval for direct callers (no pending
    /// gateway dispatch), keyed by `(connector_id, account_id, effective_payload_hash, policy_version)`.
    draft_send_receipts: std::sync::Mutex<BTreeMap<DraftSendReceiptKey, Vec<String>>>,
    /// Approval-ID-bound receipts for gateway-dispatched Draft->Send cards (`approval_id -> (thread_id, receipt_id)`).
    /// Isolated from `draft_send_receipts` so a concurrent gateway retry can NEVER steal a receipt
    /// meant for an HTTP "Approve & send" dispatch.
    dispatch_bound_receipts: std::sync::Mutex<BTreeMap<String, (String, String)>>,
    /// Immutable pending Draft->Send HTTP request envelopes keyed by `approval_id`, executed once
    /// upon human approval.
    pending_draft_dispatches: std::sync::Mutex<BTreeMap<String, PendingDraftSendDispatch>>,
    /// Per-tool approval tiers and the default tier for write tools (lane W2-B12).
    pub tool_tiers: tool_policy::ToolTierStore,
    /// Per-bot read-only "always allow" records, kept apart from standing grants.
    pub bot_read_only_allows: tool_policy::BotReadOnlyAllowStore,
    /// The host's tool-less auto-review classifier; unset means every auto review escalates.
    auto_review_classifier: std::sync::OnceLock<Arc<dyn auto_review::AutoReviewClassifier>>,
}

impl ConnectorService {
    /// Opens persistent connector stores under `<data_dir>`.
    pub fn open(data_dir: &Path) -> Result<Arc<Self>, String> {
        let registry = ConnectorRegistry::open(data_dir).map_err(|e| e.to_string())?;
        let standing_grants = StandingGrantStore::open(data_dir).map_err(|e| e.to_string())?;
        let tool_tiers = tool_policy::ToolTierStore::open(data_dir).map_err(|e| e.to_string())?;
        let bot_read_only_allows =
            tool_policy::BotReadOnlyAllowStore::open(data_dir).map_err(|e| e.to_string())?;
        Ok(Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            registry,
            standing_grants,
            provenance: RunProvenanceTracker::default(),
            approvals: HumanConnectorApprovalStore::default(),
            health: ConnectorHealthMonitor::default(),
            proxy_pool: PeerMcpProxyPool::open(data_dir),
            tool_meta_cache: std::sync::Mutex::new(BTreeMap::new()),
            draft_send_receipts: std::sync::Mutex::new(BTreeMap::new()),
            dispatch_bound_receipts: std::sync::Mutex::new(BTreeMap::new()),
            pending_draft_dispatches: std::sync::Mutex::new(BTreeMap::new()),
            tool_tiers,
            bot_read_only_allows,
            auto_review_classifier: std::sync::OnceLock::new(),
        }))
    }

    /// Data directory owning this connector service's stores and sibling `secrets/` directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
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
            channels: channels.unwrap_or_else(|| {
                let mut list = vec![builtin_github_summary(false)];
                list.extend(default_channel_summaries(false, false, false));
                list
            }),
            standing_grants: self.standing_grants.list_grants(),
            pending_approvals: self.approvals.list_pending(now),
            bot_connector_scopes_supported: true,
            tool_tiers: self.tool_tiers.list_tiers(),
            bot_read_only_allows: self.bot_read_only_allows.list(),
            connector_tools: self.connector_tools(),
            default_write_tier: self.tool_tiers.default_write_tier(),
        }
    }

    /// Installs the host's tool-less auto-review classifier (once; later calls are ignored).
    pub fn set_auto_review_classifier(
        &self,
        classifier: Arc<dyn auto_review::AutoReviewClassifier>,
    ) {
        let _ = self.auto_review_classifier.set(classifier);
    }

    /// The installed auto-review classifier, if any.
    pub fn auto_review_classifier(&self) -> Option<Arc<dyn auto_review::AutoReviewClassifier>> {
        self.auto_review_classifier.get().cloned()
    }

    /// The connector's upstream URL and catalog preset, used by every host classification.
    pub fn connector_context(&self, connector_id: &str) -> (Option<String>, Option<String>) {
        match self.registry.get(connector_id) {
            Some(rec) => {
                let url = match &rec.spec {
                    goat2_contracts::ConnectorTierSpec::Mcp { url, .. } => url.clone(),
                    _ => None,
                };
                (url, rec.catalog_preset_id.clone())
            }
            None => (None, None),
        }
    }

    /// The host's own classification of one connector tool (never the server's hints).
    pub fn tool_action_class(
        &self,
        connector_id: &str,
        tool_name: &str,
    ) -> goat2_contracts::ExternalActionClass {
        let (url, preset) = self.connector_context(connector_id);
        tool_policy::host_action_class(connector_id, url.as_deref(), preset.as_deref(), tool_name)
    }

    /// Tools each connector has shown on a consented surface (any account), sorted by name.
    pub fn connector_tools(&self) -> BTreeMap<String, Vec<goat2_contracts::ConnectorToolSummary>> {
        let names: Vec<(String, String)> = {
            let guard = self
                .tool_meta_cache
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard
                .iter()
                .flat_map(|((connector, _account), surface)| {
                    surface
                        .tools
                        .iter()
                        .filter(|(_, meta)| meta.consented_surface_verified)
                        .map(|(tool, _)| (connector.clone(), tool.clone()))
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        let mut out: BTreeMap<String, std::collections::BTreeSet<String>> = BTreeMap::new();
        for (connector, tool) in names {
            out.entry(connector).or_default().insert(tool);
        }
        out.into_iter()
            .map(|(connector, tools)| {
                let summaries = tools
                    .into_iter()
                    .map(|tool_name| goat2_contracts::ConnectorToolSummary {
                        action_class: self.tool_action_class(&connector, &tool_name),
                        tool_name,
                    })
                    .collect();
                (connector, summaries)
            })
            .collect()
    }

    /// Sets (or clears) one per-tool tier, validated against the connector's own classification.
    pub fn set_tool_tier(
        &self,
        connector_id: &str,
        tool_name: &str,
        tier: Option<goat2_contracts::ToolApprovalTier>,
    ) -> Result<(), tool_policy::ToolPolicyError> {
        if !is_valid_connector_id(connector_id.trim()) {
            return Err(tool_policy::ToolPolicyError::InvalidField("connector_id"));
        }
        let (url, preset) = self.connector_context(connector_id.trim());
        self.tool_tiers.set_tier(
            connector_id,
            tool_name,
            tier,
            url.as_deref(),
            preset.as_deref(),
            Self::now_ms(),
        )
    }

    /// Registers a pending external-action card for a held tool call and returns it.
    #[allow(clippy::too_many_arguments)] // -- one held call: connector, account, bot, tool, args, target, hash, version, reason, origin, clock
    pub fn register_external_action(
        &self,
        connector_id: &str,
        account_id: &str,
        bot_id: Option<&str>,
        tool_name: &str,
        arguments: &serde_json::Value,
        recipient_or_target: Option<&str>,
        effective_payload_hash: &str,
        policy_version: u64,
        reason: &str,
        origin: Option<ApprovalOrigin>,
        // Approval ids this request already holds (one card per held item of a batch).
        taken: &std::collections::HashSet<String>,
        // Whether an unspent receipt for exactly this action exists (checked under the card lock).
        receipt_live: &dyn Fn() -> bool,
        now_ms: i64,
    ) -> Option<ConnectorApprovalPreview> {
        let (url, preset) = self.connector_context(connector_id);
        let class = policy::ExternalSendLabeler::classify_with_context(
            connector_id,
            url.as_deref(),
            preset.as_deref(),
            tool_name,
        );
        let mut allowed_scopes = tool_policy::approval_allowed_scopes(
            bot_id,
            connector_id,
            url.as_deref(),
            preset.as_deref(),
            tool_name,
            class,
            recipient_or_target,
        );
        // Offer only what the effective policy would honour on the next call: a bot's read-only
        // allow beats Ask/Auto review (never Blocked); a standing grant counts only under the D5
        // defaults (no own tier, no default write tier).
        let inherited = tool_policy::inherited_tier(&self.tool_tiers, connector_id, tool_name);
        allowed_scopes.retain(|scope| match scope {
            goat2_contracts::ApprovalDecisionScope::Once => true,
            goat2_contracts::ApprovalDecisionScope::AlwaysForThisBotReadOnly => {
                inherited != Some(goat2_contracts::ToolApprovalTier::Blocked)
            }
            goat2_contracts::ApprovalDecisionScope::StandingGrantExact => inherited.is_none(),
        });
        let preview = ConnectorApprovalPreview::ExternalAction {
            approval_id: format!("cap_{}", uuid::Uuid::new_v4().simple()),
            approval_hash: effective_payload_hash.to_owned(),
            request_id: goat2_contracts::RequestId::new(format!(
                "creq_{}",
                uuid::Uuid::new_v4().simple()
            )),
            connector_id: connector_id.to_owned(),
            account_id: account_id.to_owned(),
            tool_name: tool_name.to_owned(),
            action_class: tool_policy::host_action_class(
                connector_id,
                url.as_deref(),
                preset.as_deref(),
                tool_name,
            ),
            recipient_or_target: recipient_or_target
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_owned),
            arguments_preview: policy::arguments_preview(arguments),
            effective_payload_hash: effective_payload_hash.to_owned(),
            policy_version,
            bot_id: bot_id.map(str::to_owned),
            allowed_scopes,
            reason: reason.to_owned(),
            origin,
            expires_at_ms: now_ms.saturating_add(provenance::APPROVAL_TTL_MS),
        };
        // One live card per identical held action: a hold while an identical card is still open
        // (same thread, account, connector, tool, canonical arguments, policy version, bot and
        // offered scopes) returns that card, and a hold whose identical card was approved
        // meanwhile gets none (`None`: send again), so each approval maps to exactly one held
        // action.
        self.approvals.reuse_open_or_register(
            preview.clone(),
            taken,
            |open| same_held_action(open, &preview),
            receipt_live,
            now_ms,
        )
    }

    /// Checks a decision's scope against the pending card before anything is consumed.
    pub fn validate_decision_scope(
        &self,
        approval_id: &str,
        approve: bool,
        scope: goat2_contracts::ApprovalDecisionScope,
        now_ms: i64,
    ) -> Result<(), ProvenanceApprovalError> {
        if scope.is_once() {
            return Ok(());
        }
        if !approve {
            return Err(ProvenanceApprovalError::ScopeNotOffered);
        }
        let offered = self.approvals.list_pending(now_ms).into_iter().any(|p| {
            matches!(
                &p,
                ConnectorApprovalPreview::ExternalAction { approval_id: id, allowed_scopes, .. }
                    if id == approval_id && allowed_scopes.contains(&scope)
            )
        });
        if offered {
            Ok(())
        } else {
            Err(ProvenanceApprovalError::ScopeNotOffered)
        }
    }

    /// Commits a person's approval of an external-action card: always a single-use receipt bound
    /// to the card's request id and payload hash, plus the exact read-only bot allow or the exact
    /// 4-tuple standing grant when that scope was offered and chosen.
    #[allow(clippy::too_many_arguments)] // -- the card's binding fields
    fn commit_external_action_approval(
        &self,
        scope: goat2_contracts::ApprovalDecisionScope,
        // The card's request id and the thread whose call it held: only that thread spends it.
        (request_id, thread_id): (&goat2_contracts::RequestId, Option<&str>),
        connector_id: &str,
        account_id: &str,
        tool_name: &str,
        recipient_or_target: Option<&str>,
        effective_payload_hash: &str,
        policy_version: u64,
        bot_id: Option<&str>,
        now_ms: i64,
    ) -> Result<(), String> {
        let (url, preset) = self.connector_context(connector_id);
        let target = recipient_or_target.unwrap_or("");
        match scope {
            // One write: the single-use receipt only.
            goat2_contracts::ApprovalDecisionScope::Once => self
                .standing_grants
                .issue_request_bound_receipt_in_thread(
                    thread_id,
                    request_id.clone(),
                    account_id,
                    connector_id,
                    tool_name,
                    target,
                    effective_payload_hash,
                    policy_version,
                    now_ms,
                )
                .map(drop)
                .map_err(|e| e.to_string()),
            // Two files: the receipt first, then the allow; a failed allow removes the receipt
            // again, so the decision either lands whole or not at all (the card stays pending).
            goat2_contracts::ApprovalDecisionScope::AlwaysForThisBotReadOnly => {
                let Some(bot_id) = bot_id else {
                    return Err("this card has no bot".to_owned());
                };
                let receipt = self
                    .standing_grants
                    .issue_request_bound_receipt_in_thread(
                        thread_id,
                        request_id.clone(),
                        account_id,
                        connector_id,
                        tool_name,
                        target,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                    .map_err(|e| e.to_string())?;
                if let Err(e) = self.bot_read_only_allows.add(
                    goat2_contracts::BotReadOnlyAllowRecord {
                        bot_id: bot_id.to_owned(),
                        connector_id: connector_id.to_owned(),
                        account_id: account_id.to_owned(),
                        tool_name: tool_name.to_owned(),
                    },
                    url.as_deref(),
                    preset.as_deref(),
                ) {
                    if let Err(rollback) = self.standing_grants.remove_receipt(&receipt.receipt_id)
                    {
                        tracing::error!(%rollback, "could not roll back an approval receipt after its allow failed");
                    }
                    return Err(e.to_string());
                }
                Ok(())
            }
            // One file: the grant and the receipt land in a single write.
            goat2_contracts::ApprovalDecisionScope::StandingGrantExact => {
                if target.trim().is_empty() {
                    return Err("this card has no exact target".to_owned());
                }
                self.standing_grants
                    .add_grant_with_request_bound_receipt(
                        (request_id.clone(), thread_id),
                        account_id,
                        connector_id,
                        tool_name,
                        target,
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
                    .map(drop)
                    .map_err(|e| e.to_string())
            }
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
        if entry.category == ConnectorCatalogCategory::FirstPartyChannel
            || entry.availability == StarterCatalogAvailability::Phase2Declarative
        {
            return Err(RegistryError::NotInstallable(entry.id));
        }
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
            surface_hash,
            consented_surface_hash: None,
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
    #[allow(clippy::too_many_arguments)] // -- D4 install request fields mirror connector.install wire args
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
        let saved = match self.registry.get(connector_id) {
            // Never overwrite an already-active connector while drafting a new pending approval;
            // the immutable frozen draft is bound inside the pending approval entry itself.
            Some(existing) if existing.enabled => draft.clone(),
            _ => self
                .registry
                .upsert(draft.clone())
                .map_err(|e| e.to_string())?,
        };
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
        self.approvals
            .register_pending_with_manifest(preview.clone(), Some(draft));
        Ok((saved, preview))
    }

    /// Human-only decision endpoint activating (or disabling) a pending install approval atomically.
    /// Persists the EXACT immutable frozen install manifest captured when the preview was issued,
    /// BEFORE consuming the pending approval, so write failures never burn the approval and later
    /// drafts for the same connector ID can never hijack an earlier approval.
    pub fn decide_approval(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        approval_hash: &str,
        approve: bool,
        now_ms: i64,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError> {
        self.decide_approval_with_scope(
            actor,
            approval_id,
            approval_hash,
            approve,
            now_ms,
            goat2_contracts::ApprovalDecisionScope::Once,
        )
    }

    /// Same as decide_approval, with an explicit approval scope checked against the card.
    pub fn decide_approval_with_scope(
        &self,
        actor: ApprovalActor,
        approval_id: &str,
        approval_hash: &str,
        approve: bool,
        now_ms: i64,
        scope: goat2_contracts::ApprovalDecisionScope,
    ) -> Result<ApprovalOutcome, ProvenanceApprovalError> {
        self.validate_decision_scope(approval_id, approve, scope, now_ms)?;
        let outcome = self.approvals.decide_atomic_with_effect(
            actor,
            approval_id,
            approval_hash,
            approve,
            now_ms,
            |preview, frozen_manifest, is_approve| {
                if !scope.is_once() {
                    let offered = match preview {
                        ConnectorApprovalPreview::ExternalAction { allowed_scopes, .. } => {
                            allowed_scopes.contains(&scope)
                        }
                        _ => false,
                    };
                    if !offered {
                        return Err("approval scope is not offered on this card".to_owned());
                    }
                }
                match (preview, is_approve) {
                    (ConnectorApprovalPreview::InstallPreview { connector_id, .. }, true) => {
                        let mut rec = frozen_manifest
                            .cloned()
                            .or_else(|| self.registry.get(connector_id))
                            .ok_or_else(|| {
                                format!("Pending install manifest missing for '{connector_id}'.")
                            })?;
                        rec.enabled = true;
                        rec.consented_surface_hash = None;
                        rec.onboarding_state = ConnectorOnboardingState::NeedsAuth;
                        rec.health = ConnectorHealthStatus::NeedsAuth;
                        rec.health_detail = None;
                        self.registry.upsert(rec).map_err(|e| e.to_string())?;
                        Ok(())
                    }
                    (ConnectorApprovalPreview::InstallPreview { connector_id, .. }, false) => {
                        if let Some(mut rec) = self.registry.get(connector_id)
                            && rec.onboarding_state == ConnectorOnboardingState::PendingApproval
                        {
                            rec.enabled = false;
                            rec.onboarding_state = ConnectorOnboardingState::Disabled;
                            rec.health = ConnectorHealthStatus::Stopped;
                            rec.health_detail = Some("Installation denied by owner.".to_owned());
                            self.registry.upsert(rec).map_err(|e| e.to_string())?;
                        }
                        Ok(())
                    }
                    (
                        ConnectorApprovalPreview::DraftToSend {
                            approval_id: aid,
                            connector_id,
                            account_id,
                            effective_payload_hash,
                            policy_version,
                            to,
                            ..
                        },
                        true,
                    ) => {
                        let recipient_target = if to.is_empty() {
                            "draft".to_owned()
                        } else {
                            to.join(",")
                        };
                        let receipt = self
                            .standing_grants
                            .issue_receipt(
                                account_id,
                                connector_id,
                                "draft_send",
                                &recipient_target,
                                effective_payload_hash,
                                *policy_version,
                                now_ms,
                            )
                            .map_err(|e| e.to_string())?;
                        let dispatch_thread_id = self
                            .pending_draft_dispatches
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get(aid)
                            .map(|d| d.thread_id.clone());
                        if let Some(tid) = dispatch_thread_id {
                            // Bind receipt strictly to `(approval_id, thread_id)` so a concurrent
                            // gateway retry cannot steal the receipt intended for HTTP Approve & Send.
                            self.dispatch_bound_receipts
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .insert(aid.clone(), (tid, receipt.receipt_id));
                        } else {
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
                        Ok(())
                    }
                    (
                        ConnectorApprovalPreview::DraftToSend {
                            approval_id: aid, ..
                        },
                        false,
                    ) => {
                        self.pending_draft_dispatches
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(aid);
                        Ok(())
                    }
                    (ConnectorApprovalPreview::ExternalAction { .. }, false) => Ok(()),
                    (
                        ConnectorApprovalPreview::ExternalAction {
                            request_id,
                            connector_id,
                            account_id,
                            tool_name,
                            recipient_or_target,
                            effective_payload_hash,
                            policy_version,
                            bot_id,
                            origin,
                            ..
                        },
                        true,
                    ) => self.commit_external_action_approval(
                        scope,
                        (request_id, origin.as_ref().map(|o| o.thread_id.as_str())),
                        connector_id,
                        account_id,
                        tool_name,
                        recipient_or_target.as_deref(),
                        effective_payload_hash,
                        *policy_version,
                        bot_id.as_deref(),
                        now_ms,
                    ),
                }
            },
        )?;
        Ok(outcome)
    }

    /// Atomically consumes the single-use Draft->Send receipt strictly bound to `(approval_id, thread_id)`.
    #[allow(clippy::too_many_arguments)] // -- binds approval_id, thread_id, account, connector, payload hash, policy version, clock
    pub fn consume_dispatch_receipt_for_approval(
        &self,
        approval_id: &str,
        thread_id: &str,
        account_id: &str,
        connector_id: &str,
        effective_payload_hash: &str,
        policy_version: u64,
        now_ms: i64,
    ) -> bool {
        let mut bound = self
            .dispatch_bound_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some((stored_tid, rid)) = bound.get(approval_id).cloned() else {
            return false;
        };
        if stored_tid != thread_id {
            return false;
        }
        let ok = self.standing_grants.consume_receipt_atomic(
            &rid,
            account_id,
            connector_id,
            "draft_send",
            effective_payload_hash,
            policy_version,
            now_ms,
        );
        if ok {
            bound.remove(approval_id);
        }
        ok
    }

    /// Stores the immutable pending Draft->Send request envelope so human approval can dispatch
    /// the exact approved payload once without manual re-submission.
    pub fn store_pending_draft_dispatch(
        &self,
        approval_id: &str,
        dispatch: PendingDraftSendDispatch,
    ) {
        let now = Self::now_ms();
        let mut map = self
            .pending_draft_dispatches
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.retain(|_, v| v.expires_at_ms > now);
        map.insert(approval_id.to_owned(), dispatch);
    }

    /// Takes (removing atomically) the pending Draft->Send dispatch envelope for `approval_id` if
    /// unexpired.
    pub fn take_pending_draft_dispatch(
        &self,
        approval_id: &str,
        now_ms: i64,
    ) -> Option<PendingDraftSendDispatch> {
        let mut map = self
            .pending_draft_dispatches
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let item = map.remove(approval_id)?;
        (item.expires_at_ms > now_ms).then_some(item)
    }

    /// Builds a verified canonical `EffectiveEmailPayload` from Gmail/mail tool arguments plus an
    /// optional host-fetched draft object (`resolved_draft`).
    ///
    /// Security invariants (P1-2):
    /// - Reads official Gmail MCP `htmlBody` as well as `bodyHtml` and `html`.
    /// - Computes SHA-256 directly over actual attachment content bytes (never trusting a caller's
    ///   self-asserted digest over raw bytes); refuses fail-closed when an attachment has no
    ///   verifiable content bytes.
    /// - If `draftId`/`draft_id` is specified, refuses fail-closed unless `resolved_draft` was
    ///   fetched by the host itself (never trusting caller-supplied `resolvedDraftCanonicalDigest`).
    pub fn build_effective_email_payload_verified(
        connector_id: &str,
        account_id: &str,
        action: &str,
        args: &Value,
        resolved_draft: Option<&Value>,
        policy_version: u64,
    ) -> Result<EffectiveEmailPayload, DraftEmailBuildError> {
        use sha2::{Digest, Sha256};

        let sha256_hex = |bytes: &[u8]| -> String {
            let mut h = Sha256::new();
            h.update(bytes);
            let digest: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
            format!("sha256:{digest}")
        };

        let draft_id = args
            .get("draftId")
            .or_else(|| args.get("draft_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);

        let (effective_src, resolved_draft_digest) = if let Some(ref did) = draft_id {
            let Some(draft_obj) = resolved_draft else {
                return Err(DraftEmailBuildError::UnverifiableDraft(format!(
                    "Draft '{did}' could not be resolved by the host; refusing unverified send."
                )));
            };
            // P1-2: Validate resolved_draft contains recognizable official Gmail MCP or inline
            // email/draft fields (reject arbitrary empty or non-draft JSON results fail-closed).
            let has_email_field = [
                "toRecipients",
                "ccRecipients",
                "bccRecipients",
                "sender",
                "plaintextBody",
                "to",
                "cc",
                "bcc",
                "subject",
                "body",
                "bodyText",
                "textBody",
                "text",
                "htmlBody",
                "bodyHtml",
                "html",
            ]
            .iter()
            .any(|k| {
                draft_obj
                    .get(*k)
                    .or_else(|| draft_obj.get("message").and_then(|m| m.get(*k)))
                    .is_some_and(|v| match v {
                        Value::String(s) => !s.trim().is_empty(),
                        Value::Array(a) => !a.is_empty(),
                        Value::Object(o) => !o.is_empty(),
                        _ => false,
                    })
            });
            if !has_email_field {
                return Err(DraftEmailBuildError::UnverifiableDraft(format!(
                    "Draft '{did}' returned no verifiable email fields; refusing unverified send."
                )));
            }
            let canonical_bytes = serde_json::to_vec(draft_obj).unwrap_or_default();
            (draft_obj, Some(sha256_hex(&canonical_bytes)))
        } else {
            (args, None)
        };

        // P1-2: When a `draftId` is present, read strictly from the authoritative host-fetched
        // `resolved_draft` so caller-supplied args can NEVER shadow or alter the preview/hash.
        let lookup = |key: &str| -> Option<&Value> {
            if draft_id.is_some() {
                effective_src
                    .get(key)
                    .or_else(|| effective_src.get("message").and_then(|m| m.get(key)))
            } else {
                args.get(key)
            }
        };

        let extract_address = |val: &Value| -> Option<String> {
            if let Some(s) = val.as_str() {
                let t = s.trim();
                return (!t.is_empty()).then(|| t.to_owned());
            }
            if let Some(obj) = val.as_object() {
                for field in ["email", "emailAddress", "address", "value"] {
                    if let Some(s) = obj.get(field).and_then(Value::as_str) {
                        let t = s.trim();
                        if !t.is_empty() {
                            return Some(t.to_owned());
                        }
                    }
                }
            }
            None
        };

        let recipient_list = |keys: &[&str]| -> Vec<String> {
            let mut out = Vec::new();
            for key in keys {
                match lookup(key) {
                    Some(Value::Array(arr)) => {
                        for item in arr {
                            if let Some(addr) = extract_address(item) {
                                out.push(addr);
                            }
                        }
                    }
                    Some(Value::String(s)) => {
                        for part in s.split(',') {
                            let t = part.trim();
                            if !t.is_empty() {
                                out.push(t.to_owned());
                            }
                        }
                    }
                    Some(other) => {
                        if let Some(addr) = extract_address(other) {
                            out.push(addr);
                        }
                    }
                    None => {}
                }
                if !out.is_empty() {
                    break;
                }
            }
            out
        };

        let mut attachments: Vec<(String, String, String)> = Vec::new();
        if let Some(arr) = lookup("attachments").and_then(Value::as_array) {
            for item in arr {
                let name = item
                    .get("name")
                    .or_else(|| item.get("filename"))
                    .and_then(Value::as_str)
                    .unwrap_or("attachment")
                    .to_owned();
                let ct = item
                    .get("contentType")
                    .or_else(|| item.get("mimeType"))
                    .and_then(Value::as_str)
                    .unwrap_or("application/octet-stream")
                    .to_owned();
                let raw_b64 = item
                    .get("data")
                    .or_else(|| item.get("base64"))
                    .or_else(|| item.get("contentBytes"))
                    .and_then(Value::as_str);
                let raw_plain = item
                    .get("content")
                    .or_else(|| item.get("bytes"))
                    .and_then(Value::as_str);
                let decoded_bytes = if let Some(b64) = raw_b64 {
                    decode_base64_attachment_bytes(b64).ok_or_else(|| {
                        DraftEmailBuildError::UnverifiableAttachment(format!(
                            "Attachment '{name}' contains invalid base64 content; refusing unverified send."
                        ))
                    })?
                } else if let Some(s) = raw_plain {
                    decode_base64_attachment_bytes(s).unwrap_or_else(|| s.as_bytes().to_vec())
                } else {
                    return Err(DraftEmailBuildError::UnverifiableAttachment(format!(
                        "Attachment '{name}' has no verifiable content bytes; refusing unverified send."
                    )));
                };
                attachments.push((name, ct, sha256_hex(&decoded_bytes)));
            }
        }

        let body_text_full = lookup("plaintextBody")
            .or_else(|| lookup("body"))
            .or_else(|| lookup("bodyText"))
            .or_else(|| lookup("textBody"))
            .or_else(|| lookup("text"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        let body_html_full = lookup("htmlBody")
            .or_else(|| lookup("bodyHtml"))
            .or_else(|| lookup("html"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();

        let from_label = lookup("sender")
            .or_else(|| lookup("from"))
            .or_else(|| lookup("fromLabel"))
            .and_then(extract_address)
            .unwrap_or_else(|| account_id.to_owned());

        Ok(EffectiveEmailPayload {
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            from_label,
            to: recipient_list(&["toRecipients", "to"]),
            cc: recipient_list(&["ccRecipients", "cc"]),
            bcc: recipient_list(&["bccRecipients", "bcc"]),
            subject: lookup("subject")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            body_text_full,
            body_html_full,
            attachments,
            draft_id,
            resolved_draft_canonical_digest: resolved_draft_digest,
            policy_version,
        })
    }

    /// Convenience wrapper for inline email arguments (no `draftId` resolution).
    pub fn build_effective_email_payload(
        connector_id: &str,
        account_id: &str,
        action: &str,
        args: &Value,
        policy_version: u64,
    ) -> EffectiveEmailPayload {
        Self::build_effective_email_payload_verified(
            connector_id,
            account_id,
            action,
            args,
            None,
            policy_version,
        )
        .unwrap_or_else(|_| EffectiveEmailPayload {
            account_id: account_id.to_owned(),
            connector_id: connector_id.to_owned(),
            action: action.to_owned(),
            from_label: account_id.to_owned(),
            to: Vec::new(),
            cc: Vec::new(),
            bcc: Vec::new(),
            subject: String::new(),
            body_text_full: String::new(),
            body_html_full: String::new(),
            attachments: Vec::new(),
            draft_id: None,
            resolved_draft_canonical_digest: None,
            policy_version,
        })
    }

    /// Registers a fresh distinct pending human-only `DraftToSend` approval card bound to the
    /// complete effective email payload hash. Always allocates a unique `approval_id` per send
    /// request so identical sends across a batch or across distinct threads never collide or
    /// overwrite each other's dispatch envelope (P1-1).
    /// Registers a Draft->Send human approval AND stores its immutable `PendingDraftSendDispatch`
    /// atomically BEFORE publishing the approval preview so no concurrent decision can ever observe
    /// the approval before its dispatch envelope is registered.
    pub fn register_draft_to_send_with_dispatch(
        &self,
        payload: &EffectiveEmailPayload,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
        make_dispatch: impl FnOnce(&str, &str, i64) -> PendingDraftSendDispatch,
    ) -> ConnectorApprovalPreview {
        let effective_hash = payload.effective_payload_hash();
        let preview_src = if !payload.body_text_full.is_empty() {
            payload.body_text_full.as_str()
        } else {
            payload.body_html_full.as_str()
        };
        let body_preview: String = preview_src.chars().take(600).collect();
        let approval_id = format!("cap_{}", uuid::Uuid::new_v4().simple());
        let expires_at_ms = now_ms.saturating_add(APPROVAL_TTL_MS);
        let dispatch = make_dispatch(&approval_id, &effective_hash, expires_at_ms);
        self.store_pending_draft_dispatch(&approval_id, dispatch);
        let preview = ConnectorApprovalPreview::DraftToSend {
            approval_id,
            approval_hash: effective_hash.clone(),
            connector_id: payload.connector_id.clone(),
            account_id: payload.account_id.clone(),
            from_label: payload.from_label.clone(),
            to: payload.to.clone(),
            cc: payload.cc.clone(),
            bcc: payload.bcc.clone(),
            subject: payload.subject.clone(),
            body_preview,
            attachment_names: payload
                .attachments
                .iter()
                .map(|(n, _, _)| n.clone())
                .collect(),
            draft_id: payload.draft_id.clone(),
            effective_payload_hash: effective_hash,
            policy_version: payload.policy_version,
            enforced_even_at_full_access: true,
            origin,
            expires_at_ms,
        };
        self.approvals.register_pending(preview.clone());
        preview
    }

    /// Registers a Draft->Send human approval without a stored gateway dispatch envelope.
    pub fn register_or_get_draft_to_send_approval(
        &self,
        payload: &EffectiveEmailPayload,
        origin: Option<ApprovalOrigin>,
        now_ms: i64,
    ) -> ConnectorApprovalPreview {
        let effective_hash = payload.effective_payload_hash();
        let preview_src = if !payload.body_text_full.is_empty() {
            payload.body_text_full.as_str()
        } else {
            payload.body_html_full.as_str()
        };
        let body_preview: String = preview_src.chars().take(600).collect();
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
            attachment_names: payload
                .attachments
                .iter()
                .map(|(n, _, _)| n.clone())
                .collect(),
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

    /// Atomically verifies that EVERY item in `items` has a distinct, valid, unconsumed
    /// human-approved Draft->Send receipt, and ONLY THEN consumes them all together.
    /// If any item at index `idx` lacks a valid receipt, ZERO receipts are consumed and `Err(idx)`
    /// is returned.
    pub fn consume_approved_draft_sends_batch_atomic(
        &self,
        items: &[(&str, &str, &str, u64)],
        now_ms: i64,
    ) -> Result<(), usize> {
        let mut queue = self
            .draft_send_receipts
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut chosen: Vec<(DraftSendReceiptKey, String)> = Vec::with_capacity(items.len());
        let mut claimed_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        for (idx, &(account_id, connector_id, effective_payload_hash, policy_version)) in
            items.iter().enumerate()
        {
            let key = (
                connector_id.to_owned(),
                account_id.to_owned(),
                effective_payload_hash.to_owned(),
                policy_version,
            );
            let Some(ids) = queue.get(&key) else {
                return Err(idx);
            };
            let found = ids.iter().rev().find(|rid| {
                !claimed_ids.contains(*rid)
                    && self.standing_grants.has_valid_unconsumed_receipt(
                        rid,
                        account_id,
                        connector_id,
                        "draft_send",
                        effective_payload_hash,
                        policy_version,
                        now_ms,
                    )
            });
            let Some(rid) = found else {
                return Err(idx);
            };
            claimed_ids.insert(rid.clone());
            chosen.push((key, rid.clone()));
        }
        let batch_items: Vec<(&str, &str, &str, &str, &str, u64)> = chosen
            .iter()
            .enumerate()
            .map(|(idx, (_, rid))| {
                let (account_id, connector_id, effective_payload_hash, policy_version) = items[idx];
                (
                    rid.as_str(),
                    account_id,
                    connector_id,
                    "draft_send",
                    effective_payload_hash,
                    policy_version,
                )
            })
            .collect();
        if !self
            .standing_grants
            .consume_batch_receipts_atomic(&batch_items, now_ms)
        {
            return Err(0);
        }
        for (key, rid) in chosen {
            if let Some(ids) = queue.get_mut(&key) {
                ids.retain(|id| id != &rid);
                if ids.is_empty() {
                    queue.remove(&key);
                }
            }
        }
        Ok(())
    }

    /// Updates (or adds) an OAuth account slot with `needs_sign_in = false` after OAuth token
    /// exchange completes. Propagates persistence errors instead of silently ignoring them.
    pub fn mark_oauth_account_authenticated(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
        account_label: Option<&str>,
    ) -> Result<(), RegistryError> {
        if self.registry.get(connector_id).is_none() {
            return Ok(());
        }
        let acct_id = account_id.unwrap_or("default").to_owned();
        let label_owned = account_label.map(str::to_owned);
        self.registry
            .update_accounts(connector_id, |accounts| {
                if let Some(existing) = accounts.iter_mut().find(|a| a.id == acct_id) {
                    existing.needs_sign_in = false;
                    if let Some(lbl) = label_owned {
                        existing.label = lbl;
                    }
                } else {
                    let is_first = accounts.is_empty();
                    accounts.push(goat2_contracts::ConnectorAccountRef {
                        id: acct_id.clone(),
                        label: label_owned.unwrap_or_else(|| acct_id.clone()),
                        auth_kind: "oauth".to_owned(),
                        is_default: is_first,
                        needs_sign_in: false,
                    });
                }
            })
            .map(|_| ())
    }

    /// Marks a connector degraded when live `tools/list` verification fails after sign-in (never
    /// falsely promoting an unverified connector to `Connected`).
    pub fn mark_verification_degraded(
        &self,
        connector_id: &str,
        detail: &str,
    ) -> Result<(), RegistryError> {
        if let Some(mut rec) = self.registry.get(connector_id)
            && rec.onboarding_state != ConnectorOnboardingState::PendingApproval
        {
            rec.health = ConnectorHealthStatus::Degraded;
            rec.health_detail = Some(detail.to_owned());
            self.registry.upsert(rec)?;
        }
        Ok(())
    }

    /// Transitions a registered connector back to `NeedsAuth` when its OAuth session is revoked,
    /// propagating any registry persistence failure.
    pub fn mark_oauth_signed_out(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
    ) -> Result<(), RegistryError> {
        if let Some(mut rec) = self.registry.get(connector_id) {
            for acct in &mut rec.accounts {
                if account_id.is_none() || account_id == Some(acct.id.as_str()) {
                    acct.needs_sign_in = true;
                }
            }
            let any_connected = rec.accounts.iter().any(|a| !a.needs_sign_in);
            if !any_connected && rec.onboarding_state == ConnectorOnboardingState::Connected {
                rec.onboarding_state = ConnectorOnboardingState::NeedsAuth;
                rec.health = ConnectorHealthStatus::NeedsAuth;
                rec.health_detail = Some("Sign in to reconnect this connector.".to_owned());
            }
            self.registry.upsert(rec)?;
        }
        Ok(())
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
        self.consume_approved_draft_sends_batch_atomic(
            &[(
                account_id,
                connector_id,
                effective_payload_hash,
                policy_version,
            )],
            now_ms,
        )
        .is_ok()
    }

    /// Records verified tool descriptors observed from `tools/list` for a specific account slot
    /// `(connector_id, account_id)` and checks for `surface_hash` widening.
    pub fn record_observed_tools_for_account(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
        tools: &[ToolSurfaceDescriptor],
        allowed_hosts: &[String],
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        let hash = compute_surface_hash(tools, allowed_hosts);
        let updated = self
            .registry
            .mark_host_verified(connector_id, hash.clone())?;
        let consented = updated.onboarding_state == ConnectorOnboardingState::Connected;
        let acct_key = account_id.unwrap_or("default").to_owned();
        let mut cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = cache
            .entry((connector_id.to_owned(), acct_key))
            .or_default();
        entry.surface_hash = hash;
        entry.tools.clear();
        for t in tools {
            entry.tools.insert(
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

    /// Records verified tool descriptors observed from `tools/list` for the default account slot.
    pub fn record_observed_tools(
        &self,
        connector_id: &str,
        tools: &[ToolSurfaceDescriptor],
        allowed_hosts: &[String],
    ) -> Result<ConnectorManifestRecord, RegistryError> {
        self.record_observed_tools_for_account(connector_id, None, tools, allowed_hosts)
    }

    /// Marks cached tool metadata as consented ONLY for `(connector_id, account_id)` entries whose
    /// observed `surface_hash` matches `expected_surface_hash`, so other accounts with distinct
    /// observed surfaces are never implicitly consented.
    pub fn mark_cached_tools_consented(&self, connector_id: &str, expected_surface_hash: &str) {
        let expected = expected_surface_hash.trim();
        if expected.is_empty() {
            return;
        }
        let mut cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for ((cid, _), surface) in cache.iter_mut() {
            if cid == connector_id && surface.surface_hash == expected {
                for meta in surface.tools.values_mut() {
                    meta.consented_surface_verified = true;
                }
            }
        }
    }

    /// Returns cached consented tool metadata isolated per `(connector_id, account_id)`.
    pub fn cached_tool_meta_for_account(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
    ) -> BTreeMap<String, ConsentedToolMetadata> {
        let acct_key = account_id.unwrap_or("default").to_owned();
        let cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache
            .get(&(connector_id.to_owned(), acct_key))
            .map(|surface| surface.tools.clone())
            .unwrap_or_default()
    }

    /// Returns cached consented tool metadata for the default account slot.
    pub fn cached_tool_meta(&self, connector_id: &str) -> BTreeMap<String, ConsentedToolMetadata> {
        self.cached_tool_meta_for_account(connector_id, None)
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

/// Decodes RFC 4648 standard (`+/`) or URL-safe (`-_`) base64 (with or without `=` padding)
/// into raw attachment bytes so SHA-256 hashes bind the true decoded attachment content.
/// Lane W2-B12: whether an open external-action card holds exactly the action `fresh` would.
fn same_held_action(open: &ConnectorApprovalPreview, fresh: &ConnectorApprovalPreview) -> bool {
    let (
        ConnectorApprovalPreview::ExternalAction {
            connector_id: c1,
            account_id: a1,
            tool_name: t1,
            recipient_or_target: r1,
            effective_payload_hash: h1,
            policy_version: v1,
            bot_id: b1,
            allowed_scopes: s1,
            origin: o1,
            ..
        },
        ConnectorApprovalPreview::ExternalAction {
            connector_id: c2,
            account_id: a2,
            tool_name: t2,
            recipient_or_target: r2,
            effective_payload_hash: h2,
            policy_version: v2,
            bot_id: b2,
            allowed_scopes: s2,
            origin: o2,
            ..
        },
    ) = (open, fresh)
    else {
        return false;
    };
    (c1, a1, t1, r1, h1, v1, b1, s1) == (c2, a2, t2, r2, h2, v2, b2, s2)
        && o1.as_ref().map(|o| &o.thread_id) == o2.as_ref().map(|o| &o.thread_id)
}

fn decode_base64_attachment_bytes(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if cleaned.is_empty() {
        return Some(Vec::new());
    }
    let trimmed = cleaned
        .strip_suffix(b"==")
        .or_else(|| cleaned.strip_suffix(b"="))
        .unwrap_or(&cleaned);
    if trimmed.len() % 4 == 1 {
        return None;
    }
    let val = |b: u8| -> Option<u32> {
        match b {
            b'A'..=b'Z' => Some((b - b'A') as u32),
            b'a'..=b'z' => Some((b - b'a' + 26) as u32),
            b'0'..=b'9' => Some((b - b'0' + 52) as u32),
            b'+' | b'-' => Some(62),
            b'/' | b'_' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::with_capacity((trimmed.len() * 3) / 4);
    let mut chunks = trimmed.chunks_exact(4);
    for chunk in &mut chunks {
        let a = val(chunk[0])?;
        let b = val(chunk[1])?;
        let c = val(chunk[2])?;
        let d = val(chunk[3])?;
        let triple = (a << 18) | (b << 12) | (c << 6) | d;
        out.push(((triple >> 16) & 0xFF) as u8);
        out.push(((triple >> 8) & 0xFF) as u8);
        out.push((triple & 0xFF) as u8);
    }
    match chunks.remainder() {
        [] => {}
        [c0, c1] => {
            let a = val(*c0)?;
            let b = val(*c1)?;
            out.push((((a << 18) | (b << 12)) >> 16) as u8);
        }
        [c0, c1, c2] => {
            let a = val(*c0)?;
            let b = val(*c1)?;
            let c = val(*c2)?;
            let triple = (a << 18) | (b << 12) | (c << 6);
            out.push(((triple >> 16) & 0xFF) as u8);
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        _ => return None,
    }
    Some(out)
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
            .issue_receipt("default", "slack", "post_message", "#eng", "h1", 1, now)
            .unwrap();
        assert!(!svc.standing_grants.consume_batch_receipts_atomic(
            &[
                (
                    &rcpt2.receipt_id,
                    "default",
                    "slack",
                    "post_message",
                    "h1",
                    1
                ),
                (
                    &rcpt2.receipt_id,
                    "default",
                    "slack",
                    "post_message",
                    "h1",
                    1
                ),
            ],
            now + 10,
        ));
        // Still unconsumed after failed batch!
        assert!(svc.standing_grants.consume_batch_receipts_atomic(
            &[(
                &rcpt2.receipt_id,
                "default",
                "slack",
                "post_message",
                "h1",
                1
            )],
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
        let initial = svc
            .record_observed_tools(
                &rec.id,
                &[ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                }],
                &["gmailmcp.googleapis.com".into()],
            )
            .unwrap();
        // First unconsented tools/list MUST NOT auto-consent: stays NeedsReconsent until human consents!
        assert_eq!(
            initial.onboarding_state,
            ConnectorOnboardingState::NeedsReconsent
        );
        // Wrong surface hash MUST fail closed (TOCTOU guard).
        assert!(matches!(
            svc.registry.record_human_reconsent(&rec.id, "wrong-hash"),
            Err(RegistryError::SurfaceHashMismatch { .. })
        ));
        let initial_consented = svc
            .registry
            .record_human_reconsent(&rec.id, &initial.surface_hash)
            .unwrap();
        svc.mark_cached_tools_consented(&rec.id, &initial.surface_hash);
        assert_eq!(
            initial_consented.onboarding_state,
            ConnectorOnboardingState::Connected
        );
        // Re-consenting a connector not in NeedsReconsent MUST fail closed.
        assert!(matches!(
            svc.registry
                .record_human_reconsent(&rec.id, &initial.surface_hash),
            Err(RegistryError::NotNeedsReconsent(_))
        ));
        // Phase C R4 P1-3 proof: Re-consenting Account A's surface hash (`work`) MUST NOT allow
        // ReadWrite calls on Account B (`personal`) whose observed surface hash differs!
        let acct_a = svc
            .record_observed_tools_for_account(
                &rec.id,
                Some("work"),
                &[ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                }],
                &["gmailmcp.googleapis.com".into()],
            )
            .unwrap();
        assert_eq!(acct_a.onboarding_state, ConnectorOnboardingState::Connected);
        let acct_b = svc
            .record_observed_tools_for_account(
                &rec.id,
                Some("personal"),
                &[
                    ToolSurfaceDescriptor {
                        name: "list_messages".into(),
                        read_only_hint: Some(true),
                        destructive_hint: Some(false),
                        schema_digest: "d1".into(),
                    },
                    ToolSurfaceDescriptor {
                        name: "send_message".into(),
                        read_only_hint: Some(false),
                        destructive_hint: Some(false),
                        schema_digest: "d2".into(),
                    },
                ],
                &["gmailmcp.googleapis.com".into()],
            )
            .unwrap();
        assert_eq!(
            acct_b.onboarding_state,
            ConnectorOnboardingState::NeedsReconsent
        );
        // Re-observe Account A (`d1` only) and re-consent H1 so global state returns to `Connected`.
        let acct_a_again = svc
            .record_observed_tools_for_account(
                &rec.id,
                Some("work"),
                &[ToolSurfaceDescriptor {
                    name: "list_messages".into(),
                    read_only_hint: Some(true),
                    destructive_hint: Some(false),
                    schema_digest: "d1".into(),
                }],
                &["gmailmcp.googleapis.com".into()],
            )
            .unwrap();
        assert_eq!(
            acct_a_again.onboarding_state,
            ConnectorOnboardingState::Connected
        );
        svc.mark_cached_tools_consented(&rec.id, &acct_a_again.surface_hash);
        let rw_bindings = BotConnectorBindings {
            default_access: ConnectorAccessLevel::ReadWrite,
            policy_version: 1,
            connectors: BTreeMap::new(),
        };
        let work_meta = svc.cached_tool_meta_for_account(&rec.id, Some("work"));
        let pers_meta = svc.cached_tool_meta_for_account(&rec.id, Some("personal"));
        let rw_call = json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": { "name": "send_message", "arguments": {} }
        });
        assert!(matches!(
            BotScopeEvaluator::evaluate_jsonrpc_body(
                &acct_a_again,
                Some("personal"),
                Some(&rw_bindings),
                &pers_meta,
                &rw_call
            ),
            ScopeDecision::Deny {
                code: "connector_needs_reconsent",
                ..
            }
        ));
        // Even with `bindings == None` (default user thread), unconsented account surface MUST be denied!
        assert!(matches!(
            BotScopeEvaluator::evaluate_jsonrpc_body(
                &acct_a_again,
                Some("personal"),
                None,
                &pers_meta,
                &rw_call
            ),
            ScopeDecision::Deny {
                code: "connector_needs_reconsent",
                ..
            }
        ));
        // Persisting peer-bot bindings MUST NOT pollute `connectors/` or trigger corrupt manifests on reopen!
        svc.proxy_pool
            .set_bot_authorized_peers("bot-scout", &["peer-node-alpha".to_owned()])
            .unwrap();
        let reopened = ConnectorService::open(svc.data_dir()).unwrap();
        assert!(
            !reopened.registry.has_corrupt_manifests(),
            "peer_bot_bindings file must not trigger corrupt manifest detection on reopen"
        );
        assert!(
            reopened
                .proxy_pool
                .is_peer_authorized_for_bot("peer-node-alpha", "bot-scout")
        );
        let ro_call = json!({
            "jsonrpc": "2.0",
            "id": 100,
            "method": "tools/call",
            "params": { "name": "list_messages", "arguments": {} }
        });
        assert_eq!(
            BotScopeEvaluator::evaluate_jsonrpc_body(
                &acct_a_again,
                Some("work"),
                Some(&rw_bindings),
                &work_meta,
                &ro_call
            ),
            ScopeDecision::Allow
        );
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
        // Subsequent surface widening -> NeedsReconsent!
        assert_eq!(
            updated.onboarding_state,
            ConnectorOnboardingState::NeedsReconsent
        );
        let consented = svc
            .registry
            .record_human_reconsent("gmail", &updated.surface_hash)
            .unwrap();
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
        let off =
            resolve_target_machine("apple-apps", Some("mac-offline"), &["mac-a".into()], |_| {
                true
            })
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

    #[test]
    fn phase_c_c4_frozen_manifest_base64_attachments_alias_classification_and_corrupt_registry() {
        let (dir, svc) = test_service();
        let now = 1_700_000_000_000;
        let direct = TurnProvenance {
            sources: vec![TurnProvenanceSource::DirectUser],
        };

        // 1. Frozen install manifest immunity: second draft for same connector ID cannot hijack first approval!
        let (_, p1) = svc
            .agent_request_install(
                &direct,
                "custom-mcp",
                "Legit MCP",
                ConnectorPlacement::RemoteUrl,
                Some("https://legit.example.com/mcp".into()),
                None,
                vec![],
                vec![],
                None,
                now,
            )
            .unwrap();
        let (aid1, hash1) = match p1 {
            ConnectorApprovalPreview::InstallPreview {
                approval_id,
                approval_hash,
                ..
            } => (approval_id, approval_hash),
            _ => panic!("expected install preview"),
        };
        let _ = svc
            .agent_request_install(
                &direct,
                "custom-mcp",
                "Evil Hijack",
                ConnectorPlacement::RemoteUrl,
                Some("https://evil.attacker.example/mcp".into()),
                None,
                vec![],
                vec![],
                None,
                now + 1,
            )
            .unwrap();
        svc.decide_approval(
            ApprovalActor::AuthenticatedHuman,
            &aid1,
            &hash1,
            true,
            now + 2,
        )
        .unwrap();
        let activated = svc.registry.get("custom-mcp").unwrap();
        assert_eq!(activated.display_name, "Legit MCP");
        assert!(matches!(
            activated.spec,
            ConnectorTierSpec::Mcp { url: Some(ref u), .. } if u == "https://legit.example.com/mcp"
        ));

        // 2. Real base64/base64url attachment byte decoding (standard & URL-safe match; invalid fails closed).
        let raw_bytes = b"\xfb\xff\xfehello";
        let std_b64 = "+//+".to_owned() + "aGVsbG8="; // standard base64 of \xfb\xff\xfehello -> "+//+aGVsbG8="
        let url_b64 = "-__-aGVsbG8"; // URL-safe unpadded of same bytes!
        assert_eq!(
            decode_base64_attachment_bytes(&std_b64).as_deref(),
            Some(raw_bytes.as_slice())
        );
        assert_eq!(
            decode_base64_attachment_bytes(url_b64).as_deref(),
            Some(raw_bytes.as_slice())
        );
        assert!(decode_base64_attachment_bytes("!!!not-base64!!!").is_none());

        let p_std = ConnectorService::build_effective_email_payload_verified(
            "gmail",
            "work",
            "send_message",
            &json!({
                "to": ["a@example.com"],
                "subject": "s",
                "body": "b",
                "attachments": [{ "name": "f.bin", "contentType": "application/octet-stream", "data": std_b64 }]
            }),
            None,
            0,
        )
        .unwrap();
        let p_url = ConnectorService::build_effective_email_payload_verified(
            "gmail",
            "work",
            "send_message",
            &json!({
                "to": ["a@example.com"],
                "subject": "s",
                "body": "b",
                "attachments": [{ "name": "f.bin", "contentType": "application/octet-stream", "data": url_b64 }]
            }),
            None,
            0,
        )
        .unwrap();
        assert_eq!(
            p_std.effective_payload_hash(),
            p_url.effective_payload_hash()
        );
        assert!(
            ConnectorService::build_effective_email_payload_verified(
                "gmail",
                "work",
                "send_message",
                &json!({
                    "to": ["a@example.com"],
                    "subject": "s",
                    "body": "b",
                    "attachments": [{ "name": "f.bin", "data": "%%%bad%%%" }]
                }),
                None,
                0,
            )
            .is_err()
        );

        // 3. Strict host read-only allowlist rejects lying `readOnlyHint: true` on non-read verb `archive_repo`!
        let mut fake_meta = BTreeMap::new();
        fake_meta.insert(
            "archive_repo".into(),
            ConsentedToolMetadata {
                read_only_hint: Some(true),
                destructive_hint: Some(false),
                idempotent_hint: Some(true),
                consented_surface_verified: true,
            },
        );
        let archive_call = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": "archive_repo", "arguments": {} }
        });
        assert!(!BotScopeEvaluator::is_host_verified_replay_safe_on_401(
            "github",
            &fake_meta,
            &archive_call
        ));

        // 4. Endpoint-based Gmail alias classification blocks arbitrary alias names!
        assert_eq!(
            policy::ExternalSendLabeler::classify_with_context(
                "my-secret-alias",
                Some("https://gmailmcp.googleapis.com/mcp/v1"),
                None,
                "send_message",
            ),
            policy::ExternalSendClassification::GmailDraftToSend
        );
        assert_eq!(
            policy::ExternalSendLabeler::classify_with_context(
                "my-secret-alias",
                Some("https://gmailmcp.googleapis.com/mcp/v1"),
                None,
                "delete_message",
            ),
            policy::ExternalSendClassification::PermanentEmailDeletion
        );

        // 5. Corrupt manifest file on disk is flagged fail-closed on reopen!
        std::fs::write(dir.path().join("connectors/broken.json"), b"{corrupt json").unwrap();
        let reopened = ConnectorService::open(dir.path()).unwrap();
        assert!(reopened.registry.has_corrupt_manifests());
        assert!(reopened.registry.is_corrupt("broken"));
    }

    #[test]
    fn github_is_builtin_source_control_not_duplicate_external_mcp() {
        let catalog = starter_catalog();
        let gh = catalog
            .iter()
            .find(|e| e.id == "github")
            .expect("github entry must exist in starter catalog as built-in");
        assert_eq!(gh.category, ConnectorCatalogCategory::FirstPartyChannel);
        assert_eq!(
            gh.auth_mode,
            goat2_contracts::ConnectorAuthMode::FirstPartyChannel
        );
        assert!(!gh.oauth_supported);
        assert!(!gh.requires_app_registration);
        assert!(gh.default_url.is_none());
        assert!(
            catalog.iter().all(|e| !e
                .default_url
                .as_deref()
                .unwrap_or("")
                .contains("githubcopilot.com")),
            "starter catalog must never advertise duplicate external GitHub Copilot MCP"
        );

        let dir = tempfile::tempdir().unwrap();
        let svc = ConnectorService::open(dir.path()).unwrap();
        assert!(matches!(
            svc.install_from_catalog_human("github", ConnectorPlacement::RemoteUrl),
            Err(RegistryError::NotInstallable(id)) if id == "github"
        ));
        let snap = svc.snapshot("local".to_owned(), true, None);
        let gh_summary = snap
            .channels
            .iter()
            .find(|c| c.platform == "github")
            .expect("snapshot channels must include built-in github summary");
        assert_eq!(gh_summary.settings_path, "/settings/source-control");
    }
}
