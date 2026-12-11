//! Sending frames: serialization, the frame size cap and its refusals, errors and bad-frame answers.

use super::*;

pub(super) fn send(tx: &Tx, frame: impl serde::Serialize) {
    let Ok(text) = serde_json::to_string(&frame) else {
        // Never the frame content (it can hold sign-in links): only that it was dropped.
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    send_text(tx, text);
}

/// A live frame larger than one flush piece (a big log line) goes out whole, like a large
/// text flush, while the queue is under half the cap; otherwise through the capped sender. So a
/// client that keeps up is not reset by one large line (perf review r5 P3).
pub(super) fn send_whole_if_large(tx: &Tx, full: &Tx, frame: impl serde::Serialize) {
    let Ok(text) = serde_json::to_string(&frame) else {
        tracing::error!("a frame failed to serialize and was not sent");
        return;
    };
    send_text_whole_if_large(tx, full, text);
}

/// [send_whole_if_large] for a frame already serialized.
pub(super) fn send_text_whole_if_large(tx: &Tx, full: &Tx, text: String) {
    if text.len() > FLUSH_PIECE_BYTES && !tx.behind() && tx.has_burst_room() {
        send_text(full, text);
        tx.burst_done();
    } else {
        send_text(tx, text);
    }
}

pub(super) fn send_text(tx: &Tx, text: String) {
    // C5-28: a frame over the cap becomes its refusal before the queue sees it, so the
    // subscription queue's overflow drop below never swallows it (and the queue never holds it).
    enqueue(tx, Outgoing::text(within_frame_cap(text)));
}

/// Puts a frame within [limits::HOST_FRAME_MAX_BYTES] on the queue, or drops it on a
/// subscription's sender over the cap ([Tx::for_subscription]).
pub(super) fn enqueue(tx: &Tx, mut out: Outgoing) {
    out.live = tx.live.clone();
    // A subscription already replaced or unsubscribed (its task not yet stopped) queues nothing.
    if out.retired() {
        return;
    }
    let len = out.len();
    if let Some(dropped) = &tx.dropped
        && (dropped.load(Ordering::SeqCst)
            || tx.queued.load(Ordering::SeqCst) + len > tx.cap.saturating_add(tx.unread_burst()))
    {
        dropped.store(true, Ordering::SeqCst);
        return;
    }
    tx.queued.fetch_add(len, Ordering::SeqCst);
    tx.enqueued.fetch_add(len as u64, Ordering::SeqCst);
    if tx.inner.send(out).is_err() {
        tx.queued.fetch_sub(len, Ordering::SeqCst);
        tx.sent.fetch_add(len as u64, Ordering::SeqCst);
    }
}

/// `code` of the `error` frame, and `reason` of the `command_result`, that replace a frame over
/// [limits::HOST_FRAME_MAX_BYTES] (C5-28).
pub(super) const PAYLOAD_TOO_LARGE: &str = "payload_too_large";
/// Fixed text of a refused subscription or connection frame (never its size or content).
pub(super) const FRAME_TOO_LARGE: &str =
    "this frame was larger than the host sends and was not sent";
/// Fixed text of a refused answer to a request.
pub(super) const ANSWER_TOO_LARGE: &str =
    "the answer was larger than the host sends and was not sent; narrow the request";

/// The ids of an outgoing frame, read from its text only when it is over the cap: every other
/// field is skipped without being kept.
#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct FrameIds {
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
    pub(super) sub_id: Option<String>,
    pub(super) req_id: Option<String>,
}

/// C5-28 backstop on each frame's text where it enters a host socket's outgoing path, so every
/// producer is covered and nothing is serialized twice: [send_text], which every queued frame of
/// the UI connection and of the peer router ([peer]) goes through, before its queue's overflow
/// decision; and the UI connection's writer for the terminal and terminal/files channels, which
/// do not use that queue. A frame within [limits::HOST_FRAME_MAX_BYTES] goes on as it is; a
/// larger one is never cut and goes on as its refusal ([over_cap_refusal]). Inbox parts never
/// reach this over the cap: their producer applies the same refusal first and ends the
/// subscription (C5-28 rule 4, [inbox]).
pub(super) fn within_frame_cap(text: String) -> String {
    if text.len() <= limits::HOST_FRAME_MAX_BYTES {
        return text;
    }
    let bytes = text.len();
    // A host frame is always a JSON object with string ids; anything else is refused without ids.
    let ids: FrameIds = serde_json::from_str(&text).unwrap_or_default();
    drop(text);
    let refusal = over_cap_refusal(ids.kind.as_deref(), bytes, ids.sub_id, ids.req_id);
    serde_json::to_string(&refusal).expect("a refusal frame serializes")
}

/// The frame that replaces one of `bytes` over [limits::HOST_FRAME_MAX_BYTES] (C5-28), logged at
/// warn with the frame type, its size and its ids only:
/// - `command_result`: the same `reqId` answered `resource_exhausted` / `payload_too_large`;
/// - a subscription frame: `error` `payload_too_large` for its `subId`; the subscription stays
///   open and its next frames go out;
/// - another answer to a request (`page`, `vcs_diff`, ...): `error` `payload_too_large` with its
///   `reqId`, as those requests are refused today;
/// - a frame with neither id: `error` `payload_too_large` without ids; the connection stays open.
pub(super) fn over_cap_refusal(
    kind: Option<&str>,
    bytes: usize,
    sub_id: Option<String>,
    req_id: Option<String>,
) -> HostFrame {
    let frame_type = kind
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .unwrap_or("unknown");
    #[cfg(test)]
    super::tests::OVER_CAP_WARNINGS.with(|n| n.set(n.get() + 1));
    tracing::warn!(
        frame_type = %frame_type,
        bytes,
        cap = limits::HOST_FRAME_MAX_BYTES,
        sub_id = ?sub_id.as_deref(),
        req_id = ?req_id.as_deref(),
        "a frame over the host frame cap was not sent (C5-28)"
    );
    match (frame_type, sub_id, req_id) {
        ("command_result", _, Some(req_id)) => HostFrame::command_err(
            req_id,
            goat2_contracts::CommandError {
                code: goat2_contracts::AgentSurfaceErrorCode::ResourceExhausted,
                reason: PAYLOAD_TOO_LARGE.into(),
                message: ANSWER_TOO_LARGE.into(),
                retryable: false,
                details: None,
            },
        ),
        (_, Some(sub_id), _) => HostFrame::Error {
            sub_id: Some(sub_id),
            req_id: None,
            code: PAYLOAD_TOO_LARGE.into(),
            message: FRAME_TOO_LARGE.into(),
        },
        (_, None, Some(req_id)) => HostFrame::Error {
            sub_id: None,
            req_id: Some(req_id),
            code: PAYLOAD_TOO_LARGE.into(),
            message: ANSWER_TOO_LARGE.into(),
        },
        (_, None, None) => HostFrame::Error {
            sub_id: None,
            req_id: None,
            code: PAYLOAD_TOO_LARGE.into(),
            message: FRAME_TOO_LARGE.into(),
        },
    }
}
pub(super) fn extract_client_frame_id(value: &Value, key: &str) -> Option<String> {
    let id = value.get(key)?.as_str()?;
    if id.is_empty()
        || id.encode_utf16().count() > goat2_contracts::limits::CLIENT_FRAME_ID_MAX_UTF16
    {
        return None;
    }
    Some(id.to_owned())
}

pub(super) fn error(
    tx: &Tx,
    sub_id: Option<String>,
    req_id: Option<String>,
    code: &str,
    message: impl ToString,
) {
    send(
        tx,
        HostFrame::Error {
            sub_id,
            req_id,
            code: code.into(),
            message: message.to_string(),
        },
    );
}
/// The bad_frame message for a frame that failed to parse or decode. serde's own text can quote
/// the offending input (`invalid type: string "..."`), and a frame can carry secrets (credentials in
/// provider_auth_respond, message text), so the reply names only the position or the frame type.
// Only classify a path length error as a command refusal if the rest of the frame decodes. This
// preserves the normal bad_frame path for malformed requests and never includes the input in reply.
pub(super) fn overlong_worktree_path(value: &Value) -> Option<String> {
    let key = match value.get("type")?.as_str()? {
        "list_worktrees" => "repo",
        "remove_worktree" => "path",
        _ => return None,
    };
    let raw = value.get(key)?.as_str()?;
    let path = goat2_contracts::ProjectText::parse(raw).ok()?;
    if path.as_str().encode_utf16().count() <= 4096 {
        return None;
    }
    let mut checked = value.clone();
    checked[key] = Value::String("/worktree".into());
    let frame: ClientFrame = serde_json::from_value(checked).ok()?;
    if !matches!(
        frame,
        ClientFrame::ListWorktrees { .. } | ClientFrame::RemoveWorktree { .. }
    ) {
        return None;
    }
    value.get("reqId")?.as_str().map(str::to_owned)
}

/// A `send_input` whose only fault is a `mode` this build does not know (P0 2026-12-03: an
/// unknown mode once reached the store and fenced the thread). Answered as that command's
/// `invalid_params` refusal, since a bad_frame carries no reqId and the sender would never hear
/// back. As [overlong_worktree_path], only when the rest of the frame decodes; the reply never
/// quotes the mode.
pub(super) fn unknown_send_mode(value: &Value) -> Option<String> {
    if value.get("type")?.as_str()? != "send_input" {
        return None;
    }
    let mode = value.get("mode")?;
    if serde_json::from_value::<goat2_contracts::InputModeKnown>(mode.clone()).is_ok() {
        return None;
    }
    let mut checked = value.clone();
    checked["mode"] = Value::String("followup".into());
    let frame: ClientFrame = serde_json::from_value(checked).ok()?;
    if !matches!(frame, ClientFrame::SendInput { .. }) {
        return None;
    }
    value.get("reqId")?.as_str().map(str::to_owned)
}

/// The refusal [unknown_send_mode] answers with.
pub(crate) const UNKNOWN_SEND_MODE: &str =
    "mode must be one of steer, followup, collect or interrupt";

pub(super) fn bad_frame_message(
    value: Option<&Value>,
    parse: Option<&serde_json::Error>,
) -> String {
    if let Some(e) = parse {
        return format!(
            "the frame is not valid JSON (line {}, column {})",
            e.line(),
            e.column()
        );
    }
    let tag = value
        .and_then(|v| v.get("type"))
        .and_then(Value::as_str)
        .filter(|t| {
            !t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        });
    match tag {
        Some(tag) => format!("not a valid {tag} frame"),
        None => "not a valid client frame".into(),
    }
}
