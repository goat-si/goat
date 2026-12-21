//! UniFFI record/enum/error types for Wave 20-R R-20E (Usage Peer-Collapse & `omittedMachines`).

use std::collections::BTreeMap;

use goat2_client_core::domains::usage_queue::UsageTotals;
use goat2_client_core::usage_omitted as core;

/// Typed UniFFI error surface for Wave 20-R R-20E / R-20F.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiUsageOmittedError {
    #[error("payload exceeded maximum allowed byte size ({max_bytes} bytes)")]
    PayloadTooLarge { max_bytes: u64 },
    #[error("invalid JSON payload: {reason}")]
    InvalidJson { reason: String },
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("internal panic contained at FFI boundary")]
    InternalError,
}

impl From<core::UsageOmittedError> for FfiUsageOmittedError {
    fn from(err: core::UsageOmittedError) -> Self {
        match err {
            core::UsageOmittedError::PayloadTooLarge { max_bytes } => {
                Self::PayloadTooLarge { max_bytes }
            }
            core::UsageOmittedError::InvalidJson { reason } => Self::InvalidJson { reason },
            core::UsageOmittedError::InvalidInput { field, reason } => {
                Self::InvalidInput { field, reason }
            }
        }
    }
}

/// Scope controlling fleet peer-card collapse on the Limits screen.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiUsagePeerCollapseScope {
    AllEnvironments,
    SelectedEnvironments,
    SinglePeer { node_id: String },
}

impl From<FfiUsagePeerCollapseScope> for core::UsagePeerCollapseScope {
    fn from(v: FfiUsagePeerCollapseScope) -> Self {
        match v {
            FfiUsagePeerCollapseScope::AllEnvironments => Self::AllEnvironments,
            FfiUsagePeerCollapseScope::SelectedEnvironments => Self::SelectedEnvironments,
            FfiUsagePeerCollapseScope::SinglePeer { node_id } => Self::SinglePeer { node_id },
        }
    }
}

/// One fleet peer's limit-reading card summary entering the collapse partitioner.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUsagePeerLimitCard {
    pub node_id: String,
    pub name: String,
    pub via_environment_id: String,
    pub online: bool,
    pub stale: bool,
    pub has_limit_readings: bool,
}

impl From<FfiUsagePeerLimitCard> for core::UsagePeerLimitCard {
    fn from(v: FfiUsagePeerLimitCard) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
            via_environment_id: v.via_environment_id,
            online: v.online,
            stale: v.stale,
            has_limit_readings: v.has_limit_readings,
        }
    }
}

impl From<core::UsagePeerLimitCard> for FfiUsagePeerLimitCard {
    fn from(v: core::UsagePeerLimitCard) -> Self {
        Self {
            node_id: v.node_id,
            name: v.name,
            via_environment_id: v.via_environment_id,
            online: v.online,
            stale: v.stale,
            has_limit_readings: v.has_limit_readings,
        }
    }
}

/// Partitioned visible active peers + collapsed empty/offline summary.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiUsagePeerCollapseResult {
    pub visible_peers: Vec<FfiUsagePeerLimitCard>,
    pub collapsed_empty_peers: Vec<FfiUsagePeerLimitCard>,
    pub collapsed_count: u32,
    pub collapsed_online_count: u32,
    pub collapsed_offline_count: u32,
    pub summary_en: String,
    pub summary_ko: String,
    pub summary_localized: String,
    pub detail_en: String,
    pub detail_ko: String,
    pub detail_localized: String,
    pub single_peer_empty_label: Option<String>,
}

impl From<core::UsagePeerCollapseResult> for FfiUsagePeerCollapseResult {
    fn from(v: core::UsagePeerCollapseResult) -> Self {
        Self {
            visible_peers: v.visible_peers.into_iter().map(Into::into).collect(),
            collapsed_empty_peers: v
                .collapsed_empty_peers
                .into_iter()
                .map(Into::into)
                .collect(),
            collapsed_count: v.collapsed_count,
            collapsed_online_count: v.collapsed_online_count,
            collapsed_offline_count: v.collapsed_offline_count,
            summary_en: v.summary_en,
            summary_ko: v.summary_ko,
            summary_localized: v.summary_localized,
            detail_en: v.detail_en,
            detail_ko: v.detail_ko,
            detail_localized: v.detail_localized,
            single_peer_empty_label: v.single_peer_empty_label,
        }
    }
}

/// Flat usage totals record returned by R-20E fleet/machine aggregators.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiUsageFleetTotals {
    pub total_tokens: i64,
    pub cost_usd: f64,
    pub sessions: i32,
    pub cached_input_tokens: i64,
    pub uncached_input_tokens: i64,
    pub cache_creation_tokens: i64,
    pub output_tokens: i64,
    pub reasoning_tokens: i64,
    pub cache_savings_usd: f64,
    pub unpriced_share: f64,
    pub records: i32,
}

impl From<UsageTotals> for FfiUsageFleetTotals {
    fn from(v: UsageTotals) -> Self {
        Self {
            total_tokens: v.total_tokens,
            cost_usd: v.cost_usd,
            sessions: v.sessions,
            cached_input_tokens: v.cached_input_tokens,
            uncached_input_tokens: v.uncached_input_tokens,
            cache_creation_tokens: v.cache_creation_tokens,
            output_tokens: v.output_tokens,
            reasoning_tokens: v.reasoning_tokens,
            cache_savings_usd: v.cache_savings_usd,
            unpriced_share: v.unpriced_share,
            records: v.records,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiMachineLedgerStatus {
    Reporting,
    Unsupported,
    Unreachable,
}

impl From<core::MachineLedgerStatus> for FfiMachineLedgerStatus {
    fn from(v: core::MachineLedgerStatus) -> Self {
        match v {
            core::MachineLedgerStatus::Reporting => Self::Reporting,
            core::MachineLedgerStatus::Unsupported => Self::Unsupported,
            core::MachineLedgerStatus::Unreachable => Self::Unreachable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiMachineLedgerRow {
    pub id: String,
    pub name: String,
    pub status: FfiMachineLedgerStatus,
    pub totals: Option<FfiUsageFleetTotals>,
    pub generated_at: Option<String>,
    pub detail: Option<String>,
}

impl From<core::MachineLedgerRow> for FfiMachineLedgerRow {
    fn from(v: core::MachineLedgerRow) -> Self {
        Self {
            id: v.id,
            name: v.name,
            status: v.status.into(),
            totals: v.totals.map(Into::into),
            generated_at: v.generated_at,
            detail: v.detail,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFleetLedgerStatus {
    Ready,
    Unsupported,
    Failed,
}

impl From<core::FleetLedgerStatus> for FfiFleetLedgerStatus {
    fn from(v: core::FleetLedgerStatus) -> Self {
        match v {
            core::FleetLedgerStatus::Ready => Self::Ready,
            core::FleetLedgerStatus::Unsupported => Self::Unsupported,
            core::FleetLedgerStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiScopedFleetUsageParseResult {
    pub status: FfiFleetLedgerStatus,
    pub hub_environment_id: String,
    pub hub_label: String,
    pub summary_json: Option<String>,
    pub machines: Vec<FfiMachineLedgerRow>,
    pub omitted_machines: u64,
}

impl From<core::ScopedFleetUsageParseResult> for FfiScopedFleetUsageParseResult {
    fn from(v: core::ScopedFleetUsageParseResult) -> Self {
        Self {
            status: v.status.into(),
            hub_environment_id: v.hub_environment_id,
            hub_label: v.hub_label,
            summary_json: v.summary.and_then(|s| serde_json::to_string(&s).ok()),
            machines: v.machines.into_iter().map(Into::into).collect(),
            omitted_machines: v.omitted_machines,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPeerScopedUsageStatus {
    Ready,
    Unsupported,
    Unreachable,
    Failed,
}

impl From<core::PeerScopedUsageStatus> for FfiPeerScopedUsageStatus {
    fn from(v: core::PeerScopedUsageStatus) -> Self {
        match v {
            core::PeerScopedUsageStatus::Ready => Self::Ready,
            core::PeerScopedUsageStatus::Unsupported => Self::Unsupported,
            core::PeerScopedUsageStatus::Unreachable => Self::Unreachable,
            core::PeerScopedUsageStatus::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPeerScopedUsageResult {
    pub status: FfiPeerScopedUsageStatus,
    pub peer_node_id: String,
    pub peer_name: String,
    pub summary_json: Option<String>,
    pub omitted_machines: u64,
}

impl From<core::PeerScopedUsageResult> for FfiPeerScopedUsageResult {
    fn from(v: core::PeerScopedUsageResult) -> Self {
        Self {
            status: v.status.into(),
            peer_node_id: v.peer_node_id,
            peer_name: v.peer_name,
            summary_json: v.summary.and_then(|s| serde_json::to_string(&s).ok()),
            omitted_machines: v.omitted_machines,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetHubUsageInput {
    pub hub_environment_id: String,
    pub hub_label: String,
    pub raw_json: String,
}

impl From<FfiFleetHubUsageInput> for core::FleetHubUsageInput {
    fn from(v: FfiFleetHubUsageInput) -> Self {
        Self {
            hub_environment_id: v.hub_environment_id,
            hub_label: v.hub_label,
            raw_json: v.raw_json,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPairedNodeMapping {
    pub node_id: String,
    pub environment_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFleetUsageCollapseInput {
    pub hub_payloads: Vec<FfiFleetHubUsageInput>,
    pub paired_node_mappings: Vec<FfiPairedNodeMapping>,
    pub peers: Vec<FfiUsagePeerLimitCard>,
    pub collapse_scope: FfiUsagePeerCollapseScope,
    pub since_day: String,
    pub until_day: String,
    pub now_epoch_ms: i64,
    pub locale_tag: Option<String>,
}

impl From<FfiFleetUsageCollapseInput> for core::FleetUsageCollapseInput {
    fn from(v: FfiFleetUsageCollapseInput) -> Self {
        let mut paired_node_to_env = BTreeMap::new();
        for m in v.paired_node_mappings {
            let k = m.node_id.trim();
            let val = m.environment_id.trim();
            if !k.is_empty() && !val.is_empty() {
                paired_node_to_env.insert(k.to_owned(), val.to_owned());
            }
        }
        Self {
            hub_payloads: v.hub_payloads.into_iter().map(Into::into).collect(),
            paired_node_to_env,
            peers: v.peers.into_iter().map(Into::into).collect(),
            collapse_scope: v.collapse_scope.into(),
            since_day: v.since_day,
            until_day: v.until_day,
            now_epoch_ms: v.now_epoch_ms,
            locale_tag: v.locale_tag,
        }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct FfiFleetUsageCollapseResult {
    pub fleet_ledger_status: FfiFleetLedgerStatus,
    pub fleet_ledger_host: Option<String>,
    pub machines: Vec<FfiMachineLedgerRow>,
    pub reporting_machine_count: u32,
    pub unsupported_machine_count: u32,
    pub unreachable_machine_count: u32,
    pub omitted_machines: u64,
    pub omitted_notice_en: Option<String>,
    pub omitted_notice_ko: Option<String>,
    pub omitted_notice_localized: Option<String>,
    pub totals: Option<FfiUsageFleetTotals>,
    pub providers_json: String,
    pub models_json: String,
    pub daily_json: String,
    pub hourly_json: String,
    pub peer_collapse: FfiUsagePeerCollapseResult,
}

impl From<core::FleetUsageCollapseResult> for FfiFleetUsageCollapseResult {
    fn from(v: core::FleetUsageCollapseResult) -> Self {
        Self {
            fleet_ledger_status: v.fleet_ledger_status.into(),
            fleet_ledger_host: v.fleet_ledger_host,
            machines: v.machines.into_iter().map(Into::into).collect(),
            reporting_machine_count: v.reporting_machine_count,
            unsupported_machine_count: v.unsupported_machine_count,
            unreachable_machine_count: v.unreachable_machine_count,
            omitted_machines: v.omitted_machines,
            omitted_notice_en: v.omitted_notice_en,
            omitted_notice_ko: v.omitted_notice_ko,
            omitted_notice_localized: v.omitted_notice_localized,
            totals: v.totals.map(Into::into),
            providers_json: serde_json::to_string(&v.providers).unwrap_or_else(|_| "[]".to_owned()),
            models_json: serde_json::to_string(&v.models).unwrap_or_else(|_| "[]".to_owned()),
            daily_json: serde_json::to_string(&v.daily).unwrap_or_else(|_| "[]".to_owned()),
            hourly_json: serde_json::to_string(&v.hourly).unwrap_or_else(|_| "[]".to_owned()),
            peer_collapse: v.peer_collapse.into(),
        }
    }
}
