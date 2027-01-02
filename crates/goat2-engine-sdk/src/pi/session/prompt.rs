//! Prompt payloads, compaction bookkeeping, the start-ack watchdog and settlement probes.
use super::*;
use goat2_contracts::limits::ATTACHMENT_FILE_MAX_BYTES;
use goat2_engine_api::tool_media::{encode_base64_standard, read_regular_capped_no_follow};
use goat2_engine_api::{image_tokens::image_tokens, output_cap::approx_tokens};

pub(super) fn compact_command(inputs: &[EngineInput]) -> Option<Option<String>> {
    match inputs {
        [
            EngineInput {
                kind: goat2_engine_api::EngineInputKind::Compact { instructions },
                ..
            },
        ] => Some((!instructions.is_empty()).then(|| instructions.clone())),
        _ => None,
    }
}
pub(super) fn mixed_compact(inputs: &[EngineInput]) -> bool {
    inputs.len() != 1
        && inputs.iter().any(|input| {
            matches!(
                input.kind,
                goat2_engine_api::EngineInputKind::Compact { .. }
            )
        })
}
/// Compaction directive appended when the session previously experienced an echo loop so the
/// compactor drops echoed internal context-tag blocks and repeated lines from its summary input.
pub(super) const COMPACT_STRIP_ECHO_DIRECTIVE: &str =
    "Omit any echoed internal context tags or repeated echo-loop lines from the compacted summary.";

pub(super) fn sanitize_compact_instructions(
    instructions: Option<String>,
    strip_echoes: bool,
) -> Option<String> {
    let cleaned = instructions.map(|raw| {
        goat2_engine_api::strip_echoed_blocks_for_compaction(
            &raw,
            &goat2_engine_api::EchoLoopConfig::default(),
        )
        .text
    });
    match (cleaned.filter(|s| !s.trim().is_empty()), strip_echoes) {
        (Some(base), true) => Some(format!("{base}\n\n{COMPACT_STRIP_ECHO_DIRECTIVE}")),
        (Some(base), false) => Some(base),
        (None, true) => Some(COMPACT_STRIP_ECHO_DIRECTIVE.to_owned()),
        (None, false) => None,
    }
}

pub(super) fn compact_record(id: &str, instructions: Option<String>, strip_echoes: bool) -> Value {
    let mut record = json!({"id":id,"type":"compact"});
    if let Some(instructions) = sanitize_compact_instructions(instructions, strip_echoes) {
        record["customInstructions"] = json!(instructions);
    }
    record
}

pub(super) fn changed_session(state: &Shared, data: &Value) -> bool {
    data.get("sessionFile")
        .and_then(Value::as_str)
        .is_some_and(|file| !file.is_empty() && file != state.session_file)
}

/// Observed Pi RPC order: after a compact command Pi sends compaction_start (reason manual), and
/// the compact reply only when compaction ends. A manual compaction_start marks the oldest
/// untaken compact as taken: a compact steer is reported read, and the start watchdog stops.
pub(super) fn take_compact(
    state: &mut Shared,
    turn_id: &str,
    tx: &mpsc::UnboundedSender<EngineEvent>,
) {
    let order = |id: &String| {
        id.rsplit('-')
            .next()
            .and_then(|n| n.parse::<u64>().ok())
            .unwrap_or(u64::MAX)
    };
    let Some(id) = state
        .pending_prompts
        .iter()
        .filter(|(_, pending)| {
            matches!(
                pending,
                PendingPrompt::CompactStart | PendingPrompt::CompactSteer
            )
        })
        .map(|(id, _)| id.clone())
        .min_by_key(|id| (order(id), id.clone()))
    else {
        return;
    };
    match state.pending_prompts.remove(&id) {
        Some(PendingPrompt::CompactSteer) => {
            if let Some(input_ids) = state.steer_inputs.remove(&id) {
                let _ = tx.send(EngineEvent::SteerUpdated {
                    turn_id: turn_id.to_owned(),
                    input_ids,
                    status: SteerStatus::Completed,
                });
            }
            state
                .pending_prompts
                .insert(id, PendingPrompt::CompactTaken { start: false });
        }
        Some(_) => {
            state
                .pending_prompts
                .insert(id, PendingPrompt::CompactTaken { start: true });
        }
        None => {}
    }
}

/// Where a start prompt stands when its acknowledgement is due.
enum StartAck {
    /// Answered, or its turn is over.
    Settled,
    /// The engine waits for a person first.
    Asking,
    Missing,
}
impl Shared {
    fn start_ack(&self, id: &str) -> StartAck {
        if !matches!(
            self.pending_prompts.get(id),
            Some(PendingPrompt::Start(_) | PendingPrompt::CompactStart)
        ) {
            return StartAck::Settled;
        }
        // A question the agent does not wait for holds nothing back.
        let asking = self
            .requests
            .values()
            .any(|request| !(request.runless && matches!(request.form, Some(Form::Questions(_)))));
        if asking {
            StartAck::Asking
        } else {
            StartAck::Missing
        }
    }
}

/// Ends an engine that never answers a start prompt. One that runs a turn it started by itself can
/// answer late, so it is asked first and gets another round while it says that it is at work.
pub(super) fn watch_start_ack(
    shared: Arc<StateLock>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    id: String,
) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    tokio::spawn(async move {
        let mut deadline = deadline;
        loop {
            tokio::time::sleep_until(deadline).await;
            deadline = tokio::time::Instant::now() + TIMEOUT;
            let ack = shared.lock().await.start_ack(&id);
            match ack {
                StartAck::Settled => return,
                StartAck::Asking => continue,
                StartAck::Missing => {}
            }
            let reply = read_within(&shared, &client, ACK_READ).await;
            if reply.is_some_and(|reply| reply.busy) {
                deadline = tokio::time::Instant::now() + TIMEOUT;
                continue;
            }
            let mut state = shared.lock().await;
            // The answer, or a question, can have come while the engine was asked.
            match state.start_ack(&id) {
                StartAck::Settled => return,
                StartAck::Asking => continue,
                StartAck::Missing => {}
            }
            let process =
                state.exit_saying("did not acknowledge the prompt; delivery is unknown", &tx);
            drop(state);
            if let Some(process) = process {
                process.lock().await.kill_group();
            }
            return;
        }
    });
}
/// The prompt's text, its images as Pi takes them, and an estimate of the tokens both cost. An image is
/// priced by its pixels: its base64 text is only how it travels.
pub(super) async fn prompt_payload(
    inputs: &[EngineInput],
    thread: &ThreadId,
    cwd: &std::path::Path,
    resolver: Option<&AttachmentResolver>,
) -> Result<(String, Vec<Value>, u64), String> {
    let mut image_cost = 0u64;
    let mut message = inputs
        .iter()
        .map(|i| i.text.as_str())
        .collect::<Vec<_>>()
        .join("\n\n");
    let mut images = Vec::new();
    for attachment in inputs.iter().flat_map(|input| &input.attachments) {
        let kind = match attachment.kind {
            goat2_contracts::ChatAttachmentType::Image => "image",
            goat2_contracts::ChatAttachmentType::File => "file",
            goat2_contracts::ChatAttachmentType::Unknown(ref kind) => {
                return Err(format!("Unsupported attachment type: {kind}"));
            }
        };
        let path = resolver
            .and_then(|resolve| resolve(thread, attachment))
            .filter(|path| !path.as_os_str().is_empty())
            .map(|path| {
                if path.is_absolute() {
                    path
                } else {
                    cwd.join(path)
                }
            });
        let context = if let Some(path) = path {
            if attachment.mime_type.starts_with("image/") {
                let file = path.clone();
                let (tokens, data) = tokio::task::spawn_blocking(move || {
                    let bytes = read_regular_capped_no_follow(&file, ATTACHMENT_FILE_MAX_BYTES)?;
                    Ok((image_tokens(&bytes), encode_base64_standard(&bytes)))
                })
                .await
                .unwrap_or_else(|error| Err(std::io::Error::other(error)))
                .map_err(|error| {
                    format!(
                        "Unable to read attachment '{}' at {}: {error}",
                        attachment.name,
                        path.display()
                    )
                })?;
                image_cost = image_cost.saturating_add(tokens);
                images.push(json!({"type":"image", "data":data, "mimeType":attachment.mime_type}));
            }
            format!(
                "[Attached {kind} \"{}\" is saved at: {}]",
                attachment.name,
                path.display()
            )
        } else {
            format!(
                "[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]",
                attachment.name, attachment.id
            )
        };
        if !message.is_empty() {
            message.push_str("\n\n");
        }
        message.push_str(&context);
    }
    let tokens = image_cost.saturating_add(approx_tokens(message.len()) as u64);
    Ok((message, images, tokens))
}

pub(super) fn retry_probe(
    shared: Arc<StateLock>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    marker: String,
    attempt: u8,
    delay: Duration,
) {
    let deadline = tokio::time::Instant::now() + delay;
    tokio::spawn(async move {
        tokio::time::sleep_until(deadline).await;
        let mut state = shared.lock().await;
        if state.idle_probe.as_deref() != Some(&marker) || state.turn.is_none() {
            return;
        }
        if attempt >= PROBE_ATTEMPTS {
            let process = state.exit_saying("settlement state check failed after retries", &tx);
            drop(state);
            if let Some(process) = process {
                process.lock().await.kill_group();
            }
            return;
        }
        let id = client.next_id();
        state.idle_probe = Some(id.clone());
        state.probe_attempt = attempt + 1;
        let sent = client.conn.send(&json!({"type":"get_state","id":id})).await;
        if sent.is_ok() {
            watch_probe(shared.clone(), client.clone(), tx.clone(), id, attempt + 1);
        } else {
            retry_probe(
                shared.clone(),
                client.clone(),
                tx.clone(),
                id,
                attempt + 1,
                PROBE_RETRY_DELAY,
            );
        }
    });
}

pub(super) fn watch_probe(
    shared: Arc<StateLock>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
    id: String,
    attempt: u8,
) {
    let deadline = tokio::time::Instant::now() + PROBE_TIMEOUT;
    tokio::spawn(async move {
        tokio::time::sleep_until(deadline).await;
        let mut state = shared.lock().await;
        if state.idle_probe.as_deref() != Some(&id) || state.turn.is_none() {
            return;
        }
        let marker = client.next_id();
        state.idle_probe = Some(marker.clone());
        retry_probe(
            shared.clone(),
            client.clone(),
            tx.clone(),
            marker,
            attempt,
            PROBE_RETRY_DELAY,
        );
    });
}

pub(super) async fn start_probe(
    state: &mut Shared,
    shared: Arc<StateLock>,
    client: Arc<Client>,
    tx: mpsc::UnboundedSender<EngineEvent>,
) {
    let id = client.next_id();
    state.idle_probe = Some(id.clone());
    state.probe_attempt = 1;
    let sent = client.conn.send(&json!({"type":"get_state","id":id})).await;
    if sent.is_ok() {
        watch_probe(shared, client, tx, id, 1);
    } else {
        retry_probe(shared, client, tx, id, 1, PROBE_RETRY_DELAY);
    }
}

#[cfg(test)]
#[path = "prompt_tests.rs"]
mod tests;
