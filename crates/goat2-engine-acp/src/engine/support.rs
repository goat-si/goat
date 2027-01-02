//! Small helpers: events, URL sign-in waits, stdout frame reading, ids and elicitation forms.

use super::*;

pub(super) fn abort_url_auth_waits(waits: &Mutex<Vec<tokio::task::AbortHandle>>) {
    for wait in std::mem::take(&mut *waits.lock().unwrap_or_else(|e| e.into_inner())) {
        wait.abort();
    }
}

/// v1 probe.ts:466-481: a URL elicitation as the person sees it (a usable web URL, a bounded id
/// and message, v1 probeHelpers.ts:9-16); None is declined.
pub(super) fn probe_url_auth_action(
    params: &Value,
    message: &str,
) -> Option<crate::registry::contracts::AcpRegistryUrlAuthAction> {
    use crate::probe::support::{bounded_opaque_value, bounded_text};
    let url = crate::probe::registry::normalize_web_url(params.get("url")?.as_str()?)?;
    let elicitation_id = bounded_opaque_value(params.get("elicitationId")?.as_str()?, 128)?;
    Some(crate::registry::contracts::AcpRegistryUrlAuthAction {
        elicitation_id,
        url,
        message: bounded_text(message, 1_024),
        created_at: None,
        expires_at: None,
    })
}

pub(super) fn emit(shared: &Shared, event: EngineEvent) {
    if let EngineEvent::SteerUpdated {
        input_ids,
        status: SteerStatus::Completed,
        ..
    } = &event
    {
        shared
            .read_interjects
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .note(input_ids);
    }
    let _ = shared.events.send(event);
}

pub(super) fn provider_catalog_event(
    instance_id: &goat2_contracts::ProviderInstanceId,
    session_id: &str,
    config_epoch: u64,
    commands: &[Value],
) -> EngineEvent {
    let (slash_commands, skills) =
        crate::probe::registry::normalize_registry_commands(commands).to_wire();
    EngineEvent::ProviderCatalog {
        instance_id: instance_id.clone(),
        session_id: session_id.to_owned(),
        config_epoch,
        slash_commands,
        skills,
    }
}

pub(super) fn json_or_null<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

pub(super) fn meta_of(
    map: Option<Map<String, Value>>,
) -> Option<agent_client_protocol::v1::schema::Meta> {
    map.and_then(|m| serde_json::from_value(Value::Object(m)).ok())
}

/// v1 `makeStrictNdJsonRpcParser` (effect-acp strictParser.ts:18-30): the longest stdout line, in
/// characters (v1 counts UTF-16 units; this counts Unicode scalar values).
pub(super) const MAX_FRAME_CHARS: usize = 16 * 1024 * 1024;

/// A line's bytes are capped at four times [MAX_FRAME_CHARS] while it is read, so memory stays
/// bounded however the bytes decode (final review 7-1 finding 1).
pub(super) const MAX_FRAME_BYTES: usize = 4 * MAX_FRAME_CHARS;

/// Characters `String::from_utf8_lossy` makes of `bytes`: each valid character, plus one U+FFFD per
/// invalid sequence, as v1's `TextDecoder` output that strictParser counts.
pub(super) fn lossy_char_count(bytes: &[u8]) -> usize {
    bytes
        .utf8_chunks()
        .map(|chunk| chunk.valid().chars().count() + usize::from(!chunk.invalid().is_empty()))
        .sum()
}

/// Read one stdout line (newline included), at most [MAX_FRAME_CHARS] characters as decoded: a
/// longer line fails the connection (final review finding 5; v1 effect-acp strictParser.ts:17-30
/// decodes, then counts). Invalid UTF-8 is replaced, as v1's `TextDecoder` does, and counts as one
/// character per invalid sequence. None at end of file.
pub(crate) async fn read_frame<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
) -> std::io::Result<Option<String>> {
    read_frame_bounded(reader, MAX_FRAME_CHARS, MAX_FRAME_BYTES).await
}

/// Bounded variant of [read_frame] with explicit `max_chars` and `max_bytes` caps so truncated or
/// newline-less streams fail cleanly with `InvalidData` in O(n) time instead of exhausting RAM.
pub(crate) async fn read_frame_bounded<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    max_chars: usize,
    max_bytes: usize,
) -> std::io::Result<Option<String>> {
    let too_big = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "ACP frame exceeds the maximum size",
        )
    };
    let mut line: Vec<u8> = Vec::new();
    let mut checked_bytes: usize = 0;
    let mut decoded_chars: usize = 0;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if line.is_empty() {
                return Ok(None);
            }
            decoded_chars += lossy_char_count(&line[checked_bytes..]);
            if decoded_chars > max_chars {
                return Err(too_big());
            }
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        let newline = available.iter().position(|b| *b == b'\n');
        let take = newline.map_or(available.len(), |i| i + 1);
        let max_with_nl = max_bytes.saturating_add(usize::from(newline.is_some()));
        if line.len().saturating_add(take) > max_with_nl {
            return Err(too_big());
        }
        line.extend_from_slice(&available[..take]);
        reader.consume(take);
        if newline.is_some() {
            decoded_chars += lossy_char_count(&line[checked_bytes..line.len() - 1]);
            if decoded_chars > max_chars {
                return Err(too_big());
            }
            return Ok(Some(String::from_utf8_lossy(&line).into_owned()));
        }
        // Incrementally count complete UTF-8 sequences (holding back at most 3 trailing
        // incomplete bytes across chunk boundaries) so cap enforcement is O(n) total.
        let tail = &line[checked_bytes..];
        let mut advance = 0usize;
        for chunk in tail.utf8_chunks() {
            decoded_chars += chunk.valid().chars().count();
            advance += chunk.valid().len();
            let invalid = chunk.invalid();
            if invalid.is_empty() {
                continue;
            }
            // If the invalid bytes sit at the very end of the buffer and could be the prefix of a
            // split multi-byte UTF-8 sequence, leave them for the next chunk.
            if advance + invalid.len() == tail.len() && invalid.len() < 4 {
                break;
            }
            decoded_chars += 1;
            advance += invalid.len();
        }
        checked_bytes += advance;
        if decoded_chars > max_chars {
            return Err(too_big());
        }
    }
}

/// The id GOAT gives each `session/prompt` of a turn.
pub fn prompt_id_of(turn_id: &str, prompt_seq: u64) -> String {
    format!("{turn_id}:{prompt_seq}")
}

/// A GOAT turn's id: `acp-turn-<sessionId>-<launchNonce>-<counter>`. Item ids, the plan id and
/// prompt ids ([prompt_id_of]) extend it; nothing parses it back, every consumer compares it whole.
pub(super) fn turn_id_of(session_id: &str, launch_nonce: &str, counter: u64) -> String {
    format!("acp-turn-{session_id}-{launch_nonce}-{counter}")
}

/// 8 random hex characters (32 bits of a v4 UUID): short, carries nothing about the host or user.
pub(super) fn launch_nonce() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].to_owned()
}

pub(super) fn selected(option_id: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option_id}})
}

pub(super) fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

pub(super) fn is_auth_required(error: &agent_client_protocol::Error) -> bool {
    error.code == agent_client_protocol::ErrorCode::AUTH_REQUIRED
}

/// The schema's `required` ids.
pub(super) fn required_ids(schema: &Value) -> Vec<String> {
    schema
        .get("required")
        .and_then(Value::as_array)
        .map(|ids| {
            ids.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// v1 `withOptionalChoices` (elicitationForm.ts:196-220): a single-choice question the schema
/// does not require is optional.
pub(super) fn with_optional_choices(
    mut form: NativeElicitationForm,
    schema: &Value,
) -> NativeElicitationForm {
    let required = required_ids(schema);
    let properties = schema.get("properties").and_then(Value::as_object);
    for question in &mut form.questions {
        if question.required.is_none()
            && question.multi_select != Some(true)
            && !question.options.is_empty()
            && properties.is_some_and(|p| p.contains_key(&question.id))
            && !required.contains(&question.id)
        {
            question.required = Some(false);
        }
    }
    form
}

#[cfg(test)]
mod tests {
    use super::read_frame_bounded;

    #[tokio::test]
    async fn bounded_frame_reader_rejects_newline_less_oversized_stream() {
        let exact = format!("{}\n", "a".repeat(32));
        let mut r = tokio::io::BufReader::with_capacity(8, exact.as_bytes());
        assert_eq!(
            read_frame_bounded(&mut r, 32, 128)
                .await
                .unwrap()
                .unwrap()
                .len(),
            33
        );
        let overflow = "x".repeat(33);
        let mut r = tokio::io::BufReader::with_capacity(8, overflow.as_bytes());
        assert_eq!(
            read_frame_bounded(&mut r, 32, 128)
                .await
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidData
        );
    }
}
