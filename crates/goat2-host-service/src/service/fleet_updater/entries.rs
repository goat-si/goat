//! Update entries and apply results: building, ranking, checking and resolving server and runtime
//! entries, and turning apply outcomes into results.

use super::*;

pub(super) async fn execute_runtime_apply_with_timeout(
    backend: &dyn FleetBackend,
    target: &FleetTarget,
    entry: &FleetRuntimeUpdateEntry,
    apply_timeout: Duration,
) -> FleetApplyItemResult {
    // The apply's own steps share a budget inside `apply_timeout`, so it answers with what
    // happened before this timeout fires (#4769).
    let apply = within(apply_timeout, backend.apply_runtime_update(target, entry));
    let result = match tokio::time::timeout(apply_timeout, apply).await {
        Ok(Ok(outcome)) => runtime_outcome_to_result(entry, outcome),
        // A failure the person must fix first says what to do before the raw output.
        Ok(Err(err)) => {
            failed_runtime_result(entry, crate::service::runtime_update_failure::explain(err))
        }
        Err(_) => failed_runtime_result(
            entry,
            format!(
                "runtime update timed out after {}s",
                apply_timeout.as_secs()
            ),
        ),
    };
    if result.status == FleetApplyItemStatus::Failed {
        // Its error is redacted and bounded where it is made ([failure_detail]).
        tracing::warn!(
            runtime = %entry.runtime,
            machine = %target.id,
            error = result.error.as_deref().unwrap_or("-"),
            "runtime update failed"
        );
    }
    result
}

/// One machine's check: a Pen member through its own report when this host can ask it (#4264),
/// anything else (this machine, an SSH host) through the backend's probes.
pub(super) async fn probe_target(
    backend: &dyn FleetBackend,
    reader: Option<&dyn crate::service::fleet_member::MemberReader>,
    target: &FleetTarget,
    include_runtimes: bool,
    timing: crate::service::fleet_member::MemberTiming,
    hub: Option<bool>,
    force: bool,
) -> TargetProbeOutcome {
    match reader {
        Some(reader) if !target.is_local => {
            if let Some(linked) = hub {
                return fleet_hub::probe_hub(
                    reader,
                    target,
                    linked,
                    include_runtimes,
                    force,
                    timing.wait,
                )
                .await;
            }
            crate::service::fleet_member::probe_member(
                backend,
                reader,
                target,
                include_runtimes,
                timing,
            )
            .await
        }
        _ => probe_single_target(backend, target, include_runtimes).await,
    }
}

pub(super) fn build_server_entry(
    target: &FleetTarget,
    snap: ServerProbeSnapshot,
) -> FleetServerUpdateEntry {
    let id = server_entry_id(target, snap.kind);
    let platform = if snap.platform.trim().is_empty() {
        target.platform.clone()
    } else {
        snap.platform
    };
    let update_available = is_update_available(
        snap.current_version.as_deref(),
        snap.available_version.as_deref(),
    );
    FleetServerUpdateEntry {
        id,
        host: target.host.clone(),
        machine_label: target.machine_label.clone(),
        platform,
        is_local: target.is_local,
        is_home: false,
        kind: snap.kind,
        current_version: snap.current_version,
        available_version: snap.available_version,
        update_available,
        selectable: snap.selectable,
        reason: snap.reason,
    }
}

pub(super) fn build_runtime_entry(
    target: &FleetTarget,
    snap: RuntimeProbeSnapshot,
) -> FleetRuntimeUpdateEntry {
    let id = format!("{}:{}", target.id, snap.runtime);
    let update_available = runtime_update_available(
        snap.current_version.as_deref(),
        snap.available_version.as_deref(),
    );
    FleetRuntimeUpdateEntry {
        id,
        host: target.host.clone(),
        machine_label: target.machine_label.clone(),
        runtime: snap.runtime,
        kind: snap.kind,
        open_codex_role: snap.open_codex_role.and_then(|role| role.role()),
        current_version: snap.current_version,
        available_version: snap.available_version,
        update_available,
        selectable: snap.selectable,
        reason: snap.reason,
        migrate_from: snap.migrate_from,
    }
}

pub(super) fn server_kind_rank(kind: FleetServerKind) -> u8 {
    match kind {
        FleetServerKind::DesktopApp => 0,
        FleetServerKind::HostServer => 1,
    }
}

pub(super) fn server_kind_target_name(kind: FleetServerKind) -> &'static str {
    match kind {
        FleetServerKind::DesktopApp => "desktop",
        FleetServerKind::HostServer => "server",
    }
}

pub(super) fn is_update_available(current: Option<&str>, available: Option<&str>) -> bool {
    let Some(avail) = available.and_then(normalize_version_tag) else {
        return false;
    };
    // An older GOAT 2 release tag is never an update (rollback; release_source::refuse_rollback).
    if let (Some(curr), Some(avail)) = (current, available)
        && crate::update::release_source::refuse_rollback(avail.trim(), curr.trim()).is_err()
    {
        return false;
    }
    match current.and_then(normalize_version_tag) {
        Some(curr) => curr != avail,
        None => true,
    }
}

pub(super) fn normalize_version_tag(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.strip_prefix('v').unwrap_or(trimmed))
}

pub(super) fn child_server_hub_block_reason(
    entry: &FleetServerUpdateEntry,
    hub_hosts: &HashSet<String>,
    hub_server_failure: Option<&str>,
    app_and_servers: &[FleetServerUpdateEntry],
    updated_hub_versions: &HashMap<String, Option<String>>,
) -> Option<String> {
    if let Some(failure) = hub_server_failure {
        return Some(failure.to_owned());
    }
    if hub_hosts.is_empty() {
        return Some(format!(
            "Hub server status is unavailable; cannot update remote child `{}` before Hub",
            entry.host
        ));
    }
    let Some(child_target) = entry
        .available_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    else {
        return Some("child target version unknown; cannot verify Hub-first ordering".to_owned());
    };
    let mut sorted_hubs: Vec<&String> = hub_hosts.iter().collect();
    sorted_hubs.sort();
    for hub_host in sorted_hubs {
        let all_hub_entries: Vec<&FleetServerUpdateEntry> = app_and_servers
            .iter()
            .filter(|s| &s.host == hub_host)
            .collect();
        if all_hub_entries.is_empty() {
            return Some(format!(
                "Hub `{hub_host}` server status is unavailable; update Hub to {child_target} first"
            ));
        }
        // Pen protocol compatibility is governed by the running HostServer (`goat2-host`).
        // Fall back to DesktopApp entries only when no HostServer row exists for the Hub, so a
        // stale unopened .app bundle never blocks Child server updates while HostServer is current.
        let host_servers: Vec<&FleetServerUpdateEntry> = all_hub_entries
            .iter()
            .copied()
            .filter(|s| s.kind == FleetServerKind::HostServer)
            .collect();
        let hub_entries = if host_servers.is_empty() {
            all_hub_entries
        } else {
            host_servers
        };
        for hub_entry in hub_entries {
            let effective_ver = updated_hub_versions
                .get(&hub_entry.id)
                .and_then(|v| v.as_deref())
                .or(hub_entry.current_version.as_deref());
            let hub_ready = effective_ver
                .is_some_and(|v| goat2_fleet::auto_update::version_at_least(v, child_target));
            if !hub_ready {
                return Some(format!(
                    "Hub `{}` ({}) is on {} and must reach {} before updating child `{}`",
                    hub_entry.host,
                    server_kind_target_name(hub_entry.kind),
                    effective_ver.unwrap_or("unknown"),
                    child_target,
                    entry.host
                ));
            }
        }
    }
    None
}

pub(super) fn check_server_entry_actionable(
    entry: &FleetServerUpdateEntry,
) -> Option<FleetApplyItemResult> {
    let available = entry
        .available_version
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty());
    if !entry.selectable {
        if available.is_some()
            && !entry.update_available
            && entry.reason.as_deref() == Some("up_to_date")
        {
            return Some(server_outcome_to_result(
                entry,
                ApplyStepOutcome {
                    status: FleetApplyItemStatus::AlreadyCurrent,
                    from_version: entry.current_version.clone(),
                    to_version: entry.current_version.clone(),
                },
            ));
        }
        return Some(failed_server_result(
            entry,
            entry
                .reason
                .clone()
                .unwrap_or_else(|| "update target is not selectable".to_string()),
        ));
    }
    if available.is_none() {
        return Some(failed_server_result(
            entry,
            "latest server release version is unknown; cannot apply update".to_string(),
        ));
    }
    None
}

pub(super) fn check_runtime_entry_actionable(
    entry: &FleetRuntimeUpdateEntry,
) -> Option<FleetApplyItemResult> {
    if !entry.selectable {
        if entry.available_version.is_some()
            && !entry.update_available
            && entry.reason.as_deref() == Some("up_to_date")
        {
            return Some(runtime_outcome_to_result(
                entry,
                ApplyStepOutcome {
                    status: FleetApplyItemStatus::AlreadyCurrent,
                    from_version: entry.current_version.clone(),
                    to_version: entry.current_version.clone(),
                },
            ));
        }
        return Some(failed_runtime_result(
            entry,
            entry
                .reason
                .clone()
                .unwrap_or_else(|| "runtime target is not selectable".to_string()),
        ));
    }
    if entry.available_version.is_none() {
        return Some(failed_runtime_result(
            entry,
            format!(
                "latest version for `{}` is unknown; cannot apply update",
                entry.runtime
            ),
        ));
    }
    None
}

pub(super) fn server_outcome_to_result(
    entry: &FleetServerUpdateEntry,
    outcome: ApplyStepOutcome,
) -> FleetApplyItemResult {
    let to_version = outcome.to_version.or_else(|| match outcome.status {
        FleetApplyItemStatus::Updated => entry.available_version.clone(),
        FleetApplyItemStatus::AlreadyCurrent => entry.current_version.clone(),
        FleetApplyItemStatus::Skipped | FleetApplyItemStatus::Failed => None,
    });
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: server_kind_target_name(entry.kind).to_string(),
        status: outcome.status,
        from_version: outcome
            .from_version
            .or_else(|| entry.current_version.clone()),
        to_version,
        open_codex_role: None,
        error: None,
        waiting: None,
    }
}

pub(super) fn runtime_outcome_to_result(
    entry: &FleetRuntimeUpdateEntry,
    outcome: ApplyStepOutcome,
) -> FleetApplyItemResult {
    // An update is reported only when the version moved (owner 2026-12-05: "X -> X Updated").
    if outcome.status == FleetApplyItemStatus::Updated
        && let (Some(from), Some(to)) = (
            outcome
                .from_version
                .as_deref()
                .or(entry.current_version.as_deref()),
            outcome.to_version.as_deref(),
        )
        && normalize_version_tag(from) == normalize_version_tag(to)
    {
        return failed_runtime_result(
            entry,
            format!(
                "the update finished, but {} still reports {to}",
                entry.runtime
            ),
        );
    }
    let to_version = outcome.to_version.or_else(|| match outcome.status {
        FleetApplyItemStatus::Updated => entry.available_version.clone(),
        FleetApplyItemStatus::AlreadyCurrent => entry.current_version.clone(),
        FleetApplyItemStatus::Skipped | FleetApplyItemStatus::Failed => None,
    });
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: entry.runtime.clone(),
        status: outcome.status,
        from_version: outcome
            .from_version
            .or_else(|| entry.current_version.clone()),
        to_version,
        open_codex_role: entry.open_codex_role,
        error: None,
        waiting: None,
    }
}

/// The part of a failed command's output kept in a fleet error (GOAT 1 #3262, P0-01.5): the
/// error reaches apply results (the UI) and the host log, so it is redacted and bounded here.
pub(super) fn failure_detail(output: &str) -> String {
    crate::ssh::host_prepare::command_output_detail(output, None)
}

/// A failure's error as the dialog shows it: never empty.
pub(super) fn nonempty_error(error: String) -> String {
    if error.trim().is_empty() {
        "the update failed without saying why".to_owned()
    } else {
        error
    }
}

pub(super) fn failed_server_result(
    entry: &FleetServerUpdateEntry,
    error: String,
) -> FleetApplyItemResult {
    let error = nonempty_error(error);
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: server_kind_target_name(entry.kind).to_string(),
        status: FleetApplyItemStatus::Failed,
        from_version: entry.current_version.clone(),
        to_version: None,
        open_codex_role: None,
        error: Some(error),
        waiting: None,
    }
}

pub(super) fn failed_runtime_result(
    entry: &FleetRuntimeUpdateEntry,
    error: String,
) -> FleetApplyItemResult {
    let error = nonempty_error(error);
    FleetApplyItemResult {
        id: entry.id.clone(),
        host: entry.host.clone(),
        target: entry.runtime.clone(),
        status: FleetApplyItemStatus::Failed,
        from_version: entry.current_version.clone(),
        to_version: None,
        open_codex_role: entry.open_codex_role,
        error: Some(error),
        waiting: None,
    }
}

pub(super) fn unknown_target_result(requested_id: &str) -> FleetApplyItemResult {
    FleetApplyItemResult {
        id: requested_id.to_string(),
        host: requested_id.to_string(),
        target: requested_id.to_string(),
        status: FleetApplyItemStatus::Failed,
        from_version: None,
        to_version: None,
        open_codex_role: None,
        error: Some(format!("unknown update target: {requested_id}")),
        waiting: None,
    }
}

pub(super) fn resolve_server_entry<'a>(
    snapshot: &'a CachedFleetSnapshot,
    requested_id: &str,
) -> Option<(&'a FleetServerUpdateEntry, &'a FleetTarget)> {
    // 1. Exact ID match (e.g. "local:desktop", "local:server", "<id>:server").
    if let Some(entry) = snapshot
        .check_result
        .app_and_servers
        .iter()
        .find(|e| e.id == requested_id)
        && let Some(target) = snapshot.server_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 2. Case-insensitive ID match.
    let trimmed = requested_id.trim();
    if let Some(entry) = snapshot
        .check_result
        .app_and_servers
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(trimmed))
        && let Some(target) = snapshot.server_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 3. Ergonomic bare `<target.id>`, `<target.host>`, or known alias match (prefer HostServer).
    let req_norm = normalize_alias(trimmed)?;
    let mut fallback: Option<(&FleetServerUpdateEntry, &FleetTarget)> = None;
    for entry in &snapshot.check_result.app_and_servers {
        let Some(target) = snapshot.server_targets.get(&entry.id) else {
            continue;
        };
        if target_alias_keys(target).contains(&req_norm) {
            if entry.kind == FleetServerKind::HostServer {
                return Some((entry, target));
            }
            if fallback.is_none() {
                fallback = Some((entry, target));
            }
        }
    }
    fallback
}

pub(super) fn resolve_runtime_entry<'a>(
    snapshot: &'a CachedFleetSnapshot,
    requested_id: &str,
) -> Option<(&'a FleetRuntimeUpdateEntry, &'a FleetTarget)> {
    // 1. Exact ID match (e.g. "<target.id>:<runtime>").
    if let Some(entry) = snapshot
        .check_result
        .runtimes
        .iter()
        .find(|e| e.id == requested_id)
        && let Some(target) = snapshot.runtime_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 2. Case-insensitive ID match.
    let trimmed = requested_id.trim();
    if let Some(entry) = snapshot
        .check_result
        .runtimes
        .iter()
        .find(|e| e.id.eq_ignore_ascii_case(trimmed))
        && let Some(target) = snapshot.runtime_targets.get(&entry.id)
    {
        return Some((entry, target));
    }

    // 3. Alias-qualified `<host_or_alias>:<runtime>` fallback.
    let (host_part, runtime_part) = trimmed.rsplit_once(':')?;
    let host_norm = normalize_alias(host_part)?;
    let runtime_trimmed = runtime_part.trim();
    for entry in &snapshot.check_result.runtimes {
        if !entry.runtime.eq_ignore_ascii_case(runtime_trimmed) {
            continue;
        }
        let Some(target) = snapshot.runtime_targets.get(&entry.id) else {
            continue;
        };
        if target_alias_keys(target).contains(&host_norm) {
            return Some((entry, target));
        }
    }
    None
}

pub(super) fn dedup_preserve_order(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.clone()) {
            out.push(item);
        }
    }
    out
}

pub(super) fn restarting_hub_reason(hub: &str, child: &str) -> String {
    format!(
        "Hub `{hub}` restarts onto its new server after this update; update `{child}` again once it is back"
    )
}
