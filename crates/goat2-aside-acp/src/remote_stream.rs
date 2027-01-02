//! Bidirectional `/bayside/sessions/:id` WebSocket streaming and non-blocking suspension handling.

use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{Sink, SinkExt, Stream, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};

use crate::citations::CitationStreamFilter;
use crate::errors::{AsideError, sanitize_error_text};
use crate::prompt::remote_content;
use crate::remote::{RemoteControlClient, RemoteTurnRequest, SuspensionRequest};
use crate::remote_media::{MEDIA_WAIT, TurnMedia, running_update};
use crate::remote_tools::ToolCalls;
use crate::remote_usage::ContextGauge;
use crate::steer::{CANCELLED, END_TURN, raised};

/// Largest frame and message read. A tool result with images is one frame.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// Longest wait for a stop request to be written before the interrupt call, which does the same, and
/// for the last frames of a socket that takes no more.
const WRITE_WAIT: Duration = Duration::from_secs(1);
/// Longest wait, once the turn ended, for Aside to say whether it took a steer sent just before.
const ACK_WAIT: Duration = Duration::from_secs(5);
/// Time a steer gets to start its work after an end that may be that of the interrupted step, and between
/// two questions whether Aside works on it.
const START_WAIT: Duration = Duration::from_secs(2);

/// A steer that was sent and not acknowledged yet.
struct SentSteer {
    request_id: String,
    said: String,
}

/// Time for the last frames to arrive once Aside says that it is idle.
const SETTLE_WAIT: Duration = Duration::from_millis(200);
/// Questions in a row Aside may leave unanswered.
const MAX_UNANSWERED: u32 = 3;

/// An end that need not be the last one: Aside took a steer, and may work on it after the end of what it
/// interrupted.
struct EarlyEnd {
    /// When to ask Aside whether it works on, or when to end once it is idle.
    due: Instant,
    end: Result<String, AsideError>,
    idle: bool,
    unanswered: u32,
}

impl EarlyEnd {
    fn new(end: Result<String, AsideError>, wait: Duration) -> Self {
        Self {
            due: Instant::now() + wait,
            end,
            idle: false,
            unanswered: 0,
        }
    }

    /// Something of the answer arrived. It may have an end of its own, or this was all.
    fn answered(&mut self) {
        *self = Self::new(Ok(END_TURN.to_owned()), START_WAIT);
    }
}

type Asking<'a> = Pin<Box<dyn Future<Output = Option<bool>> + Send + 'a>>;

/// An open connection to a session's stream.
pub(crate) type SessionSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

impl RemoteControlClient {
    /// Opens the stream of a session, which starts no work in it. None when the turn was cancelled first.
    pub(crate) async fn open_session_socket(
        &self,
        host_id: &str,
        aside_session_id: &str,
        cancel_rx: &mut watch::Receiver<bool>,
    ) -> Result<Option<SessionSocket>, AsideError> {
        if *cancel_rx.borrow() {
            return Ok(None);
        }
        let request = self.bayside_ws_request(host_id, aside_session_id)?;
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        tokio::select! {
            () = raised(cancel_rx) => Ok(None),
            res = tokio_tungstenite::connect_async_with_config(request, Some(limits), false) => {
                res.map(|(socket, _)| Some(socket)).map_err(connect_error)
            }
        }
    }

    /// Stream one turn over an open `/bayside/sessions/:sessionId` with structured text/thinking/tool deltas
    /// and non-blocking interactive suspension handling so `session/cancel` is observed immediately.
    pub(crate) async fn run_streaming_turn(
        &self,
        req: RemoteTurnRequest<'_>,
        socket: SessionSocket,
    ) -> Result<(String, String), AsideError> {
        if *req.cancel_rx.borrow() {
            return Ok((String::new(), CANCELLED.to_owned()));
        }
        let (sink, stream) = socket.split();
        self.follow_turn(req, sink, stream).await
    }

    /// Submits the message over an open connection and follows the turn to its end.
    async fn follow_turn(
        &self,
        req: RemoteTurnRequest<'_>,
        mut sink: impl Sink<Message, Error = WsError> + Unpin + Send + 'static,
        mut stream: impl Stream<Item = Result<Message, WsError>> + Unpin,
    ) -> Result<(String, String), AsideError> {
        let RemoteTurnRequest {
            host_id,
            acp_session_id,
            aside_session_id,
            prompt,
            images,
            context_window,
            mut cancel_rx,
            updates_tx,
            suspensions_tx,
            mut steers,
            confirmed_local,
        } = req;
        // Writes have a task of their own, so a slow peer holds up neither reading nor a cancel. The set
        // ends the task when this turn is over, flushing queued frames and sending an explicit close frame.
        let (outgoing, mut to_send) = mpsc::unbounded_channel::<Outbound>();
        let mut writer = tokio::task::JoinSet::new();
        writer.spawn(async move {
            let mut closed = false;
            while let Some(frame) = to_send.recv().await {
                match frame {
                    Outbound::Json(value) => {
                        sink.send(Message::Text(value.to_string().into())).await?;
                    }
                    Outbound::Close(close) => {
                        sink.send(Message::Close(Some(close))).await?;
                        sink.flush().await?;
                        let _ = sink.close().await;
                        closed = true;
                        break;
                    }
                }
            }
            if !closed {
                let _ = sink.flush().await;
            }
            Ok::<_, WsError>(())
        });
        let mut unwritable: Option<(Instant, String)> = None;
        let _ = outgoing.send(Outbound::Json(json!({ "op": "open" })));

        let submit_id = uuid::Uuid::new_v4().to_string();
        let ts = crate::state::now_epoch_ms();
        let _ = outgoing.send(Outbound::Json(json!({
            "op": "submit",
            "requestId": submit_id,
            "mode": "prompt",
            "message": {
                "role": "user",
                "content": remote_content(prompt, images),
                "timestamp": ts
            }
        })));
        let mut sent: Option<SentSteer> = None;
        let mut ack_by: Option<Instant> = None;
        let mut early: Option<EarlyEnd> = None;
        let mut asking: Option<Asking<'_>> = None;
        // Why the connection is over, and whether it is: nothing is read from it any more.
        let mut lost: Option<AsideError> = None;
        let mut closed = false;
        // Set once Aside took a steer. True when something arrived since that or since the last end.
        let mut steered: Option<bool> = None;

        let mut assistant_text = String::new();
        let mut citations = CitationStreamFilter::default();
        // Drafts carried the text of the run.
        let mut drafted = false;
        let mut tool_calls = ToolCalls::new(updates_tx.clone());
        let mut gauge = ContextGauge::new(updates_tx.clone(), context_window);
        let active_suspension_key = Arc::new(tokio::sync::Mutex::new(None::<String>));
        let mut suspension_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        let mut media = TurnMedia::new(updates_tx.clone(), MEDIA_WAIT);
        // How the turn ended, while images of it are still on their way.
        let mut ended: Option<Result<String, AsideError>> = None;

        loop {
            if !closed && let Some(err) = lost.take() {
                closed = true;
                for task in suspension_tasks.drain(..) {
                    task.abort();
                }
                flush_citations(&mut citations, &mut assistant_text, &updates_tx);
                tool_calls.report_held();
                media.flush();
                // No answer comes to what was sent.
                ack_by = Some(Instant::now());
                if ended.is_none() && early.is_none() {
                    ended = Some(Err(err));
                } else {
                    // After an early end, Aside says whether something is missing.
                    lost = Some(err);
                }
            }
            if (ended.is_some() || early.is_some()) && sent.is_some() && ack_by.is_none() {
                ack_by = Some(Instant::now() + ACK_WAIT);
            }
            if media.is_idle()
                && sent.is_none()
                && let Some(end) = ended.take()
            {
                flush_citations(&mut citations, &mut assistant_text, &updates_tx);
                let (code, reason) = if end.is_ok() {
                    (CloseCode::Normal, "normal")
                } else {
                    (CloseCode::Error, "agent error")
                };
                close_ws_gracefully(outgoing, &mut writer, code, reason).await;
                return end.map(|stop_reason| (assistant_text, stop_reason));
            }
            tokio::select! {
                _ = media.overdue() => media.give_up_overdue(),
                () = tool_calls.overdue() => tool_calls.report_overdue(),
                Some(written) = writer.join_next() => {
                    if let Ok(Err(e)) = written {
                        // What the peer sent before may still be read, its reason for closing too.
                        let error = sanitize_error_text(&e.to_string());
                        unwritable = Some((Instant::now() + WRITE_WAIT, error));
                    }
                }
                Some(err) = write_error(&unwritable), if !closed => lost = Some(err),
                Some(steer) = steers.ready.recv(), if sent.is_none() && ended.is_none() && !closed => {
                    let request_id = uuid::Uuid::new_v4().to_string();
                    let _ = outgoing.send(Outbound::Json(json!({
                        "op": "submit",
                        "requestId": request_id,
                        "mode": "steer",
                        "message": {
                            "role": "user",
                            "content": remote_content(&steer.for_remote(confirmed_local), &steer.images),
                            "timestamp": crate::state::now_epoch_ms(),
                            "metadata": { "steer": true }
                        }
                    })));
                    sent = Some(SentSteer { request_id, said: steer.summary() });
                }
                () = at(ack_by), if sent.is_some() => {
                    // Aside may have it all the same: the session is interrupted before it runs again.
                    sent = None;
                    ack_by = None;
                    steers.prompts.leave_unconfirmed();
                    if ended.is_none() {
                        ended = early.take().map(|early| early.end);
                    }
                }
                () = at(early.as_ref().map(|early| early.due)),
                    if ended.is_none() && sent.is_none() && asking.is_none() =>
                {
                    if early.as_ref().is_some_and(|early| early.idle) {
                        ended = early.take().map(|early| early.end);
                    } else {
                        asking = Some(Box::pin(self.is_working(host_id, aside_session_id)));
                    }
                }
                working = answer(&mut asking) => {
                    asking = None;
                    if let Some(open) = early.as_mut() {
                        open.unanswered = if working.is_none() { open.unanswered + 1 } else { 0 };
                        open.idle = working == Some(false);
                        open.due = Instant::now() + if open.idle { SETTLE_WAIT } else { START_WAIT };
                        // The caller interrupts the session after an error.
                        if closed && working == Some(true) {
                            early = None;
                            ended = Some(Err(lost.take().unwrap_or_else(|| {
                                AsideError::offline("The connection to Aside was lost.")
                            })));
                        } else if open.unanswered >= MAX_UNANSWERED {
                            early = None;
                            ended = Some(Err(AsideError::offline(
                                "Aside did not say whether it still works on the message.",
                            )));
                        }
                    }
                }
                () = raised(&mut cancel_rx) => {
                    for task in suspension_tasks.drain(..) {
                        task.abort();
                    }
                    flush_citations(&mut citations, &mut assistant_text, &updates_tx);
                    tool_calls.report_held();
                    media.flush();
                    // Aside may still run a steer it has not acknowledged.
                    if ended.is_some() && sent.is_none() {
                        continue;
                    }
                    let _ = outgoing.send(Outbound::Json(json!({
                        "op": "stop",
                        "requestId": uuid::Uuid::new_v4().to_string()
                    })));
                    close_ws_gracefully(outgoing, &mut writer, CloseCode::Normal, "cancelled").await;
                    self.interrupt_session(host_id, aside_session_id).await?;
                    return Ok((assistant_text, CANCELLED.to_owned()));
                }
                next_msg = stream.next(), if !closed => {
                    let frame = match read_frame(next_msg) {
                        Ok(Some(frame)) => frame,
                        Ok(None) => continue,
                        Err(err) => {
                            lost = Some(err);
                            continue;
                        }
                    };
                    let frame_type = frame.get("t").and_then(Value::as_str).unwrap_or_default();
                    match frame_type {
                        "media" => media.reply(&frame),
                        "ack" if sent.as_ref().is_some_and(|sent| {
                            frame.get("requestId").and_then(Value::as_str) == Some(sent.request_id.as_str())
                        }) => {
                            let said = sent.take().map(|sent| sent.said);
                            ack_by = None;
                            if let Some(err) = frame.get("error").and_then(Value::as_str) {
                                steers.prompts.refused(&AsideError::classify(err));
                                continue;
                            }
                            steers.prompts.taken(said);
                            if let Some(end) = ended.take().or_else(|| early.take().map(|early| early.end)) {
                                early = Some(EarlyEnd::new(end, START_WAIT));
                                asking = None;
                                flush_citations(&mut citations, &mut assistant_text, &updates_tx);
                                drafted = false;
                            }
                            steered = Some(false);
                        }
                        // What follows the end belongs to another turn.
                        _ if ended.is_some() => {}
                        "ack" => {
                            if frame.get("requestId").and_then(Value::as_str) == Some(submit_id.as_str())
                                && let Some(err) = frame.get("error").and_then(Value::as_str)
                            {
                                close_ws_gracefully(outgoing, &mut writer, CloseCode::Error, "agent error").await;
                                return Err(AsideError::classify(err));
                            }
                        }
                        "draft" => {
                            if let Some(early) = early.as_mut() {
                                early.answered();
                            }
                            asking = None;
                            ack_by = None;
                            steered = steered.map(|_| true);
                            let mut out = TurnText {
                                text: &mut assistant_text,
                                citations: &mut citations,
                                updates: &updates_tx,
                            };
                            drafted |= handle_draft_frame(&frame, &mut out, &mut tool_calls);
                        }
                        "event" => {
                            if let Some(ev) = frame.get("event") {
                                let kind = ev.get("kind").and_then(Value::as_str).unwrap_or_default();
                                match kind {
                                    "message" => {
                                        if ev.pointer("/message/role").and_then(Value::as_str) != Some("user") {
                                            if let Some(early) = early.as_mut() {
                                                early.answered();
                                            }
                                            asking = None;
                                            ack_by = None;
                                            steered = steered.map(|_| true);
                                        }
                                        let mut out = TurnText {
                                            text: &mut assistant_text,
                                            citations: &mut citations,
                                            updates: &updates_tx,
                                        };
                                        let names = handle_committed_message(
                                            ev,
                                            &mut out,
                                            &mut drafted,
                                            &mut tool_calls,
                                            &mut gauge,
                                            &mut media,
                                        );
                                        for name in names {
                                            let _ = outgoing.send(Outbound::Json(json!({ "op": "media", "ref": name })));
                                        }
                                    }
                                    "park" => {
                                        tool_calls.suspended();
                                        suspension_tasks.push(self.spawn_suspension_handler(
                                            host_id.to_owned(),
                                            acp_session_id.to_owned(),
                                            aside_session_id.to_owned(),
                                            Arc::clone(&active_suspension_key),
                                            suspensions_tx.clone(),
                                            cancel_rx.clone(),
                                        ));
                                    }
                                    "wake" => {
                                        *active_suspension_key.lock().await = None;
                                    }
                                    "turnEnd" => {
                                        for task in suspension_tasks.drain(..) {
                                            task.abort();
                                        }
                                        flush_citations(
                                            &mut citations,
                                            &mut assistant_text,
                                            &updates_tx,
                                        );
                                        tool_calls.report_held();
                                        gauge.turn_end(ev);
                                        let status = ev.get("status").and_then(Value::as_str).unwrap_or("completed");
                                        if status == "failed" {
                                            let reason = ev
                                                .get("reason")
                                                .and_then(Value::as_str)
                                                .unwrap_or("Aside turn failed");
                                            ended = Some(Err(AsideError::classify(reason)));
                                        } else if status == "stopped" {
                                            ended = Some(Ok(CANCELLED.to_owned()));
                                        } else {
                                            ended = Some(Ok(END_TURN.to_owned()));
                                        }
                                        if let Some(answered) = steered.as_mut()
                                            && let Some(end) = ended.take_if(|end| end.is_ok())
                                        {
                                            // A steer interrupts a step, and this may be the end of that.
                                            let whole = std::mem::take(answered) && status != "stopped";
                                            let wait = if whole { Duration::ZERO } else { START_WAIT };
                                            early = Some(EarlyEnd::new(end, wait));
                                            asking = None;
                                            drafted = false;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                        }
                        "session"
                            if frame.pointer("/session/status").and_then(Value::as_str)
                                == Some("suspended") =>
                        {
                            tool_calls.suspended();
                            suspension_tasks.push(self.spawn_suspension_handler(
                                host_id.to_owned(),
                                acp_session_id.to_owned(),
                                aside_session_id.to_owned(),
                                Arc::clone(&active_suspension_key),
                                suspensions_tx.clone(),
                                cancel_rx.clone(),
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    /// Whether Aside works in the session. None when it does not answer.
    async fn is_working(&self, host_id: &str, session_id: &str) -> Option<bool> {
        let session = self.get_session(host_id, session_id).await.ok()?;
        let status = session.get("status").and_then(Value::as_str);
        Some(matches!(status, Some("running" | "suspended")))
    }

    fn spawn_suspension_handler(
        &self,
        host_id: String,
        acp_session_id: String,
        aside_session_id: String,
        active_key: Arc<tokio::sync::Mutex<Option<String>>>,
        suspensions_tx: mpsc::UnboundedSender<SuspensionRequest>,
        cancel_rx: watch::Receiver<bool>,
    ) -> tokio::task::JoinHandle<()> {
        let client = self.clone();
        tokio::spawn(async move {
            client
                .handle_suspension_event(
                    &host_id,
                    &acp_session_id,
                    &aside_session_id,
                    &active_key,
                    &suspensions_tx,
                    cancel_rx,
                )
                .await;
        })
    }

    async fn handle_suspension_event(
        &self,
        host_id: &str,
        acp_session_id: &str,
        aside_session_id: &str,
        active_key: &Arc<tokio::sync::Mutex<Option<String>>>,
        suspensions_tx: &mpsc::UnboundedSender<SuspensionRequest>,
        mut cancel_rx: watch::Receiver<bool>,
    ) {
        let Ok(session) = self.get_session(host_id, aside_session_id).await else {
            return;
        };
        let Some(susp) = session.get("suspension").filter(|v| v.is_object()) else {
            return;
        };
        let tool_call_id = susp
            .get("toolCallId")
            .and_then(Value::as_str)
            .unwrap_or("suspension")
            .to_owned();
        let suspension_id = susp
            .get("suspensionId")
            .or_else(|| susp.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let request_id = susp
            .get("requestId")
            .and_then(Value::as_str)
            .map(str::to_owned);
        let dedup_key = format!(
            "{}:{}",
            tool_call_id,
            suspension_id.as_deref().unwrap_or("")
        );
        {
            let mut guard = active_key.lock().await;
            if guard.as_deref() == Some(dedup_key.as_str()) {
                return;
            }
            *guard = Some(dedup_key);
        }

        let kind = susp
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("approval");
        match kind {
            "ask-user-question" => {
                let questions = susp
                    .get("questions")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let message = susp
                    .get("message")
                    .or_else(|| susp.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("Aside needs your input")
                    .to_owned();
                let (reply_tx, reply_rx) = oneshot::channel();
                if suspensions_tx
                    .send(SuspensionRequest::Question {
                        session_id: acp_session_id.to_owned(),
                        message,
                        questions,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                let answer = tokio::select! {
                    _ = raised(&mut cancel_rx) => None,
                    res = reply_rx => res.ok().flatten(),
                };
                if let Some(answers) = answer {
                    let _ = self
                        .resolve_suspension(
                            host_id,
                            aside_session_id,
                            &tool_call_id,
                            suspension_id.as_deref(),
                            request_id.as_deref(),
                            json!({ "answers": answers }),
                        )
                        .await;
                } else {
                    let _ = self
                        .reject_suspension(
                            host_id,
                            aside_session_id,
                            &tool_call_id,
                            suspension_id.as_deref(),
                            request_id.as_deref(),
                            "User declined or cancelled input prompt",
                        )
                        .await;
                }
            }
            _ => {
                let confirm = kind == "action-confirmation";
                let title = susp
                    .get("title")
                    .or_else(|| (!confirm).then(|| susp.get("toolName")).flatten())
                    .or_else(|| susp.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or(if confirm {
                        "Confirm Aside action"
                    } else {
                        "Allow Aside tool action"
                    })
                    .to_owned();
                let (reply_tx, reply_rx) = oneshot::channel();
                if suspensions_tx
                    .send(SuspensionRequest::Permission {
                        session_id: acp_session_id.to_owned(),
                        tool_call_id: tool_call_id.clone(),
                        title,
                        raw_input: susp.clone(),
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    return;
                }
                let decision = tokio::select! {
                    _ = raised(&mut cancel_rx) => None,
                    res = reply_rx => res.ok().flatten(),
                };
                // Keep `account: false` so native suspensions remain permitted over Remote Control.
                let payload = if confirm {
                    let ok = matches!(decision.as_deref(), Some("allow_once" | "allow_always"));
                    json!({ "verdict": if ok { "confirm" } else { "cancel" } })
                } else {
                    let (verdict, always) = match decision.as_deref() {
                        Some("allow_always") => ("allow", true),
                        Some("allow_once") => ("allow", false),
                        _ => ("deny", false),
                    };
                    json!({ "verdict": verdict, "always": always, "account": false })
                };
                let _ = self
                    .resolve_suspension(
                        host_id,
                        aside_session_id,
                        &tool_call_id,
                        suspension_id.as_deref(),
                        request_id.as_deref(),
                        payload,
                    )
                    .await;
            }
        }
    }
}

enum Outbound {
    Json(Value),
    Close(CloseFrame),
}

async fn close_ws_gracefully(
    outgoing: mpsc::UnboundedSender<Outbound>,
    writer: &mut tokio::task::JoinSet<Result<(), WsError>>,
    code: CloseCode,
    reason: &'static str,
) {
    let _ = outgoing.send(Outbound::Close(CloseFrame {
        code,
        reason: reason.into(),
    }));
    drop(outgoing);
    let _ = tokio::time::timeout(WRITE_WAIT, writer.join_next()).await;
    // A message still on its way must not reach Aside after shutdown/interrupt.
    writer.shutdown().await;
}

/// Why no connection was opened. A refused token is a sign-in problem, and Aside is reachable then.
fn connect_error(error: WsError) -> AsideError {
    match error {
        WsError::Http(reply) if reply.status() == StatusCode::UNAUTHORIZED => {
            AsideError::auth("Aside Remote Control refused the API token. Enter a valid one.")
        }
        error => AsideError::offline(error.to_string()),
    }
}

struct TurnText<'a> {
    text: &'a mut String,
    citations: &'a mut CitationStreamFilter,
    updates: &'a mpsc::UnboundedSender<Value>,
}

impl TurnText<'_> {
    fn emit(&mut self, text: &str) {
        emit_assistant_text(text, self.text, self.updates);
    }

    fn flush(&mut self) {
        flush_citations(self.citations, self.text, self.updates);
    }
}

fn emit_assistant_text(
    text: &str,
    assistant_text: &mut String,
    updates_tx: &mpsc::UnboundedSender<Value>,
) {
    if text.is_empty() {
        return;
    }
    assistant_text.push_str(text);
    let _ = updates_tx.send(json!({
        "sessionUpdate": "agent_message_chunk",
        "content": { "type": "text", "text": text }
    }));
}

fn flush_citations(
    citations: &mut CitationStreamFilter,
    assistant_text: &mut String,
    updates_tx: &mpsc::UnboundedSender<Value>,
) {
    let rest = citations.finish();
    emit_assistant_text(&rest, assistant_text, updates_tx);
}

/// Reports a draft. True when it was text of the answer.
fn handle_draft_frame(frame: &Value, out: &mut TurnText<'_>, tool_calls: &mut ToolCalls) -> bool {
    let channel = frame
        .get("channel")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let op = frame.get("op").and_then(Value::as_str).unwrap_or_default();
    if channel.ends_with(":text") && op == "append" {
        out.citations.ingest_value(frame);
        if let Some(chunk) = frame.get("chunk").and_then(Value::as_str) {
            if !chunk.is_empty() {
                tool_calls.report_held();
            }
            let clean = out.citations.push(chunk);
            out.emit(&clean);
            return !chunk.is_empty();
        }
    } else if channel.ends_with(":thinking") && op == "append" {
        if let Some(chunk) = frame.get("chunk").and_then(Value::as_str) {
            if !chunk.is_empty() {
                tool_calls.report_held();
            }
            let _ = out.updates.send(json!({
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": chunk }
            }));
        }
    } else if channel.ends_with(":toolCall") && op == "replace" {
        if let Some(value) = frame.get("value") {
            tool_calls.draft(value);
        }
    } else if let Some(key) = frame.get("key").and_then(Value::as_str)
        && let Some(tool_id) = key.strip_prefix("call:")
        && let Some(val) = frame.get("value")
        && let Some(update) = running_update(tool_id, &extract_tool_content_text(val), val)
    {
        tool_calls.started(tool_id);
        let _ = out.updates.send(update);
    }
    false
}

/// Reports a finished message, and returns the names of the images to ask for.
fn handle_committed_message(
    ev: &Value,
    out: &mut TurnText<'_>,
    drafted: &mut bool,
    tool_calls: &mut ToolCalls,
    gauge: &mut ContextGauge,
    media: &mut TurnMedia,
) -> Vec<String> {
    let Some(msg) = ev.get("message") else {
        return Vec::new();
    };
    let role = msg.get("role").and_then(Value::as_str).unwrap_or_default();
    match role {
        "toolResult" => {
            out.citations.ingest_value(msg);
            let Some(id) = msg.get("toolCallId").and_then(Value::as_str) else {
                return Vec::new();
            };
            tool_calls.finished(id);
            let is_err = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
            media.tool_result(id, is_err, extract_tool_content_text(msg), msg)
        }
        "assistant" => {
            out.citations.ingest_value(msg);
            let blocks = msg.get("content").and_then(Value::as_array);
            // Drafts already carried the text, unless there were none.
            if *drafted {
                out.flush();
            } else {
                let mut said = false;
                for block in blocks.into_iter().flatten() {
                    if block.get("type").and_then(Value::as_str) == Some("text")
                        && let Some(t) = block.get("text").and_then(Value::as_str)
                    {
                        said |= !t.is_empty();
                        let clean = out.citations.push(t);
                        out.emit(&clean);
                    }
                }
                out.flush();
                *drafted = said;
            }
            tool_calls.committed(msg);
            gauge.message(msg);
            media.assistant_message(msg)
        }
        _ => Vec::new(),
    }
}

/// The error of a failed write, once the time to read what is left is over. Never without one.
async fn write_error(unwritable: &Option<(Instant, String)>) -> Option<AsideError> {
    match unwritable {
        Some((at, error)) => {
            tokio::time::sleep_until(*at).await;
            Some(AsideError::offline(error.clone()))
        }
        None => std::future::pending().await,
    }
}

/// The JSON of a text frame, None for any other, and an error when the stream is over.
fn read_frame(next: Option<Result<Message, WsError>>) -> Result<Option<Value>, AsideError> {
    match next {
        None => Err(AsideError::offline(
            "Aside Remote Control stream closed before turn completed",
        )),
        Some(Err(e)) => Err(AsideError::offline(sanitize_error_text(&e.to_string()))),
        Some(Ok(Message::Close(_))) => Err(AsideError::offline(
            "Aside Remote Control socket closed before turn completed",
        )),
        Some(Ok(Message::Text(text))) => Ok(serde_json::from_str(&text).ok()),
        Some(Ok(_)) => Ok(None),
    }
}

fn extract_tool_content_text(value: &Value) -> String {
    if let Some(s) = value.as_str() {
        return s.to_owned();
    }
    if let Some(arr) = value.get("content").and_then(Value::as_array) {
        let parts: Vec<&str> = arr
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .collect();
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    value
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_default()
}

/// What Aside says. Never returns when it was not asked.
async fn answer(asking: &mut Option<Asking<'_>>) -> Option<bool> {
    match asking {
        Some(asking) => asking.await,
        None => std::future::pending().await,
    }
}

/// Waits until that time. Never returns without one.
async fn at(time: Option<Instant>) {
    match time {
        Some(time) => tokio::time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::config::{AsideAcpConfig, DEFAULT_ASIDE_API_URL};
    use crate::steer::{SteerIntake, TurnPrompts};

    fn client(api_url: String) -> RemoteControlClient {
        RemoteControlClient::from_config(&AsideAcpConfig {
            api_token: Some("test-rc-token".to_owned()),
            api_url,
            ..AsideAcpConfig::for_test()
        })
        .expect("client")
    }

    fn request(cancel_rx: watch::Receiver<bool>) -> RemoteTurnRequest<'static> {
        RemoteTurnRequest {
            host_id: "host",
            acp_session_id: "acp",
            aside_session_id: "ses",
            prompt: "go",
            images: &[],
            context_window: None,
            cancel_rx,
            updates_tx: mpsc::unbounded_channel().0,
            suspensions_tx: mpsc::unbounded_channel().0,
            steers: SteerIntake {
                ready: mpsc::channel(1).1,
                prompts: TurnPrompts::new(None, mpsc::unbounded_channel().0),
            },
            confirmed_local: true,
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_message_that_cannot_be_written_fails_the_turn() {
        let sink = Box::pin(futures_util::sink::unfold((), |(), _: Message| async {
            Err::<(), _>(WsError::AlreadyClosed)
        }));
        let (_cancel, cancel_rx) = watch::channel(false);
        let client = client(DEFAULT_ASIDE_API_URL.to_owned());
        let turn = client.follow_turn(request(cancel_rx), sink, futures_util::stream::pending());
        let end = tokio::time::timeout(Duration::from_secs(60), turn).await;
        assert!(end.expect("the turn ends").is_err());
    }

    #[tokio::test]
    async fn a_message_still_being_written_is_given_up_before_the_interrupt() {
        struct Held(Arc<AtomicBool>);
        impl Drop for Held {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }
        let given_up = Arc::new(AtomicBool::new(false));
        let held = Held(Arc::clone(&given_up));
        let sink = Box::pin(futures_util::sink::unfold(held, |held, _: Message| async {
            std::future::pending::<()>().await;
            Ok::<_, WsError>(held)
        }));
        let (seen_tx, mut seen) = mpsc::unbounded_channel();
        let app = axum::Router::new().fallback(move || {
            let _ = seen_tx.send(given_up.load(Ordering::SeqCst));
            async { axum::Json(json!({ "result": {} })) }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let server = tokio::spawn(async move { axum::serve(listener, app).await });
        let (cancel, cancel_rx) = watch::channel(false);
        cancel.send(true).expect("cancel");
        let end = client(url)
            .follow_turn(request(cancel_rx), sink, futures_util::stream::pending())
            .await;
        assert_eq!(end.expect("cancelled").1, "cancelled");
        assert_eq!(seen.recv().await, Some(true));
        server.abort();
    }

    #[tokio::test]
    async fn shutdown_flushes_queued_messages_and_sends_explicit_ws_close_1000_or_1011() {
        for (status, want) in [
            ("completed", CloseCode::Normal),
            ("failed", CloseCode::Error),
        ] {
            let sent = Arc::new(std::sync::Mutex::new(Vec::<Message>::new()));
            let sink = Box::pin(futures_util::sink::unfold(
                Arc::clone(&sent),
                |sent, msg: Message| async move {
                    sent.lock().unwrap().push(msg);
                    Ok::<_, WsError>(sent)
                },
            ));
            let end = json!({"t": "event", "event": {"kind": "turnEnd", "status": status, "reason": "boom"}});
            let stream =
                futures_util::stream::iter(vec![Ok(Message::Text(end.to_string().into()))]);
            let (_cancel, cancel_rx) = watch::channel(false);
            let res = client(DEFAULT_ASIDE_API_URL.to_owned())
                .follow_turn(request(cancel_rx), sink, stream)
                .await;
            assert_eq!(res.is_ok(), status == "completed");
            let frames = sent.lock().unwrap();
            assert!(
                frames.len() >= 3 && matches!(&frames[..2], [Message::Text(_), Message::Text(_)])
            );
            assert!(matches!(frames.last(), Some(Message::Close(Some(c))) if c.code == want));
        }
    }
}
