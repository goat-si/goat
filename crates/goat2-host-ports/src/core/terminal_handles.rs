//! Signed handles, ownership checks, error mapping and output capping of the MCP `terminal.*` calls
//! (moved from goat2-host-core `core/mcp_terminal.rs`, host free). The handlers stay in core.

use std::collections::BTreeMap;
use std::path::Path;

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::terminal::{HcError, TerminalError, TerminalInfo};

type HmacSha256 = Hmac<Sha256>;

const MAX_HANDLE_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalToken {
    pub thread_id: String,
    pub terminal_id: String,
    pub generation: u64,
    pub owner: String,
    pub root: String,
    pub mutable: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<u64>,
}

pub struct TerminalPermit {
    pub owner: String,
    pub root: String,
    pub env: BTreeMap<String, String>,
}

pub fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

pub fn denied(message: impl Into<String>) -> SurfaceResult {
    err(ErrorCode::PermissionDenied, "capability_denied", message)
}

pub fn invalid(message: impl Into<String>) -> SurfaceResult {
    err(ErrorCode::InvalidRequest, "invalid_request", message)
}

pub fn issue_token(secret: &[u8; 32], token: &TerminalToken) -> String {
    let payload = serde_json::to_vec(token).expect("terminal token json");
    let body = URL_SAFE_NO_PAD.encode(&payload);
    let mut mac = HmacSha256::new_from_slice(secret).expect("hmac key");
    mac.update(body.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    format!("{body}.{sig}")
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP answer type, built once per request
pub fn read_token(secret: &[u8; 32], raw: &str) -> Result<TerminalToken, SurfaceResult> {
    let bad = || {
        invalid(
            "The terminal handle or cursor is invalid or expired. Obtain a fresh handle with terminal.list.",
        )
    };
    if raw.is_empty() || raw.len() > MAX_HANDLE_BYTES {
        return Err(bad());
    }
    let mut parts = raw.split('.');
    let (Some(body), Some(sig), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(bad());
    };
    if body.is_empty() || sig.is_empty() {
        return Err(bad());
    }
    let sig_bytes = URL_SAFE_NO_PAD.decode(sig).map_err(|_| bad())?;
    let mut mac = HmacSha256::new_from_slice(secret).expect("hmac key");
    mac.update(body.as_bytes());
    mac.verify_slice(&sig_bytes).map_err(|_| bad())?;
    let json_bytes = URL_SAFE_NO_PAD.decode(body).map_err(|_| bad())?;
    serde_json::from_slice(&json_bytes).map_err(|_| bad())
}

/// The terminal a handle was just issued for, with its generation. Only for this host's own answer: the signature is
/// not checked, so a handle from a caller goes through [read_token].
pub fn issued_terminal(handle: &str) -> Option<(String, u64)> {
    let body = URL_SAFE_NO_PAD.decode(handle.split('.').next()?).ok()?;
    let token: TerminalToken = serde_json::from_slice(&body).ok()?;
    Some((token.terminal_id, token.generation))
}

fn paths_match(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    match (
        std::fs::canonicalize(Path::new(a)),
        std::fs::canonicalize(Path::new(b)),
    ) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP answer type, built once per request
pub fn check_token_binding(
    caller: &Caller,
    permit: &TerminalPermit,
    token: &TerminalToken,
) -> Result<(), SurfaceResult> {
    if token.thread_id == caller.thread_id.as_str()
        && token.owner == permit.owner
        && paths_match(&token.root, &permit.root)
    {
        Ok(())
    } else {
        Err(denied(
            "This terminal handle belongs to another opener, binding or workspace.",
        ))
    }
}

pub fn is_agent_owned(info: &TerminalInfo, caller: &Caller, permit: &TerminalPermit) -> bool {
    !info.is_tui
        && info.thread_id == caller.thread_id.as_str()
        && info.agent_owner.as_deref() == Some(permit.owner.as_str())
        && paths_match(&info.cwd, &permit.root)
}

pub fn terminal_status(info: &TerminalInfo) -> &'static str {
    if info.live {
        "running"
    } else if info.reason.as_deref() == Some("error") {
        "error"
    } else {
        "exited"
    }
}

pub fn map_terminal_error(error: TerminalError) -> SurfaceResult {
    use TerminalError as E;
    match error {
        E::BrainDeadline => crate::bot::brain_fence::deadline_refusal(),
        E::Core(HcError::BrainDeadline) => crate::bot::brain_fence::deadline_refusal(),
        E::Core(HcError::LateWrite) => SurfaceResult::err(
            ErrorCode::UnknownOutcome,
            "unknown_outcome",
            "The terminal operation may have taken effect after this machine's Pool brain permit ran out; read the terminal before retrying.",
            false,
        ),
        E::NotOwned(_) | E::NotRestartable(_) => denied("Only the terminal opener may mutate it."),
        E::NotLeaseHolder { .. } => err(ErrorCode::Conflict, "not_lease_holder", "Lease held."),
        E::Ended(_) => err(ErrorCode::Conflict, "conflict", "Terminal has exited."),
        E::Cwd(msg) => invalid(msg),
        E::BadAddress(_) | E::NotAttached(_) => invalid(
            "The terminal handle or cursor is invalid or expired. Obtain a fresh handle with terminal.list.",
        ),
        E::IdempotencyConflict => err(
            ErrorCode::Conflict,
            "idempotency_mismatch",
            "Key already used with different arguments",
        ),
        E::Core(HcError::Rpc { kind, .. }) if kind == "not_found" => err(
            ErrorCode::NotFound,
            "not_found",
            "Terminal is no longer retained.",
        ),
        E::Core(HcError::Unavailable(_) | HcError::Closed) => SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_available",
            "Terminal service is unavailable.",
            true,
        ),
        E::RestartFailed(_, _) | E::Core(_) | E::Tui(_) => err(
            ErrorCode::Internal,
            "orchestration_error",
            "The terminal operation failed. Read its status before retrying.",
        ),
    }
}

/// Lossy UTF-8 of `raw` capped at `max_utf8_bytes` without splitting a code point, plus the raw
/// bytes consumed, so cursors advance without skipping or exceeding the byte budget.
pub fn bounded_lossy_utf8(raw: &[u8], max_utf8_bytes: usize) -> (String, usize) {
    const REPLACEMENT: &str = "\u{FFFD}";
    let mut out = String::with_capacity(raw.len().min(max_utf8_bytes));
    let mut consumed = 0usize;
    for chunk in raw.utf8_chunks() {
        let valid = chunk.valid();
        if out.len() + valid.len() <= max_utf8_bytes {
            out.push_str(valid);
            consumed += valid.len();
        } else {
            let remaining = max_utf8_bytes - out.len();
            let mut take = 0usize;
            for ch in valid.chars() {
                let len = ch.len_utf8();
                if take + len > remaining {
                    break;
                }
                take += len;
            }
            out.push_str(&valid[..take]);
            consumed += take;
            return (out, consumed);
        }
        let invalid_bytes = chunk.invalid();
        if !invalid_bytes.is_empty() {
            if out.len() + REPLACEMENT.len() > max_utf8_bytes {
                // Edge case: max_utf8_bytes < 3 and the very first byte is invalid UTF-8.
                // Consume nothing only if we already emitted data; otherwise advance past the
                // invalid sequence with empty replacement so callers never stall forever.
                if out.is_empty() {
                    consumed += invalid_bytes.len();
                }
                return (out, consumed);
            }
            out.push_str(REPLACEMENT);
            consumed += invalid_bytes.len();
        }
    }
    (out, consumed)
}
