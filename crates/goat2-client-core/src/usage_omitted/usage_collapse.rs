// Parity-Pair: packages/goat2-client/src/usageLedger.ts
//! R-20E: Canonical Usage peer-collapse, `omittedMachines` validation/formatting, and disjoint
//! multi-hub fleet usage aggregation (iOS Build 19 & Android Beta .18 parity).

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::domains::usage_queue::{
    USAGE_ALL_TIME_SINCE_DAY, UsageBucket, UsageEnvironmentSummary, UsageModelRow,
    UsageProviderAmount, UsageTotals, aggregate_fleet_usage, parse_ymd_to_epoch_days,
    project_usage_environment_ledger,
};

use super::{MAX_SAFE_WIRE_INTEGER, UsageOmittedError};

const ANDROID_ALL_TIME_SINCE_DAY: &str = "2000-01-01";
const MAX_FLEET_HUB_INPUTS: usize = 64;
const MAX_PEER_CARDS: usize = 1024;

/// Scope controlling how fleet peers are partitioned on the Limits screen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UsagePeerCollapseScope {
    AllEnvironments,
    SelectedEnvironments,
    SinglePeer { node_id: String },
}

/// One fleet peer's limit-reading summary entering the peer-collapse partitioner.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsagePeerLimitCard {
    pub node_id: String,
    pub name: String,
    pub via_environment_id: String,
    pub online: bool,
    #[serde(default)]
    pub stale: bool,
    pub has_limit_readings: bool,
}

/// Partitioned visible active peers + collapsed empty/offline summary (iOS B19 & Android .18).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsagePeerCollapseResult {
    pub visible_peers: Vec<UsagePeerLimitCard>,
    pub collapsed_empty_peers: Vec<UsagePeerLimitCard>,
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

/// Wire status of a machine in `usageLedgerScope.machines[]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MachineLedgerStatus {
    Reporting,
    Unsupported,
    Unreachable,
}

impl MachineLedgerStatus {
    fn rank(self) -> u8 {
        match self {
            Self::Reporting => 2,
            Self::Unsupported => 1,
            Self::Unreachable => 0,
        }
    }

    fn parse(raw: Option<&str>) -> Self {
        match raw
            .map(str::trim)
            .map(str::to_ascii_lowercase)
            .as_deref()
            .unwrap_or("unreachable")
        {
            "reporting" | "ok" | "online" | "ready" => Self::Reporting,
            "unsupported" | "outdated" => Self::Unsupported,
            _ => Self::Unreachable,
        }
    }
}

/// One machine row from `usageLedgerScope.machines[]`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineLedgerRow {
    pub id: String,
    pub name: String,
    pub status: MachineLedgerStatus,
    pub totals: Option<UsageTotals>,
    pub generated_at: Option<String>,
    pub detail: Option<String>,
}

/// Resolution status of a scoped `query_usage { fleet: true }` response.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FleetLedgerStatus {
    Ready,
    Unsupported,
    Failed,
}

/// Result of parsing a single hub's scoped fleet `query_usage` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopedFleetUsageParseResult {
    pub status: FleetLedgerStatus,
    pub hub_environment_id: String,
    pub hub_label: String,
    pub summary: Option<UsageEnvironmentSummary>,
    pub machines: Vec<MachineLedgerRow>,
    pub omitted_machines: u64,
}

/// Resolution status of a single-peer `query_usage { machine }` response (iOS P0-5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerScopedUsageStatus {
    Ready,
    Unsupported,
    Unreachable,
    Failed,
}

/// Result of parsing a single-peer `query_usage { machine }` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerScopedUsageResult {
    pub status: PeerScopedUsageStatus,
    pub peer_node_id: String,
    pub peer_name: String,
    pub summary: Option<UsageEnvironmentSummary>,
    pub omitted_machines: u64,
}

/// Raw fleet `query_usage` payload from one connected hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetHubUsageInput {
    pub hub_environment_id: String,
    pub hub_label: String,
    pub raw_json: String,
}

/// Full input to [`aggregate_fleet_usage_with_collapse`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetUsageCollapseInput {
    pub hub_payloads: Vec<FleetHubUsageInput>,
    pub paired_node_to_env: BTreeMap<String, String>,
    pub peers: Vec<UsagePeerLimitCard>,
    pub collapse_scope: UsagePeerCollapseScope,
    pub since_day: String,
    pub until_day: String,
    pub now_epoch_ms: i64,
    pub locale_tag: Option<String>,
}

/// Combined R-20E fleet aggregation + peer-collapse + `omittedMachines` output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetUsageCollapseResult {
    pub fleet_ledger_status: FleetLedgerStatus,
    pub fleet_ledger_host: Option<String>,
    pub machines: Vec<MachineLedgerRow>,
    pub reporting_machine_count: u32,
    pub unsupported_machine_count: u32,
    pub unreachable_machine_count: u32,
    pub omitted_machines: u64,
    pub omitted_notice_en: Option<String>,
    pub omitted_notice_ko: Option<String>,
    pub omitted_notice_localized: Option<String>,
    pub totals: Option<UsageTotals>,
    pub providers: Vec<UsageProviderAmount>,
    pub models: Vec<UsageModelRow>,
    pub daily: Vec<UsageBucket>,
    pub hourly: Vec<UsageBucket>,
    pub peer_collapse: UsagePeerCollapseResult,
}

pub(crate) fn is_korean_locale(locale_tag: Option<&str>) -> bool {
    locale_tag.is_some_and(|raw| {
        let lower = raw.trim().to_ascii_lowercase();
        lower == "ko" || lower.starts_with("ko-") || lower.starts_with("ko_")
    })
}

pub(crate) fn format_grouped_u64(value: u64) -> String {
    let digits = value.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (len - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Formats the localized notice for `usageLedgerScope.omittedMachines` (iOS B19 & Android .18).
pub fn format_omitted_machines_notice(count: u64, locale_tag: Option<&str>) -> String {
    let formatted = format_grouped_u64(count);
    if is_korean_locale(locale_tag) {
        format!("조회하지 않은 머신: {formatted}대")
    } else {
        format!("Machines not asked: {formatted}")
    }
}

/// Strictly parses `usageLedgerScope.omittedMachines` from a JSON object string:
/// absent/null -> `Ok(0)`, non-negative safe integer -> `Ok(n)`, booleans/negatives/non-integers -> `Err`.
pub fn parse_omitted_machines_from_scope_json(scope_json: &str) -> Result<u64, UsageOmittedError> {
    UsageOmittedError::check_payload_len(scope_json)?;
    let value: Value = serde_json::from_str(scope_json)
        .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
    let obj = value
        .as_object()
        .ok_or_else(|| UsageOmittedError::invalid_json("scope must be a JSON object"))?;
    parse_omitted_machines_value(obj.get("omittedMachines")).ok_or_else(|| {
        UsageOmittedError::invalid_input(
            "omittedMachines",
            "must be a non-negative safe integer or null",
        )
    })
}

fn parse_omitted_machines_value(raw: Option<&Value>) -> Option<u64> {
    match raw {
        None | Some(Value::Null) => Some(0),
        Some(Value::Number(num)) => {
            if let Some(u) = num.as_u64() {
                (u <= MAX_SAFE_WIRE_INTEGER).then_some(u)
            } else if let Some(i) = num.as_i64() {
                (i >= 0 && (i as u64) <= MAX_SAFE_WIRE_INTEGER).then_some(i as u64)
            } else {
                num.as_f64().and_then(|f| {
                    (f.is_finite()
                        && f >= 0.0
                        && f <= (MAX_SAFE_WIRE_INTEGER as f64)
                        && f.fract() == 0.0)
                        .then_some(f as u64)
                })
            }
        }
        Some(_) => None,
    }
}

/// Collapses empty "No reading"/offline fleet peers into visible active peers + one compact
/// summary/detail disclosure record (iOS `UsageViewModel.swift:158-171` & Android `UsageViewModel.kt:71-88`).
pub fn collapse_usage_limit_peers(
    peers: &[UsagePeerLimitCard],
    scope: &UsagePeerCollapseScope,
    locale_tag: Option<&str>,
) -> UsagePeerCollapseResult {
    let mut order: Vec<String> = Vec::new();
    let mut deduped: BTreeMap<String, UsagePeerLimitCard> = BTreeMap::new();
    for raw in peers.iter().take(MAX_PEER_CARDS) {
        let node_id = raw.node_id.trim();
        if node_id.is_empty() {
            continue;
        }
        let name = raw.name.trim();
        let normalized = UsagePeerLimitCard {
            node_id: node_id.to_owned(),
            name: if name.is_empty() { node_id } else { name }.to_owned(),
            via_environment_id: raw.via_environment_id.trim().to_owned(),
            online: raw.online,
            stale: raw.stale,
            has_limit_readings: raw.has_limit_readings,
        };
        match deduped.get_mut(node_id) {
            None => {
                order.push(node_id.to_owned());
                deduped.insert(node_id.to_owned(), normalized);
            }
            Some(existing) => {
                let prefer_new = (normalized.has_limit_readings && !existing.has_limit_readings)
                    || (normalized.has_limit_readings == existing.has_limit_readings
                        && normalized.online
                        && !existing.online);
                if prefer_new {
                    *existing = normalized;
                }
            }
        }
    }

    let ordered: Vec<UsagePeerLimitCard> = order
        .into_iter()
        .filter_map(|id| deduped.remove(&id))
        .collect();
    let is_ko = is_korean_locale(locale_tag);

    let (visible_peers, collapsed_empty_peers, single_peer_empty_label) = match scope {
        UsagePeerCollapseScope::SelectedEnvironments => (Vec::new(), Vec::new(), None),
        UsagePeerCollapseScope::SinglePeer { node_id } => {
            let target = node_id.trim();
            let matched: Vec<UsagePeerLimitCard> = ordered
                .into_iter()
                .filter(|p| p.node_id == target)
                .collect();
            let empty_label = matched.first().and_then(|peer| {
                if peer.has_limit_readings {
                    None
                } else if peer.online {
                    Some(
                        if is_ko {
                            "측정값 없음"
                        } else {
                            "No reading"
                        }
                        .to_owned(),
                    )
                } else {
                    Some(if is_ko { "오프라인" } else { "Offline" }.to_owned())
                }
            });
            (matched, Vec::new(), empty_label)
        }
        UsagePeerCollapseScope::AllEnvironments => {
            let (visible, empty) = ordered.into_iter().partition(|p| p.has_limit_readings);
            (visible, empty, None)
        }
    };

    let collapsed_count = u32::try_from(collapsed_empty_peers.len()).unwrap_or(u32::MAX);
    let collapsed_online_count =
        u32::try_from(collapsed_empty_peers.iter().filter(|p| p.online).count())
            .unwrap_or(u32::MAX);
    let collapsed_offline_count = collapsed_count.saturating_sub(collapsed_online_count);

    let (summary_en, summary_ko, detail_en, detail_ko) = if collapsed_count == 0 {
        (String::new(), String::new(), String::new(), String::new())
    } else {
        let count_str = format_grouped_u64(u64::from(collapsed_count));
        let s_en = if collapsed_count == 1 {
            "1 machine without limit readings".to_owned()
        } else {
            format!("{count_str} machines without limit readings")
        };
        let s_ko = format!("한도 정보 없는 머신 {count_str}대");
        let (d_en, d_ko) = if collapsed_online_count > 0 && collapsed_offline_count > 0 {
            let on = format_grouped_u64(u64::from(collapsed_online_count));
            let off = format_grouped_u64(u64::from(collapsed_offline_count));
            (
                format!("{on} online · {off} offline"),
                format!("온라인 {on} · 오프라인 {off}"),
            )
        } else if collapsed_online_count > 0 {
            ("No reading".to_owned(), "측정값 없음".to_owned())
        } else {
            ("Offline".to_owned(), "오프라인".to_owned())
        };
        (s_en, s_ko, d_en, d_ko)
    };

    let summary_localized = if is_ko { &summary_ko } else { &summary_en }.clone();
    let detail_localized = if is_ko { &detail_ko } else { &detail_en }.clone();

    UsagePeerCollapseResult {
        visible_peers,
        collapsed_empty_peers,
        collapsed_count,
        collapsed_online_count,
        collapsed_offline_count,
        summary_en,
        summary_ko,
        summary_localized,
        detail_en,
        detail_ko,
        detail_localized,
        single_peer_empty_label,
    }
}

/// Parses one hub's `query_usage { fleet: true }` response into typed status, machine rows,
/// validated `omittedMachines`, and projected `UsageEnvironmentSummary`.
pub fn parse_scoped_fleet_usage_payload(
    hub_environment_id: &str,
    hub_label: &str,
    raw_json: &str,
    since_day: &str,
    until_day: &str,
    now_epoch_ms: i64,
) -> Result<ScopedFleetUsageParseResult, UsageOmittedError> {
    UsageOmittedError::check_payload_len(raw_json)?;
    let env_id = hub_environment_id.trim();
    if env_id.is_empty() {
        return Err(UsageOmittedError::invalid_input(
            "hub_environment_id",
            "must be non-empty",
        ));
    }
    let label = {
        let t = hub_label.trim();
        if t.is_empty() { env_id } else { t }
    };
    let make_status = |status| ScopedFleetUsageParseResult {
        status,
        hub_environment_id: env_id.to_owned(),
        hub_label: label.to_owned(),
        summary: None,
        machines: Vec::new(),
        omitted_machines: 0,
    };

    let Ok(Value::Object(root_obj)) = serde_json::from_str::<Value>(raw_json) else {
        return Ok(make_status(FleetLedgerStatus::Failed));
    };
    let unwrapped = root_obj
        .get("value")
        .and_then(Value::as_object)
        .filter(|v| v.contains_key("usageLedger") || v.contains_key("usageLedgerScope"))
        .unwrap_or(&root_obj);

    let has_valid_ledger = is_valid_usage_ledger_object(unwrapped.get("usageLedger"));
    let Some(scope_val) = unwrapped.get("usageLedgerScope") else {
        // RN `usageLedger.ts:109`: valid ledger without scope => older host => Unsupported.
        return Ok(make_status(if has_valid_ledger {
            FleetLedgerStatus::Unsupported
        } else {
            FleetLedgerStatus::Failed
        }));
    };
    let Some(scope_obj) = scope_val.as_object() else {
        return Ok(make_status(FleetLedgerStatus::Failed));
    };
    if !has_valid_ledger {
        return Ok(make_status(FleetLedgerStatus::Failed));
    }
    let Some(omitted_machines) = parse_omitted_machines_value(scope_obj.get("omittedMachines"))
    else {
        return Ok(make_status(FleetLedgerStatus::Failed));
    };
    let Some(machines) = parse_scope_machines(scope_obj, since_day, until_day) else {
        return Ok(make_status(FleetLedgerStatus::Failed));
    };

    let ledger_json = if std::ptr::eq(unwrapped, &root_obj) {
        raw_json.to_owned()
    } else {
        serde_json::to_string(unwrapped).unwrap_or_else(|_| raw_json.to_owned())
    };
    let summary = project_usage_environment_ledger(
        env_id,
        label,
        &ledger_json,
        since_day,
        until_day,
        now_epoch_ms,
        None,
    )
    .ok();

    Ok(ScopedFleetUsageParseResult {
        status: FleetLedgerStatus::Ready,
        hub_environment_id: env_id.to_owned(),
        hub_label: label.to_owned(),
        summary,
        machines,
        omitted_machines,
    })
}

/// Parses a single-peer `query_usage { machine }` response (iOS Build 19 P0-5: never renders
/// a zeroed ledger when the target machine is `unreachable` or `unsupported`).
pub fn parse_peer_scoped_usage_payload(
    peer_node_id: &str,
    peer_name: &str,
    raw_json: &str,
    since_day: &str,
    until_day: &str,
    now_epoch_ms: i64,
) -> Result<PeerScopedUsageResult, UsageOmittedError> {
    UsageOmittedError::check_payload_len(raw_json)?;
    let node_id = peer_node_id.trim();
    if node_id.is_empty() {
        return Err(UsageOmittedError::invalid_input(
            "peer_node_id",
            "must be non-empty",
        ));
    }
    let name = {
        let t = peer_name.trim();
        if t.is_empty() { node_id } else { t }
    };
    let parsed = parse_scoped_fleet_usage_payload(
        node_id,
        name,
        raw_json,
        since_day,
        until_day,
        now_epoch_ms,
    )?;

    let (status, summary) = match parsed.status {
        FleetLedgerStatus::Unsupported => (PeerScopedUsageStatus::Unsupported, None),
        FleetLedgerStatus::Failed => (PeerScopedUsageStatus::Failed, None),
        FleetLedgerStatus::Ready => {
            let matched = parsed
                .machines
                .iter()
                .find(|m| m.id == node_id)
                .or_else(|| (parsed.machines.len() == 1).then(|| &parsed.machines[0]));
            match matched.map(|m| m.status) {
                Some(MachineLedgerStatus::Reporting) => {
                    (PeerScopedUsageStatus::Ready, parsed.summary)
                }
                Some(MachineLedgerStatus::Unsupported) => {
                    (PeerScopedUsageStatus::Unsupported, None)
                }
                Some(MachineLedgerStatus::Unreachable) => {
                    (PeerScopedUsageStatus::Unreachable, None)
                }
                None => (PeerScopedUsageStatus::Failed, None),
            }
        }
    };

    Ok(PeerScopedUsageResult {
        status,
        peer_node_id: node_id.to_owned(),
        peer_name: name.to_owned(),
        summary,
        omitted_machines: parsed.omitted_machines,
    })
}

/// Parses the `query_usage` reply of a machine this app is connected to directly.
///
/// Such a request names no `machine`, and the host then answers with its own ledger and no
/// `usageLedgerScope`. Use this parser only for that request. A reply that came through another
/// host belongs in [`parse_peer_scoped_usage_payload`], where a missing scope means an older host
/// answered with its own ledger instead of the requested machine's.
pub fn parse_direct_machine_usage_payload(
    node_id: &str,
    machine_name: &str,
    raw_json: &str,
    since_day: &str,
    until_day: &str,
    now_epoch_ms: i64,
) -> Result<PeerScopedUsageResult, UsageOmittedError> {
    let scoped = parse_peer_scoped_usage_payload(
        node_id,
        machine_name,
        raw_json,
        since_day,
        until_day,
        now_epoch_ms,
    )?;
    let Ok(Value::Object(root)) = serde_json::from_str::<Value>(raw_json) else {
        return Ok(scoped);
    };
    let reply = root
        .get("value")
        .and_then(Value::as_object)
        .filter(|value| value.contains_key("usageLedger"))
        .unwrap_or(&root);
    let has_scope = reply
        .get("usageLedgerScope")
        .is_some_and(|scope| !scope.is_null());
    if has_scope || !is_valid_usage_ledger_object(reply.get("usageLedger")) {
        return Ok(scoped);
    }

    let ledger_json = serde_json::to_string(reply)
        .map_err(|err| UsageOmittedError::invalid_json(err.to_string()))?;
    let summary = project_usage_environment_ledger(
        &scoped.peer_node_id,
        &scoped.peer_name,
        &ledger_json,
        since_day,
        until_day,
        now_epoch_ms,
        None,
    )
    .ok();
    Ok(PeerScopedUsageResult {
        status: if summary.is_some() {
            PeerScopedUsageStatus::Ready
        } else {
            PeerScopedUsageStatus::Failed
        },
        summary,
        ..scoped
    })
}

/// Aggregates fleet usage payloads across one or more hubs with deterministic sorting, disjoint
/// reporting-mesh deduplication, paired-node normalization, `omittedMachines` rollup, and
/// peer limit-card collapse.
pub fn aggregate_fleet_usage_with_collapse(
    input: &FleetUsageCollapseInput,
) -> Result<FleetUsageCollapseResult, UsageOmittedError> {
    if input.hub_payloads.len() > MAX_FLEET_HUB_INPUTS {
        return Err(UsageOmittedError::invalid_input(
            "hub_payloads",
            format!("exceeded max {MAX_FLEET_HUB_INPUTS} hub payloads"),
        ));
    }

    let peer_collapse = collapse_usage_limit_peers(
        &input.peers,
        &input.collapse_scope,
        input.locale_tag.as_deref(),
    );
    let fleet_ledger_host = input.hub_payloads.first().map(|h| {
        let t = h.hub_label.trim();
        if t.is_empty() {
            h.hub_environment_id.trim()
        } else {
            t
        }
        .to_owned()
    });

    let mut ready_hubs: Vec<(String, UsageEnvironmentSummary, Vec<MachineLedgerRow>, u64)> =
        Vec::new();
    let mut saw_unsupported = false;
    let mut saw_failed = false;

    for hub in &input.hub_payloads {
        let parsed = parse_scoped_fleet_usage_payload(
            &hub.hub_environment_id,
            &hub.hub_label,
            &hub.raw_json,
            &input.since_day,
            &input.until_day,
            input.now_epoch_ms,
        )?;
        match parsed.status {
            FleetLedgerStatus::Ready => {
                if let Some(summary) = parsed.summary {
                    let rows = parsed
                        .machines
                        .into_iter()
                        .map(|mut row| {
                            if let Some(env_id) = input.paired_node_to_env.get(&row.id) {
                                let t = env_id.trim();
                                if !t.is_empty() {
                                    row.id = t.to_owned();
                                }
                            }
                            row
                        })
                        .collect();
                    ready_hubs.push((
                        parsed.hub_environment_id,
                        summary,
                        rows,
                        parsed.omitted_machines,
                    ));
                } else {
                    saw_failed = true;
                }
            }
            FleetLedgerStatus::Unsupported => saw_unsupported = true,
            FleetLedgerStatus::Failed => saw_failed = true,
        }
    }

    // P1-2: Deterministic sort — most reporting machines first, then hub_environment_id ASC.
    ready_hubs.sort_by(|lhs, rhs| {
        let count = |rows: &[MachineLedgerRow]| {
            rows.iter()
                .filter(|m| m.status == MachineLedgerStatus::Reporting)
                .count()
        };
        count(&rhs.2)
            .cmp(&count(&lhs.2))
            .then_with(|| lhs.0.cmp(&rhs.0))
    });

    let mut disjoint_summaries: Vec<UsageEnvironmentSummary> = Vec::new();
    let mut merged_reporting_ids: BTreeSet<String> = BTreeSet::new();
    let mut machine_order: Vec<String> = Vec::new();
    let mut merged_machines: BTreeMap<String, MachineLedgerRow> = BTreeMap::new();
    let mut omitted_machines: u64 = 0;

    for (_hub_id, summary, rows, hub_omitted) in ready_hubs {
        let reporting_ids: BTreeSet<String> = rows
            .iter()
            .filter(|r| r.status == MachineLedgerStatus::Reporting)
            .map(|r| r.id.clone())
            .collect();
        if disjoint_summaries.is_empty()
            || (!reporting_ids.is_empty() && reporting_ids.is_disjoint(&merged_reporting_ids))
        {
            disjoint_summaries.push(summary);
            merged_reporting_ids.extend(reporting_ids);
            omitted_machines = omitted_machines.saturating_add(hub_omitted);
        } else {
            omitted_machines = omitted_machines.max(hub_omitted);
        }

        for row in rows {
            match merged_machines.get_mut(&row.id) {
                None => {
                    machine_order.push(row.id.clone());
                    merged_machines.insert(row.id.clone(), row);
                }
                Some(existing) => {
                    let upgrade = row.status.rank() > existing.status.rank()
                        || (row.status == existing.status
                            && row.totals.is_some()
                            && existing.totals.is_none());
                    if upgrade {
                        *existing = row;
                    }
                }
            }
        }
    }

    let machines: Vec<MachineLedgerRow> = machine_order
        .into_iter()
        .filter_map(|id| merged_machines.remove(&id))
        .collect();
    let count_status =
        |st| u32::try_from(machines.iter().filter(|m| m.status == st).count()).unwrap_or(u32::MAX);
    let reporting_machine_count = count_status(MachineLedgerStatus::Reporting);
    let unsupported_machine_count = count_status(MachineLedgerStatus::Unsupported);
    let unreachable_machine_count = count_status(MachineLedgerStatus::Unreachable);

    let (fleet_ledger_status, totals, providers, models, daily, hourly) =
        if !disjoint_summaries.is_empty() {
            if disjoint_summaries.len() == 1 {
                let s = disjoint_summaries.remove(0);
                (
                    FleetLedgerStatus::Ready,
                    Some(s.totals),
                    s.providers,
                    s.models,
                    s.daily,
                    s.hourly,
                )
            } else {
                let m = aggregate_fleet_usage(&disjoint_summaries, None, input.now_epoch_ms);
                (
                    FleetLedgerStatus::Ready,
                    Some(m.totals),
                    m.providers,
                    m.models,
                    m.daily,
                    m.hourly,
                )
            }
        } else if saw_unsupported && !saw_failed {
            (
                FleetLedgerStatus::Unsupported,
                None,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        } else {
            (
                FleetLedgerStatus::Failed,
                None,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        };

    let (omitted_notice_en, omitted_notice_ko, omitted_notice_localized) = if omitted_machines > 0 {
        let en = format_omitted_machines_notice(omitted_machines, Some("en"));
        let ko = format_omitted_machines_notice(omitted_machines, Some("ko"));
        let loc = if is_korean_locale(input.locale_tag.as_deref()) {
            &ko
        } else {
            &en
        }
        .clone();
        (Some(en), Some(ko), Some(loc))
    } else {
        (None, None, None)
    };

    Ok(FleetUsageCollapseResult {
        fleet_ledger_status,
        fleet_ledger_host,
        machines,
        reporting_machine_count,
        unsupported_machine_count,
        unreachable_machine_count,
        omitted_machines,
        omitted_notice_en,
        omitted_notice_ko,
        omitted_notice_localized,
        totals,
        providers,
        models,
        daily,
        hourly,
        peer_collapse,
    })
}

fn is_valid_usage_ledger_object(raw: Option<&Value>) -> bool {
    raw.and_then(Value::as_object).is_some_and(|obj| {
        ["today", "week7d", "month30d", "all"]
            .iter()
            .all(|k| obj.get(*k).is_some_and(Value::is_object))
    })
}

fn select_window_key(since_day: &str, until_day: &str) -> &'static str {
    let (s, u) = (since_day.trim(), until_day.trim());
    if s == USAGE_ALL_TIME_SINCE_DAY || s == ANDROID_ALL_TIME_SINCE_DAY {
        return "all";
    }
    if !s.is_empty() && s == u {
        return "today";
    }
    let span = match (parse_ymd_to_epoch_days(s), parse_ymd_to_epoch_days(u)) {
        (Some(sd), Some(ud)) => (ud - sd + 1).max(1),
        _ => 30,
    };
    if span <= 7 {
        "week7d"
    } else if span <= 31 {
        "month30d"
    } else if span <= 92 {
        "quarter90d"
    } else {
        "all"
    }
}

fn parse_scope_machines(
    scope_obj: &Map<String, Value>,
    since_day: &str,
    until_day: &str,
) -> Option<Vec<MachineLedgerRow>> {
    let raw_machines = scope_obj.get("machines")?.as_array()?;
    let window_key = select_window_key(since_day, until_day);
    let mut rows = Vec::with_capacity(raw_machines.len());

    for entry in raw_machines {
        let Some(entry_obj) = entry.as_object() else {
            continue;
        };
        let Some(machine_obj) = entry_obj.get("machine").and_then(Value::as_object) else {
            continue;
        };
        let Some(node_id) = machine_obj
            .get("nodeId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let name = machine_obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(node_id);
        let status = MachineLedgerStatus::parse(entry_obj.get("status").and_then(Value::as_str));
        let totals = if status == MachineLedgerStatus::Reporting {
            entry_obj
                .get("totals")
                .and_then(Value::as_object)
                .and_then(|m| m.get(window_key))
                .and_then(Value::as_object)
                .map(parse_machine_aggregate_totals)
        } else {
            None
        };
        let opt_str = |key| {
            entry_obj
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
        };
        rows.push(MachineLedgerRow {
            id: node_id.to_owned(),
            name: name.to_owned(),
            status,
            totals,
            generated_at: opt_str("generatedAt"),
            detail: opt_str("detail"),
        });
    }
    Some(rows)
}

fn json_i64(value: Option<&Value>) -> i64 {
    match value {
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| i64::try_from(u).unwrap_or(i64::MAX)))
            .or_else(|| {
                n.as_f64()
                    .filter(|f| f.is_finite())
                    .map(|f| f.round().clamp(i64::MIN as f64, i64::MAX as f64) as i64)
            })
            .unwrap_or(0),
        _ => 0,
    }
}

fn json_i32(value: Option<&Value>) -> i32 {
    i32::try_from(json_i64(value).clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(0)
}

fn json_f64(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(n)) => n.as_f64().filter(|f| f.is_finite()).unwrap_or(0.0),
        _ => 0.0,
    }
}

fn parse_machine_aggregate_totals(agg: &Map<String, Value>) -> UsageTotals {
    let eff = json_f64(agg.get("effectiveCostUsd"));
    let cost_usd = if eff > 0.0 {
        eff
    } else {
        json_f64(agg.get("estimatedCostUsd")).max(0.0)
    };
    let events = json_i32(agg.get("eventCount")).max(0);
    let unpriced = json_i32(agg.get("unpricedEventCount")).clamp(0, events);
    UsageTotals {
        total_tokens: json_i64(agg.get("totalTokens")).max(0),
        cost_usd,
        sessions: 0,
        cached_input_tokens: json_i64(agg.get("cacheReadTokens")).max(0),
        uncached_input_tokens: json_i64(agg.get("inputTokens")).max(0),
        cache_creation_tokens: json_i64(agg.get("cacheWriteTokens")).max(0),
        output_tokens: json_i64(agg.get("outputTokens")).max(0),
        reasoning_tokens: json_i64(agg.get("reasoningTokens")).max(0),
        cache_savings_usd: json_f64(agg.get("cacheSavingsUsd")).max(0.0),
        unpriced_share: if events > 0 {
            f64::from(unpriced) / f64::from(events)
        } else {
            0.0
        },
        records: events,
    }
}
