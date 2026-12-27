//! The machine's own side of a decommission: it answers plan and finalize, tears itself down and
//! forgets a decommissioned peer. Split out of control/decommission.rs (Wave F).

use super::*;

// ---- the machine's side ----------------------------------------------------------------------------------

pub(super) fn wipe_roots(host: &Host) -> Option<WipeRoots> {
    let home = goat2_host_service::config::home_dir()?;
    let data_dir = std::path::absolute(&host.options().data_dir).ok()?;
    Some(WipeRoots { home, data_dir })
}

/// The machine answers the hub that decommissions it (`PeerRpcBody::MachineDecommission`, #4437).
pub async fn handle_peer_decommission(
    host: &Host,
    step: MachineDecommissionStep,
    confirm_device_id: &str,
    request: MachineDecommissionTargetRequest,
) -> SurfaceResult {
    let Some(me) = WsHost::this_machine(host) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "machine_identity_unknown",
            "This machine does not know its own device id yet; try again in a moment.",
            true,
        );
    };
    if confirm_device_id != me.node_id {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "confirm_mismatch",
            "The decommission names another machine; nothing was changed.",
            false,
        );
    }
    let Some(roots) = wipe_roots(host) else {
        return SurfaceResult::err(
            ErrorCode::Unavailable,
            "home_unknown",
            "This machine cannot tell its home folder, so it plans no wipe.",
            false,
        );
    };
    let targets = match plan::plan_wipe(&request.wipe, &roots) {
        Ok(t) => t,
        Err(r) => return SurfaceResult::err(ErrorCode::InvalidRequest, r.reason, r.message, false),
    };
    let wipe_json: Vec<Value> = targets
        .iter()
        .map(|t| json!({"category": t.category.as_str(), "path": t.path, "exists": std::fs::symlink_metadata(&t.path).is_ok()}))
        .collect();
    let active_runs =
        crate::control::machine::active_runs_for_machine(host, &me.node_id).unwrap_or(0);
    let drain = crate::control::machine::machine_drain_state(host, &me.node_id);
    let marker = host.options().data_dir.join(FINALIZE_MARKER);
    let earlier = std::fs::read(&marker)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    if step == MachineDecommissionStep::Plan {
        // Reading a hand-off receipt is the hub's acknowledgement: from then on the machine may leave the mesh.
        let mut finalize = earlier.clone();
        if let Some(m) = finalize.as_mut()
            && m.get("phase").and_then(Value::as_str) == Some("handed_off")
            && m.get("acknowledged") != Some(&json!(true))
        {
            m["acknowledged"] = json!(true);
            record(&marker, m, "the hub's acknowledgement");
        }
        return SurfaceResult::ok(json!({
            "nodeId": me.node_id,
            "drainState": drain.as_str(),
            "acceptingPlacements": drain.is_accepting_placements(),
            "activeRuns": active_runs,
            "wipe": wipe_json,
            "finalizing": earlier.is_some(),
            "finalize": finalize,
        }));
    }
    // A teardown already under way (or handed off) answers its receipt; a failed one, or one a restart cut short
    // before its hand-off, starts again.
    let in_flight = TEARDOWNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .contains(&marker);
    let request_value = serde_json::to_value(request).unwrap_or(Value::Null);
    if let Some(mut earlier) = earlier {
        let phase = earlier.get("phase").and_then(Value::as_str).unwrap_or("");
        if phase == "handed_off" || (phase == "wiping" && in_flight) {
            // Only the same operation with the same request gets this receipt; another one never passes for it.
            if earlier.get("request") != Some(&request_value) {
                return SurfaceResult::err(
                    ErrorCode::FailedPrecondition,
                    "teardown_mismatch",
                    "This machine already runs a different teardown; nothing was changed.",
                    false,
                );
            }
            earlier["alreadyFinalizing"] = json!(true);
            return SurfaceResult::ok(earlier);
        }
    }
    if drain.is_accepting_placements() {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "not_drained",
            format!(
                "This machine is {} and still takes new work; drain it first.",
                drain.as_str()
            ),
            false,
        );
    }
    if active_runs > 0 && !request.interrupt_runs {
        return SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "active_runs_remaining",
            format!("This machine still has {active_runs} active run(s); nothing was changed."),
            true,
        );
    }
    if request.wipe.goat_data && !(request.uninstall && request.leave_mesh) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_options",
            "Wiping the GOAT 2 data folder needs uninstall and leaveMesh.",
            false,
        );
    }
    let interrupted = if request.interrupt_runs {
        interrupt_local_runs(host).await
    } else {
        0
    };
    let mut receipt = json!({
        "accepted": true,
        "nodeId": me.node_id,
        "acceptedAtMs": now_ms(),
        "uninstall": request.uninstall,
        "leaveMesh": request.leave_mesh,
        "interruptedRuns": interrupted,
        "wipe": wipe_json,
        "phase": "wiping",
        "acknowledged": false,
        "request": request_value,
    });
    if let Err(e) = write_marker(&marker, &receipt) {
        return SurfaceResult::err(
            ErrorCode::Internal,
            "persist_failed",
            format!("Could not record the accepted teardown: {e}"),
            true,
        );
    }
    TEARDOWNS
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(marker.clone());
    let answer = receipt.clone();
    let hooks = hooks_for(host);
    let host = host.clone();
    let device_id = me.node_id.clone();
    tokio::spawn(async move {
        run_teardown(
            &host,
            hooks,
            &marker,
            &mut receipt,
            request,
            targets,
            roots,
            &device_id,
        )
        .await;
        TEARDOWNS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&marker);
    });
    SurfaceResult::ok(answer)
}

/// The machine's teardowns under way in this process, by marker path.
pub(super) static TEARDOWNS: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

fn record(marker: &Path, receipt: &Value, what: &str) {
    if let Err(e) = write_marker(marker, receipt) {
        tracing::warn!(%e, "decommission: could not record {what}");
    }
}

/// The machine's own teardown after it answered `finalize`: remove the non-data targets itself (receipts), start
/// the detached finalizer for the rest (uninstall, data folder), record the hand-off, wait for the hub to read it,
/// leave the mesh, then let the finalizer go. A finalizer that cannot start fails the teardown before the machine
/// leaves, so the hub sees it and can retry.
#[allow(clippy::too_many_arguments)] // reason: one teardown task owns the parts the finalize handler checked; a struct would only rename them
pub(super) async fn run_teardown(
    host: &Host,
    hooks: Arc<dyn DecommissionHooks>,
    marker: &Path,
    receipt: &mut Value,
    request: MachineDecommissionTargetRequest,
    targets: Vec<plan::WipeTarget>,
    roots: WipeRoots,
    device_id: &str,
) {
    tokio::time::sleep(hooks.finalize_delay()).await;
    let (data, own): (Vec<_>, Vec<_>) = targets
        .into_iter()
        .partition(|t| t.category == plan::WipeCategory::GoatData);
    let own_roots = roots.clone();
    let wiped = tokio::task::spawn_blocking(move || plan::execute_wipe(&own, &own_roots))
        .await
        .unwrap_or_default();
    receipt["wiped"] = Value::Array(
        wiped
            .iter()
            .map(|(t, o)| {
                let message = match o {
                    plan::WipeOutcome::Refused(m) | plan::WipeOutcome::Failed(m) => Some(m.clone()),
                    _ => None,
                };
                json!({"category": t.category.as_str(), "path": t.path, "outcome": o.as_str(), "message": message})
            })
            .collect(),
    );
    let not_removed = wiped
        .iter()
        .filter(|(_, o)| {
            !matches!(
                o,
                plan::WipeOutcome::Removed
                    | plan::WipeOutcome::Absent
                    | plan::WipeOutcome::LinkRemoved
            )
        })
        .count();
    if not_removed > 0 {
        // Nothing more is stopped or removed and the machine stays in the mesh: the hub sees the failure and a retry
        // starts over.
        receipt["phase"] = json!("failed");
        receipt["reason"] = json!("wipe_incomplete");
        receipt["message"] = json!(format!(
            "The machine could not remove {not_removed} path(s) (see wiped); it stopped its teardown and stays in the mesh."
        ));
        record(marker, receipt, "the failed wipe");
        return;
    }
    let mut go_file = None;
    if request.uninstall || !data.is_empty() {
        let receipt_path = goat2_host_service::decommission::receipt_path(device_id);
        // Agents see nothing of the data folder, so none can let the finalizer go or have this written elsewhere.
        let mut go = roots
            .data_dir
            .join(receipt_path.file_stem().unwrap_or_default());
        go.set_extension("go");
        let now = now_ms();
        let deadline = now
            .saturating_add(u64::try_from(hooks.ack_wait().as_millis()).unwrap_or(u64::MAX))
            .saturating_add(120_000);
        let fin = FinalizePlan {
            device_id: device_id.to_owned(),
            data_dir: roots.data_dir.clone(),
            home: roots.home.clone(),
            uninstall: request.uninstall,
            wipe: data
                .iter()
                .map(|t| FinalizeWipeItem {
                    category: t.category.as_str().to_owned(),
                    path: t.path.clone(),
                })
                .collect(),
            not_before_ms: now,
            go_file: Some(go.clone()),
            go_deadline_ms: deadline,
            receipt_path,
        };
        let finalizer = Arc::clone(&hooks);
        let started = tokio::task::spawn_blocking(move || finalizer.start_finalizer(&fin)).await;
        match started.unwrap_or_else(|e| Err(e.to_string())) {
            Ok(started) => {
                receipt["finalizer"] = started;
                go_file = Some(go);
            }
            Err(e) => {
                receipt["phase"] = json!("failed");
                receipt["reason"] = json!("finalizer_failed");
                receipt["message"] = json!(clamp(&format!(
                    "The machine could not start its finalizer ({e}); it stays in the mesh and nothing else was stopped."
                )));
                record(marker, receipt, "the failed teardown");
                return;
            }
        }
    }
    receipt["phase"] = json!("handed_off");
    record(marker, receipt, "the hand-off");
    if request.leave_mesh {
        let until = tokio::time::Instant::now() + hooks.ack_wait();
        while tokio::time::Instant::now() < until {
            let acked = std::fs::read(marker)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .is_some_and(|m| m.get("acknowledged") == Some(&json!(true)));
            if acked {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        if let Err(e) = hooks.pen_leave(host).await {
            tracing::warn!(%e, "decommission: leaving the Pen 2 mesh failed; the hub revokes this machine");
        }
    }
    if let Some(go) = go_file
        && let Err(e) = std::fs::write(&go, b"go")
    {
        tracing::warn!(%e, "decommission: could not let the finalizer go; it goes on at its deadline");
    }
}

/// Interrupts every active run on this machine (`interrupt_and_stop`); answers how many were asked to stop.
pub(super) async fn interrupt_local_runs(host: &Host) -> u32 {
    let mut n = 0;
    for card in host.store().cards() {
        if card.archived_at.is_some() || card.active_run_id.is_none() {
            continue;
        }
        let args = crate::api::InterruptArgs {
            thread_id: card.id.clone(),
            run_id: card.active_run_id.clone(),
            reason: Some("This machine is being decommissioned.".to_owned()),
            stopped_by: None,
            stop_cascade: false,
            client_request_id: None,
        };
        if host.interrupt_thread(args, false).await.is_ok() {
            n += 1;
        }
    }
    n
}

/// A hub that decommissioned `device_id` asks this machine to forget it too (`PeerRpcBody::MachineForget`).
pub async fn handle_peer_forget(host: &Host, device_id: &str) -> SurfaceResult {
    if !crate::control::machine::validate_device_id(device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_node_id",
            "invalid deviceId",
            false,
        );
    }
    if WsHost::this_machine(host).is_some_and(|m| m.node_id == device_id) {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "cannot_forget_self",
            "A machine does not forget itself.",
            false,
        );
    }
    let forgotten = forget_locally(host, device_id);
    let record = forget_control(host, device_id, false).await;
    SurfaceResult::ok(
        json!({"deviceId": device_id, "forgotten": forgotten, "controlRecord": record}),
    )
}
