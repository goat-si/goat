//! `goat2 schedule` subcommand handlers (`list`, `status`, `run`, `delete`).

use std::path::Path;

use serde_json::{Value, json};

use crate::cli::CliOutcome;
use crate::cli::args::ScheduleCommand;
use crate::cli::client::{HostClient, scrub_text};
use crate::scheduled_tasks::{
    LastRunStatus, SCHEDULED_TASKS_DB_FILE, ScheduleError, ScheduleStore, format_rfc3339_ms,
};

/// Executes a `goat2 schedule` subcommand.
pub async fn execute(data_dir: &Path, command: &ScheduleCommand) -> CliOutcome {
    match command {
        ScheduleCommand::List => execute_list(data_dir),
        ScheduleCommand::Status => execute_status(data_dir).await,
        ScheduleCommand::Run { id } => execute_run(data_dir, id).await,
        ScheduleCommand::Delete { id } => execute_delete(data_dir, id).await,
    }
}

fn map_schedule_error(err: ScheduleError) -> CliOutcome {
    match err {
        ScheduleError::NotFound(msg) => {
            CliOutcome::error("scheduled_task_not_found", scrub_text(&msg, &[]))
        }
        ScheduleError::InvalidRequest(msg) => {
            CliOutcome::error("invalid_request", scrub_text(&msg, &[]))
        }
        ScheduleError::PermissionDenied(msg) => {
            CliOutcome::error("permission_denied", scrub_text(&msg, &[]))
        }
        ScheduleError::Conflict(msg) | ScheduleError::Held(msg) => {
            CliOutcome::error("conflict", scrub_text(&msg, &[]))
        }
        ScheduleError::Internal(msg) => {
            CliOutcome::error("schedule_store_error", scrub_text(&msg, &[]))
        }
    }
}

fn execute_list(data_dir: &Path) -> CliOutcome {
    if !data_dir.join(SCHEDULED_TASKS_DB_FILE).exists() {
        return CliOutcome::Applied(json!({ "tasks": [] }));
    }

    let store = match ScheduleStore::open(data_dir) {
        Ok(s) => s,
        Err(err) => return map_schedule_error(err),
    };
    let tasks = match store.list_tasks(None) {
        Ok(t) => t,
        Err(err) => return map_schedule_error(err),
    };

    let views: Vec<Value> = match tasks
        .iter()
        .map(|task| serde_json::to_value(task.to_view()))
        .collect::<Result<Vec<_>, _>>()
    {
        Ok(v) => v,
        Err(err) => {
            return CliOutcome::error(
                "protocol_error",
                scrub_text(&format!("failed to encode scheduled tasks: {err}"), &[]),
            );
        }
    };

    let mut payload = json!({ "tasks": views });
    crate::control::redact_value(&mut payload, &[]);
    CliOutcome::Applied(payload)
}

async fn execute_status(data_dir: &Path) -> CliOutcome {
    let tasks = if !data_dir.join(SCHEDULED_TASKS_DB_FILE).exists() {
        Vec::new()
    } else {
        let store = match ScheduleStore::open(data_dir) {
            Ok(s) => s,
            Err(err) => return map_schedule_error(err),
        };
        match store.list_tasks(None) {
            Ok(t) => t,
            Err(err) => return map_schedule_error(err),
        }
    };

    let host_running = match HostClient::connect(data_dir).await {
        Ok(client) => {
            client.close().await;
            true
        }
        Err(_) => false,
    };

    let total = tasks.len();
    let enabled = tasks.iter().filter(|t| t.enabled).count();
    let disabled = total.saturating_sub(enabled);
    let running = tasks
        .iter()
        .filter(|t| t.last_run_status == LastRunStatus::Running)
        .count();
    let failed = tasks
        .iter()
        .filter(|t| t.last_run_status == LastRunStatus::Failed)
        .count();
    let succeeded = tasks
        .iter()
        .filter(|t| t.last_run_status == LastRunStatus::Succeeded)
        .count();
    let never_run = tasks
        .iter()
        .filter(|t| t.last_run_status == LastRunStatus::Never)
        .count();

    let next = tasks
        .iter()
        .filter(|t| t.enabled)
        .filter_map(|t| t.next_run_at_ms.map(|ms| (ms, t.id.as_str())))
        .min_by(|(a_ms, a_id), (b_ms, b_id)| a_ms.cmp(b_ms).then_with(|| a_id.cmp(b_id)));
    let next_run_at = next.map(|(ms, _)| format_rfc3339_ms(ms));
    let next_task_id = next.map(|(_, id)| id.to_owned());

    let mut payload = json!({
        "hostRunning": host_running,
        "total": total,
        "enabled": enabled,
        "disabled": disabled,
        "running": running,
        "failed": failed,
        "succeeded": succeeded,
        "neverRun": never_run,
        "nextRunAt": next_run_at,
        "nextTaskId": next_task_id,
    });
    crate::control::redact_value(&mut payload, &[]);
    CliOutcome::Applied(payload)
}

async fn execute_run(data_dir: &Path, id: &str) -> CliOutcome {
    let client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => return err,
    };
    client.close().await;

    if !data_dir.join(SCHEDULED_TASKS_DB_FILE).exists() {
        return CliOutcome::error(
            "scheduled_task_not_found",
            format!("scheduled task not found: {}", scrub_text(id, &[])),
        );
    }

    let mut store = match ScheduleStore::open(data_dir) {
        Ok(s) => s,
        Err(err) => return map_schedule_error(err),
    };
    let task = match store.get_task(id) {
        Ok(Some(t)) => t,
        Ok(None) => {
            return CliOutcome::error(
                "scheduled_task_not_found",
                format!("scheduled task not found: {}", scrub_text(id, &[])),
            );
        }
        Err(err) => return map_schedule_error(err),
    };

    if !task.enabled {
        return CliOutcome::error(
            "schedule_disabled",
            format!("scheduled task '{}' is disabled", scrub_text(id, &[])),
        );
    }
    let now_ms = chrono::Utc::now().timestamp_millis();
    if task.schedule.is_webhook() {
        // A test request is an event, and events run nothing before the start.
        if !task.started_at(now_ms) {
            return CliOutcome::error(
                "schedule_not_started",
                format!(
                    "scheduled task '{}' has not reached its startsAt",
                    scrub_text(id, &[])
                ),
            );
        }
        return queue_webhook_test(data_dir, id);
    }

    match store.schedule_immediate_run(id, now_ms) {
        Ok(true) => {}
        Ok(false) => {
            return CliOutcome::error(
                "schedule_disabled",
                format!(
                    "scheduled task '{}' could not be queued (disabled or removed)",
                    scrub_text(id, &[])
                ),
            );
        }
        Err(err) => return map_schedule_error(err),
    }

    CliOutcome::Applied(json!({
        "taskId": id,
        "triggered": true,
        "status": "queued_for_dispatch",
        "nextRunAt": format_rfc3339_ms(now_ms),
    }))
}

/// `schedule run` on a webhook routine: queue an owner test request (`{}`) in the gateway
/// outbox; the running host's webhook intake picks it up like a real request.
fn queue_webhook_test(data_dir: &Path, id: &str) -> CliOutcome {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let secrets = match crate::secrets::FileSecretStore::open(data_dir.join("secrets")) {
        Ok(secrets) => secrets,
        Err(err) => return CliOutcome::error("schedule_store_error", err.kind().to_owned()),
    };
    let gateway = match goat2_host_gateway::gateway::store::GatewayStore::open_with_secrets(
        data_dir.join("gateway.sqlite"),
        secrets,
    ) {
        Ok(gateway) => gateway,
        Err(err) => return CliOutcome::error("schedule_store_error", err.kind().to_owned()),
    };
    let pending = crate::scheduled_tasks::owner_test_webhook(id, None, now_ms);
    let now = u64::try_from(now_ms).unwrap_or(0);
    match gateway.enqueue_webhook(&pending, &[], now, now) {
        Ok(true) => CliOutcome::Applied(json!({
            "taskId": id,
            "triggered": true,
            "status": "queued_webhook_test",
            "deliveryId": pending.delivery_id,
        })),
        Ok(false) => CliOutcome::error("conflict", "the test request is already queued"),
        Err(err) => CliOutcome::error("schedule_store_error", err.kind().to_owned()),
    }
}

/// Deletes through the running host when there is one, so its webhook gateway drops a deleted
/// routine's endpoint at once. Only when no host is running does it delete in the database (the
/// next start reconciles the gateway); any other connection failure is reported.
async fn execute_delete(data_dir: &Path, id: &str) -> CliOutcome {
    let connected = match HostClient::connect(data_dir).await {
        Ok(client) => Some(client),
        Err(CliOutcome::Error { code, .. }) if code == "host_not_running" => None,
        Err(err) => return err,
    };
    if let Some(mut client) = connected {
        let req_id = format!("cli-schedule-delete-{}", uuid::Uuid::new_v4().simple());
        let frame = goat2_contracts::ClientFrame::DeleteScheduledTask {
            req_id: req_id.clone(),
            client_request_id: req_id.clone(),
            scheduled_task_id: id.to_owned(),
            machine: None,
        };
        let result = client
            .send_command(&req_id, &frame, std::time::Duration::from_secs(30))
            .await;
        client.close().await;
        return match result {
            Ok(_) => CliOutcome::Applied(json!({ "taskId": id, "deleted": true })),
            Err(err) => err,
        };
    }
    if !data_dir.join(SCHEDULED_TASKS_DB_FILE).exists() {
        return CliOutcome::error(
            "scheduled_task_not_found",
            format!("scheduled task not found: {}", scrub_text(id, &[])),
        );
    }

    let mut store = match ScheduleStore::open(data_dir) {
        Ok(s) => s,
        Err(err) => return map_schedule_error(err),
    };
    match store.delete_task(id) {
        Ok(true) => CliOutcome::Applied(json!({
            "taskId": id,
            "deleted": true,
        })),
        Ok(false) => CliOutcome::error(
            "scheduled_task_not_found",
            format!("scheduled task not found: {}", scrub_text(id, &[])),
        ),
        Err(err) => map_schedule_error(err),
    }
}
