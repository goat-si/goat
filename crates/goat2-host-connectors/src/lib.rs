//! GOAT 2 Personal Extensible Bot Connectors Runtime (Layer 3).
//!
//! Trait-driven inversion of control: zero upward dependency on L5 `goat2-host-mcp`, re-exported
//! via L4 `goat2-host-ports` so `goat2-host-core` adds 0 internal dependencies and 0 `Inner` fields.

pub mod auto_review;
mod card_text;
pub mod catalog;
pub mod declarative;
pub mod google_ai_transfer;
pub mod google_ledger;
pub mod google_purge;
pub mod google_scope;
pub mod health;
pub mod peer_proxy;
pub mod policy;
pub mod provenance;
pub mod registry;
pub mod scope;
pub mod token_flight;
pub mod tool_policy;

#[cfg(test)]
mod approval_scope_tests;
#[cfg(test)]
mod microsoft_365_tests;

mod service_approvals;
mod service_drafts;

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use goat2_contracts::{
    ConnectorApprovalPreview, ConnectorChannelSummary, ConnectorHealthStatus,
    ConnectorManifestRecord, ConnectorOnboardingState, ConnectorsSnapshot, is_valid_connector_id,
};
use serde_json::Value;

use crate::catalog::{default_channel_summaries, starter_catalog};
use crate::declarative::DeclarativeRuntime;
use crate::health::ConnectorHealthMonitor;
use crate::peer_proxy::PeerMcpProxyPool;
use crate::policy::StandingGrantStore;
use crate::provenance::{HumanConnectorApprovalStore, RunProvenanceTracker};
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
pub(crate) struct CachedAccountToolSurface {
    surface_hash: String,
    tools: BTreeMap<String, ConsentedToolMetadata>,
    billable_tools: BTreeSet<String>,
    billable_surface_loaded: bool,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct PersistedBillableTools {
    #[serde(default)]
    connectors: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

const BILLABLE_TOOLS_FILENAME: &str = "connector_billable_tools.json";
const MAX_BILLABLE_TOOLS_FILE_BYTES: u64 = 1 << 20;

fn read_regular_file_capped(path: &Path, cap: u64) -> Option<Vec<u8>> {
    use std::io::Read;
    let file = {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(0o4000)
                .open(path)
                .ok()?
        }
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(0x0004)
                .open(path)
                .ok()?
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
            let lower = path.to_string_lossy().to_ascii_lowercase();
            if lower.starts_with(r"\\.\")
                || lower.starts_with(r"\\?\pipe\")
                || lower.starts_with("//./")
                || lower.starts_with("//?/pipe/")
            {
                return None;
            }
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | SECURITY_SQOS_PRESENT)
                .open(path)
                .ok()?;
            let ft = file.metadata().ok()?.file_type();
            if ft.is_symlink() || !ft.is_file() {
                return None;
            }
            file
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly",
            windows
        )))]
        {
            return None;
        }
    };
    let meta = file.metadata().ok()?;
    if !meta.file_type().is_file() || meta.len() > cap {
        return None;
    }
    let mut buf = Vec::new();
    file.take(cap + 1).read_to_end(&mut buf).ok()?;
    (buf.len() as u64 <= cap).then_some(buf)
}

fn load_persisted_billable_tools(
    data_dir: &Path,
) -> BTreeMap<(String, String), CachedAccountToolSurface> {
    let path = data_dir.join(BILLABLE_TOOLS_FILENAME);
    let Some(raw) = read_regular_file_capped(&path, MAX_BILLABLE_TOOLS_FILE_BYTES) else {
        return BTreeMap::new();
    };
    let Ok(parsed) = serde_json::from_slice::<PersistedBillableTools>(&raw) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for (connector_id, accounts) in parsed.connectors {
        for (account_id, billable_tools) in accounts {
            out.insert(
                (connector_id.clone(), account_id),
                CachedAccountToolSurface {
                    billable_tools,
                    billable_surface_loaded: true,
                    ..CachedAccountToolSurface::default()
                },
            );
        }
    }
    out
}

pub(crate) fn persist_billable_tools(
    data_dir: &Path,
    cache: &BTreeMap<(String, String), CachedAccountToolSurface>,
) {
    let mut persisted = PersistedBillableTools::default();
    for ((connector_id, account_id), surface) in cache {
        if surface.billable_surface_loaded || !surface.billable_tools.is_empty() {
            persisted
                .connectors
                .entry(connector_id.clone())
                .or_default()
                .insert(account_id.clone(), surface.billable_tools.clone());
        }
    }
    let Ok(bytes) = serde_json::to_vec(&persisted) else {
        return;
    };
    let path = data_dir.join(BILLABLE_TOOLS_FILENAME);
    let _ = goat2_host_kit::durable_fs::write_file_atomic_private(&path, &bytes);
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
    /// Consent and paid-key records of the Google Workspace AI-transfer policy.
    pub transfer_consents: google_ai_transfer::TransferConsentStore,
    /// Which threads received Google Workspace data, for a disconnect.
    pub google_access: google_ledger::GoogleAccessLedger,
    /// Confirmed disconnects of Google Workspace connectors that have not finished.
    pub google_purges: google_purge::PurgeJournals,
    /// Installed declarative definitions, and the engine that runs them.
    packages: declarative::store::PackageStore,
    pub declarative: DeclarativeRuntime,
    install_lock: std::sync::Mutex<()>,
    /// Per-connector token fetch single-flight coalescer & auth-session epoch tracker.
    pub token_flights: token_flight::TokenFlightCoalescer<String, String>,
    /// Shared per-issuer HTTP 429 backoff table across connector token refreshes.
    pub issuer_backoff: token_flight::IssuerBackoffTable,
    /// The host's tool-less auto-review classifier; unset means every auto review escalates.
    auto_review_classifier: std::sync::OnceLock<Arc<dyn auto_review::AutoReviewClassifier>>,
}

impl ConnectorService {
    /// Opens persistent connector stores under `<data_dir>`.
    pub fn open(data_dir: &Path) -> Result<Arc<Self>, String> {
        Self::open_with(data_dir, DeclarativeRuntime::default())
    }

    /// [Self::open] with other address rules for declarative connectors, for test servers on this machine.
    #[cfg(any(test, feature = "test-support"))]
    pub fn open_with_network(
        data_dir: &Path,
        network: declarative::net::Network,
    ) -> Result<Arc<Self>, String> {
        Self::open_with(data_dir, DeclarativeRuntime::new(network))
    }

    fn open_with(data_dir: &Path, declarative: DeclarativeRuntime) -> Result<Arc<Self>, String> {
        let registry = ConnectorRegistry::open(data_dir).map_err(|e| e.to_string())?;
        let packages = declarative::store::PackageStore::open(data_dir, &registry.known_ids())
            .map_err(|e| e.to_string())?;
        let standing_grants = StandingGrantStore::open(data_dir).map_err(|e| e.to_string())?;
        let tool_tiers = tool_policy::ToolTierStore::open(data_dir).map_err(|e| e.to_string())?;
        let bot_read_only_allows =
            tool_policy::BotReadOnlyAllowStore::open(data_dir).map_err(|e| e.to_string())?;
        let transfer_consents =
            google_ai_transfer::TransferConsentStore::open(data_dir).map_err(|e| e.to_string())?;
        let google_access = google_ledger::GoogleAccessLedger::open(data_dir)?;
        let google_purges = google_purge::PurgeJournals::open(data_dir)?;
        Ok(Arc::new(Self {
            data_dir: data_dir.to_path_buf(),
            packages,
            declarative,
            install_lock: std::sync::Mutex::new(()),
            google_access,
            google_purges,
            registry,
            standing_grants,
            provenance: RunProvenanceTracker::default(),
            approvals: HumanConnectorApprovalStore::default(),
            health: ConnectorHealthMonitor::default(),
            proxy_pool: PeerMcpProxyPool::open(data_dir),
            tool_meta_cache: std::sync::Mutex::new(load_persisted_billable_tools(data_dir)),
            draft_send_receipts: std::sync::Mutex::new(BTreeMap::new()),
            dispatch_bound_receipts: std::sync::Mutex::new(BTreeMap::new()),
            pending_draft_dispatches: std::sync::Mutex::new(BTreeMap::new()),
            tool_tiers,
            bot_read_only_allows,
            transfer_consents,
            token_flights: token_flight::TokenFlightCoalescer::new(),
            issuer_backoff: token_flight::IssuerBackoffTable::default(),
            auto_review_classifier: std::sync::OnceLock::new(),
        }))
    }

    /// Data directory owning this connector service's stores and sibling `secrets/` directory.
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    /// Current Unix timestamp in milliseconds.
    pub fn now_ms() -> i64 {
        goat2_host_kit::primitives::now_ms_i64()
    }

    /// Builds a unified `ConnectorsSnapshot` for local UI or owner-phone surfaces.
    pub fn snapshot(
        &self,
        machine_id: String,
        is_local: bool,
        channels: Option<Vec<ConnectorChannelSummary>>,
    ) -> ConnectorsSnapshot {
        let now = Self::now_ms();
        let connectors = self.registry.list();
        let channels = channels.unwrap_or_else(|| default_channel_summaries(false, false, false));
        let review_tool_details = self.review_tools();
        ConnectorsSnapshot {
            machine_id,
            is_local,
            recommended_ids: catalog::recommended_ids(&connectors, &channels),
            connectors,
            catalog: starter_catalog(),
            channels,
            standing_grants: self.standing_grants.list_grants(),
            pending_approvals: self.approvals.list_pending(now),
            bot_connector_scopes_supported: true,
            tool_tiers: self.tool_tiers.list_tiers(),
            bot_read_only_allows: self.bot_read_only_allows.list(),
            connector_tools: self.connector_tools(),
            default_write_tier: self.tool_tiers.default_write_tier(),
            review_tools: review_tool_details
                .iter()
                .map(|(id, tools)| {
                    let names = tools.iter().map(|tool| tool.tool_name.clone());
                    (id.clone(), names.collect())
                })
                .collect(),
            review_tool_details,
            own_client_ids: Vec::new(),
            google_ai_transfer: None,
            google_ai_transfer_per_bot: None,
            google_ai_transfer_per_provider: None,
            // The sign-in store is not known here: the caller fills it in.
            needs_reauth_or_disconnect_purge: Vec::new(),
            // Neither are the host's guards or the client: only the caller can open it.
            google_disconnect_purge_supported: false,
            google_data_pending_purge: self.google_purges.unpurged(),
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
        self.tool_summaries(|_, _, meta| meta.consented_surface_verified)
    }

    /// Tools of each connector that waits for the person's consent: exactly the list its
    /// `surface_hash` stands for, since that is what allowing it covers. Another account's
    /// different list is not mixed in.
    pub fn review_tools(&self) -> BTreeMap<String, Vec<goat2_contracts::ConnectorToolSummary>> {
        let waiting: BTreeMap<String, String> = self
            .registry
            .list()
            .into_iter()
            .filter(|rec| rec.onboarding_state == ConnectorOnboardingState::NeedsReconsent)
            .map(|rec| (rec.id, rec.surface_hash))
            .collect();
        self.tool_summaries(|connector, surface, meta| {
            !meta.consented_surface_verified
                && waiting.get(connector) == Some(&surface.surface_hash)
        })
    }

    fn tool_summaries(
        &self,
        keep: impl Fn(&str, &CachedAccountToolSurface, &ConsentedToolMetadata) -> bool,
    ) -> BTreeMap<String, Vec<goat2_contracts::ConnectorToolSummary>> {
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
                        .filter(|(_, meta)| keep(connector, surface, meta))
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

    /// Updates (or adds) an OAuth account slot with `needs_sign_in = false` after OAuth token
    /// exchange completes. Propagates persistence errors instead of silently ignoring them.
    ///
    /// `account_label` is the person's own name for the slot. `identity` is who the app says signed
    /// in: it names a slot the person did not, and follows a change of account there.
    pub fn mark_oauth_account_authenticated(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
        account_label: Option<&str>,
        identity: Option<&str>,
    ) -> Result<(), RegistryError> {
        if self.registry.get(connector_id).is_none() {
            return Ok(());
        }
        let acct_id = account_id.unwrap_or("default").to_owned();
        self.token_flights
            .bump_account_epoch(&token_flight::TokenFlightKey::new(
                connector_id,
                Some(&acct_id),
            ));
        self.registry
            .update_accounts(connector_id, |accounts| {
                if let Some(existing) = accounts.iter_mut().find(|a| a.id == acct_id) {
                    existing.needs_sign_in = false;
                    let unnamed = acct_id == "default"
                        || existing.label == existing.id
                        || existing.label.contains('@');
                    if let Some(label) = account_label.or(identity.filter(|_| unnamed)) {
                        existing.label = label.to_owned();
                    }
                } else {
                    let is_first = accounts.is_empty();
                    accounts.push(goat2_contracts::ConnectorAccountRef {
                        id: acct_id.clone(),
                        label: account_label.or(identity).unwrap_or(&acct_id).to_owned(),
                        auth_kind: "oauth".to_owned(),
                        is_default: is_first,
                        needs_sign_in: false,
                    });
                }
            })
            .map(|_| self.health.reset(connector_id))?;
        // Signed in again: only the tool list is still to be read. If that fails the app is not
        // answering, and asking for another sign-in would not help.
        if let Some(mut rec) = self.registry.get(connector_id)
            && rec.onboarding_state == ConnectorOnboardingState::Expired
        {
            rec.onboarding_state = ConnectorOnboardingState::NeedsAuth;
            rec.health_detail = None;
            self.registry.upsert(rec)?;
        }
        Ok(())
    }

    /// Records that an app stopped accepting its stored sign-in and could not be renewed, so every
    /// client can ask the person to sign in again. The connector leaves `Connected` only when no
    /// other account of it still works. A server that is not a connector is left alone.
    pub fn mark_oauth_session_expired(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
    ) -> Result<(), RegistryError> {
        const DETAIL: &str = "Sign in again to keep using this app.";
        let Some(mut rec) = self.registry.get(connector_id) else {
            return Ok(());
        };
        let slot = account_id.unwrap_or("default");
        for account in rec.accounts.iter_mut().filter(|a| a.id == slot) {
            account.needs_sign_in = true;
        }
        if rec.accounts.iter().all(|a| a.needs_sign_in)
            && matches!(
                rec.onboarding_state,
                ConnectorOnboardingState::Connected | ConnectorOnboardingState::NeedsReconsent
            )
        {
            rec.onboarding_state = ConnectorOnboardingState::Expired;
            rec.health = ConnectorHealthStatus::NeedsAuth;
            rec.health_detail = Some(DETAIL.to_owned());
            self.health
                .record_needs_auth(connector_id, DETAIL.to_owned(), Self::now_ms());
        }
        self.registry.upsert(rec).map(|_| ())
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
            match account_id {
                Some(acct) => {
                    self.token_flights
                        .bump_account_epoch(&token_flight::TokenFlightKey::new(
                            connector_id,
                            Some(acct),
                        ));
                }
                None => {
                    self.token_flights.bump_target_epoch(connector_id);
                }
            }
            for acct in &mut rec.accounts {
                if account_id.is_none() || account_id == Some(acct.id.as_str()) {
                    acct.needs_sign_in = true;
                }
            }
            let any_connected = rec.accounts.iter().any(|a| !a.needs_sign_in);
            if !any_connected
                && matches!(
                    rec.onboarding_state,
                    ConnectorOnboardingState::Connected
                        | ConnectorOnboardingState::Expired
                        | ConnectorOnboardingState::NeedsReconsent
                )
            {
                rec.onboarding_state = ConnectorOnboardingState::NeedsAuth;
                rec.health = ConnectorHealthStatus::NeedsAuth;
                rec.health_detail = Some("Sign in to reconnect this connector.".to_owned());
            }
            self.registry.upsert(rec)?;
        }
        Ok(())
    }

    /// Records verified tool descriptors observed from `tools/list` for a specific account slot
    /// `(connector_id, account_id)` atomically together with any billable/credit-spend tool
    /// markers under a single cache lock, checking for `surface_hash` widening and persisting the
    /// billable set across restarts.
    pub fn record_observed_tools_with_billable_for_account(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
        tools: &[ToolSurfaceDescriptor],
        billable_tools: impl IntoIterator<Item = String>,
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
        entry.billable_tools = billable_tools.into_iter().collect();
        entry.billable_surface_loaded = true;
        persist_billable_tools(&self.data_dir, &cache);
        Ok(updated)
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
        self.record_observed_tools_with_billable_for_account(
            connector_id,
            account_id,
            tools,
            std::iter::empty::<String>(),
            allowed_hosts,
        )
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

    /// Records tool names observed with credit/billable spend markers in `tools/list` annotations
    /// or `inputSchema` for `(connector_id, account_id)` and persists them across host restarts.
    pub fn record_billable_tools_for_account(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
        tools: impl IntoIterator<Item = String>,
    ) {
        let acct_key = account_id.unwrap_or("default").to_owned();
        let mut cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let entry = cache
            .entry((connector_id.to_owned(), acct_key))
            .or_default();
        entry.billable_tools = tools.into_iter().collect();
        entry.billable_surface_loaded = true;
        persist_billable_tools(&self.data_dir, &cache);
    }

    /// Returns `true` when the exact `(connector_id, account_id)` slot already has an observed
    /// tool surface whose billable markers were loaded/published atomically (in memory or from
    /// disk). Never treats `"default"` as observed for a distinct named account.
    pub fn has_observed_tool_surface_for_account(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
    ) -> bool {
        let acct_key = account_id.unwrap_or("default").to_owned();
        let cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache
            .get(&(connector_id.to_owned(), acct_key))
            .is_some_and(|s| s.billable_surface_loaded)
    }

    /// Returns `true` when the exact `(connector_id, account_id)` slot's observed tool surface
    /// marked `tool_name` as credit-spending or billable.
    pub fn is_tool_marked_billable_for_account(
        &self,
        connector_id: &str,
        account_id: Option<&str>,
        tool_name: &str,
    ) -> bool {
        let acct_key = account_id.unwrap_or("default").to_owned();
        let cache = self
            .tool_meta_cache
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        cache
            .get(&(connector_id.to_owned(), acct_key))
            .is_some_and(|surface| surface.billable_tools.contains(tool_name))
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
mod tests;
