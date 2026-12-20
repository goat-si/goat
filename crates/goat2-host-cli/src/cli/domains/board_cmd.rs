//! CLI commands for board inspection, live watching, and operator wake doorbells:
//! - `goat2 board status <board-id> [--machine <node>] [--json]`
//! - `goat2 board watch <board-id> [--machine <node>] [--after-seq <n>] [--timeout <secs>] [--json]`
//! - `goat2 board wake <board-id> [--member <id>] [--urgent] [--machine <node>] [--json]`

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    BoardId, BoardMemberStatus, BoardStallClass, BoardStatusResult, BoardUpdate, BoardWakeInput,
    BoardWakeResult, BoardWsAction, BoardWsActionResult, ClientFrame, HostFrame, MachineRef,
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::args::{BoardCommand, CliCommand};
use super::super::client::{self, COMMAND_TIMEOUT, HostClient};
use super::super::{CliOutcome, CliOutput, EXIT_ERROR, EXIT_OK, output};

const CLEAN_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
const EXIT_SIGINT: i32 = 130;
#[cfg(unix)]
const EXIT_SIGTERM: i32 = 143;

/// Executes `goat2 board status|watch|wake`.
pub async fn execute_output(data_dir: &Path, cmd: &BoardCommand, json_mode: bool) -> CliOutput {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => {
            return output::format_outcome(&err, Some(&CliCommand::Board(cmd.clone())), json_mode);
        }
    };

    let mut stdout = std::io::stdout();
    let result = match cmd {
        BoardCommand::Status { board_id, machine } => {
            let outcome =
                execute_status_with_client(&mut client, board_id, machine.as_deref()).await;
            output::format_outcome(&outcome, Some(&CliCommand::Board(cmd.clone())), json_mode)
        }
        BoardCommand::Wake {
            board_id,
            member,
            urgent,
            machine,
        } => {
            let outcome = execute_wake_with_client(
                &mut client,
                board_id,
                member.as_deref(),
                *urgent,
                machine.as_deref(),
            )
            .await;
            output::format_outcome(&outcome, Some(&CliCommand::Board(cmd.clone())), json_mode)
        }
        BoardCommand::Watch {
            board_id,
            machine,
            after_seq,
            timeout_secs,
        } => {
            execute_watch_with_client_and_writer(
                &mut client,
                board_id,
                machine.as_deref(),
                *after_seq,
                *timeout_secs,
                json_mode,
                &mut stdout,
            )
            .await
        }
    };
    client.send_close().await;
    result
}

async fn resolve_machine(
    client: &mut HostClient,
    target: Option<&str>,
) -> Result<Option<MachineRef>, CliOutcome> {
    let Some(raw) = target.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let fleet = client.get_fleet().await?;
    if let Some(m) = fleet.machines.iter().find(|m| {
        m.status.machine.node_id == raw || m.status.machine.name.eq_ignore_ascii_case(raw)
    }) {
        return Ok(Some(m.status.machine.clone()));
    }
    Err(CliOutcome::error(
        "machine_not_found",
        format!(
            "no fleet machine matching '{}'",
            client::scrub_text(raw, client.secrets())
        ),
    ))
}

async fn fetch_status(
    client: &mut HostClient,
    board_id: &str,
    machine: Option<MachineRef>,
) -> Result<BoardStatusResult, CliOutcome> {
    let req_id = client.next_id("board-status");
    let client_request_id = client.next_id("board-status-req");
    let frame = ClientFrame::BoardAction {
        req_id: req_id.clone(),
        client_request_id,
        action: BoardWsAction::Status {
            board_id: BoardId::new(board_id),
        },
        machine,
    };
    let value = client
        .send_command(&req_id, &frame, COMMAND_TIMEOUT)
        .await?;
    match value.and_then(|v| v.board_action) {
        Some(action) => match *action {
            BoardWsActionResult::Status { result } => Ok(*result),
            _ => Err(CliOutcome::error(
                "protocol_error",
                "unexpected board action result for status",
            )),
        },
        None => Err(CliOutcome::error(
            "protocol_error",
            "host returned empty result for board status",
        )),
    }
}

pub(crate) async fn execute_status_with_client(
    client: &mut HostClient,
    board_id: &str,
    machine: Option<&str>,
) -> CliOutcome {
    let resolved = match resolve_machine(client, machine).await {
        Ok(m) => m,
        Err(err) => return err,
    };
    match fetch_status(client, board_id, resolved).await {
        Ok(status) => match serde_json::to_value(status) {
            Ok(mut val) => {
                scrub_json_value(&mut val, client.secrets());
                CliOutcome::Applied(val)
            }
            Err(err) => CliOutcome::error("format_error", err.to_string()),
        },
        Err(err) => err,
    }
}

pub(crate) async fn execute_wake_with_client(
    client: &mut HostClient,
    board_id: &str,
    member: Option<&str>,
    urgent: bool,
    machine: Option<&str>,
) -> CliOutcome {
    let resolved = match resolve_machine(client, machine).await {
        Ok(m) => m,
        Err(err) => return err,
    };
    let req_id = client.next_id("board-wake");
    let client_request_id = client.next_id("board-wake-req");
    let frame = ClientFrame::BoardAction {
        req_id: req_id.clone(),
        client_request_id,
        action: BoardWsAction::Wake {
            input: BoardWakeInput {
                board_id: BoardId::new(board_id),
                member: member.map(str::to_owned),
                urgent,
            },
        },
        machine: resolved,
    };
    match client.send_command(&req_id, &frame, COMMAND_TIMEOUT).await {
        Ok(value) => match value.and_then(|v| v.board_action) {
            Some(action) => match *action {
                BoardWsActionResult::Wake { result } => match serde_json::to_value(*result) {
                    Ok(mut val) => {
                        scrub_json_value(&mut val, client.secrets());
                        CliOutcome::Applied(val)
                    }
                    Err(err) => CliOutcome::error("format_error", err.to_string()),
                },
                _ => CliOutcome::error("protocol_error", "unexpected board action result for wake"),
            },
            None => CliOutcome::error("protocol_error", "host returned empty result for wake"),
        },
        Err(err) => err,
    }
}

pub(crate) async fn execute_watch_with_client_and_writer<W: Write>(
    client: &mut HostClient,
    board_id: &str,
    machine: Option<&str>,
    after_seq: Option<u64>,
    timeout_secs: Option<u64>,
    json_mode: bool,
    writer: &mut W,
) -> CliOutput {
    let resolved = match resolve_machine(client, machine).await {
        Ok(m) => m,
        Err(err) => {
            return output::format_outcome(&err, None, json_mode);
        }
    };

    let initial = match fetch_status(client, board_id, resolved.clone()).await {
        Ok(s) => s,
        Err(err) => return output::format_outcome(&err, None, json_mode),
    };
    emit_status_snapshot(&initial, json_mode, client.secrets(), writer);

    let sub_req_id = client.next_id("board-sub");
    let subscribe = ClientFrame::SubscribeBoard {
        req_id: sub_req_id.clone(),
        board_id: BoardId::new(board_id),
        after_seq: after_seq.or(Some(initial.summary.high_water)),
        epoch: Some(initial.summary.epoch.clone()),
        v2: true,
        machine: resolved.clone(),
    };
    if let Err(err) = client
        .send_command(&sub_req_id, &subscribe, COMMAND_TIMEOUT)
        .await
    {
        return output::format_outcome(&err, None, json_mode);
    }

    let deadline = timeout_secs.map(|secs| Instant::now() + Duration::from_secs(secs));
    let (exit_code, stderr) = watch_loop(
        client,
        board_id,
        resolved.clone(),
        deadline,
        json_mode,
        writer,
    )
    .await;

    let unsub_req_id = client.next_id("board-unsub");
    let _ = tokio::time::timeout(CLEAN_SHUTDOWN_TIMEOUT, async {
        let _ = client
            .send_frame(&ClientFrame::UnsubscribeBoard {
                req_id: unsub_req_id,
                board_id: BoardId::new(board_id),
                machine: resolved,
            })
            .await;
    })
    .await;

    CliOutput {
        stdout: String::new(),
        stderr,
        exit_code,
    }
}

enum FrameOrSignal {
    Frame(Box<HostFrame>),
    Error(CliOutcome),
    Signal(i32),
}

impl FrameOrSignal {
    fn from_result(res: Result<HostFrame, CliOutcome>) -> Self {
        match res {
            Ok(f) => Self::Frame(Box::new(f)),
            Err(e) => Self::Error(e),
        }
    }
}

#[cfg(unix)]
async fn next_frame_or_signal(
    client: &mut HostClient,
    deadline: Option<Instant>,
    sigterm: Option<&mut tokio::signal::unix::Signal>,
) -> FrameOrSignal {
    tokio::select! {
        biased;
        res = tokio::signal::ctrl_c() => {
            if res.is_ok() {
                return FrameOrSignal::Signal(EXIT_SIGINT);
            }
            FrameOrSignal::from_result(client.next_host_frame_opt(deadline).await)
        }
        _ = async {
            if let Some(s) = sigterm {
                s.recv().await;
            } else {
                std::future::pending::<()>().await;
            }
        } => FrameOrSignal::Signal(EXIT_SIGTERM),
        frame = client.next_host_frame_opt(deadline) => FrameOrSignal::from_result(frame),
    }
}

#[cfg(not(unix))]
async fn next_frame_or_signal(client: &mut HostClient, deadline: Option<Instant>) -> FrameOrSignal {
    tokio::select! {
        biased;
        res = tokio::signal::ctrl_c() => {
            if res.is_ok() {
                return FrameOrSignal::Signal(EXIT_SIGINT);
            }
            FrameOrSignal::from_result(client.next_host_frame_opt(deadline).await)
        }
        frame = client.next_host_frame_opt(deadline) => FrameOrSignal::from_result(frame),
    }
}

async fn send_status_request(
    client: &mut HostClient,
    board_id: &str,
    machine: Option<MachineRef>,
) -> Result<String, CliOutcome> {
    let req_id = client.next_id("board-status");
    let client_request_id = client.next_id("board-status-req");
    let frame = ClientFrame::BoardAction {
        req_id: req_id.clone(),
        client_request_id,
        action: BoardWsAction::Status {
            board_id: BoardId::new(board_id),
        },
        machine,
    };
    client.send_frame(&frame).await?;
    Ok(req_id)
}

async fn watch_loop<W: Write>(
    client: &mut HostClient,
    board_id: &str,
    machine: Option<MachineRef>,
    deadline: Option<Instant>,
    json_mode: bool,
    writer: &mut W,
) -> (i32, String) {
    #[cfg(unix)]
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();

    // Single-flight non-blocking status refresh so concurrent `BoardUpdate` and `Resync` frames
    // are never discarded while a `BoardWsAction::Status` command is in flight.
    let mut pending_status_req: Option<String> = None;
    let mut refresh_queued = false;

    loop {
        #[cfg(unix)]
        let next = next_frame_or_signal(client, deadline, sigterm.as_mut()).await;
        #[cfg(not(unix))]
        let next = next_frame_or_signal(client, deadline).await;

        match next {
            FrameOrSignal::Signal(code) => {
                if json_mode {
                    let mut ev = json!({
                        "type": "watch_interrupted",
                        "boardId": board_id,
                        "exitCode": code,
                    });
                    scrub_json_value(&mut ev, client.secrets());
                    let _ = write_ndjson_line(writer, &ev);
                }
                return (code, String::new());
            }
            FrameOrSignal::Error(CliOutcome::Error { code, .. }) if code == "timeout" => {
                if json_mode {
                    let mut ev = json!({
                        "type": "watch_done",
                        "boardId": board_id,
                        "reason": "timeout",
                    });
                    scrub_json_value(&mut ev, client.secrets());
                    let _ = write_ndjson_line(writer, &ev);
                }
                return (EXIT_OK, String::new());
            }
            FrameOrSignal::Error(err) => {
                let formatted = output::format_outcome(&err, None, json_mode);
                if !formatted.stdout.is_empty() {
                    let _ = writeln!(writer, "{}", formatted.stdout);
                    let _ = writer.flush();
                }
                return (EXIT_ERROR, formatted.stderr);
            }
            FrameOrSignal::Frame(frame) => match *frame {
                HostFrame::BoardUpdate {
                    board_id: bid,
                    update,
                    ..
                } if bid.as_str() == board_id => {
                    let is_resync = matches!(update, BoardUpdate::Resync { .. });
                    let refresh_status = matches!(
                        update,
                        BoardUpdate::Event { .. }
                            | BoardUpdate::Member { .. }
                            | BoardUpdate::Summary { .. }
                    );
                    emit_board_update(board_id, &update, json_mode, client.secrets(), writer);
                    if is_resync {
                        return (EXIT_ERROR, String::new());
                    }
                    if refresh_status {
                        if pending_status_req.is_none() {
                            match send_status_request(client, board_id, machine.clone()).await {
                                Ok(req_id) => pending_status_req = Some(req_id),
                                Err(err) => {
                                    let formatted = output::format_outcome(&err, None, json_mode);
                                    if !formatted.stdout.is_empty() {
                                        let _ = writeln!(writer, "{}", formatted.stdout);
                                        let _ = writer.flush();
                                    }
                                    return (EXIT_ERROR, formatted.stderr);
                                }
                            }
                        } else {
                            refresh_queued = true;
                        }
                    }
                }
                HostFrame::CommandResult {
                    req_id, ok, value, ..
                } if pending_status_req.as_deref() == Some(req_id.as_str()) => {
                    pending_status_req = None;
                    if ok
                        && let Some(action) = value.and_then(|v| v.board_action)
                        && let BoardWsActionResult::Status { result } = *action
                    {
                        emit_status_snapshot(&result, json_mode, client.secrets(), writer);
                    }
                    if refresh_queued {
                        refresh_queued = false;
                        match send_status_request(client, board_id, machine.clone()).await {
                            Ok(next_id) => pending_status_req = Some(next_id),
                            Err(err) => {
                                let formatted = output::format_outcome(&err, None, json_mode);
                                if !formatted.stdout.is_empty() {
                                    let _ = writeln!(writer, "{}", formatted.stdout);
                                    let _ = writer.flush();
                                }
                                return (EXIT_ERROR, formatted.stderr);
                            }
                        }
                    }
                }
                HostFrame::Error {
                    req_id: Some(req_id),
                    ..
                } if pending_status_req.as_deref() == Some(req_id.as_str()) => {
                    pending_status_req = None;
                    refresh_queued = false;
                }
                _ => {}
            },
        }
    }
}

fn emit_status_snapshot<W: Write>(
    status: &BoardStatusResult,
    json_mode: bool,
    secrets: &[String],
    writer: &mut W,
) {
    if json_mode {
        let mut line = json!({
            "type": "status",
            "boardId": status.board_id,
            "summary": status.summary,
            "roster": status.roster,
            "stall": status.stall,
        });
        scrub_json_value(&mut line, secrets);
        let _ = write_ndjson_line(writer, &line);
    } else {
        let rendered = client::scrub_text(&render_status_human_struct(status), secrets);
        let _ = writeln!(writer, "{rendered}");
        let _ = writer.flush();
    }
}

fn emit_board_update<W: Write>(
    board_id: &str,
    update: &BoardUpdate,
    json_mode: bool,
    secrets: &[String],
    writer: &mut W,
) {
    if json_mode {
        let mut line = json!({
            "type": "board_update",
            "boardId": board_id,
            "update": update,
        });
        scrub_json_value(&mut line, secrets);
        let _ = write_ndjson_line(writer, &line);
        return;
    }
    let text = match update {
        BoardUpdate::Event { event } => {
            let kind = serde_json::to_value(&event.kind)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "event".to_owned());
            let author = match &event.author {
                goat2_contracts::BoardPrincipal::Person => "person".to_owned(),
                goat2_contracts::BoardPrincipal::System => "system".to_owned(),
                goat2_contracts::BoardPrincipal::Member { member_id } => {
                    member_id.as_str().to_owned()
                }
            };
            format!(
                "[#{seq}] {kind} ({author}): {}",
                event.text,
                seq = event.seq
            )
        }
        BoardUpdate::Member { membership } => format!(
            "[member] {} active={} read_seq={}",
            membership.member_id, membership.active, membership.last_read_seq
        ),
        BoardUpdate::Receipt { receipt, .. } => format!(
            "[receipt] {} {} -> {:?}",
            receipt.event_id, receipt.member_id, receipt.state
        ),
        BoardUpdate::Summary { summary } => format!(
            "[summary] high_water={} active_members={}",
            summary.high_water, summary.active_member_count
        ),
        BoardUpdate::Plan { plan } => format!("[plan] revision={}", plan.revision),
        BoardUpdate::Channels { revision, .. } => format!("[channels] revision={revision}"),
        BoardUpdate::Resync { error, .. } => format!("[resync] {}", error.message),
    };
    let _ = writeln!(writer, "{}", client::scrub_text(&text, secrets));
    let _ = writer.flush();
}

pub(crate) fn render_status_human_value(value: &Value) -> Option<String> {
    let status: BoardStatusResult = serde_json::from_value(value.clone()).ok()?;
    Some(render_status_human_struct(&status))
}

pub(crate) fn render_status_human_struct(status: &BoardStatusResult) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Board {} (high_water={}, active_members={}, tombstoned={})",
        status.board_id,
        status.summary.high_water,
        status.summary.active_member_count,
        status.summary.tombstoned
    ));
    if status.roster.is_empty() {
        lines.push("No active members.".to_owned());
    } else {
        lines.push("MEMBER\tALIAS\tSTATE\tREAD_SEQ\tLAST_POST\tUNREAD\tHOST".to_owned());
        for m in &status.roster {
            let state = match m.state {
                BoardMemberStatus::Working => "working",
                BoardMemberStatus::Waiting => "waiting",
                BoardMemberStatus::Done => "done",
                BoardMemberStatus::Muted => "muted",
            };
            let alias = m
                .alias
                .as_deref()
                .map(|a| format!("@{a}"))
                .unwrap_or_else(|| {
                    if m.is_owner {
                        "@owner".into()
                    } else {
                        "-".into()
                    }
                });
            let last_post = m
                .last_post_seq
                .map(|s| s.to_string())
                .unwrap_or_else(|| "-".into());
            let host = m.host_name.as_deref().unwrap_or("-");
            lines.push(format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}",
                m.member_id, alias, state, m.read_seq, last_post, m.unread_count, host
            ));
        }
    }
    let stall_line = if status.stall.stalled {
        let class = status
            .stall
            .class
            .map(|c| match c {
                BoardStallClass::UnaddressedResult => "unaddressed_result",
                BoardStallClass::OwnerUnreadActionable => "owner_unread_actionable",
                BoardStallClass::UnansweredAddressed => "unanswered_addressed",
                BoardStallClass::MutualWaitDeadlock => "mutual_wait_deadlock",
            })
            .unwrap_or("unknown");
        let target = status
            .stall
            .target_alias
            .as_deref()
            .map(|a| format!("@{a}"))
            .or_else(|| {
                status
                    .stall
                    .target_member_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned())
            })
            .unwrap_or_else(|| "-".into());
        let seq = status
            .stall
            .event_seq
            .map(|s| format!("#{s}"))
            .unwrap_or_else(|| "-".into());
        let reason = status.stall.reason.as_deref().unwrap_or("stalled");
        format!(
            "Stall: STALLED [{class}] target={target} {seq} — {reason} (alerts={}/3, dormant={})",
            status.stall.alerts_sent, status.stall.dormant
        )
    } else {
        format!(
            "Stall: ok (alerts={}/3, dormant={})",
            status.stall.alerts_sent, status.stall.dormant
        )
    };
    lines.push(stall_line);
    lines.join("\n")
}

pub(crate) fn render_wake_human_value(value: &Value) -> Option<String> {
    let wake: BoardWakeResult = serde_json::from_value(value.clone()).ok()?;
    Some(format!(
        "Woke {} ({}) on board {} (urgent={}, delivered={}, request_id={}).",
        wake.member_id,
        wake.thread_key,
        wake.board_id,
        wake.urgent,
        wake.delivered,
        wake.request_id
    ))
}

fn write_ndjson_line<W: Write>(writer: &mut W, value: &Value) -> std::io::Result<()> {
    writeln!(writer, "{value}")?;
    writer.flush()
}

fn scrub_json_value(value: &mut Value, secrets: &[String]) {
    crate::control::redact_value(value, secrets);
    crate::auth::client_tokens::redact_client_tokens_value(value);
}

#[cfg(test)]
#[path = "board_cmd_tests.rs"]
mod tests;
