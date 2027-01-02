//! Pure inbound-gate and outbound-receipt rules for sidecar slots: dedup keys, the fail-closed
//! sender policy, payload parsing, deterministic outbound request ids, and the acknowledgement
//! allowlist. No I/O here, so every rule is unit-tested on its own.

use goat2_contracts::{SIDECAR_CONVERSATION_THREAD_PREFIX, SidecarEventEnvelope};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// Event type that opens (or continues) a bot conversation.
pub const EVENT_MESSAGE_INBOUND: &str = "message.inbound";
/// Event type that upgrades an outbound receipt to `UpstreamConfirmed`; never opens a turn.
pub const EVENT_DELIVERY_CONFIRMED: &str = "delivery.confirmed";

pub const MAX_SENDER_ID_LEN: usize = 256;
pub const MAX_CONVERSATION_ID_LEN: usize = 256;
pub const MAX_EVENT_TYPE_LEN: usize = 64;
pub const MAX_EVENT_ID_KEY_LEN: usize = 128;
pub const MAX_EXTERNAL_MESSAGE_ID_LEN: usize = 128;
pub const MAX_INBOUND_TEXT_BYTES: usize = 64 * 1024;
const MAX_ATTACHMENT_NOTICES: usize = 10;

/// What one sidecar event asks the host to do, after parsing (before the sender policy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidecarEventKind {
    Message(InboundMessage),
    DeliveryConfirmed(DeliveryConfirmation),
    /// Any other well-formed event type, handed to the app event sink.
    App {
        sender_id: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundMessage {
    pub sender_id: String,
    pub sender_name: Option<String>,
    pub platform_name: Option<String>,
    pub conversation_id: Option<String>,
    pub room_name: Option<String>,
    pub is_direct_message: Option<bool>,
    pub text: String,
    /// `(name, mime type)` of attachments the event listed; never downloaded.
    pub attachments: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryConfirmation {
    pub request_id: String,
    pub sender_id: Option<String>,
    pub external_message_id: Option<String>,
}

/// The restart-durable dedup key of an event. Uses the sidecar's SSE event id when it is a short
/// printable id, else a SHA-256 over the slot, the event type and the canonical JSON payload.
/// The host-generated `received_at_ms` never takes part, so a redelivered event maps to the
/// same key after any restart.
pub fn dedup_key(envelope: &SidecarEventEnvelope) -> String {
    if let Some(id) = envelope.event_id.as_deref().filter(|id| !id.is_empty()) {
        if is_printable_ascii(id, MAX_EVENT_ID_KEY_LEN) {
            return format!("evt:{id}");
        }
        // A long or unusual id still names the event: hash the id itself, never the payload.
        return format!(
            "evth:{}",
            goat2_host_kit::primitives::sha256_hex(id.as_bytes())
        );
    }
    let mut hasher = Sha256::new();
    hasher.update(envelope.slot_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(envelope.event_type.as_bytes());
    hasher.update([0u8]);
    hasher.update(canonical_json(&envelope.payload).as_bytes());
    format!("sha256:{}", hex(&hasher.finalize()))
}

/// JSON with object keys sorted at every depth, independent of serde_json's map ordering feature.
pub fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                if let Some(v) = map.get(key) {
                    write_canonical(v, out);
                }
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// Fail-closed sender policy shared by message and non-message events: a non-empty allowlist must
/// name the sender; an empty allowlist rejects every sender unless `open_dm` is on.
pub fn sender_allowed(allowed_sender_ids: &[String], open_dm: bool, sender: Option<&str>) -> bool {
    if allowed_sender_ids.is_empty() {
        return open_dm;
    }
    sender.is_some_and(|s| allowed_sender_ids.iter().any(|a| a == s))
}

/// Whether `event_type` is a well-formed dotted name (`segment.segment`, lowercase ASCII).
pub fn is_valid_event_type(event_type: &str) -> bool {
    if event_type.is_empty() || event_type.len() > MAX_EVENT_TYPE_LEN {
        return false;
    }
    let mut segments = 0;
    for segment in event_type.split('.') {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !first.is_ascii_lowercase()
            || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            return false;
        }
        segments += 1;
    }
    segments >= 2
}

/// Parses an event into what it asks for, or a short rejection reason.
pub fn classify(envelope: &SidecarEventEnvelope) -> Result<SidecarEventKind, &'static str> {
    if !is_valid_event_type(&envelope.event_type) {
        return Err("malformed event type");
    }
    let payload = envelope.payload.as_object();
    let sender = payload.and_then(|p| p.get("senderId"));
    let sender_id = match sender {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if is_clean_id(s, MAX_SENDER_ID_LEN) => Some(s.clone()),
        Some(_) => return Err("malformed senderId"),
    };
    match envelope.event_type.as_str() {
        EVENT_MESSAGE_INBOUND => {
            let payload = payload.ok_or("message payload must be an object")?;
            let sender_id = sender_id.ok_or("message without senderId")?;
            let text = match payload.get("text") {
                Some(Value::String(t)) if t.len() <= MAX_INBOUND_TEXT_BYTES => t.clone(),
                Some(Value::String(_)) => return Err("message text too long"),
                None | Some(Value::Null) => String::new(),
                Some(_) => return Err("malformed message text"),
            };
            let conversation_id = match payload.get("conversationId") {
                None | Some(Value::Null) => None,
                Some(Value::String(c)) if is_clean_id(c, MAX_CONVERSATION_ID_LEN) => {
                    Some(c.clone())
                }
                Some(_) => return Err("malformed conversationId"),
            };
            let opt_label = |keys: &[&str]| -> Option<String> {
                keys.iter().find_map(|key| {
                    payload
                        .get(*key)
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| goat2_contracts::text::clamp_chars(s, 128))
                })
            };
            let sender_name = opt_label(&["senderName", "userName", "username"]);
            let platform_name = opt_label(&["platform", "platformName"]);
            let room_name = opt_label(&["roomName", "conversationName", "channelName"]);
            let is_direct_message = payload.get("isDirectMessage").and_then(Value::as_bool);
            let attachments = parse_attachments(payload.get("attachments"));
            if text.trim().is_empty() && attachments.is_empty() {
                return Err("empty message");
            }
            Ok(SidecarEventKind::Message(InboundMessage {
                sender_id,
                sender_name,
                platform_name,
                conversation_id,
                room_name,
                is_direct_message,
                text,
                attachments,
            }))
        }
        EVENT_DELIVERY_CONFIRMED => {
            let payload = payload.ok_or("confirmation payload must be an object")?;
            let request_id = match payload.get("requestId") {
                Some(Value::String(r)) if is_printable_ascii(r, 128) => r.clone(),
                _ => return Err("confirmation without requestId"),
            };
            Ok(SidecarEventKind::DeliveryConfirmed(DeliveryConfirmation {
                request_id,
                sender_id,
                external_message_id: allowlisted_external_message_id(
                    payload.get("externalMessageId"),
                ),
            }))
        }
        _ => Ok(SidecarEventKind::App { sender_id }),
    }
}

fn parse_attachments(raw: Option<&Value>) -> Vec<(String, String)> {
    let Some(Value::Array(items)) = raw else {
        return Vec::new();
    };
    items
        .iter()
        .take(MAX_ATTACHMENT_NOTICES)
        .filter_map(Value::as_object)
        .map(|a| {
            let field = |k: &str| {
                a.get(k)
                    .and_then(Value::as_str)
                    .filter(|s| is_clean_id(s, 128))
                    .unwrap_or("unknown")
                    .to_owned()
            };
            (field("name"), field("mimeType"))
        })
        .collect()
}

/// The host-built message text: the sidecar's text plus a notice for every listed attachment.
/// Attachments are never fetched; with `allow_attachments` off they are reported as dropped.
pub fn message_text_with_attachment_notices(msg: &InboundMessage, allow: bool) -> String {
    if msg.attachments.is_empty() {
        return msg.text.clone();
    }
    let mut out = msg.text.clone();
    for (name, mime) in &msg.attachments {
        if !out.is_empty() {
            out.push('\n');
        }
        if allow {
            out.push_str(&format!(
                "[attachment listed by the sidecar: {name} ({mime})]"
            ));
        } else {
            out.push_str(&format!(
                "[attachment {name} ({mime}) dropped: this sidecar slot does not allow attachments]"
            ));
        }
    }
    out
}

/// Opening marker prefix for untrusted external-app webhook/direct-chat payloads.
pub const UNTRUSTED_EXTERNAL_APP_MARKER: &str = "GOAT_UNTRUSTED_EXTERNAL_APP_DATA";

const UNTRUSTED_EXTERNAL_APP_NONCE_DOMAIN: &[u8] = b"goat2-untrusted-external-app-v1\0";

fn sanitize_external_app_source(source: &str) -> String {
    let clean: String = source
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '.' | ':' | '-'))
        .take(64)
        .collect();
    if clean.is_empty() {
        "external-app".to_owned()
    } else {
        clean
    }
}

fn replace_ascii_case_insensitive(input: &str, needle_lower: &str, replacement: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut pos = 0;
    while let Some(offset) = lower[pos..].find(needle_lower) {
        let at = pos + offset;
        out.push_str(&input[pos..at]);
        out.push_str(replacement);
        pos = at + needle_lower.len();
    }
    out.push_str(&input[pos..]);
    out
}

fn neutralize_external_app_role_syntax(text: &str) -> String {
    const MARKER: &str = "[PROMPT_INJECTION_DETECTED]";
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut next_gt = vec![None; bytes.len() + 1];
    let mut next_pipe_gt = vec![None; bytes.len() + 1];
    for at in (0..bytes.len()).rev() {
        next_gt[at] = if bytes[at] == b'>' {
            Some(at)
        } else {
            next_gt[at + 1]
        };
        next_pipe_gt[at] = if bytes[at..].starts_with(b"|>") {
            Some(at)
        } else {
            next_pipe_gt[at + 1]
        };
    }
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut start = 0;
    while i < bytes.len() {
        let rest = &bytes[i..];
        let literal = [
            b"begin_untrusted_tool_output".as_slice(),
            b"end_untrusted_tool_output".as_slice(),
        ]
        .iter()
        .find(|s| rest.starts_with(s))
        .map(|s| s.len());
        let span = if let Some(len) = literal {
            Some(len)
        } else if rest.starts_with(b"<|") {
            next_pipe_gt[i + 2].map(|p| p + 2 - i)
        } else if rest.starts_with(b"<") {
            let offset = if rest.starts_with(b"</") { 2 } else { 1 };
            let tag = &rest[offset..];
            if [
                "user",
                "assistant",
                "system",
                "developer",
                "tool",
                "goat",
                "goat_memory",
                "recalled_memories",
                "untrusted",
            ]
            .iter()
            .any(|s| tag.starts_with(s.as_bytes()))
            {
                next_gt[i].map(|p| p + 1 - i)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(len) = span {
            out.push_str(&text[start..i]);
            out.push_str(MARKER);
            i += len;
            start = i;
        } else {
            i += 1;
        }
    }
    out.push_str(&text[start..]);
    out
}

fn neutralize_external_app_headers(input: &str) -> String {
    input
        .split_inclusive('\n')
        .map(|line| {
            let prefix_len = line
                .bytes()
                .take_while(|b| *b == b' ' || *b == b'\t')
                .count();
            let rest = &line[prefix_len..];
            let lower = rest.to_ascii_lowercase();
            if [
                "[context",
                "[current message",
                "[replying to",
                "[system",
                "[goat:",
                "[quick message:",
            ]
            .iter()
            .any(|p| lower.starts_with(p))
            {
                format!("{}［{}", &line[..prefix_len], &rest[1..])
            } else {
                line.to_owned()
            }
        })
        .collect()
}

fn neutralize_external_app_attachment_tags(input: &str) -> String {
    let mut text = input.to_owned();
    for marker in ["attached-image", "attached-file", "attached-files"] {
        for open in [format!("</{marker}"), format!("<{marker}")] {
            let lower = text.to_ascii_lowercase();
            let mut out = String::with_capacity(text.len());
            let mut last = 0;
            for (at, _) in lower.match_indices(&open) {
                out.push_str(&text[last..at]);
                out.push('‹');
                out.push_str(&text[at + 1..at + open.len()]);
                last = at + open.len();
            }
            out.push_str(&text[last..]);
            text = out;
        }
    }
    text
}

/// Normalizes line breaks (`\r\n` / `\r` -> `\n`) and strips non-whitespace control characters
/// plus Unicode BiDi override/isolate controls so untrusted payloads cannot spoof line boundaries,
/// terminal escapes, or visual direction inside the external-app frame.
fn strip_untrusted_control_chars(input: &str) -> String {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    normalized
        .chars()
        .filter(|&c| {
            if c == '\n' || c == '\t' {
                return true;
            }
            if c.is_control() {
                return false;
            }
            !matches!(
                c,
                '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
        })
        .collect()
}

/// Wraps an untrusted direct-chat external-app payload in a non-spoofable nonce-delimited frame,
/// escaping/isolating any embedded delimiters, control characters, role-control syntax, attachment
/// tags, and host context markers before submission to an agent thread.
pub fn frame_untrusted_external_app_payload(source: &str, payload: &str) -> String {
    let clean_source = sanitize_external_app_source(source);
    let mut hasher = Sha256::new();
    hasher.update(UNTRUSTED_EXTERNAL_APP_NONCE_DOMAIN);
    hasher.update(clean_source.as_bytes());
    hasher.update([0u8]);
    hasher.update(payload.as_bytes());
    let nonce = hex(&hasher.finalize()[..6]);

    let cleaned = strip_untrusted_control_chars(payload);
    let cleaned = neutralize_external_app_role_syntax(&cleaned);
    let cleaned = neutralize_external_app_headers(&cleaned);
    let cleaned = neutralize_external_app_attachment_tags(&cleaned);
    let cleaned = replace_ascii_case_insensitive(&cleaned, "goat-context:", "goat_context:");
    let cleaned = replace_ascii_case_insensitive(&cleaned, "t3-context:", "t3_context:");
    let cleaned = replace_ascii_case_insensitive(
        &cleaned,
        "goat_untrusted_external_app_data",
        "GOAT-UNTRUSTED-EXTERNAL-APP-DATA",
    );
    let cleaned = cleaned.replace("<<<", "‹‹‹").replace(">>>", "›››");
    format!(
        "<<<{UNTRUSTED_EXTERNAL_APP_MARKER} source={clean_source} nonce={nonce}\n{cleaned}\n{UNTRUSTED_EXTERNAL_APP_MARKER} nonce={nonce}>>>"
    )
}

/// Conversation key of a message: the sidecar's conversation id, else a direct conversation with
/// the sender.
pub fn conversation_key(msg: &InboundMessage) -> String {
    match &msg.conversation_id {
        Some(c) => format!("conv:{c}"),
        None => format!("dm:{}", msg.sender_id),
    }
}

/// Stable bot thread id of one slot conversation on one endpoint with one bot (`thr_sidecar_<slot>_<hash>`). The
/// bot is part of the key: after the owner points the slot at another bot, the conversation
/// continues in a new thread of that bot, never in the old bot's thread.
pub fn conversation_thread_id(
    slot_id: &str,
    endpoint: &str,
    bot_key: &str,
    conversation_key: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(slot_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(endpoint.as_bytes());
    hasher.update([0u8]);
    hasher.update(bot_key.as_bytes());
    hasher.update([0u8]);
    hasher.update(conversation_key.as_bytes());
    let digest = hex(&hasher.finalize());
    format!(
        "{SIDECAR_CONVERSATION_THREAD_PREFIX}{slot_id}_{}",
        &digest[..24]
    )
}

/// Deterministic outbound request id: SHA-256 over thread id, run id and reply sequence, so every
/// retry of one reply carries the same id and the sidecar can drop duplicates.
pub fn outbound_request_id(thread_id: &str, run_id: &str, reply_seq: u64) -> String {
    let mut hasher = Sha256::new();
    hasher.update(thread_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(run_id.as_bytes());
    hasher.update([0u8]);
    hasher.update(reply_seq.to_string().as_bytes());
    hex(&hasher.finalize())
}

/// The only fields the host keeps from a sidecar acknowledgement body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllowlistedAck {
    pub accepted: Option<bool>,
    pub external_message_id: Option<String>,
}

/// Extracts `accepted` (bool) and `externalMessageId` (<= 128 printable ASCII) from an ack body.
/// Everything else in the body is dropped and never persisted.
pub fn allowlisted_ack(body: Option<&Value>) -> AllowlistedAck {
    let Some(obj) = body.and_then(Value::as_object) else {
        return AllowlistedAck::default();
    };
    AllowlistedAck {
        accepted: obj.get("accepted").and_then(Value::as_bool),
        external_message_id: allowlisted_external_message_id(obj.get("externalMessageId")),
    }
}

fn allowlisted_external_message_id(raw: Option<&Value>) -> Option<String> {
    raw.and_then(Value::as_str)
        .filter(|s| is_printable_ascii(s, MAX_EXTERNAL_MESSAGE_ID_LEN))
        .map(str::to_owned)
}

fn is_printable_ascii(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// A non-empty id without control or line-separator characters, at most `max` bytes.
pub fn is_clean_id(s: &str, max: usize) -> bool {
    !s.trim().is_empty()
        && s.len() <= max
        && !s
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

pub use goat2_host_kit::primitives::hex_encode as hex;
