//! Paired-phone authorization denial responses.

use super::*;

/// Denies a raw pre-decode frame (such as `desktop_screen_attach`) on a phone connection.
pub(in crate::ws) fn deny_raw_frame(tx: &Tx, value: &serde_json::Value) {
    let req_id = value
        .get("reqId")
        .and_then(serde_json::Value::as_str)
        .filter(|r| !r.is_empty() && r.encode_utf16().count() <= 256)
        .map(str::to_owned);
    let sub_id = value
        .get("subId")
        .and_then(serde_json::Value::as_str)
        .filter(|s| !s.is_empty() && s.encode_utf16().count() <= 256)
        .map(str::to_owned);
    error(
        tx,
        sub_id,
        req_id,
        "not_authorized",
        "this frame is not allowed on a phone connection",
    );
}

/// Denies a decoded [ClientFrame] that is not authorized on a phone connection.
pub(in crate::ws) fn deny_frame(
    tx: &Tx,
    frame: &ClientFrame,
    req_id: Option<String>,
    sub_id: Option<String>,
) {
    if crate::api::is_command(frame)
        && let Some(req_id) = req_id
    {
        send(
            tx,
            HostFrame::command_err(
                req_id,
                CommandError {
                    code: AgentSurfaceErrorCode::PermissionDenied,
                    reason: "not_authorized".into(),
                    message: "this command is not allowed on a phone connection".into(),
                    retryable: false,
                    details: None,
                },
            ),
        );
        return;
    }
    error(
        tx,
        sub_id,
        req_id,
        "not_authorized",
        "this frame is not allowed on a phone connection",
    );
}
