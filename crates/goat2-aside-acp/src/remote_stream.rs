//! Bidirectional `/bayside/sessions/:id` WebSocket streaming and non-blocking suspension handling.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use crate::cli::tool_kind_for_name;
use crate::errors::{AsideError, sanitize_error_text};
use crate::prompt::remote_content;
use crate::remote::{RemoteControlClient, RemoteTurnRequest, SuspensionRequest};
use crate::remote_media::{MEDIA_WAIT, TurnMedia, running_update};

/// Largest frame and message read. A tool result with images is one frame.
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;
/// Longest wait for a stop request to be written. The interrupt call after it does the same.
const STOP_WAIT: Duration = Duration::from_secs(1);

impl RemoteControlClient {
    /// Stream one turn over `/bayside/sessions/:sessionId` with structured text/thinking/tool deltas
    /// and non-blocking interactive suspension handling so `session/cancel` is observed immediately.
    pub async fn run_streaming_turn(
        &self,
        req: RemoteTurnRequest<'_>,
    ) -> Result<(String, String), AsideError> {
        let RemoteTurnRequest {
            host_id,
            acp_session_id,
            aside_session_id,
            prompt,
            images,
            mut cancel_rx,
            updates_tx,
            suspensions_tx,
        } = req;
        if *cancel_rx.borrow() {
            return Ok((String::new(), "cancelled".to_owned()));
        }
        let ws_url = self.bayside_ws_url(host_id, aside_session_id)?;
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE_BYTES))
            .max_frame_size(Some(MAX_MESSAGE_BYTES));
        let (ws_stream, _) = tokio::select! {
            _ = wait_cancel(&mut cancel_rx) => {
                return Ok((String::new(), "cancelled".to_owned()));
            }
            res = tokio_tungstenite::connect_async_with_config(&ws_url, Some(limits), false) => {
                res.map_err(|e| AsideError::offline(sanitize_error_text(&e.to_string())))?
            }
        };
        if *cancel_rx.borrow() {
            return Ok((String::new(), "cancelled".to_owned()));
        }
        let (mut sink, mut stream) = ws_stream.split();

        // Writes have a task of their own, so a slow peer holds up neither reading nor a cancel. A
        // broken socket shows when reading. The set ends the task when this turn is over.
        let (outgoing, mut to_send) = mpsc::unbounded_channel::<Value>();
        let mut writer = tokio::task::JoinSet::new();
        writer.spawn(async move {
            while let Some(frame) = to_send.recv().await {
                if sink
                    .send(Message::Text(frame.to_string().into()))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });
        let _ = outgoing.send(json!({ "op": "open" }));

        let submit_id = uuid::Uuid::new_v4().to_string();
        let ts = crate::state::now_epoch_ms();
        let _ = outgoing.send(json!({
            "op": "submit",
            "requestId": submit_id,
            "mode": "prompt",
            "message": {
                "role": "user",
                "content": remote_content(prompt, images),
                "timestamp": ts
            }
        }));

        let mut assistant_text = String::new();
        let mut tool_calls: HashMap<String, (String, String)> = HashMap::new();
        let active_suspension_key = Arc::new(tokio::sync::Mutex::new(None::<String>));
        let mut suspension_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
        let mut media = TurnMedia::new(updates_tx.clone(), MEDIA_WAIT);
        // How the turn ended, while images of it are still on their way.
        let mut ended: Option<Result<String, AsideError>> = None;

        loop {
            if media.is_idle()
                && let Some(end) = ended.take()
            {
                return end.map(|stop_reason| (assistant_text, stop_reason));
            }
            tokio::select! {
                _ = media.overdue() => media.give_up_overdue(),
                _ = wait_cancel(&mut cancel_rx) => {
                    for task in suspension_tasks.drain(..) {
                        task.abort();
                    }
                    media.flush();
                    if ended.is_some() {
                        continue;
                    }
                    let _ = outgoing.send(json!({
                        "op": "stop",
                        "requestId": uuid::Uuid::new_v4().to_string()
                    }));
                    drop(outgoing);
                    let _ = tokio::time::timeout(STOP_WAIT, writer.join_next()).await;
                    self.interrupt_session(host_id, aside_session_id).await?;
                    return Ok((assistant_text, "cancelled".to_owned()));
                }
                next_msg = stream.next() => {
                    let frame = match read_frame(next_msg) {
                        Ok(Some(frame)) => frame,
                        Ok(None) => continue,
                        Err(err) => {
                            for task in suspension_tasks.drain(..) {
                                task.abort();
                            }
                            media.flush();
                            ended.get_or_insert(Err(err));
                            continue;
                        }
                    };
                    let frame_type = frame.get("t").and_then(Value::as_str).unwrap_or_default();
                    match frame_type {
                        "media" => media.reply(&frame),
                        // What follows the end belongs to another turn.
                        _ if ended.is_some() => {}
                        "ack" => {
                            if frame.get("requestId").and_then(Value::as_str) == Some(submit_id.as_str())
                                && let Some(err) = frame.get("error").and_then(Value::as_str)
                            {
                                return Err(AsideError::classify(err));
                            }
                        }
                        "draft" => {
                            handle_draft_frame(&frame, &mut assistant_text, &mut tool_calls, &updates_tx);
                        }
                        "event" => {
                            if let Some(ev) = frame.get("event") {
                                let kind = ev.get("kind").and_then(Value::as_str).unwrap_or_default();
                                match kind {
                                    "message" => {
                                        let names = handle_committed_message(
                                            ev,
                                            &mut assistant_text,
                                            &updates_tx,
                                            &mut media,
                                        );
                                        for name in names {
                                            let _ = outgoing.send(json!({ "op": "media", "ref": name }));
                                        }
                                    }
                                    "park" => {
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
                                        let status = ev.get("status").and_then(Value::as_str).unwrap_or("completed");
                                        if status == "failed" {
                                            let reason = ev
                                                .get("reason")
                                                .and_then(Value::as_str)
                                                .unwrap_or("Aside turn failed");
                                            ended = Some(Err(AsideError::classify(reason)));
                                        } else if status == "stopped" {
                                            ended = Some(Ok("cancelled".to_owned()));
                                        } else {
                                            ended = Some(Ok("end_turn".to_owned()));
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
                    _ = wait_cancel(&mut cancel_rx) => None,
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
            "action-confirmation" => {
                let title = susp
                    .get("title")
                    .or_else(|| susp.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Confirm Aside action")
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
                    _ = wait_cancel(&mut cancel_rx) => None,
                    res = reply_rx => res.ok().flatten(),
                };
                let confirmed = decision
                    .as_deref()
                    .is_some_and(|id| id == "allow_once" || id == "allow_always");
                let _ = self
                    .resolve_suspension(
                        host_id,
                        aside_session_id,
                        &tool_call_id,
                        suspension_id.as_deref(),
                        request_id.as_deref(),
                        json!({ "verdict": if confirmed { "confirm" } else { "cancel" } }),
                    )
                    .await;
            }
            _ => {
                let title = susp
                    .get("title")
                    .or_else(|| susp.get("toolName"))
                    .or_else(|| susp.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("Allow Aside tool action")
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
                    _ = wait_cancel(&mut cancel_rx) => None,
                    res = reply_rx => res.ok().flatten(),
                };
                let (verdict, always) = match decision.as_deref() {
                    Some("allow_always") => ("allow", true),
                    Some("allow_once") => ("allow", false),
                    _ => ("deny", false),
                };
                // Keep `account: false` so native suspensions remain permitted over Remote Control.
                let _ = self
                    .resolve_suspension(
                        host_id,
                        aside_session_id,
                        &tool_call_id,
                        suspension_id.as_deref(),
                        request_id.as_deref(),
                        json!({ "verdict": verdict, "always": always, "account": false }),
                    )
                    .await;
            }
        }
    }
}

fn handle_draft_frame(
    frame: &Value,
    assistant_text: &mut String,
    tool_calls: &mut HashMap<String, (String, String)>,
    updates_tx: &mpsc::UnboundedSender<Value>,
) {
    let channel = frame
        .get("channel")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let op = frame.get("op").and_then(Value::as_str).unwrap_or_default();
    if channel.ends_with(":text") && op == "append" {
        if let Some(chunk) = frame.get("chunk").and_then(Value::as_str) {
            assistant_text.push_str(chunk);
            let _ = updates_tx.send(json!({
                "sessionUpdate": "agent_message_chunk",
                "content": { "type": "text", "text": chunk }
            }));
        }
    } else if channel.ends_with(":thinking") && op == "append" {
        if let Some(chunk) = frame.get("chunk").and_then(Value::as_str) {
            let _ = updates_tx.send(json!({
                "sessionUpdate": "agent_thought_chunk",
                "content": { "type": "text", "text": chunk }
            }));
        }
    } else if channel.ends_with(":toolCall") && op == "replace" {
        if let Some(val) = frame.get("value")
            && let Some(id) = val.get("id").and_then(Value::as_str)
        {
            let name = val
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("tool")
                .to_owned();
            tool_calls.insert(channel.to_owned(), (id.to_owned(), name.clone()));
            let _ = updates_tx.send(json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "title": name,
                "kind": tool_kind_for_name(&name),
                "status": "in_progress"
            }));
        }
    } else if let Some(key) = frame.get("key").and_then(Value::as_str)
        && let Some(tool_id) = key.strip_prefix("call:")
        && let Some(val) = frame.get("value")
        && let Some(update) = running_update(tool_id, &extract_tool_content_text(val), val)
    {
        let _ = updates_tx.send(update);
    }
}

/// Reports a finished message, and returns the names of the images to ask for.
fn handle_committed_message(
    ev: &Value,
    assistant_text: &mut String,
    updates_tx: &mpsc::UnboundedSender<Value>,
    media: &mut TurnMedia,
) -> Vec<String> {
    let Some(msg) = ev.get("message") else {
        return Vec::new();
    };
    let role = msg.get("role").and_then(Value::as_str).unwrap_or_default();
    match role {
        "toolResult" => {
            let Some(id) = msg.get("toolCallId").and_then(Value::as_str) else {
                return Vec::new();
            };
            let is_err = msg.get("isError").and_then(Value::as_bool).unwrap_or(false);
            media.tool_result(id, is_err, extract_tool_content_text(msg), msg)
        }
        "assistant" => {
            let blocks = msg.get("content").and_then(Value::as_array);
            // Drafts already carried the text, unless there were none.
            if assistant_text.is_empty() {
                for block in blocks.into_iter().flatten() {
                    if block.get("type").and_then(Value::as_str) == Some("text")
                        && let Some(t) = block.get("text").and_then(Value::as_str)
                    {
                        assistant_text.push_str(t);
                        let _ = updates_tx.send(json!({
                            "sessionUpdate": "agent_message_chunk",
                            "content": { "type": "text", "text": t }
                        }));
                    }
                }
            }
            media.assistant_message(msg)
        }
        _ => Vec::new(),
    }
}

/// The JSON of a text frame, None for any other, and an error when the stream is over.
fn read_frame(
    next: Option<Result<Message, tokio_tungstenite::tungstenite::Error>>,
) -> Result<Option<Value>, AsideError> {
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

async fn wait_cancel(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}
