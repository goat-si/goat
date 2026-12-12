//! `goat2 connect join-qr`: a headless machine (reached over SSH, no GOAT window) that waits for the owner's approval
//! to join the mesh shows what the window shows (#5402): the `goat2-approve:mesh/v1` QR to scan with the GOAT app on a
//! phone already in the mesh, the six-digit code to type there, and when the QR expires.
//!
//! The six-digit code is a verification secret for the requesting screen: never in the QR, never in logs. Only a person
//! at the terminal gets it (not `--json`, stdin and stderr both terminals: the rule of `goat2 ssh add`'s trust prompt),
//! on stderr; without one the command changes nothing and shows nothing. The outcome on stdout carries the state, never
//! the code or the challenge, and every failure is a fixed message (Pen's error text is never passed on). A missing,
//! expired or nearly expired QR is replaced once through Pen `account.join.qr.refresh`, which rotates the challenge,
//! the request id, the expiry and the code together: the new QR is taken from that reply alone.

use std::io::Write;

use serde_json::{Value, json};

use super::pen_control::{PenControlError, PenControlTransport};
use crate::cli::CliOutcome;
use crate::qr::{Ecc, QrCode};

/// A QR with this little time left is replaced first (the window offers a new one at the same point).
const REFRESH_LEFT_MS: i64 = 25_000;
/// The longest QR life the app accepts (`MESH_JOIN_QR_MAX_TTL_SEC` in `packages/shared/src/qrApproval.ts`).
const MAX_TTL_SEC: i64 = 120;
/// Light modules around the symbol (the QR standard's quiet zone).
const QUIET_ZONE: usize = 4;

/// What the terminal shows for one pending approval.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Approval {
    pub(crate) uri: String,
    pub(crate) code: String,
    pub(crate) expires_at_ms: i64,
}

/// The `meshJoin` object of a Pen `account.status` reply (a refresh answers the object itself).
fn mesh_join(reply: &Value) -> Option<&Value> {
    reply
        .get("meshJoin")
        .or_else(|| reply.get("account").and_then(|a| a.get("meshJoin")))
        .filter(|v| v.is_object())
}

/// The host's `clean_str` (`crates/goat2-host-ws/src/account_status_http.rs`): trimmed, non-empty, at most `max`
/// bytes, no control characters. The window reads `meshJoin` after it.
fn clean(value: Option<&Value>, max: usize) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
}

/// The first of `keys` that is present, cleaned (`extract_mesh_join` reads `a`, else `b`).
fn first<'a>(object: &'a Value, keys: &[&str], max: usize) -> Option<&'a str> {
    clean(keys.iter().find_map(|k| object.get(*k)), max)
}

fn base64url(s: &str, len: std::ops::RangeInclusive<usize>) -> bool {
    len.contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// `SAFE_ID_PATTERN`: the same text after `encodeURIComponent`, so the URI needs no escaping.
fn safe_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Six digits, spaces allowed between them (`123 456`).
fn six_digits(s: &str) -> Option<String> {
    let digits: String = s.chars().filter(|c| *c != ' ').collect();
    (digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// The approval the window would show for this `meshJoin` at `now_ms` (`buildSafeMeshJoinQrUri` in
/// `apps/web/src/auth/AccountMeshJoinPanel.tsx` with `buildMeshJoinQrUri`'s checks): None unless it waits for approval
/// with every field valid, a QR that has not expired and lives at most [MAX_TTL_SEC], and a six-digit code. The
/// account id the window also wants is not read: the URI does not carry it, the phone does not check it, and Pen's
/// `meshJoin` never holds it (`account.status` puts it beside `meshJoin`).
pub(crate) fn approval(mesh_join: &Value, now_ms: i64) -> Option<Approval> {
    if first(mesh_join, &["state"], 48) != Some("pending_approval") {
        return None;
    }
    let challenge = first(mesh_join, &["qrChallenge"], 128).filter(|s| base64url(s, 22..=22))?;
    let key_hash = first(mesh_join, &["qrPubKeyHash", "devicePubKeyHash"], 64)
        .filter(|s| base64url(s, 43..=43))?;
    let mesh = first(mesh_join, &["targetMeshId"], 64).filter(|s| safe_id(s))?;
    let request =
        first(mesh_join, &["qrRequestId", "requestId"], 64).filter(|s| base64url(s, 12..=64))?;
    // `qrApproverNodeId ?? approverNodeId` (each cleaned), else `queuedBy`, else the mesh id.
    let approver = clean(mesh_join.get("qrApproverNodeId"), 128)
        .or_else(|| clean(mesh_join.get("approverNodeId"), 128))
        .filter(|s| safe_id(s))
        .or_else(|| clean(mesh_join.get("queuedBy"), 128).filter(|s| safe_id(s)))
        .unwrap_or(mesh);
    let expires_at_ms = mesh_join
        .get("qrExpiresAt")
        .or_else(|| mesh_join.get("qrExpiresAtMs"))
        .and_then(Value::as_i64)?;
    let exp_sec = expires_at_ms.div_euclid(1000);
    if !(1..=MAX_TTL_SEC).contains(&(exp_sec - now_ms.div_euclid(1000))) {
        return None;
    }
    let code = six_digits(first(mesh_join, &["qrVerifyCode"], 16)?)?;
    Some(Approval {
        uri: format!(
            "goat2-approve:mesh/v1?c={challenge}&p={key_hash}&m={mesh}&a={approver}&r={request}&e={exp_sec}"
        ),
        code,
        expires_at_ms,
    })
}

/// The QR, the code and the time left, for the person's terminal only.
pub(crate) fn terminal_text(approval: &Approval, now_ms: i64) -> Option<String> {
    let qr = QrCode::encode_bytes(approval.uri.as_bytes(), Ecc::Medium).ok()?;
    // Whole seconds rounded up, as the window counts down.
    let left = ((approval.expires_at_ms - now_ms).max(0) + 999) / 1000;
    Some(format!(
        "Approve this computer from a phone in your mesh: open the GOAT app, scan this QR and type the code.\n\n{}\nCode: {} {}   (expires in {}:{:02})\nType it only into your own GOAT app. Anyone who can see or record this terminal (a shared screen, a session log) can read it.\n",
        qr.to_terminal(QUIET_ZONE),
        &approval.code[..3],
        &approval.code[3..],
        left / 60,
        left % 60,
    ))
}

/// A fixed message for each failure: Pen's own text is never passed on (it could hold the code or the challenge).
fn pen_failure(err: &PenControlError, refreshing: bool) -> CliOutcome {
    let (code, message) = match err {
        PenControlError::NotRunning(_) => (
            "pen_not_running",
            "Pen is not running on this machine. Start GOAT on it (or goat2-host serve) and try again.",
        ),
        PenControlError::UnsupportedOp(_) => (
            "unsupported_daemon_op",
            "The Pen running on this machine cannot show a join approval QR. Update GOAT on this machine.",
        ),
        PenControlError::Transport(_) => (
            "pen_transport_error",
            "Pen did not answer in time. Try again.",
        ),
        PenControlError::Refused(reason) if refreshing && reason.contains("qr_rate_limited") => (
            "join_qr_rate_limited",
            "Too many approval QRs in a short time. Wait a few minutes, then run goat2 connect join-qr again.",
        ),
        PenControlError::Refused(_) if refreshing => (
            "join_qr_refresh_refused",
            "Pen did not make a new approval QR; this machine may no longer wait for approval. Run goat2 connect status.",
        ),
        PenControlError::Refused(_) => (
            "pen_refused",
            "Pen did not report this machine's join state. Run goat2 connect status.",
        ),
    };
    CliOutcome::error(code, message)
}

/// Whether the code may be written to this process's terminal: not `--json`, stdin and stderr both terminals (the rule
/// of `goat2 ssh add`'s trust prompt), and no GOAT thread marker (`THREAD_CREDENTIAL_ENV_VARS`). The marker check only
/// says "a GOAT thread's marker is still set here": Codex puts `GOAT_THREAD_ID` back on its shell commands, which may run
/// in a pseudo-terminal, while the other engines strip the markers and run their commands with piped stdin and stderr,
/// so the terminal check refuses those. A shell with no marker is not thereby known to be a person: an agent that opens
/// its own pseudo-terminal elsewhere (an `ssh -t` to this machine) passes, which is why the guidance names no command.
pub(crate) fn person_at_terminal(
    json: bool,
    stdin_terminal: bool,
    stderr_terminal: bool,
    env: impl Fn(&str) -> Option<std::ffi::OsString>,
) -> bool {
    !json
        && stdin_terminal
        && stderr_terminal
        && crate::cli::domains::auth_cmd::detect_thread_env_var(env).is_none()
}

/// Only a missing, expired or nearly expired QR is replaced: a refresh rotates the challenge on the owner's side, so a
/// fault a new QR cannot fix is reported instead.
fn needs_new_qr(mesh_join: Option<&Value>, now_ms: i64) -> bool {
    let Some(mj) = mesh_join else { return true };
    let expires_at = mj
        .get("qrExpiresAt")
        .or_else(|| mj.get("qrExpiresAtMs"))
        .and_then(Value::as_i64);
    first(mj, &["qrChallenge"], 128).is_none()
        || expires_at.is_none_or(|at| at - now_ms <= REFRESH_LEFT_MS)
}

/// Runs `goat2 connect join-qr`. `terminal` is the person's terminal (see [person_at_terminal]), the one place the
/// code is written (None: nothing is refreshed or shown); `now_ms` reads the clock.
pub(crate) async fn execute_join_qr(
    transport: &dyn PenControlTransport,
    terminal: Option<&mut (dyn Write + Send)>,
    now_ms: &(dyn Fn() -> i64 + Sync),
) -> CliOutcome {
    let status = match transport.call(json!({ "op": "account.status" })).await {
        Ok(v) => v,
        Err(err) => return pen_failure(&err, false),
    };
    let state = match mesh_join(&status) {
        None => "none",
        Some(mj) => first(mj, &["state"], 48)
            .filter(|s| s.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'))
            .unwrap_or("unknown"),
    };
    if state != "pending_approval" {
        return CliOutcome::Applied(json!({ "state": state, "shownOnTerminal": false }));
    }
    let Some(terminal) = terminal else {
        return CliOutcome::Applied(json!({ "state": state, "shownOnTerminal": false }));
    };
    let fresh_enough = |a: &Approval| a.expires_at_ms - now_ms() > REFRESH_LEFT_MS;
    let current = mesh_join(&status);
    let shown = if needs_new_qr(current, now_ms()) {
        // A refresh can wait up to a minute for the owner's machine.
        let _ = terminal
            .write_all(b"Asking for a new approval QR...\n")
            .and_then(|()| terminal.flush());
        let refreshed = match transport
            .call(json!({ "op": "account.join.qr.refresh" }))
            .await
        {
            Ok(v) => v,
            Err(err) => return pen_failure(&err, true),
        };
        let fresh = mesh_join(&refreshed).unwrap_or(&refreshed);
        approval(fresh, now_ms()).filter(fresh_enough)
    } else {
        current.and_then(|mj| approval(mj, now_ms()))
    };
    let Some(shown) = shown else {
        return CliOutcome::error(
            "join_qr_unavailable",
            "This machine waits for approval, but Pen gave no usable approval QR. Try again in a moment.",
        );
    };
    let on_terminal = terminal_text(&shown, now_ms()).is_some_and(|text| {
        terminal
            .write_all(text.as_bytes())
            .and_then(|()| terminal.flush())
            .is_ok()
    });
    CliOutcome::Applied(json!({
        "state": "pending_approval",
        "expiresAt": shown.expires_at_ms,
        "shownOnTerminal": on_terminal,
    }))
}

#[cfg(test)]
#[path = "join_qr_tests.rs"]
mod tests;
