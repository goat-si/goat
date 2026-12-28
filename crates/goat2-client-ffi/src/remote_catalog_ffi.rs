//! UniFFI exports for Wave 19-R / R-19B:
//! - Canonical `(node_id, raw_thread_id)` direct & Hub-relayed card metadata lookup
//! - `read_page` log-line metadata hydration & `CardIndexes` synchronization
//! - Remote fleet peer subscription planner (`subscribe_providers`, `subscribe_settings`,
//!   `subscribe_artifacts`, `subscribe_memory`, `subscribe_projects` with `{ machine }`)
//!
//! Strictly synchronous, deterministic, zero `.unwrap()`/`.expect()` in production paths.

use std::collections::BTreeMap;
use std::sync::Arc;

use goat2_client_core::indexes::{ResolvedCardMetadata, js_trim};
use goat2_client_core::ingest::{
    CardModelOption, HydratedThreadMetadata, ReadPageHydrationError, clean_display_name,
    hydrate_thread_metadata_from_read_page, merge_hydrated_thread_metadata,
    parse_card_metadata_json, reconcile_hydrated_into_index, synthesize_shell_card_record,
};
use goat2_client_core::supervisor::catalog::{
    ActiveRemoteSubscription, PlannedRemoteSubscriptionFrame, PlannedRemoteUnsubscribeFrame,
    RemoteFleetPeerInput, RemoteSubscriptionCapabilities, RemoteSubscriptionPlan,
    RemoteSubscriptionSkipReason, RemoteSubscriptionTopic, RemoteSubscriptionTransportMode,
    SkippedRemoteSubscription, plan_direct_peer_subscriptions,
    plan_remote_peer_subscriptions_for_transport,
};
use goat2_client_core::supervisor::{PeerReachability, SupervisorError};
use serde_json::Value;

use crate::error::ClientCoreError;
use crate::indexes::CardIndexes;
use crate::shell_store_ffi::FfiShellCardRecord;

const MAX_MACHINE_NAMES_JSON_BYTES: usize = 512 * 1024;
const MAX_MACHINE_NAMES_ENTRIES: usize = 512;

/// Typed error surface for remote catalog lookup, `read_page` hydration, and subscription planning.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiRemoteCatalogError {
    #[error("card index lock was poisoned")]
    Poisoned,
    #[error("payload exceeded maximum allowed byte size")]
    PayloadTooLarge,
    #[error("invalid JSON input: {reason}")]
    InvalidJson { reason: String },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("missing thread identifier")]
    MissingThreadId,
}

impl From<ClientCoreError> for FfiRemoteCatalogError {
    fn from(err: ClientCoreError) -> Self {
        match err {
            ClientCoreError::Poisoned => Self::Poisoned,
            other => Self::InvalidInput {
                field: "indexes".into(),
                reason: other.to_string(),
            },
        }
    }
}

impl From<ReadPageHydrationError> for FfiRemoteCatalogError {
    fn from(err: ReadPageHydrationError) -> Self {
        match err {
            ReadPageHydrationError::PayloadTooLarge => Self::PayloadTooLarge,
            ReadPageHydrationError::InvalidJson { reason } => Self::InvalidJson { reason },
            ReadPageHydrationError::MissingThreadId => Self::MissingThreadId,
        }
    }
}

impl From<SupervisorError> for FfiRemoteCatalogError {
    fn from(err: SupervisorError) -> Self {
        match err {
            SupervisorError::InvalidInput { field, reason } => Self::InvalidInput { field, reason },
            other => Self::InvalidInput {
                field: "catalog".into(),
                reason: other.to_string(),
            },
        }
    }
}

/// One normalized model option entry (e.g. `reasoningEffort = "xhigh"`, `persistenceMode = true`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCardModelOption {
    pub id: String,
    pub value: String,
    pub is_bool: bool,
}

impl From<CardModelOption> for FfiCardModelOption {
    fn from(v: CardModelOption) -> Self {
        Self {
            id: v.id,
            value: v.value,
            is_bool: v.is_bool,
        }
    }
}

impl From<FfiCardModelOption> for CardModelOption {
    fn from(v: FfiCardModelOption) -> Self {
        Self {
            id: v.id,
            value: v.value,
            is_bool: v.is_bool,
        }
    }
}

/// Canonical `(node_id, raw_thread_id)` metadata resolved across direct and Hub-relayed cards.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiResolvedCardMetadata {
    pub node_id: String,
    pub raw_thread_id: String,
    pub title: Option<String>,
    pub machine_display_name: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub workspace_cwd: Option<String>,
    pub workspace_root: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub provider_instance_id: Option<String>,
    pub model_id: Option<String>,
    pub model_options: Vec<FfiCardModelOption>,
    pub interaction_mode: Option<String>,
    pub runtime_mode: Option<String>,
    pub is_relayed: bool,
    pub is_synthetic: bool,
    pub transport_environment_id: String,
    pub applied_seq: Option<u64>,
    pub card_seq: u64,
    pub updated_at_ms: i64,
}

impl From<ResolvedCardMetadata> for FfiResolvedCardMetadata {
    fn from(v: ResolvedCardMetadata) -> Self {
        Self {
            node_id: v.node_id,
            raw_thread_id: v.raw_thread_id,
            title: v.title,
            machine_display_name: v.machine_display_name,
            project_id: v.project_id,
            parent_thread_id: v.parent_thread_id,
            workspace_cwd: v.workspace_cwd,
            workspace_root: v.workspace_root,
            worktree_path: v.worktree_path,
            branch: v.branch,
            provider_instance_id: v.provider_instance_id,
            model_id: v.model_id,
            model_options: v.model_options.into_iter().map(Into::into).collect(),
            interaction_mode: v.interaction_mode,
            runtime_mode: v.runtime_mode,
            is_relayed: v.is_relayed,
            is_synthetic: v.is_synthetic,
            transport_environment_id: v.transport_environment_id,
            applied_seq: v.applied_seq,
            card_seq: v.card_seq,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

impl From<FfiResolvedCardMetadata> for ResolvedCardMetadata {
    fn from(v: FfiResolvedCardMetadata) -> Self {
        let auto_review_active = v
            .runtime_mode
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("auto"))
            && v.provider_instance_id.as_deref().is_none_or(|p| {
                let lower = p.to_ascii_lowercase();
                lower.contains("codex") || lower.contains("antigravity")
            });
        Self {
            node_id: v.node_id,
            raw_thread_id: v.raw_thread_id,
            title: v.title,
            machine_display_name: v.machine_display_name,
            project_id: v.project_id,
            parent_thread_id: v.parent_thread_id,
            workspace_cwd: v.workspace_cwd,
            workspace_root: v.workspace_root,
            worktree_path: v.worktree_path,
            branch: v.branch,
            provider_instance_id: v.provider_instance_id,
            model_id: v.model_id,
            model_options: v.model_options.into_iter().map(Into::into).collect(),
            interaction_mode: v.interaction_mode,
            auto_review_active,
            runtime_mode: v.runtime_mode,
            is_relayed: v.is_relayed,
            is_synthetic: v.is_synthetic,
            transport_environment_id: v.transport_environment_id,
            applied_seq: v.applied_seq,
            card_seq: v.card_seq,
            updated_at_ms: v.updated_at_ms,
        }
    }
}

/// Thread metadata hydrated from `read_page` log lines (and optionally merged with a cached card).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHydratedThreadMetadata {
    pub machine_node_id: Option<String>,
    pub machine_display_name: Option<String>,
    pub raw_thread_id: String,
    pub title: Option<String>,
    pub project_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub workspace_cwd: Option<String>,
    pub workspace_root: Option<String>,
    pub worktree_path: Option<String>,
    pub branch: Option<String>,
    pub provider_instance_id: Option<String>,
    pub model_id: Option<String>,
    pub model_options: Vec<FfiCardModelOption>,
    pub interaction_mode: Option<String>,
    pub runtime_mode: Option<String>,
    pub title_seq: Option<u64>,
    pub engine_seq: Option<u64>,
    pub mode_seq: Option<u64>,
    pub workspace_seq: Option<u64>,
    pub highest_line_seq: Option<u64>,
    pub hydrated_from_read_page: bool,
    pub has_authoritative_card: bool,
}

impl From<HydratedThreadMetadata> for FfiHydratedThreadMetadata {
    fn from(v: HydratedThreadMetadata) -> Self {
        Self {
            machine_node_id: v.machine_node_id,
            machine_display_name: v.machine_display_name,
            raw_thread_id: v.raw_thread_id,
            title: v.title,
            project_id: v.project_id,
            parent_thread_id: v.parent_thread_id,
            workspace_cwd: v.workspace_cwd,
            workspace_root: v.workspace_root,
            worktree_path: v.worktree_path,
            branch: v.branch,
            provider_instance_id: v.provider_instance_id,
            model_id: v.model_id,
            model_options: v.model_options.into_iter().map(Into::into).collect(),
            interaction_mode: v.interaction_mode,
            runtime_mode: v.runtime_mode,
            title_seq: v.title_seq,
            engine_seq: v.engine_seq,
            mode_seq: v.mode_seq,
            workspace_seq: v.workspace_seq,
            highest_line_seq: v.highest_line_seq,
            hydrated_from_read_page: v.hydrated_from_read_page,
            has_authoritative_card: v.has_authoritative_card,
        }
    }
}

impl From<FfiHydratedThreadMetadata> for HydratedThreadMetadata {
    fn from(v: FfiHydratedThreadMetadata) -> Self {
        Self {
            machine_node_id: v.machine_node_id,
            machine_display_name: v.machine_display_name,
            raw_thread_id: v.raw_thread_id,
            title: v.title,
            project_id: v.project_id,
            parent_thread_id: v.parent_thread_id,
            workspace_cwd: v.workspace_cwd,
            workspace_root: v.workspace_root,
            worktree_path: v.worktree_path,
            branch: v.branch,
            provider_instance_id: v.provider_instance_id,
            model_id: v.model_id,
            model_options: v.model_options.into_iter().map(Into::into).collect(),
            interaction_mode: v.interaction_mode,
            runtime_mode: v.runtime_mode,
            title_seq: v.title_seq,
            engine_seq: v.engine_seq,
            mode_seq: v.mode_seq,
            workspace_seq: v.workspace_seq,
            highest_line_seq: v.highest_line_seq,
            hydrated_from_read_page: v.hydrated_from_read_page,
            has_authoritative_card: v.has_authoritative_card,
        }
    }
}

/// Remote feed subscription topic forwarded via `{ machine }`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRemoteSubscriptionTopic {
    Providers,
    Settings,
    Artifacts,
    Memory,
    Projects,
}

impl From<FfiRemoteSubscriptionTopic> for RemoteSubscriptionTopic {
    fn from(v: FfiRemoteSubscriptionTopic) -> Self {
        match v {
            FfiRemoteSubscriptionTopic::Providers => Self::Providers,
            FfiRemoteSubscriptionTopic::Settings => Self::Settings,
            FfiRemoteSubscriptionTopic::Artifacts => Self::Artifacts,
            FfiRemoteSubscriptionTopic::Memory => Self::Memory,
            FfiRemoteSubscriptionTopic::Projects => Self::Projects,
        }
    }
}

impl From<RemoteSubscriptionTopic> for FfiRemoteSubscriptionTopic {
    fn from(v: RemoteSubscriptionTopic) -> Self {
        match v {
            RemoteSubscriptionTopic::Providers => Self::Providers,
            RemoteSubscriptionTopic::Settings => Self::Settings,
            RemoteSubscriptionTopic::Artifacts => Self::Artifacts,
            RemoteSubscriptionTopic::Memory => Self::Memory,
            RemoteSubscriptionTopic::Projects => Self::Projects,
        }
    }
}

/// Peer reachability status for remote subscription planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRemotePeerReachability {
    Unknown,
    Reachable,
    Unreachable,
    Offline,
}

impl From<FfiRemotePeerReachability> for PeerReachability {
    fn from(v: FfiRemotePeerReachability) -> Self {
        match v {
            FfiRemotePeerReachability::Unknown => Self::Unknown,
            FfiRemotePeerReachability::Reachable => Self::Reachable,
            FfiRemotePeerReachability::Unreachable => Self::Unreachable,
            FfiRemotePeerReachability::Offline => Self::Offline,
        }
    }
}

/// Host capability flags from `HostFrame::HostStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteSubscriptionCapabilities {
    pub remote_settings: bool,
    pub remote_artifacts: bool,
    pub remote_memory: bool,
    pub remote_projects: bool,
}

impl From<FfiRemoteSubscriptionCapabilities> for RemoteSubscriptionCapabilities {
    fn from(v: FfiRemoteSubscriptionCapabilities) -> Self {
        Self {
            remote_settings: v.remote_settings,
            remote_artifacts: v.remote_artifacts,
            remote_memory: v.remote_memory,
            remote_projects: v.remote_projects,
        }
    }
}

impl From<RemoteSubscriptionCapabilities> for FfiRemoteSubscriptionCapabilities {
    fn from(v: RemoteSubscriptionCapabilities) -> Self {
        Self {
            remote_settings: v.remote_settings,
            remote_artifacts: v.remote_artifacts,
            remote_memory: v.remote_memory,
            remote_projects: v.remote_projects,
        }
    }
}

/// Fleet peer record passed into [`remote_catalog_plan_peer_subscriptions`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteFleetPeerInput {
    pub node_id: String,
    pub display_name: String,
    pub enabled: bool,
    pub reachability: FfiRemotePeerReachability,
    #[uniffi(default = false)]
    pub is_hub: bool,
}

impl From<FfiRemoteFleetPeerInput> for RemoteFleetPeerInput {
    fn from(v: FfiRemoteFleetPeerInput) -> Self {
        Self {
            node_id: v.node_id,
            display_name: v.display_name,
            enabled: v.enabled,
            reachability: v.reachability.into(),
            is_hub: v.is_hub,
        }
    }
}

/// Already-open remote subscription held by the client transport.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiActiveRemoteSubscription {
    pub node_id: String,
    pub topic: FfiRemoteSubscriptionTopic,
    pub sub_id: String,
}

impl From<FfiActiveRemoteSubscription> for ActiveRemoteSubscription {
    fn from(v: FfiActiveRemoteSubscription) -> Self {
        Self {
            node_id: v.node_id,
            topic: v.topic.into(),
            sub_id: v.sub_id,
        }
    }
}

/// Canonical outbound remote subscription `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlannedRemoteSubscriptionFrame {
    pub node_id: String,
    pub display_name: String,
    pub topic: FfiRemoteSubscriptionTopic,
    pub frame_type: String,
    pub sub_id: String,
    pub wire_json: String,
}

impl From<PlannedRemoteSubscriptionFrame> for FfiPlannedRemoteSubscriptionFrame {
    fn from(v: PlannedRemoteSubscriptionFrame) -> Self {
        Self {
            node_id: v.node_id,
            display_name: v.display_name,
            topic: v.topic.into(),
            frame_type: v.frame_type,
            sub_id: v.sub_id,
            wire_json: v.wire_json,
        }
    }
}

/// Canonical outbound `unsubscribe` `ClientFrame`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPlannedRemoteUnsubscribeFrame {
    pub node_id: String,
    pub topic: FfiRemoteSubscriptionTopic,
    pub sub_id: String,
    pub wire_json: String,
}

impl From<PlannedRemoteUnsubscribeFrame> for FfiPlannedRemoteUnsubscribeFrame {
    fn from(v: PlannedRemoteUnsubscribeFrame) -> Self {
        Self {
            node_id: v.node_id,
            topic: v.topic.into(),
            sub_id: v.sub_id,
            wire_json: v.wire_json,
        }
    }
}

/// Transport policy for remote peer subscriptions (`phone_policy.rs` 1-hop vs Hub-relayed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRemoteSubscriptionTransportMode {
    HubRelayed,
    PairedPhoneOneHop,
}

impl From<FfiRemoteSubscriptionTransportMode> for RemoteSubscriptionTransportMode {
    fn from(v: FfiRemoteSubscriptionTransportMode) -> Self {
        match v {
            FfiRemoteSubscriptionTransportMode::HubRelayed => Self::HubRelayed,
            FfiRemoteSubscriptionTransportMode::PairedPhoneOneHop => Self::PairedPhoneOneHop,
        }
    }
}

/// Reason a peer or `(peer, topic)` pair was skipped during remote subscription planning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiRemoteSubscriptionSkipReason {
    SelfMachine,
    Disabled,
    NotReachable,
    CapabilityUnsupported,
    PhoneOneHopRequired,
    InvalidNodeId,
    ConflatedPenNodeId,
    InvalidDisplayName,
}

impl From<RemoteSubscriptionSkipReason> for FfiRemoteSubscriptionSkipReason {
    fn from(v: RemoteSubscriptionSkipReason) -> Self {
        match v {
            RemoteSubscriptionSkipReason::SelfMachine => Self::SelfMachine,
            RemoteSubscriptionSkipReason::Disabled => Self::Disabled,
            RemoteSubscriptionSkipReason::NotReachable => Self::NotReachable,
            RemoteSubscriptionSkipReason::CapabilityUnsupported => Self::CapabilityUnsupported,
            RemoteSubscriptionSkipReason::PhoneOneHopRequired => Self::PhoneOneHopRequired,
            RemoteSubscriptionSkipReason::InvalidNodeId => Self::InvalidNodeId,
            RemoteSubscriptionSkipReason::ConflatedPenNodeId => Self::ConflatedPenNodeId,
            RemoteSubscriptionSkipReason::InvalidDisplayName => Self::InvalidDisplayName,
        }
    }
}

/// Diagnostic skip entry produced by [`remote_catalog_plan_peer_subscriptions`].
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSkippedRemoteSubscription {
    pub node_id: String,
    pub topic: Option<FfiRemoteSubscriptionTopic>,
    pub reason: FfiRemoteSubscriptionSkipReason,
}

impl From<SkippedRemoteSubscription> for FfiSkippedRemoteSubscription {
    fn from(v: SkippedRemoteSubscription) -> Self {
        Self {
            node_id: v.node_id,
            topic: v.topic.map(Into::into),
            reason: v.reason.into(),
        }
    }
}

/// Deterministic reconciliation plan for remote fleet peer subscriptions.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiRemoteSubscriptionPlan {
    pub subscribe: Vec<FfiPlannedRemoteSubscriptionFrame>,
    pub unsubscribe: Vec<FfiPlannedRemoteUnsubscribeFrame>,
    pub skipped: Vec<FfiSkippedRemoteSubscription>,
}

impl From<RemoteSubscriptionPlan> for FfiRemoteSubscriptionPlan {
    fn from(v: RemoteSubscriptionPlan) -> Self {
        Self {
            subscribe: v.subscribe.into_iter().map(Into::into).collect(),
            unsubscribe: v.unsubscribe.into_iter().map(Into::into).collect(),
            skipped: v.skipped.into_iter().map(Into::into).collect(),
        }
    }
}

fn parse_machine_names_json(
    raw: Option<String>,
) -> Result<BTreeMap<String, String>, FfiRemoteCatalogError> {
    let Some(json_str) = raw else {
        return Ok(BTreeMap::new());
    };
    if js_trim(&json_str).is_empty() {
        return Ok(BTreeMap::new());
    }
    if json_str.len() > MAX_MACHINE_NAMES_JSON_BYTES {
        return Err(FfiRemoteCatalogError::PayloadTooLarge);
    }
    let val: Value =
        serde_json::from_str(&json_str).map_err(|_| FfiRemoteCatalogError::InvalidJson {
            reason: "malformed machine_names_json".into(),
        })?;
    let obj = val
        .as_object()
        .ok_or_else(|| FfiRemoteCatalogError::InvalidJson {
            reason: "machine_names_json must be a JSON object".into(),
        })?;
    let mut map = BTreeMap::new();
    for (k, v) in obj.iter().take(MAX_MACHINE_NAMES_ENTRIES) {
        let key = js_trim(k);
        if let Some(name) = v.as_str().map(js_trim).filter(|s| !s.is_empty())
            && !key.is_empty()
        {
            map.insert(key.to_owned(), name.to_owned());
        }
    }
    Ok(map)
}

/// Canonical `(node_id, raw_thread_id)` card metadata lookup across direct and Hub-relayed cards
/// stored in [`CardIndexes`].
#[uniffi::export]
pub fn remote_catalog_lookup_card_metadata(
    indexes: Arc<CardIndexes>,
    node_id: Option<String>,
    raw_thread_id: String,
    transport_environment_id: Option<String>,
    machine_names_json: Option<String>,
) -> Result<Option<FfiResolvedCardMetadata>, FfiRemoteCatalogError> {
    let machine_names = parse_machine_names_json(machine_names_json)?;
    let resolved = indexes.with_core(|core| {
        core.resolve_card_metadata(
            node_id.as_deref(),
            &raw_thread_id,
            transport_environment_id.as_deref(),
            &machine_names,
        )
    })?;
    Ok(resolved.map(Into::into))
}

/// Stateless parser turning a single wire `ThreadCard` JSON string into [`FfiResolvedCardMetadata`].
#[uniffi::export]
pub fn remote_catalog_parse_card_metadata_json(
    card_json: String,
    fallback_node_id: Option<String>,
    transport_environment_id: Option<String>,
    card_seq: u64,
    updated_at_ms: i64,
    machine_names_json: Option<String>,
) -> Result<Option<FfiResolvedCardMetadata>, FfiRemoteCatalogError> {
    let machine_names = parse_machine_names_json(machine_names_json)?;
    let Some(parsed) = parse_card_metadata_json(&card_json) else {
        return Ok(None);
    };
    let Some(raw_thread_id) = parsed.thread_id.clone() else {
        return Ok(None);
    };
    let fallback_node = fallback_node_id
        .as_deref()
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let transport_env = transport_environment_id
        .as_deref()
        .map(js_trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let Some(node_id) = parsed
        .machine_node_id
        .clone()
        .or(fallback_node)
        .or_else(|| transport_env.clone())
    else {
        return Ok(None);
    };
    let transport_environment_id = transport_env.unwrap_or_else(|| node_id.clone());
    let is_relayed = parsed.has_machine_origin || transport_environment_id != node_id;
    let machine_display_name = parsed.machine_display_name.or_else(|| {
        machine_names
            .get(&node_id)
            .and_then(|n| clean_display_name(Some(n)))
    });
    Ok(Some(FfiResolvedCardMetadata {
        node_id,
        raw_thread_id,
        title: parsed.title,
        machine_display_name,
        project_id: parsed.project_id,
        parent_thread_id: parsed.parent_thread_id,
        workspace_cwd: parsed.workspace_cwd,
        workspace_root: parsed.workspace_root,
        worktree_path: parsed.worktree_path,
        branch: parsed.branch,
        provider_instance_id: parsed.provider_instance_id,
        model_id: parsed.model_id,
        model_options: parsed.model_options.into_iter().map(Into::into).collect(),
        interaction_mode: parsed.interaction_mode,
        runtime_mode: parsed.runtime_mode,
        is_relayed,
        is_synthetic: parsed.is_synthetic,
        transport_environment_id,
        applied_seq: parsed.applied_seq,
        card_seq,
        updated_at_ms,
    }))
}

/// Hydrates thread metadata (`title`, `machine_node_id`, `provider_instance_id`, `model_id`,
/// `model_options`, workspace) from a wire `read_page` JSON payload, optionally merging on top of
/// an existing cached [`FfiResolvedCardMetadata`].
#[uniffi::export]
pub fn remote_catalog_hydrate_read_page(
    read_page_json: String,
    requested_node_id: Option<String>,
    requested_thread_id: String,
    existing_card: Option<FfiResolvedCardMetadata>,
    machine_names_json: Option<String>,
) -> Result<FfiHydratedThreadMetadata, FfiRemoteCatalogError> {
    let machine_names = parse_machine_names_json(machine_names_json)?;
    let existing_core: Option<ResolvedCardMetadata> = existing_card.map(Into::into);
    let hydrated = hydrate_thread_metadata_from_read_page(
        &read_page_json,
        requested_node_id.as_deref(),
        &requested_thread_id,
        existing_core.as_ref(),
        &machine_names,
    )?;
    Ok(hydrated.into())
}

/// Hydrates a `read_page` JSON payload outside the lock, then atomically re-checks
/// [`CardIndexes`] under the resolved `(machine_node_id, raw_thread_id)`, merges with any
/// existing card, and upserts a synthesized [`FfiShellCardRecord`] ONLY when no authoritative
/// card exists (zero TOCTOU race).
#[uniffi::export]
pub fn remote_catalog_hydrate_read_page_into_indexes(
    indexes: Arc<CardIndexes>,
    read_page_json: String,
    requested_node_id: Option<String>,
    requested_thread_id: String,
    transport_environment_id: Option<String>,
    machine_names_json: Option<String>,
    updated_at_ms: i64,
) -> Result<FfiHydratedThreadMetadata, FfiRemoteCatalogError> {
    let machine_names = parse_machine_names_json(machine_names_json)?;
    let hydrated = hydrate_thread_metadata_from_read_page(
        &read_page_json,
        requested_node_id.as_deref(),
        &requested_thread_id,
        None,
        &machine_names,
    )?;
    let reconciled = indexes.with(|core| {
        reconcile_hydrated_into_index(
            core,
            hydrated,
            transport_environment_id.as_deref(),
            &machine_names,
            updated_at_ms,
        )
    })?;
    Ok(reconciled.into())
}

/// Merges an incoming `read_page` hydration result (e.g., an earlier scroll-back page) into a
/// current [`FfiHydratedThreadMetadata`] using per-field seq monotonicity.
#[uniffi::export]
pub fn remote_catalog_merge_hydrated_metadata(
    current: FfiHydratedThreadMetadata,
    incoming: FfiHydratedThreadMetadata,
) -> FfiHydratedThreadMetadata {
    let cur: HydratedThreadMetadata = current.into();
    let inc: HydratedThreadMetadata = incoming.into();
    merge_hydrated_thread_metadata(&cur, &inc).into()
}

/// Synthesizes a canonical [`FfiShellCardRecord`] from a [`FfiHydratedThreadMetadata`] snapshot.
#[uniffi::export]
pub fn remote_catalog_synthesize_shell_card(
    hydrated: FfiHydratedThreadMetadata,
    updated_at_ms: i64,
) -> Option<FfiShellCardRecord> {
    let core: HydratedThreadMetadata = hydrated.into();
    synthesize_shell_card_record(&core, updated_at_ms).map(Into::into)
}

/// Parses remote subscription capability flags from a wire `host_status` JSON frame.
#[uniffi::export]
pub fn remote_catalog_parse_host_status_capabilities(
    host_status_json: String,
) -> Result<FfiRemoteSubscriptionCapabilities, FfiRemoteCatalogError> {
    let caps = RemoteSubscriptionCapabilities::from_host_status_json(&host_status_json)?;
    Ok(caps.into())
}

/// Plans canonical `{ machine }` subscription frames (`subscribe_providers`, `subscribe_settings`,
/// `subscribe_artifacts`, `subscribe_memory`, `subscribe_projects`) and stale/duplicate
/// `unsubscribe` frames for discovered remote fleet peers, respecting `transport_mode`
/// (`HubRelayed` vs `PairedPhoneOneHop` `phone_policy.rs` gating).
#[uniffi::export]
pub fn remote_catalog_plan_peer_subscriptions(
    transport_environment_id: String,
    peers: Vec<FfiRemoteFleetPeerInput>,
    capabilities: FfiRemoteSubscriptionCapabilities,
    requested_topics: Vec<FfiRemoteSubscriptionTopic>,
    active_subscriptions: Vec<FfiActiveRemoteSubscription>,
    transport_mode: FfiRemoteSubscriptionTransportMode,
) -> Result<FfiRemoteSubscriptionPlan, FfiRemoteCatalogError> {
    let core_peers: Vec<RemoteFleetPeerInput> = peers.into_iter().map(Into::into).collect();
    let core_topics: Vec<RemoteSubscriptionTopic> =
        requested_topics.into_iter().map(Into::into).collect();
    let core_active: Vec<ActiveRemoteSubscription> =
        active_subscriptions.into_iter().map(Into::into).collect();
    let plan = plan_remote_peer_subscriptions_for_transport(
        &transport_environment_id,
        &core_peers,
        capabilities.into(),
        &core_topics,
        &core_active,
        transport_mode.into(),
    )?;
    Ok(plan.into())
}

/// Plans direct 1-hop subscription frames (without `{ machine }`) for a paired phone connected
/// directly to `peer_node_id`, satisfying `phone_policy.rs` (`orchestration:read` / `memory:read`).
#[uniffi::export]
pub fn remote_catalog_plan_direct_peer_subscriptions(
    peer_node_id: String,
    display_name: String,
    requested_topics: Vec<FfiRemoteSubscriptionTopic>,
) -> Result<Vec<FfiPlannedRemoteSubscriptionFrame>, FfiRemoteCatalogError> {
    let core_topics: Vec<RemoteSubscriptionTopic> =
        requested_topics.into_iter().map(Into::into).collect();
    let frames = plan_direct_peer_subscriptions(&peer_node_id, &display_name, &core_topics)?;
    Ok(frames.into_iter().map(Into::into).collect())
}
