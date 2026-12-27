//! Host-backed MCP handlers for `process.run`, `process.read`, `process.list`, and `process.stop`.

use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{InputMode, InputSource, LogEvent, ThreadId};
use goat2_host_ports::process_bg::ProcessWakeMode;
use goat2_host_terminal::bg_process::{
    BgProcessError, BgProcessStartParams, BgProcessWakeSink, WakeFuture,
};
use serde_json::{Value, json};

use super::*;
use crate::core::actor::{Msg, NewInput};
use crate::core::commands;

struct HostBgWakeSink {
    host: Host,
    caller: Caller,
}

impl BgProcessWakeSink for HostBgWakeSink {
    fn deliver_wake(
        &self,
        thread_id: ThreadId,
        wake_id: String,
        text: String,
        wake_mode: ProcessWakeMode,
    ) -> WakeFuture {
        let host = self.host.clone();
        Box::pin(async move {
            let store = host.store().clone();
            let thread = thread_id.clone();
            let check_id = wake_id.clone();
            let already_accepted = tokio::task::spawn_blocking(move || {
                store.read_after(&thread, 0).map(|lines| {
                    lines.iter().any(|line| {
                        matches!(
                            &line.event,
                            LogEvent::InputAccepted(input) if input.client_request_id == check_id
                        )
                    })
                })
            })
            .await
            .map_err(|e| e.to_string())?
            .map_err(|e| e.to_string())?;
            if already_accepted {
                return Ok(());
            }
            let mode = match wake_mode {
                ProcessWakeMode::Followup => InputMode::Followup,
                ProcessWakeMode::Steer => InputMode::Steer,
            };
            let input = NewInput {
                caller_run: None,
                from: InputSource::System,
                created_by: None,
                sender_thread_id: None,
                creation_source: None,
                text,
                attachments: Vec::new(),
                context_records: Vec::new(),
                mode: Some(mode),
                client_request_id: wake_id,
                kind: None,
                source: None,
                request_hash: None,
                target_boundary: None,
                model_override: None,
                quoted_message: None,
                trigger: None,
            };
            commands::ask(&host, &thread_id, |tx| Msg::Wake(input, tx))
                .await
                .map_err(|e| e.message)?;
            Ok(())
        })
    }

    fn notify_changed(&self, thread_id: &ThreadId) {
        self.host.refresh_overlay_card(thread_id);
    }

    fn started(&self, process_id: &str) {
        goat2_host_bot::bot::board_collab::work_started(
            &self.host,
            &self.caller.thread_id,
            Some(&self.caller.run_id),
            process_id,
        );
    }
}

fn map_bg_error(err: BgProcessError) -> SurfaceResult {
    let code = match err.code {
        "invalid_params" => ErrorCode::InvalidRequest,
        "not_found" => ErrorCode::NotFound,
        "not_authorized" => ErrorCode::PermissionDenied,
        "limit_reached" => ErrorCode::Conflict,
        _ => ErrorCode::Internal,
    };
    SurfaceResult::err(code, err.code, err.message, false)
}

/// The requested working folder, relative paths taken from the thread's folder (or the host's).
fn resolve_process_cwd(host: &Host, caller: &Caller, requested: Option<&str>) -> PathBuf {
    let base = host
        .store()
        .card(&caller.thread_id)
        .and_then(|card| {
            let cwd = card.resolved_cwd().trim();
            (!cwd.is_empty()).then(|| PathBuf::from(cwd))
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));

    match requested.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            let candidate = PathBuf::from(raw);
            if candidate.is_absolute() {
                candidate
            } else {
                base.join(candidate)
            }
        }
        None => base,
    }
}

pub(super) async fn handle_process_run(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let decoded: ProcessRunArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let cwd = resolve_process_cwd(host, caller, decoded.cwd.as_deref());
    let params = BgProcessStartParams {
        thread_id: caller.thread_id.clone(),
        data_dir: host.options().data_dir.clone(),
        command: decoded.command,
        cwd,
        label: decoded.label,
        wait_ms: decoded.wait_ms,
        timeout_ms: decoded.timeout_ms,
        mode: decoded.mode,
        match_pattern: decoded.match_pattern,
        wake_mode: decoded.wake_mode,
        client_request_id: decoded.client_request_id,
    };
    let sink: Arc<dyn BgProcessWakeSink> = Arc::new(HostBgWakeSink {
        host: host.clone(),
        caller: caller.clone(),
    });
    match host.bg_processes().start(sink, params).await {
        Ok(snapshot) => {
            // It ended while the call waited, so no wake follows.
            if snapshot.ended_at.is_some() {
                goat2_host_bot::bot::board_collab::work_ended(host, &snapshot.process_id);
            }
            SurfaceResult::ok(json!({ "process": snapshot }))
        }
        Err(err) => map_bg_error(err),
    }
}

pub(super) fn handle_process_read(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let decoded: ProcessReadArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    match host
        .bg_processes()
        .read(&caller.thread_id, &decoded.process_id, decoded.tail_bytes)
    {
        Ok(snapshot) => SurfaceResult::ok(json!({ "process": snapshot })),
        Err(err) => map_bg_error(err),
    }
}

pub(super) fn handle_process_list(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    let decoded: ProcessListArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let processes = host
        .bg_processes()
        .list(&caller.thread_id, decoded.include_ended.unwrap_or(false));
    SurfaceResult::ok(json!({ "processes": processes }))
}

pub(super) async fn handle_process_stop(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> SurfaceResult {
    let decoded: ProcessStopArgs = match serde_json::from_value(args) {
        Ok(v) => v,
        Err(err) => return invalid_params(err.to_string()),
    };
    let sink = HostBgWakeSink {
        host: host.clone(),
        caller: caller.clone(),
    };
    match host
        .bg_processes()
        .stop(&sink, &caller.thread_id, &decoded.process_id)
        .await
    {
        Ok(snapshot) => {
            goat2_host_bot::bot::board_collab::work_ended(host, &snapshot.process_id);
            SurfaceResult::ok(json!({ "process": snapshot }))
        }
        Err(err) => map_bg_error(err),
    }
}
