//! H-24 CLI live WebSocket wait (`goat2 wait <thread_id>` / `goat2 thread wait <thread_id>`).
//!
//! Subscribes directly to `ClientFrame::SubscribeThread` over the verified loopback WebSocket
//! with zero HTTP polling, reconstructs active run / open human request state across replay
//! batches and checkpoints, handles `ThreadReset::ThreadMissing`, supports race-free `--after-seq`,
//! streams scrubbed NDJSON lines under `--stream`, returns exit code `2` on blocking human
//! approvals/handoffs (excluding `UsageLimit` and `Async` requests), and unsubscribes + closes
//! cleanly within 500 ms on timeout or SIGINT/SIGTERM.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, Fold, HostFrame, LogEvent, LogLine, RequestKind, RequestOpened,
    RequestResponseMode, ResetReason, RunOutcome, ThreadId, TurnItemBody,
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::args::{CliCommand, ThreadWaitArgs};
use super::super::client::{self, HostClient};
use super::super::{CliOutcome, CliOutput, output};

const CLEAN_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
const EXIT_SIGINT: i32 = 130;
#[cfg(unix)]
const EXIT_SIGTERM: i32 = 143;

/// Executes `goat2 wait` / `goat2 thread wait`, writing live NDJSON lines to stdout when
/// `--stream` is set and formatting the final outcome cleanly.
pub async fn execute_output(data_dir: &Path, args: &ThreadWaitArgs, json_mode: bool) -> CliOutput {
    let mut client = match HostClient::connect(data_dir).await {
        Ok(c) => c,
        Err(err) => {
            return output::format_outcome(
                &err,
                Some(&CliCommand::ThreadWait(args.clone())),
                json_mode,
            );
        }
    };

    let mut stdout = std::io::stdout();
    execute_with_client_and_writer(&mut client, args, json_mode, &mut stdout).await
}

/// Core live WebSocket wait loop with injectable [`HostClient`] and [`Write`] sink for tests.
pub(crate) async fn execute_with_client_and_writer<W: Write>(
    client: &mut HostClient,
    args: &ThreadWaitArgs,
    json_mode: bool,
    writer: &mut W,
) -> CliOutput {
    let sub_id = client.next_id("wait");
    let subscribe = ClientFrame::SubscribeThread {
        sub_id: sub_id.clone(),
        thread_id: ThreadId(args.thread_id.clone()),
        machine: None,
        after: None,
        compact_window: None,
        max_turns: None,
        max_bytes: None,
        accept_batches: Some(true),
        include_inherited: Some(false),
        fold_settled_turns: Some(false),
    };

    if let Err(err) = client.send_frame(&subscribe).await {
        return finish_outcome(args, json_mode, err, client.secrets(), writer);
    }

    let deadline = args
        .timeout_secs
        .map(|secs| Instant::now() + Duration::from_secs(secs));
    let mut state = WaitAccumulator::default();

    let wait_result = wait_loop(client, &sub_id, args, deadline, &mut state, writer).await;

    // Best-effort unsubscribe and close bounded by 500 ms so neither timeouts nor signals hang.
    let _ = tokio::time::timeout(CLEAN_SHUTDOWN_TIMEOUT, async {
        let _ = client
            .send_frame(&ClientFrame::Unsubscribe { sub_id })
            .await;
        client.send_close().await;
    })
    .await;

    match wait_result {
        LoopResult::Outcome(outcome) => {
            finish_outcome(args, json_mode, outcome, client.secrets(), writer)
        }
        LoopResult::Interrupted(exit_code) => {
            if args.stream {
                let mut ev = json!({
                    "type": "wait_interrupted",
                    "threadId": args.thread_id,
                    "lastSeq": state.last_seq,
                    "exitCode": exit_code,
                });
                scrub_json_value(&mut ev, client.secrets());
                let _ = write_ndjson_line(writer, &ev);
                CliOutput {
                    stdout: String::new(),
                    stderr: String::new(),
                    exit_code,
                }
            } else {
                let mut payload = json!({
                    "status": "interrupted",
                    "threadId": args.thread_id,
                    "lastSeq": state.last_seq,
                });
                scrub_json_value(&mut payload, client.secrets());
                CliOutput {
                    stdout: if json_mode {
                        payload.to_string()
                    } else {
                        String::new()
                    },
                    stderr: if json_mode {
                        String::new()
                    } else {
                        "interrupted while waiting for thread".to_owned()
                    },
                    exit_code,
                }
            }
        }
    }
}

enum LoopResult {
    Outcome(CliOutcome),
    Interrupted(i32),
}

async fn wait_loop<W: Write>(
    client: &mut HostClient,
    sub_id: &str,
    args: &ThreadWaitArgs,
    deadline: Option<Instant>,
    state: &mut WaitAccumulator,
    writer: &mut W,
) -> LoopResult {
    #[cfg(unix)]
    let mut sigterm =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();

    loop {
        #[cfg(unix)]
        let frame_res = next_frame_or_signal(client, deadline, sigterm.as_mut()).await;
        #[cfg(not(unix))]
        let frame_res = next_frame_or_signal(client, deadline).await;
        let frame = match frame_res {
            FrameOrSignal::Frame(frame) => *frame,
            FrameOrSignal::Error(CliOutcome::Error { code, message: _ }) if code == "timeout" => {
                return LoopResult::Outcome(CliOutcome::error(
                    "wait_timeout",
                    format!(
                        "timed out waiting for thread '{}' (last seq {})",
                        client::scrub_text(&args.thread_id, client.secrets()),
                        state.last_seq
                    ),
                ));
            }
            FrameOrSignal::Error(err) => return LoopResult::Outcome(err),
            FrameOrSignal::Signal(code) => return LoopResult::Interrupted(code),
        };

        match frame {
            HostFrame::ThreadReset {
                sub_id: sid,
                reason,
                ..
            } if sid == sub_id => {
                if reason == ResetReason::ThreadMissing {
                    return LoopResult::Outcome(CliOutcome::error(
                        "thread_not_found",
                        format!(
                            "thread '{}' was not found",
                            client::scrub_text(&args.thread_id, client.secrets())
                        ),
                    ));
                }
                state.reset();
            }
            HostFrame::ThreadEvent {
                sub_id: sid, line, ..
            } if sid == sub_id => {
                state.apply_line(&line);
                if args.stream && should_stream_line(&line, args.after_seq) {
                    emit_stream_line(&args.thread_id, &line, client.secrets(), writer);
                }
                if let Some(outcome) =
                    state.check_settled(&args.thread_id, args.after_seq, client.secrets())
                {
                    return LoopResult::Outcome(outcome);
                }
            }
            HostFrame::ThreadEventBatch {
                sub_id: sid, lines, ..
            } if sid == sub_id => {
                for line in &lines {
                    state.apply_line(line);
                    if args.stream && should_stream_line(line, args.after_seq) {
                        emit_stream_line(&args.thread_id, line, client.secrets(), writer);
                    }
                }
                if let Some(outcome) =
                    state.check_settled(&args.thread_id, args.after_seq, client.secrets())
                {
                    return LoopResult::Outcome(outcome);
                }
            }
            HostFrame::ThreadCaughtUp {
                sub_id: sid,
                cursor,
                fold,
                ..
            } if sid == sub_id => {
                state.apply_caught_up(cursor.seq, fold.as_deref());
                if let Some(outcome) =
                    state.check_settled(&args.thread_id, args.after_seq, client.secrets())
                {
                    return LoopResult::Outcome(outcome);
                }
            }
            HostFrame::Error {
                sub_id: Some(sid),
                code,
                message,
                ..
            } if sid == sub_id => {
                return LoopResult::Outcome(CliOutcome::error(
                    client::scrub_text(&code, client.secrets()),
                    client::scrub_text(&message, client.secrets()),
                ));
            }
            _ => {}
        }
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
            Ok(frame) => Self::Frame(Box::new(frame)),
            Err(err) => Self::Error(err),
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

fn finish_outcome<W: Write>(
    args: &ThreadWaitArgs,
    json_mode: bool,
    outcome: CliOutcome,
    secrets: &[String],
    writer: &mut W,
) -> CliOutput {
    let formatted = output::format_outcome(
        &outcome,
        Some(&CliCommand::ThreadWait(args.clone())),
        json_mode,
    );
    let scrubbed_stdout = client::scrub_text(&formatted.stdout, secrets);
    let scrubbed_stderr = client::scrub_text(&formatted.stderr, secrets);

    if args.stream {
        let line = if json_mode && !scrubbed_stdout.is_empty() {
            scrubbed_stdout
        } else {
            let mut summary = match &outcome {
                CliOutcome::Applied(v) => json!({ "type": "wait_settled", "result": v }),
                CliOutcome::NeedsApproval {
                    handoff_id,
                    message,
                    details,
                } => json!({
                    "type": "wait_needs_approval",
                    "handoffId": handoff_id,
                    "message": message,
                    "details": details,
                }),
                CliOutcome::Error { code, message } => json!({
                    "type": "wait_error",
                    "code": code,
                    "message": message,
                }),
                CliOutcome::Exited { exit_code, payload } => json!({
                    "type": "wait_exited",
                    "exitCode": exit_code,
                    "payload": payload,
                }),
            };
            scrub_json_value(&mut summary, secrets);
            summary.to_string()
        };
        let _ = writeln!(writer, "{line}");
        let _ = writer.flush();
        return CliOutput {
            stdout: String::new(),
            stderr: scrubbed_stderr,
            exit_code: formatted.exit_code,
        };
    }
    CliOutput {
        stdout: scrubbed_stdout,
        stderr: scrubbed_stderr,
        exit_code: formatted.exit_code,
    }
}

fn should_stream_line(line: &LogLine, after_seq: Option<u64>) -> bool {
    after_seq.is_none_or(|min_seq| line.seq > min_seq)
}

fn emit_stream_line<W: Write>(thread_id: &str, line: &LogLine, secrets: &[String], writer: &mut W) {
    let event_json = serde_json::to_value(&line.event).unwrap_or(Value::Null);
    let mut record = json!({
        "type": "thread_event",
        "threadId": thread_id,
        "seq": line.seq,
        "at": line.at,
        "eventType": line.event.type_tag(),
        "event": event_json,
    });
    scrub_json_value(&mut record, secrets);
    let _ = write_ndjson_line(writer, &record);
}

fn write_ndjson_line<W: Write>(writer: &mut W, value: &Value) -> std::io::Result<()> {
    writeln!(writer, "{value}")?;
    writer.flush()
}

fn scrub_json_value(value: &mut Value, secrets: &[String]) {
    crate::control::redact_value(value, secrets);
    crate::auth::client_tokens::redact_client_tokens_value(value);
}

/// Returns `true` when an open request blocks a run waiting for a human action (exit code 2).
/// Explicitly excludes `UsageLimit` and `RequestResponseMode::Async` requests.
pub(crate) fn is_blocking_human_request(req: &RequestOpened) -> bool {
    if req.response_mode.as_ref() == Some(&RequestResponseMode::Async) {
        return false;
    }
    matches!(
        req.kind,
        RequestKind::Approval
            | RequestKind::Question
            | RequestKind::Signin
            | RequestKind::Resend
            | RequestKind::Decision
            | RequestKind::Secret
            | RequestKind::Handoff
    )
}

/// Pure state accumulator for replaying and tracking live thread state over WebSocket.
#[derive(Debug, Default)]
pub(crate) struct WaitAccumulator {
    pub(crate) caught_up: bool,
    pub(crate) active_run_id: Option<String>,
    pub(crate) last_run_id: Option<String>,
    pub(crate) last_run_outcome: Option<RunOutcome>,
    pub(crate) last_run_reason: Option<String>,
    pub(crate) last_run_finished_seq: Option<u64>,
    pub(crate) last_seq: u64,
    pub(crate) latest_answer: Option<String>,
    pub(crate) open_requests: Vec<RequestOpened>,
}

impl WaitAccumulator {
    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn apply_line(&mut self, line: &LogLine) {
        self.last_seq = self.last_seq.max(line.seq);
        match &line.event {
            LogEvent::Checkpoint(cp) => {
                self.reconcile_fold(&cp.fold);
            }
            LogEvent::RunStarted(rs) => {
                self.active_run_id = Some(rs.run_id.0.clone());
                self.last_run_id = Some(rs.run_id.0.clone());
                self.last_run_reason = None;
                self.latest_answer = None;
            }
            LogEvent::ItemCompleted(ic) => {
                if let TurnItemBody::AssistantMessage { text, .. } = &ic.item.body
                    && !text.is_empty()
                {
                    self.latest_answer = Some(text.clone());
                }
            }
            LogEvent::RequestOpened(ro) => {
                if let Some(pos) = self
                    .open_requests
                    .iter()
                    .position(|existing| existing.request_id == ro.request_id)
                {
                    self.open_requests[pos] = ro.clone();
                } else {
                    self.open_requests.push(ro.clone());
                }
            }
            LogEvent::RequestResolved(rr) => {
                self.open_requests
                    .retain(|existing| existing.request_id != rr.request_id);
            }
            LogEvent::RunFinished(rf) => {
                self.active_run_id = None;
                self.last_run_id = Some(rf.run_id.0.clone());
                self.last_run_outcome = Some(rf.outcome.clone());
                self.last_run_reason = rf.reason.clone();
                self.last_run_finished_seq = Some(line.seq);
            }
            _ => {}
        }
    }

    pub(crate) fn apply_caught_up(&mut self, cursor_seq: u64, fold: Option<&Fold>) {
        self.last_seq = self.last_seq.max(cursor_seq);
        self.caught_up = true;
        if let Some(fold) = fold {
            self.reconcile_fold(fold);
        }
    }

    fn reconcile_fold(&mut self, fold: &Fold) {
        self.active_run_id = fold.active_run_id.as_ref().map(|id| id.0.clone());
        if let Some(ref active) = self.active_run_id {
            self.last_run_id = Some(active.clone());
        }
        self.open_requests = fold.open_requests.clone();
        if fold.last_run_outcome.is_some() {
            self.last_run_outcome = fold.last_run_outcome.clone();
        }
    }

    pub(crate) fn check_settled(
        &self,
        thread_id: &str,
        after_seq: Option<u64>,
        secrets: &[String],
    ) -> Option<CliOutcome> {
        if !self.caught_up {
            return None;
        }

        // Blocking human requests take precedence over active run waiting (exit code 2).
        if let Some(req) = self
            .open_requests
            .iter()
            .find(|r| is_blocking_human_request(r))
        {
            let handoff_id = Some(client::scrub_text(&req.request_id.0, secrets));
            let message = client::scrub_text(&req.summary, secrets);
            let mut details = json!({
                "threadId": thread_id,
                "requestId": req.request_id.0,
                "kind": req.kind,
                "summary": req.summary,
                "lastSeq": self.last_seq,
                "activeRunId": self.active_run_id,
            });
            scrub_json_value(&mut details, secrets);
            return Some(CliOutcome::NeedsApproval {
                handoff_id,
                message,
                details: Some(details),
            });
        }

        // Still running with no blocking human request: keep listening live over WS.
        if self.active_run_id.is_some() {
            return None;
        }

        // Idle: if --after-seq was provided, settle only when a run finished strictly after it.
        if let Some(min_seq) = after_seq {
            let finished_after = self
                .last_run_finished_seq
                .is_some_and(|finished_seq| finished_seq > min_seq);
            if !finished_after {
                return None;
            }
        }

        let outcome_str = self
            .last_run_outcome
            .as_ref()
            .and_then(|o| serde_json::to_value(o).ok())
            .and_then(|v| v.as_str().map(str::to_owned))
            .unwrap_or_else(|| "idle".to_owned());

        let mut payload = json!({
            "threadId": thread_id,
            "settled": true,
            "outcome": outcome_str,
            "runId": self.last_run_id,
            "lastSeq": self.last_seq,
            "answer": self.latest_answer,
            "reason": self.last_run_reason,
        });
        scrub_json_value(&mut payload, secrets);
        Some(CliOutcome::Applied(payload))
    }
}

#[cfg(test)]
mod tests {
    use futures_util::{SinkExt, StreamExt};
    use goat2_contracts::{
        Epoch, ItemId, LogLine, MessageId, RequestId, RequestKind, RequestOpened,
        RequestResponseMode, ResetReason, RunFinished, RunId, RunOutcome, RunStarted, ThreadCursor,
        ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
    };
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::Message;

    use super::*;
    use crate::cli::args;

    fn make_line(seq: u64, event: LogEvent) -> LogLine {
        LogLine {
            v: 1,
            seq,
            at: "2026-12-13T05:00:00Z".to_owned(),
            event,
        }
    }

    fn make_request(
        id: &str,
        kind: RequestKind,
        summary: &str,
        response_mode: Option<RequestResponseMode>,
    ) -> RequestOpened {
        RequestOpened {
            response_mode,
            restart_questions: None,
            resumed_after_restart: None,
            opened_at: None,
            computer_use_app: None,
            request_id: RequestId(id.to_owned()),
            run_id: Some(RunId("run-1".to_owned())),
            item_id: None,
            kind,
            summary: summary.to_owned(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }
    }

    fn make_answer_line(seq: u64, text: &str) -> LogLine {
        make_line(
            seq,
            LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
                run_id: RunId("run-1".to_owned()),
                item: TurnItem {
                    id: ItemId(format!("item-{seq}")),
                    thread_id: ThreadId("thr-live".to_owned()),
                    run_id: Some(RunId("run-1".to_owned())),
                    provider_thread_id: None,
                    provider_turn_id: None,
                    native_item_ref: None,
                    parent_item_id: None,
                    ordinal: seq as u32,
                    status: TurnItemStatus::Completed,
                    title: None,
                    started_at: Some("2026-12-13T05:00:00Z".to_owned()),
                    completed_at: Some("2026-12-13T05:00:01Z".to_owned()),
                    updated_at: "2026-12-13T05:00:01Z".to_owned(),
                    body: TurnItemBody::AssistantMessage {
                        phase: None,
                        delivery: None,
                        message_id: MessageId(format!("msg-{seq}")),
                        text: text.to_owned(),
                        attachments: None,
                        streaming: false,
                    },
                },
                engine_locator: None,
                blob: None,
            })),
        )
    }

    #[test]
    fn parses_wait_and_thread_wait_aliases_and_validates_flags() {
        let a = args::parse([
            "wait",
            "thr-1",
            "--timeout",
            "30",
            "--after-seq=4",
            "--stream",
        ])
        .expect("parse wait");
        assert_eq!(
            a.command,
            CliCommand::ThreadWait(ThreadWaitArgs {
                thread_id: "thr-1".to_owned(),
                timeout_secs: Some(30),
                after_seq: Some(4),
                stream: true,
            })
        );

        let b = args::parse(["--json", "thread", "wait", "thr-2"]).expect("parse thread wait");
        assert!(b.json);
        assert_eq!(
            b.command,
            CliCommand::ThreadWait(ThreadWaitArgs {
                thread_id: "thr-2".to_owned(),
                timeout_secs: None,
                after_seq: None,
                stream: false,
            })
        );

        assert!(args::parse(["wait", "thr-1", "--timeout", "0"]).is_err());
        assert!(args::parse(["wait"]).is_err());
    }

    #[test]
    fn blocking_request_filter_excludes_usage_limit_and_async_mode() {
        assert!(is_blocking_human_request(&make_request(
            "r1",
            RequestKind::Approval,
            "Approve?",
            None
        )));
        assert!(is_blocking_human_request(&make_request(
            "r2",
            RequestKind::Handoff,
            "Sign in",
            Some(RequestResponseMode::Message)
        )));
        assert!(!is_blocking_human_request(&make_request(
            "r3",
            RequestKind::UsageLimit,
            "Rate limited",
            None
        )));
        assert!(!is_blocking_human_request(&make_request(
            "r4",
            RequestKind::Question,
            "Non-blocking ask",
            Some(RequestResponseMode::Async)
        )));
    }

    async fn spawn_mock_ws(
        frames_fn: impl FnOnce(String) -> Vec<HostFrame> + Send + 'static,
    ) -> (String, tokio::task::JoinHandle<Vec<ClientFrame>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr");
        let handle = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.expect("accept");
            let mut ws = tokio_tungstenite::accept_async(stream)
                .await
                .expect("ws accept");
            let mut received = Vec::new();
            let first = ws.next().await.expect("first frame").expect("ok");
            let Message::Text(text) = first else {
                panic!("expected text subscribe frame");
            };
            let client_frame: ClientFrame = serde_json::from_str(&text).expect("parse subscribe");
            let sub_id = match &client_frame {
                ClientFrame::SubscribeThread { sub_id, .. } => sub_id.clone(),
                other => panic!("unexpected frame: {other:?}"),
            };
            received.push(client_frame);

            for host_frame in frames_fn(sub_id) {
                let encoded = serde_json::to_string(&host_frame).expect("encode host frame");
                ws.send(Message::text(encoded)).await.expect("send frame");
            }

            // Drain remaining client frames (Pong, Unsubscribe) until client closes or timeout.
            while let Ok(Some(Ok(msg))) =
                tokio::time::timeout(Duration::from_millis(300), ws.next()).await
            {
                match msg {
                    Message::Text(text) => {
                        if let Ok(frame) = serde_json::from_str::<ClientFrame>(&text) {
                            received.push(frame);
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            received
        });
        (format!("ws://{addr}/ws"), handle)
    }

    #[tokio::test]
    async fn live_ws_wait_handles_replay_live_finish_streaming_and_secret_scrubbing() {
        let secret = "goat_cli_supersecret_token_99999";
        let (ws_url, server) = spawn_mock_ws(move |sub_id| {
            vec![
                HostFrame::Ping {
                    at: "2026-12-13T05:00:00Z".to_owned(),
                },
                HostFrame::ThreadEventBatch {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-live".to_owned()),
                    lines: vec![make_line(
                        5,
                        LogEvent::RunStarted(RunStarted {
                            run_id: RunId("run-1".to_owned()),
                            input_ids: vec![],
                            generation: 1,
                            engine_ref: None,
                        }),
                    )],
                },
                HostFrame::ThreadCaughtUp {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-live".to_owned()),
                    cursor: ThreadCursor {
                        epoch: Epoch("e1".to_owned()),
                        seq: 5,
                    },
                    inherited_history: None,
                    native_agents: vec![],
                    native_agents_truncated: 0,
                    native_agents_from: None,
                    replay_rule: 1,
                    card: None,
                    fold: None,
                    folded_turns: vec![],
                },
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-live".to_owned()),
                    line: Box::new(make_answer_line(6, &format!("Done with token {secret}"))),
                },
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id,
                    thread_id: ThreadId("thr-live".to_owned()),
                    line: Box::new(make_line(
                        7,
                        LogEvent::RunFinished(RunFinished {
                            run_id: RunId("run-1".to_owned()),
                            outcome: RunOutcome::Completed,
                            stopped_by: None,
                            reason: None,
                            token_usage: None,
                            model_unavailable: None,
                        }),
                    )),
                },
            ]
        })
        .await;

        let mut client = HostClient::connect_ws_url(&ws_url, secret)
            .await
            .expect("connect");
        let wait_args = ThreadWaitArgs {
            thread_id: "thr-live".to_owned(),
            timeout_secs: Some(5),
            after_seq: Some(5),
            stream: true,
        };
        let mut buf: Vec<u8> = Vec::new();
        let out = execute_with_client_and_writer(&mut client, &wait_args, true, &mut buf).await;
        assert_eq!(out.exit_code, 0);
        let streamed = String::from_utf8(buf).expect("utf8");
        // Token must be scrubbed from both streamed events and final summary.
        assert!(
            !streamed.contains(secret),
            "secret leaked in stream: {streamed}"
        );
        assert!(streamed.contains("\"seq\":6"));
        assert!(streamed.contains("\"seq\":7"));
        assert!(streamed.contains("\"settled\":true"));

        let received = server.await.expect("server join");
        assert!(matches!(received[0], ClientFrame::SubscribeThread { .. }));
        assert!(
            received
                .iter()
                .any(|f| matches!(f, ClientFrame::Pong { .. }))
        );
        assert!(
            received
                .iter()
                .any(|f| matches!(f, ClientFrame::Unsubscribe { .. })),
            "expected clean Unsubscribe frame, got: {received:?}"
        );
    }

    #[tokio::test]
    async fn stream_mode_emits_terminal_wait_error_and_scrubs_host_token() {
        let secret = "goat_cli_err_token_77777";
        let (ws_url, _server) = spawn_mock_ws(move |sub_id| {
            vec![HostFrame::Error {
                req_id: None,
                sub_id: Some(sub_id),
                code: format!("err_{secret}"),
                message: format!("failed using {secret}"),
            }]
        })
        .await;

        let mut client = HostClient::connect_ws_url(&ws_url, secret)
            .await
            .expect("connect");
        let wait_args = ThreadWaitArgs {
            thread_id: "thr-err".to_owned(),
            timeout_secs: Some(5),
            after_seq: None,
            stream: true,
        };
        let mut buf: Vec<u8> = Vec::new();
        let out = execute_with_client_and_writer(&mut client, &wait_args, false, &mut buf).await;
        assert_eq!(out.exit_code, crate::cli::EXIT_ERROR);
        let streamed = String::from_utf8(buf).expect("utf8");
        assert!(
            streamed.contains("\"type\":\"wait_error\""),
            "missing wait_error: {streamed}"
        );
        assert!(
            !streamed.contains(secret),
            "secret leaked in stream: {streamed}"
        );
        assert!(
            !out.stderr.contains(secret),
            "secret leaked in stderr: {}",
            out.stderr
        );
    }

    #[tokio::test]
    async fn live_ws_wait_returns_exit_2_on_blocking_approval_and_exit_1_on_missing_thread() {
        let (ws_url, _server) = spawn_mock_ws(|sub_id| {
            vec![
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-ask".to_owned()),
                    line: Box::new(make_line(
                        1,
                        LogEvent::RequestOpened(make_request(
                            "req-42",
                            RequestKind::Approval,
                            "Approve deploy",
                            None,
                        )),
                    )),
                },
                HostFrame::ThreadCaughtUp {
                    machine: None,
                    sub_id,
                    thread_id: ThreadId("thr-ask".to_owned()),
                    cursor: ThreadCursor {
                        epoch: Epoch("e1".to_owned()),
                        seq: 1,
                    },
                    inherited_history: None,
                    native_agents: vec![],
                    native_agents_truncated: 0,
                    native_agents_from: None,
                    replay_rule: 1,
                    card: None,
                    fold: None,
                    folded_turns: vec![],
                },
            ]
        })
        .await;

        let mut client = HostClient::connect_ws_url(&ws_url, "tok")
            .await
            .expect("connect");
        let wait_args = ThreadWaitArgs {
            thread_id: "thr-ask".to_owned(),
            timeout_secs: Some(5),
            after_seq: None,
            stream: false,
        };
        let mut buf = Vec::new();
        let out = execute_with_client_and_writer(&mut client, &wait_args, true, &mut buf).await;
        assert_eq!(out.exit_code, crate::cli::EXIT_NEEDS_APPROVAL);
        assert!(out.stdout.contains("\"needs_approval\""));
        assert!(out.stdout.contains("req-42"));

        // ThreadMissing reset -> immediate thread_not_found (exit 1).
        let (missing_url, _server2) = spawn_mock_ws(|sub_id| {
            vec![HostFrame::ThreadReset {
                machine: None,
                sub_id,
                thread_id: ThreadId("thr-missing".to_owned()),
                reason: ResetReason::ThreadMissing,
                epoch: Epoch("e1".to_owned()),
            }]
        })
        .await;
        let mut client2 = HostClient::connect_ws_url(&missing_url, "tok")
            .await
            .expect("connect2");
        let missing_args = ThreadWaitArgs {
            thread_id: "thr-missing".to_owned(),
            timeout_secs: Some(5),
            after_seq: None,
            stream: false,
        };
        let out2 =
            execute_with_client_and_writer(&mut client2, &missing_args, true, &mut buf).await;
        assert_eq!(out2.exit_code, crate::cli::EXIT_ERROR);
        assert!(
            out2.stderr.contains("thread_not_found") || out2.stdout.contains("thread_not_found")
        );
    }

    #[tokio::test]
    async fn live_ws_wait_after_seq_waits_for_finish_strictly_greater_than_after_seq() {
        let (ws_url, _server) = spawn_mock_ws(|sub_id| {
            vec![
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-race".to_owned()),
                    line: Box::new(make_line(
                        10,
                        LogEvent::RunFinished(RunFinished {
                            run_id: RunId("run-old".to_owned()),
                            outcome: RunOutcome::Completed,
                            stopped_by: None,
                            reason: None,
                            token_usage: None,
                            model_unavailable: None,
                        }),
                    )),
                },
                HostFrame::ThreadCaughtUp {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-race".to_owned()),
                    cursor: ThreadCursor {
                        epoch: Epoch("e1".to_owned()),
                        seq: 10,
                    },
                    inherited_history: None,
                    native_agents: vec![],
                    native_agents_truncated: 0,
                    native_agents_from: None,
                    replay_rule: 1,
                    card: None,
                    fold: None,
                    folded_turns: vec![],
                },
                // Live new run starts & finishes at seq 12 (> after_seq 10).
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id: sub_id.clone(),
                    thread_id: ThreadId("thr-race".to_owned()),
                    line: Box::new(make_line(
                        11,
                        LogEvent::RunStarted(RunStarted {
                            run_id: RunId("run-new".to_owned()),
                            input_ids: vec![],
                            generation: 2,
                            engine_ref: None,
                        }),
                    )),
                },
                HostFrame::ThreadEvent {
                    machine: None,
                    sub_id,
                    thread_id: ThreadId("thr-race".to_owned()),
                    line: Box::new(make_line(
                        12,
                        LogEvent::RunFinished(RunFinished {
                            run_id: RunId("run-new".to_owned()),
                            outcome: RunOutcome::Completed,
                            stopped_by: None,
                            reason: None,
                            token_usage: None,
                            model_unavailable: None,
                        }),
                    )),
                },
            ]
        })
        .await;

        let mut client = HostClient::connect_ws_url(&ws_url, "tok")
            .await
            .expect("connect");
        let wait_args = ThreadWaitArgs {
            thread_id: "thr-race".to_owned(),
            timeout_secs: Some(5),
            after_seq: Some(10),
            stream: false,
        };
        let mut buf = Vec::new();
        let out = execute_with_client_and_writer(&mut client, &wait_args, true, &mut buf).await;
        assert_eq!(out.exit_code, 0);
        assert!(out.stdout.contains("\"runId\":\"run-new\""));
        assert!(out.stdout.contains("\"lastSeq\":12"));
    }
}
