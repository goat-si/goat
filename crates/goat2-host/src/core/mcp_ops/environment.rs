//! MCP `environment.usage` and `mcp_host_diagnostics` handlers.

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;

impl Host {
    pub(super) async fn op_mcp_host_diagnostics(
        &self,
        _caller: &Caller,
        args: crate::api::HostDiagnosticsArgs,
    ) -> SurfaceResult {
        let opts = crate::diagnostics::HostDiagnosticsOptions {
            include_logs: args.include_logs.unwrap_or(true),
            log_limit: args
                .log_limit
                .unwrap_or(100)
                .clamp(1, crate::diagnostics::DEFAULT_RING_CAPACITY),
            min_log_level: args.min_log_level,
            log_category: args.log_category,
            rescan_strays: args.rescan_strays.unwrap_or(false),
            rescan_storage: args.rescan_storage.unwrap_or(false),
        };
        let Some(snapshot) = crate::api::WsHost::diagnostics_snapshot(self, opts).await else {
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "diagnostics_unavailable",
                "Host diagnostics are not available on this host",
                false,
            );
        };
        match serde_json::to_value(&snapshot) {
            Ok(val) => SurfaceResult::ok(val),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize host diagnostics snapshot",
                false,
            ),
        }
    }

    pub(super) async fn op_environment_usage(
        &self,
        _caller: &Caller,
        args: crate::api::EnvironmentUsageArgs,
    ) -> SurfaceResult {
        use crate::pen_links::PeerStatusError;
        use crate::providers::usage_ledger::fleet::{
            FleetHostUsageEntry, FleetUsageReachability, build_fleet_rollup,
        };

        if args.fleet == Some(true) && args.host.is_some() {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_arguments",
                "fleet cannot be combined with host",
                false,
            );
        }

        fn select_bucket(
            snapshot: &goat2_contracts::UsageLedgerSnapshot,
            window: goat2_contracts::UsageLedgerWindow,
        ) -> goat2_contracts::UsageLedgerBucket {
            match window {
                goat2_contracts::UsageLedgerWindow::Today => snapshot.today.clone(),
                goat2_contracts::UsageLedgerWindow::Week7d => snapshot.week_7d.clone(),
                goat2_contracts::UsageLedgerWindow::Month30d => snapshot.month_30d.clone(),
                goat2_contracts::UsageLedgerWindow::Quarter90d => {
                    snapshot.quarter_90d.clone().unwrap_or_else(|| {
                        crate::providers::usage_ledger::empty_wire_bucket(
                            goat2_contracts::UsageLedgerWindow::Quarter90d,
                        )
                    })
                }
                goat2_contracts::UsageLedgerWindow::All => snapshot.all.clone(),
            }
        }

        fn snapshot_response(
            snapshot: &goat2_contracts::UsageLedgerSnapshot,
            window: Option<goat2_contracts::UsageLedgerWindow>,
        ) -> SurfaceResult {
            let payload = match window {
                Some(w) => serde_json::json!({
                    "generatedAt": snapshot.generated_at,
                    "window": w,
                    "bucket": select_bucket(snapshot, w),
                }),
                None => match serde_json::to_value(snapshot) {
                    Ok(v) => v,
                    Err(_) => {
                        return SurfaceResult::err(
                            ErrorCode::Internal,
                            "serialization_failed",
                            "failed to serialize usage ledger snapshot",
                            false,
                        );
                    }
                },
            };
            SurfaceResult::ok(payload)
        }

        // Targeted single remote host query over Pen 2.
        if let Some(target_raw) = args.host.as_deref() {
            let target = target_raw.trim();
            if target.is_empty()
                || target.encode_utf16().count() > 256
                || target.chars().any(char::is_control)
            {
                return SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "invalid_arguments",
                    "host must be a non-empty machine identifier",
                    false,
                );
            }
            let local_machine = crate::api::WsHost::this_machine(self);
            if target.eq_ignore_ascii_case("local")
                || local_machine.as_ref().is_some_and(|m| m.node_id == target)
            {
                let snapshot = self
                    .inner
                    .usage_ledger
                    .query(args.refresh.unwrap_or(false))
                    .await;
                return snapshot_response(&snapshot, args.window);
            }
            let links = self.inner.pen_links.lock().expect("pen links").clone();
            let Some(links) = links else {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "remote_hosts_unavailable",
                    "Remote machines over Pen 2 are not available on this host",
                    false,
                );
            };
            let (pen_node_id, device_id) = match links.resolve_host_target(target) {
                Ok(resolved) => resolved,
                Err(PeerStatusError::NotFound) => {
                    return SurfaceResult::err(
                        ErrorCode::NotFound,
                        "machine_not_found",
                        "No authorized remote machine matches the requested host",
                        false,
                    );
                }
                Err(PeerStatusError::Ambiguous) => {
                    return SurfaceResult::err(
                        ErrorCode::InvalidRequest,
                        "ambiguous_host",
                        "More than one remote machine matches that name; pass the device id",
                        false,
                    );
                }
                Err(_) => {
                    return SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "remote_hosts_unavailable",
                        "Remote host lookup failed",
                        true,
                    );
                }
            };
            return match links
                .fetch_host_usage_for_member(&pen_node_id, &device_id)
                .await
            {
                Ok(remote) => snapshot_response(&remote.snapshot, args.window),
                Err(PeerStatusError::IdentityMismatch) => SurfaceResult::err(
                    ErrorCode::PermissionDenied,
                    "machine_identity_mismatch",
                    "Remote machine failed Pen 2 identity verification",
                    false,
                ),
                Err(PeerStatusError::NotFound) => SurfaceResult::err(
                    ErrorCode::NotFound,
                    "machine_not_found",
                    "Remote machine is no longer a member of this mesh",
                    false,
                ),
                Err(PeerStatusError::VersionMismatch | PeerStatusError::Unsupported(_)) => {
                    SurfaceResult::err(
                        ErrorCode::Unavailable,
                        "remote_usage_unsupported",
                        "Remote machine does not support usage ledger RPC",
                        false,
                    )
                }
                Err(PeerStatusError::Unreachable(msg)) => {
                    SurfaceResult::err(ErrorCode::Unavailable, "remote_host_unreachable", msg, true)
                }
                Err(PeerStatusError::Ambiguous) => SurfaceResult::err(
                    ErrorCode::InvalidRequest,
                    "ambiguous_host",
                    "Ambiguous remote host",
                    false,
                ),
            };
        }

        let local_snapshot = self
            .inner
            .usage_ledger
            .query(args.refresh.unwrap_or(false))
            .await;

        if args.fleet != Some(true) {
            return snapshot_response(&local_snapshot, args.window);
        }

        // Pen fleet multi-host usage rollup: local + bounded concurrent Pen 2 peer fan-out.
        const MAX_FANOUT_CONCURRENCY: usize = 8;
        const MAX_FANOUT_REMOTES: usize = 32;
        const FANOUT_TOTAL_BUDGET: std::time::Duration = std::time::Duration::from_secs(8);

        let local_machine =
            crate::api::WsHost::this_machine(self).unwrap_or_else(|| goat2_contracts::MachineRef {
                node_id: "local".to_owned(),
                name: goat2_fleet::label::machine_label(),
            });
        let local_entry = FleetHostUsageEntry {
            host: None,
            machine: local_machine.clone(),
            reachability: FleetUsageReachability::Reachable,
            error: None,
            generated_at: Some(local_snapshot.generated_at.clone()),
            bucket: args.window.map(|w| select_bucket(&local_snapshot, w)),
            snapshot: args.window.is_none().then_some(local_snapshot.clone()),
        };

        let mut host_entries = vec![local_entry];
        let mut omitted_hosts: usize = 0;

        let pen_links = self.inner.pen_links.lock().expect("pen links").clone();
        if let Some(links) = pen_links {
            let mut members: Vec<(String, String, String)> = links
                .bound_members()
                .into_iter()
                .filter(|(_, device_id, _)| local_machine.node_id != *device_id)
                .collect();
            if members.len() > MAX_FANOUT_REMOTES {
                omitted_hosts = members.len() - MAX_FANOUT_REMOTES;
                members.truncate(MAX_FANOUT_REMOTES);
            }
            let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_FANOUT_CONCURRENCY));
            let deadline = tokio::time::Instant::now() + FANOUT_TOTAL_BUDGET;
            let mut futures = Vec::with_capacity(members.len());
            for (pen_node_id, device_id, name) in members {
                let links = links.clone();
                let sem = sem.clone();
                futures.push(async move {
                    let res = match tokio::time::timeout_at(deadline, sem.acquire_owned()).await {
                        Ok(Ok(_permit)) => match tokio::time::timeout_at(
                            deadline,
                            links.fetch_host_usage_for_member(&pen_node_id, &device_id),
                        )
                        .await
                        {
                            Ok(res) => res,
                            Err(_) => Err(PeerStatusError::Unreachable(
                                "environment.usage fleet fan-out budget exceeded".into(),
                            )),
                        },
                        _ => Err(PeerStatusError::Unreachable(
                            "environment.usage fleet fan-out budget exceeded".into(),
                        )),
                    };
                    (device_id, name, res)
                });
            }
            let results = futures_util::future::join_all(futures).await;
            for (device_id, name, res) in results {
                let fallback_machine = goat2_contracts::MachineRef {
                    node_id: device_id.clone(),
                    name,
                };
                let entry = match res {
                    Ok(remote) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: remote.machine,
                        reachability: FleetUsageReachability::Reachable,
                        error: None,
                        generated_at: Some(remote.snapshot.generated_at.clone()),
                        bucket: args.window.map(|w| select_bucket(&remote.snapshot, w)),
                        snapshot: args.window.is_none().then_some(remote.snapshot),
                    },
                    Err(PeerStatusError::VersionMismatch) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unsupported,
                        error: Some("incompatible mesh protocol version".into()),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::Unsupported(msg)) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unsupported,
                        error: Some(msg),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::IdentityMismatch) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unreachable,
                        error: Some("remote machine failed Pen 2 identity verification".into()),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::Unreachable(msg)) => FleetHostUsageEntry {
                        host: Some(device_id),
                        machine: fallback_machine,
                        reachability: FleetUsageReachability::Unreachable,
                        error: Some(msg),
                        generated_at: None,
                        bucket: None,
                        snapshot: None,
                    },
                    Err(PeerStatusError::NotFound | PeerStatusError::Ambiguous) => continue,
                };
                host_entries.push(entry);
            }
        }

        let rollup = build_fleet_rollup(
            local_snapshot.generated_at,
            args.window,
            host_entries,
            omitted_hosts,
        );
        match serde_json::to_value(&rollup) {
            Ok(v) => SurfaceResult::ok(v),
            Err(_) => SurfaceResult::err(
                ErrorCode::Internal,
                "serialization_failed",
                "failed to serialize fleet usage rollup",
                false,
            ),
        }
    }
}
