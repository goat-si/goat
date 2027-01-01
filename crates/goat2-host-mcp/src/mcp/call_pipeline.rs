//! [Service::call_inner]: decode, pre-key checks, caller resolution, fences, approvals and dispatch
//! for one MCP call; moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;
use goat2_host_ports::mcp::secret_fetch::{
    SECRET_FETCH_RECEIPT_EXTRA_MS, secret_fetch_receipt, secret_fetch_sent_nothing,
};
use goat2_host_ports::source_point::selected_run;

fn decode_arg<T: serde::de::DeserializeOwned>(args: Value) -> Result<T, serde_json::Error> {
    serde_json::from_value(args)
}

macro_rules! decode_or_invalid {
    ($args:expr, $entry:expr, $wrap:expr) => {
        match decode_arg($args) {
            Ok(value) => value,
            Err(error) => return ($wrap)(invalid($entry, error.to_string())),
        }
    };
}

mod authorize;
mod decode;
#[cfg(test)]
mod tests;
mod validate;

fn sensitive_arguments(path: &str) -> bool {
    matches!(
        path,
        "control.run" | "control.plan" | "environment.settings_update" | "secret.fetch"
    ) || goat2_contracts::is_vault_call(Some(path), &Value::Null)
}

fn key_mismatch(path: &str) -> SurfaceResult {
    if path == "pull_request.create" {
        return SurfaceResult::err(
            ErrorCode::InvalidRequest,
            "invalid_request",
            "This clientRequestId was already used with different pull request arguments.",
            false,
        );
    }
    idempotency_mismatch()
}

// Creation asks for approval after reserving the key. Only the read phase returns
// these transient failures. An ambiguous POST is UnknownOutcome and must stay taken.
fn create_settlement(result: &SurfaceResult) -> Settle {
    match result {
        SurfaceResult::NeedsHuman { .. } => Settle::Release,
        SurfaceResult::Error { error }
            if matches!(
                (error.code, error.reason.as_str()),
                (ErrorCode::Unavailable, "forge_unavailable")
                    | (ErrorCode::ResourceExhausted, "forge_rate_limited")
                    | (ErrorCode::Timeout, "forge_timeout")
            ) =>
        {
            Settle::Release
        }
        _ => settlement(result),
    }
}

/// An approval covers one send, so the id stays used unless nothing reached the site.
fn secret_fetch_settlement(result: &SurfaceResult) -> Settle {
    match result {
        SurfaceResult::NeedsHuman { .. } => Settle::Release,
        SurfaceResult::Error { error } if secret_fetch_sent_nothing(&error.reason) => {
            Settle::Release
        }
        _ => settlement(result),
    }
}

impl Service {
    pub(super) async fn call_inner(
        &self,
        breaker: &circuit_breaker::McpCircuitBreaker,
        grant: McpGrant,
        path: &str,
        args: Value,
    ) -> SurfaceResult {
        #[cfg(test)]
        let selected = self
            .producer_entry
            .filter(|e| e["path"] == path || e["name"] == path)
            .or_else(|| entry(path));
        #[cfg(not(test))]
        let selected = entry(path);
        let Some(e) = selected else {
            return SurfaceResult::err(
                ErrorCode::NotFound,
                "unknown_path",
                goat2_host_mcp_catalog::unknown_path_message(path),
                false,
            );
        };
        let path = e["path"].as_str().unwrap_or("");
        if path == "screen.run" {
            // The thread's code cells run in the same process and can return its globals.
            self.private_threads.add(&grant.thread_id);
        }
        let resolved_caller = if let Some(remote) = crate::auth::active_remote_mcp() {
            let caller = match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            };
            if let Err(err) = check_remote_external_mcp_policy(&remote, path, e, Some(&args)) {
                return err.into();
            }
            Some(caller)
        } else if let Some(client) = grant.client.as_ref() {
            let caller = match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            };
            if let Err(err) = check_outside_client_policy(client, path, e, Some(&args)) {
                return err.into();
            }
            Some(caller)
        } else {
            None
        };
        if code_run::current_active_code_cell().is_some()
            && (path.ends_with(".wait")
                || (path == "mcp.events"
                    && args
                        .get("waitMs")
                        .and_then(Value::as_u64)
                        .is_some_and(|ms| ms > 0))
                || (matches!(path, "task.create" | "thread.start")
                    && args
                        .get("mode")
                        .and_then(Value::as_str)
                        .is_some_and(|m| m.trim().eq_ignore_ascii_case("wait"))))
        {
            return SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "wait_forbidden",
                "Blocking waits are forbidden inside a code cell.",
                false,
            );
        }
        if path == "screen.run" && !grant.screen_capable {
            if let Err(error) = self.host.caller(&grant).await {
                return error.into();
            }
            return SurfaceResult::err(
                ErrorCode::Unavailable,
                "screen_engine_not_ready",
                "This engine cannot run screen cells yet.",
                false,
            );
        }
        // Decode before reserving: invalid calls must never hold a key.
        // MCP-D21: a path whose catalog schema has no `host` refuses one here. Some argument structs
        // accept unknown fields, so a dropped `host` would run the call on this machine while the
        // caller believes it reached another one (tests/host_parity.rs).
        if args.get("host").is_some() && e["inputSchema"]["properties"].get("host").is_none() {
            let message = match path {
                "project.create" | "project.update" => {
                    "host is not supported: projects are created and changed on their own machine"
                        .to_owned()
                }
                _ => format!("host is not supported: {path} runs on this machine only"),
            };
            return invalid(e, message);
        }
        if let Some(error) = safety_gate::enforce_mcp_call_safety_gate(&args) {
            return error;
        }
        let refused = decode::validate_decoding(path, args.clone(), e)
            .or_else(|| validate::validate_args(path, args.clone(), e));
        if let Some(error) = check_input_loop(breaker, &grant.thread_id, path, &args, refused) {
            return error;
        }
        if let Some(error) = outbound_upload_guard::check_mcp_call_outbound_upload(path, &args) {
            return error;
        }
        let caller = match resolved_caller {
            Some(c) => c,
            None => match self.host.caller(&grant).await {
                Ok(c) => c,
                Err(err) => return err.into(),
            },
        };
        if let Err(refused) = fence_rules::check(self.host.as_ref(), &caller, path, e, &args).await
        {
            return refused;
        }
        // Two Plan detectors: the card-level one (`is_plan_mode`) also drives child Plan
        // inheritance, so the child-delegation paths (which refuse escalation with
        // `interaction_mode_escalation_denied`) pass only for it. Ask/report paths pass for
        // either; every other non-read path is fenced for either detector (the broader
        // host-authoritative `caller_in_plan_mode` -- unknown runtime mode, provider launch
        // args -- is not known to inheritance at all).
        let plan_card = self.host.is_plan_mode(&caller).await;
        if plan_card && !plan_mode_allows_path(path, e) {
            return crate::core::plan_mode_read_only_error(path);
        }
        let plan_delegation = plan_card
            && matches!(
                path,
                "thread.start" | "task.create" | "thread.launch" | "thread.fork"
            );
        if !plan_delegation
            && path != "code.run"
            && path != "surface.call"
            && !PLAN_MODE_ASK_REPORT_PATHS.contains(&path)
            && (e["effect"].as_str() != Some("read") || path == "html.preview")
            && (plan_card || self.host.caller_in_plan_mode(&caller).await)
        {
            return SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "plan_mode_read_only",
                format!(
                    "Tool '{path}' is blocked because this thread is in Plan mode (read-only)."
                ),
                false,
            );
        }
        // The Pool's main bot changes nothing unless this machine holds the Pool's brain: one
        // chokepoint for every non-read tool, so a new write tool is fenced without its own call.
        if brain_fenced_path(path, e)
            && let Err(refused) = self.host.brain_fence(&caller, path).await
        {
            return refused;
        }
        if path == "code.run" {
            if let Some(reason) = self.host.sandbox_gate_reason() {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "code_mode_unavailable",
                    format!("Code Mode (goat_run) is unavailable: {reason}"),
                    false,
                );
            }
            let exposed = self.host.resolve_code_mode_exposed(&grant).await;
            if !exposed {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "code_mode_disabled",
                    "Code Mode (goat_run) is not enabled for this provider session.",
                    false,
                );
            }
            let request: goat2_contracts::CodeRunRequest =
                decode_or_invalid!(args, e, std::convert::identity);
            return code_run::execute_code_run(self, breaker, grant, &caller, request).await;
        }
        // Bound to the engine when its process started; never taken from the caller's arguments.
        let screen_capable = grant.screen_capable;
        let code_mode_exposed = if path == "surface.describe" {
            self.host.resolve_code_mode_exposed(&grant).await
        } else {
            false
        };
        if path == "workspace.write" {
            let decoded = decode_or_invalid!(args.clone(), e, std::convert::identity);
            if let Err(error) = self.host.authorize_workspace_write(&caller, &decoded).await {
                return error.into();
            }
        }
        if matches!(
            path,
            "terminal.open"
                | "terminal.write"
                | "terminal.clear"
                | "terminal.restart"
                | "terminal.close"
        ) {
            let handle = args.get("handle").and_then(Value::as_str);
            if let Err(result) = self
                .host
                .authorize_terminal_operate(&caller, path, handle)
                .await
            {
                return result;
            }
        }
        if matches!(path, "appearance.theme_set" | "machine.color_set")
            && let Err(result) = self
                .host
                .precheck_appearance_write(&caller, path, &args)
                .await
        {
            return result;
        }
        if control_extended::is_write_path(path)
            && let Err(result) = self
                .host
                .precheck_control_extended_write(&caller, path, &args)
                .await
        {
            return result;
        }
        // storage.clean deletes only what a person approved for this exact call: the items are
        // checked against the latest scan, then the person is asked, before the key is reserved.
        // Items the scan no longer offers ask nobody here; the key then replays an earlier outcome,
        // or the handler (which checks and asks again before any deletion) refuses them.
        if path == "storage.clean" {
            let decoded = match serde_json::from_value::<api::StorageCleanArgs>(args.clone()) {
                Ok(decoded) => decoded,
                Err(err) => return invalid(e, err.to_string()),
            };
            if let Err(message) = decoded.check() {
                return invalid(e, message);
            }
            match storage_ops::approval_target(self.host.as_ref(), &decoded).await {
                Ok(None) => {}
                Ok(Some(target)) => {
                    if let Err(result) = self
                        .host
                        .authorize_control_write(&caller, path, Some(&target))
                        .await
                    {
                        return result;
                    }
                }
                Err(_) => {}
            }
        }
        if goat2_host_ports::mcp::provider_lifecycle::handles(path) {
            if let Some(target) =
                goat2_host_ports::mcp::provider_lifecycle::pre_key_gate_target(path, &args)
                && let Err(result) = self
                    .host
                    .authorize_control_write(&caller, path, target.as_deref())
                    .await
            {
                return result;
            }
        } else if matches!(
            path,
            "environment.settings_update"
                | "provider.set_enabled"
                | "provider.update"
                | "provider.set_default"
                | "provider.use"
                | "provider.check"
                | "machine.connect"
                | "machine.trust"
                | "machine.forget"
                | "machine.cordon"
                | "machine.uncordon"
                | "machine.drain"
                | "machine.complete_drain"
                | "machine.hide"
                | "machine.unhide"
                | "appearance.theme_set"
                | "machine.color_set" // The precheck of control.run asked for every machine of the plan, or a person approved the plan itself.
        ) || (path != "control.run" && control_extended::is_write_path(path))
        {
            let target = match authorize::control_write_gate_target(path, &args, e) {
                Ok(t) => t,
                Err(res) => return res,
            };
            if let Err(result) = self
                .host
                .authorize_control_write(&caller, path, target.as_deref())
                .await
            {
                return result;
            }
        }
        if extra_dispatch::is_approval_gated_write_path(path)
            && let Err(result) = self.host.authorize_extra_write(&caller, path, &args).await
        {
            return result;
        }
        if matches!(
            path,
            "schedule.create" | "schedule.update" | "schedule.delete" | "schedule.run"
        ) {
            let from_outside = |t: &schedule::ScheduleTriggerInput| t.kind.is_event_driven();
            let (target_task_id, mutates_execution, event_driven) = match path {
                "schedule.update" => {
                    let decoded: schedule::ScheduleUpdateArgs =
                        decode_or_invalid!(args.clone(), e, std::convert::identity);
                    let mutates = decoded.mutates_execution();
                    let event_driven = decoded.schedule.as_ref().is_some_and(from_outside);
                    (Some(decoded.scheduled_task_id), mutates, event_driven)
                }
                "schedule.delete" => {
                    let decoded: schedule::ScheduleDeleteArgs =
                        decode_or_invalid!(args.clone(), e, std::convert::identity);
                    (Some(decoded.scheduled_task_id), true, false)
                }
                "schedule.run" => {
                    let decoded: schedule::ScheduleRunArgs =
                        decode_or_invalid!(args.clone(), e, std::convert::identity);
                    (Some(decoded.task_id), true, false)
                }
                _ => {
                    let decoded: schedule::ScheduleCreateArgs =
                        decode_or_invalid!(args.clone(), e, std::convert::identity);
                    (None, true, from_outside(&decoded.schedule))
                }
            };
            // With host the task may live on another machine, which checks it there; a host naming
            // this machine reaches the local handler, which runs this gate again with the task id.
            let target_task_id = target_task_id.filter(|_| args.get("host").is_none());
            let machine = args.get("host").and_then(Value::as_str).map(str::to_owned);
            let gate = self.host.authorize_schedule_write(
                &caller,
                path,
                target_task_id.as_deref(),
                mutates_execution,
                event_driven,
            );
            // A person asked to approve the write sees the machine it names.
            let gated = goat2_host_ports::remote_symmetry::with_schedule_machine(machine, gate);
            if let Err(result) = gated.await {
                return result;
            }
        }
        if let Some(error) = self.authorize_call(&caller, path, args.clone(), e).await {
            return error;
        }
        if path == "surface.call" {
            let (nested_path, nested_args) = match resolve_call_args(&args) {
                Ok(resolved) => resolved,
                Err(message) => return invalid(e, message),
            };
            if is_meta_path(&nested_path) {
                return invalid(
                    e,
                    "This tool cannot run inside goat_call. Call it directly.".into(),
                );
            }
            return Box::pin(self.call(breaker, grant, &nested_path, nested_args)).await;
        }
        // thread.start clamps its wait in the host (C5-41); thread.wait refuses above 60 s.
        if path == "thread.wait"
            && args
                .get("timeoutMs")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 60000)
        {
            return invalid(e, "timeoutMs exceeds 60000".into());
        }
        // thread.send {waitForReply} waits at most 60 s too (lane goat2_mcp_reply_delivery S1).
        if path == "thread.send"
            && args
                .get("waitTimeoutMs")
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 60000)
        {
            return invalid(e, "waitTimeoutMs exceeds 60000".into());
        }
        if path == "request.ask"
            && args.get("kind") == Some(&json!("decision"))
            && args
                .get("options")
                .and_then(Value::as_array)
                .is_none_or(Vec::is_empty)
        {
            return invalid(e, "decision requires options".into());
        }
        if e.get("operation").is_some() {
            // The generic operation registry is in-memory and cannot atomically admit an
            // operation handle with a domain's own durable key settlement. Keep this
            // combination closed until a durable producer supplies that integration.
            if self.host.settles_own_key(path) {
                return SurfaceResult::err(
                    ErrorCode::Unavailable,
                    "self_settling_operation_unavailable",
                    "Self-settling operation producers are not available",
                    false,
                );
            }
            if !matches!(self.keys(), Keys::Durable(_)) {
                return storage_failed();
            }
            if let Err(error) = self.operations.ready().await {
                return error;
            }
        }
        if path == "device.open"
            && let Err(result) = self.host.authorize_device_open(&caller).await
        {
            return result;
        }
        // Cached receipts skip dispatch. Recheck authority and bind an implicit selection
        // to the key, so a changed default cannot replay another connection's receipt.
        let mut args = args;
        if e["idempotency"] == "key"
            && (goat2_contracts::is_discord_tool_path(path)
                || goat2_contracts::is_telegram_tool_path(path))
        {
            let connection = match self
                .host
                .authorize_channel_action(&caller, path, &args)
                .await
            {
                Ok(connection) => connection,
                Err(refusal) => return refusal,
            };
            let Some(fields) = args.as_object_mut() else {
                return invalid(e, "Expected channel arguments.".into());
            };
            fields.insert("connectionId".into(), Value::String(connection));
        }
        // A wait's key lives with its active row, and becomes reusable after it fires or is
        // cancelled. Generic MCP receipts outlive that row and would replay a stale wait.
        if path != "bot.wait_until"
            && e["idempotency"] == "key"
            && let Some(id) = args.get("clientRequestId").and_then(Value::as_str)
        {
            // S3: every answer to a keyed send, a replayed one included, passes the reply inbox (a
            // replay never reaches thread_send, so the watch a restart dropped is made again there).
            let inbox_caller = (path == "thread.send").then(|| caller.clone());
            // Files join one run's reply: a later run that reuses the key attaches them again.
            let run_scoped =
                (path == "attachment.deliver").then(|| format!("{}:{id}", caller.run_id));
            let id = run_scoped.as_deref().unwrap_or(id);
            let key = keys::key_for(caller.thread_id.as_str(), path, id);
            let keyed_args = goat2_host_ports::mcp::provider_lifecycle::sanitize_args_for_keying(
                path,
                caller.thread_id.as_str(),
                &args,
            );
            // The durable store salts and hashes keyed_args itself. Only a fingerprint
            // may stay in the replay map for calls carrying a value, even on write failure.
            let replay_args = if sensitive_arguments(path) {
                Value::String(crate::screen::journal::step_fingerprint(path, &keyed_args))
            } else {
                keyed_args.clone()
            };
            let result: SurfaceResult = async {
                let mut map = self.reservations.lock().await;
                if let Some((old, rx)) = map.get(&key) {
                    if old != &replay_args {
                        return key_mismatch(path);
                    }
                    let mut rx = rx.clone();
                    drop(map);
                    loop {
                        if let Some(result) = rx.borrow().clone() {
                            return result;
                        }
                        if rx.changed().await.is_err() {
                            return outcome_unknown(path);
                        }
                    }
                }
                // Not running in this start. The map entry goes in first (callers with this key now
                // wait on it); the store lookup, the reservation, the call and its settlement all run
                // in one detached task, so a caller that goes away can never leave a reserved key
                // behind without its call (review r3 P2).
                let (tx, mut rx) = watch::channel(None);
                map.insert(key.clone(), (replay_args, rx.clone()));
                drop(map);
                let svc = self.clone();
                let breaker = breaker.clone();
                let active_code_cell = code_run::current_active_code_cell();
                let run_keyed = async move {
                    // An earlier start may have kept this key's outcome.
                    // One store for the whole call: the reservation and the settlement.
                    let keys = svc.keys();
                    let early = match &keys {
                        Keys::Memory => None,
                        Keys::Unavailable => Some(storage_failed()),
                        Keys::Durable(store) => {
                            let (reserve_store, k, a) =
                                (store.clone(), key.clone(), keyed_args);
                            match tokio::task::spawn_blocking(move || {
                                reserve_store.reserve(&k, &a, now_ms())
                            })
                            .await
                            {
                                Ok(Ok(keys::Found::Reserved)) => None,
                                Ok(Ok(keys::Found::Replay(result))) => Some(*result),
                                Ok(Ok(keys::Found::Mismatch)) => Some(key_mismatch(path)),
                                Ok(Ok(keys::Found::Unknown)) => Some(outcome_unknown(path)),
                                // v1 storage_failed: the key could not be recorded, so nothing ran.
                                Ok(Err(_)) | Err(_) => Some(storage_failed()),
                            }
                        }
                    };
                    if let Some(answer) = early {
                        // Nothing ran in this start: the answer is the store's (or a refusal).
                        svc.reservations.lock().await.remove(&key);
                        tx.send_replace(Some(answer));
                        return;
                    }
                    let settled = Arc::new(tokio::sync::Notify::new());
                    let (mut result, operation) = svc
                        .execute(
                            &breaker,
                            caller,
                            screen_capable,
                            code_mode_exposed,
                            path,
                            args,
                            e,
                            Some(settled.clone()),
                        )
                        .await;
                    redact_surface_result_client_tokens(&mut result);
                    remote_mcp_policy::redact_surface_result_remote_tokens(&mut result);
                    let settle = if let Some(mut operation) = operation {
                        // Publish the accepted handle immediately; keep the durable reservation and
                        // the in-process replay until the work supplies a final observation.
                        tx.send_replace(Some(result.clone()));
                        loop {
                            if let Some(settle) = operation.borrow_and_update().settle {
                                break settle;
                            }
                            if operation.changed().await.is_err() {
                                break Settle::Unknown;
                            }
                        }
                    } else if path == "pull_request.create" {
                        let settle = create_settlement(&result);
                        if settle == Settle::Unknown {
                            result = outcome_unknown(path);
                        }
                        settle
                    } else if path == "secret.fetch" {
                        secret_fetch_settlement(&result)
                    } else if path == goat2_host_ports::mcp::goat_apps::MANAGE
                        && goat2_host_ports::mcp::goat_apps::may_come_again(&result)
                    {
                        Settle::Release
                    } else {
                        if (matches!(path, "thread.delete" | "thread.delete_finished")
                            && matches!(&result, SurfaceResult::NeedsHuman { .. }))
                            || (path == "worktree.remove"
                                && matches!(&result, SurfaceResult::Error { error } if matches!(error.reason.as_str(), "busy" | "main_checkout" | "project_folder" | "unsaved_work" | "default_branch" | "in_use" | "not_a_worktree" | "not_available" | "no_active_run" | "not_allowed" | "thread_not_found")))
                        {
                            Settle::Release
                        } else {
                            settlement(&result)
                        }
                    };
                    let release = settle == Settle::Release;
                    // A domain that settles its own key does so in its own transaction with its
                    // record: it admitted its accepted answer (replayed by the store while this start
                    // runs), completed, released or marked it unknown. The router writes nothing and
                    // keeps nothing in memory: a retry reads the store, so a later settlement is never
                    // shadowed by an answer held here (P5-M review).
                    if let (true, Keys::Durable(store)) = (svc.host.settles_own_key(path), &keys) {
                        // A call refused before the domain took the key (bad arguments, an early
                        // error) leaves this start's row running: the router settles that one as
                        // any other call; a row the domain admitted or settled is left alone
                        // (review P2).
                        let (store, k, r) = (store.clone(), key.clone(), result.clone());
                        let written = tokio::task::spawn_blocking(move || {
                            store.with_db(|db| {
                                let tx = db.transaction()?;
                                let untouched = store
                                    .state_in(&tx, &k)?
                                    .is_some_and(|row| row.this_boot && row.state == "running");
                                if untouched {
                                    match settle {
                                        Settle::Release => store.release_in(&tx, &k)?,
                                        Settle::Complete => store.complete_in(&tx, &k, &r, now_ms())?,
                                        Settle::Unknown => store.unknown_in(&tx, &k)?,
                                    }
                                }
                                tx.commit()
                            })
                        })
                        .await;
                        // Unconfirmed (the store could not be read or written): nobody hears an
                        // answer the store may not back, every waiter gets outcome_unknown, and the
                        // key keeps whatever row it has, so nothing reruns (P5-M review).
                        let answer = if matches!(written, Ok(Ok(()))) {
                            result
                        } else {
                            tracing::warn!(%path, "a keyed MCP outcome could not be confirmed");
                            outcome_unknown(path)
                        };
                        svc.reservations.lock().await.remove(&key);
                        tx.send_replace(Some(answer));
                        return;
                    }
                    // Settled durably before anyone hears the outcome, so a retry after a restart
                    // replays what this call did. If that write fails, the caller still gets the
                    // outcome (as v1, ToolAdmission.ts settle: logged, receipt abandoned) and the
                    // row stays running, which a later start reads as outcome_unknown.
                    let receipt = if path == "secret.fetch" {
                        secret_fetch_receipt(&result)
                    } else if goat2_host_ports::mcp::pen_pairing::is_write_path(path) {
                        goat2_host_ports::mcp::pen_pairing::receipt(&result)
                    } else {
                        result.clone()
                    };
                    let kept = match &keys {
                        Keys::Durable(store) => {
                            let completed_at = if path == "secret.fetch" {
                                now_ms() + SECRET_FETCH_RECEIPT_EXTRA_MS
                            } else {
                                now_ms()
                            };
                            let (store, k, r) = (store.clone(), key.clone(), receipt.clone());
                            let written = tokio::task::spawn_blocking(move || match settle {
                                Settle::Release => store.release(&k),
                                Settle::Complete => store.complete(&k, &r, completed_at),
                                Settle::Unknown => store.unknown(&k),
                            })
                            .await;
                            let written = matches!(written, Ok(Ok(())));
                            if !written {
                                tracing::warn!(%path, "a keyed MCP outcome was not recorded");
                            }
                            written
                        }
                        Keys::Memory | Keys::Unavailable => false,
                    };
                    // Released keys go; a kept outcome is served by the store from now on (memory
                    // stays bounded); otherwise the map keeps replaying it for this start.
                    if release || kept {
                        svc.reservations.lock().await.remove(&key);
                    } else if (settle == Settle::Unknown || receipt != result)
                        && let Some((_, receiver)) = svc.reservations.lock().await.get_mut(&key)
                    {
                        // Current waiters hear the original result. A retry gets only the
                        // reduced receipt or outcome_unknown, under the same argument identity.
                        let replay = if settle == Settle::Unknown { outcome_unknown(path) } else { receipt };
                        *receiver = watch::channel(Some(replay)).1;
                    }
                    settled.notify_one();
                    if tx.borrow().is_none() {
                        tx.send_replace(Some(result));
                    }
                };
                let run_keyed = scope_spawned_caller_context(run_keyed);
                if let Some(ctx) = active_code_cell {
                    tokio::spawn(code_run::ACTIVE_CODE_CELL_CALL.scope(ctx, run_keyed));
                } else {
                    tokio::spawn(run_keyed);
                }
                loop {
                    if let Some(result) = rx.borrow().clone() {
                        return result;
                    }
                    if rx.changed().await.is_err() {
                        return outcome_unknown(path);
                    }
                }
            }
            .await;
            return match inbox_caller {
                Some(caller) => self.host.refresh_send_inbox(&caller, result).await,
                None => result,
            };
        }
        self.execute(
            breaker,
            caller,
            screen_capable,
            code_mode_exposed,
            path,
            args,
            e,
            None,
        )
        .await
        .0
    }
}
/// The machine a `machine.{cordon,uncordon,drain,complete_drain}` call names (#4438): `nodeId` and/or
/// `host`, at least one; the handler resolves `host` and checks the two name the same machine.
fn drain_target_args(node_id: Option<&str>, host: Option<&str>) -> Result<(), String> {
    if node_id.is_none() && host.is_none() {
        return Err("pass nodeId or host".into());
    }
    if let Some(id) = node_id
        && !crate::control::machine::validate_device_id(id)
    {
        return Err("invalid nodeId".into());
    }
    if let Some(host) = host {
        let trimmed = host.trim();
        if trimmed.is_empty()
            || trimmed.encode_utf16().count() > 256
            || trimmed.chars().any(char::is_control)
        {
            return Err("host must be a non-empty machine identifier".into());
        }
    }
    Ok(())
}
