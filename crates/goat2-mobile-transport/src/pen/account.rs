//! The account phone admission (Go `pen/internal/phoneoracle/admit.go` `RequestAccountPhoneAdmit`): a state machine of
//! its own on a kind `0x04` session.
//!
//! 1. Dial [`PenSession::Account`] (`{"v":1,"stream":"account-phone","name":<label>}`).
//! 2. After the key confirmation send ONE raw encrypted record (no `DATA`/`FIN`/`CREDIT` stream framing):
//!    `{"t":"phone-admit","assertion":<the login assertion, compacted>,"deviceName":<label>,"platform":<p>}`.
//! 3. Read ONE raw record back (at most 4096 bytes): `{"t":"queued","id":..,"code":..,...}`.
//! 4. The desktop's six-digit `code` must equal this session's pairing code (`pair_code(pair_sas(h))`),
//!    compared in constant time: the channel binding a person checks on both screens.
//!
//! The request bytes are zeroized after use. Approval happens later on the desktop; the phone then connects as an
//! ordinary listed client (the daemon's `phone_account_admit.go`).

use crate::pen::client::{CachedHints, PenClientError, PenDialOptions, dial_session};
use crate::pen::identity::PenIdentity;
use crate::pen::pathrace::RelayWinnerCache;
use crate::pen::session::PenSession;
use crate::pen::wire::close_code;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::Notify;
use zeroize::Zeroizing;

/// The largest phone-admit request and reply (Go: reply cap; the daemon's `phoneAccountAdmitMaxBody`).
pub const PHONE_ADMIT_MAX_BYTES: usize = 4096;
/// The bound of a whole admission when the caller gives none (Go: 15 s).
pub const DEFAULT_ACCOUNT_ADMIT_TIMEOUT: Duration = Duration::from_secs(15);
/// The longest device label, in bytes.
pub const MAX_DEVICE_LABEL_BYTES: usize = 64;

/// What the phone asks to be admitted with.
#[derive(Clone)]
pub struct AccountAdmitRequest {
    /// The login assertion JSON (`login` module); sent with its own member order, compacted.
    pub assertion_json: String,
    pub device_name: String,
    pub platform: String,
}

impl std::fmt::Debug for AccountAdmitRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountAdmitRequest")
            .field("device_name", &self.device_name)
            .field("platform", &self.platform)
            .finish_non_exhaustive()
    }
}

/// A queued admission: show `code` beside the desktop's before the person approves there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountPhoneAdmit {
    pub request_id: String,
    pub code: String,
    pub machine_name: String,
    pub node_id: String,
    pub noise_pub: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, Error)]
pub enum AccountAdmitError {
    #[error("account admit: a valid login assertion JSON is required")]
    InvalidAssertion,
    #[error("account admit: the phone-admit request exceeds {PHONE_ADMIT_MAX_BYTES} bytes")]
    RequestTooLarge,
    #[error("account admit: dial failed: {0}")]
    Dial(PenClientError),
    #[error("account admit: write phone-admit request: {0}")]
    Write(String),
    #[error("account admit: read phone-admit reply: {0}")]
    Read(String),
    #[error("account admit: phone-admit reply too large")]
    ReplyTooLarge,
    #[error("account admit: invalid phone-admit reply")]
    InvalidReply,
    #[error("account admit: unexpected phone-admit reply")]
    UnexpectedReply,
    #[error("account admit: phone-admit SAS mismatch")]
    SasMismatch,
    #[error("account admit: timed out")]
    Timeout,
    #[error("account admit: canceled")]
    Canceled,
}

/// The device label Go sends: trimmed, at most 64 bytes (cut on a character boundary, where Go cuts bytes and
/// would turn a split character into U+FFFD), "Phone" when empty.
pub fn normalize_device_label(raw: &str) -> String {
    let mut label = raw.trim();
    if label.len() > MAX_DEVICE_LABEL_BYTES {
        label = &label[..label.floor_char_boundary(MAX_DEVICE_LABEL_BYTES)];
    }
    if label.is_empty() {
        "Phone".to_owned()
    } else {
        label.to_owned()
    }
}

/// The platform Go sends: `ios`, `android`, else `mobile` (trimmed, case-insensitive).
pub fn normalize_platform(raw: &str) -> &'static str {
    match raw.trim().to_lowercase().as_str() {
        "ios" => "ios",
        "android" => "android",
        _ => "mobile",
    }
}

/// The phone-admit request record (Go `json.Marshal` of the request struct: the raw assertion compacted, every
/// string with Go's escaping, `<`, `>`, `&`, U+2028 and U+2029 included).
pub fn phone_admit_request(
    assertion_json: &str,
    device_label: &str,
    platform: &str,
) -> Result<Zeroizing<Vec<u8>>, AccountAdmitError> {
    let trimmed = assertion_json.trim();
    if trimmed.is_empty() || serde_json::from_str::<serde::de::IgnoredAny>(trimmed).is_err() {
        return Err(AccountAdmitError::InvalidAssertion);
    }
    let mut out = Zeroizing::new(Vec::with_capacity(trimmed.len() + 96));
    out.extend_from_slice(b"{\"t\":\"phone-admit\",\"assertion\":");
    compact_go_json(trimmed, &mut out);
    out.extend_from_slice(b",\"deviceName\":");
    go_json_string(device_label, &mut out);
    out.extend_from_slice(b",\"platform\":");
    go_json_string(platform, &mut out);
    out.push(b'}');
    if out.len() > PHONE_ADMIT_MAX_BYTES {
        return Err(AccountAdmitError::RequestTooLarge);
    }
    Ok(out)
}

/// Check a phone-admit reply against this session's pairing code.
pub fn verify_phone_admit_reply(
    reply: &[u8],
    local_code: &str,
) -> Result<AccountPhoneAdmit, AccountAdmitError> {
    #[derive(serde::Deserialize)]
    struct Reply {
        #[serde(default)]
        t: String,
        #[serde(default)]
        id: String,
        #[serde(default)]
        code: String,
        #[serde(default, rename = "machineName")]
        machine_name: String,
        #[serde(default, rename = "nodeId")]
        node_id: String,
        #[serde(default, rename = "noisePub")]
        noise_pub: String,
        #[serde(default, rename = "expiresAt")]
        expires_at: String,
    }
    if reply.len() > PHONE_ADMIT_MAX_BYTES {
        return Err(AccountAdmitError::ReplyTooLarge);
    }
    let r: Reply = serde_json::from_slice(reply).map_err(|_| AccountAdmitError::InvalidReply)?;
    if r.t != "queued" || r.id.is_empty() {
        return Err(AccountAdmitError::UnexpectedReply);
    }
    if !constant_time_eq(r.code.as_bytes(), local_code.as_bytes()) {
        return Err(AccountAdmitError::SasMismatch);
    }
    Ok(AccountPhoneAdmit {
        request_id: r.id,
        code: r.code,
        machine_name: r.machine_name,
        node_id: r.node_id,
        noise_pub: r.noise_pub,
        expires_at: r.expires_at,
    })
}

/// Run one account phone admission with `opts.node_id`, bounded by `opts.timeout` (15 s when zero). A caller
/// cancels by setting `canceled_flag` and then notifying `cancel` (as a socket's cancel does): the flag alone is
/// read only before the dial and by the dial itself.
// discipline-allow: suppression-reason the admission takes the same dial inputs as dial_session plus its request
#[allow(clippy::too_many_arguments)]
pub async fn account_phone_admit(
    opts: &PenDialOptions,
    identity: &PenIdentity,
    winners: &RelayWinnerCache,
    cached: &CachedHints,
    cancel: &Notify,
    canceled_flag: &AtomicBool,
    request: &AccountAdmitRequest,
) -> Result<AccountPhoneAdmit, AccountAdmitError> {
    let label = normalize_device_label(&request.device_name);
    let platform = normalize_platform(&request.platform);
    let record = phone_admit_request(&request.assertion_json, &label, platform)?;
    let timeout = if opts.timeout.is_zero() {
        DEFAULT_ACCOUNT_ADMIT_TIMEOUT
    } else {
        opts.timeout
    };
    let session = PenSession::Account {
        device_label: label,
    };
    // The dial gets the same bound as the whole admission (a zero timeout would end it at once).
    let dial_opts = PenDialOptions {
        timeout,
        ..opts.clone()
    };
    let run = async {
        let mut dialed = dial_session(
            &dial_opts,
            &session,
            identity,
            winners,
            cached,
            cancel,
            canceled_flag,
        )
        .await
        .map_err(|e| match e {
            PenClientError::Canceled => AccountAdmitError::Canceled,
            e => AccountAdmitError::Dial(e),
        })?;
        let local_code = Zeroizing::new(dialed.pair_code());
        let exchange = async {
            let ct = dialed
                .session
                .send
                .encrypt_record(&record)
                .map_err(|e| AccountAdmitError::Write(e.to_string()))?;
            dialed
                .link
                .send_binary_flushed(ct)
                .await
                .map_err(|e| AccountAdmitError::Write(e.to_string()))?;
            let ct = dialed
                .link
                .recv_binary()
                .await
                .map_err(|e| AccountAdmitError::Read(e.to_string()))?;
            let reply = Zeroizing::new(
                dialed
                    .session
                    .recv
                    .decrypt_record(&ct)
                    .map_err(|e| AccountAdmitError::Read(e.to_string()))?,
            );
            verify_phone_admit_reply(&reply, &local_code)
        }
        .await;
        dialed.link.close(close_code::NORMAL).await;
        exchange
    };
    // A cancel ends the admission at any step, the request and reply exchange included.
    let canceled = cancel.notified();
    tokio::pin!(canceled);
    canceled.as_mut().enable();
    if canceled_flag.load(std::sync::atomic::Ordering::Acquire) {
        return Err(AccountAdmitError::Canceled);
    }
    tokio::select! {
        biased;
        () = &mut canceled => Err(AccountAdmitError::Canceled),
        r = tokio::time::timeout(timeout, run) => r.map_err(|_| AccountAdmitError::Timeout)?,
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Append `s` as a JSON string the way Go's `encoding/json` writes it (HTML escaping on).
fn go_json_string(s: &str, out: &mut Vec<u8>) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    out.push(b'"');
    for c in s.chars() {
        match c {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\u{8}' => out.extend_from_slice(b"\\b"),
            '\u{c}' => out.extend_from_slice(b"\\f"),
            '<' | '>' | '&' | '\u{2028}' | '\u{2029}' => {
                let v = c as u32;
                out.extend_from_slice(b"\\u");
                for shift in [12, 8, 4, 0] {
                    out.push(HEX[((v >> shift) & 0xF) as usize]);
                }
            }
            c if (c as u32) < 0x20 => {
                let v = c as u32;
                out.extend_from_slice(b"\\u00");
                out.push(HEX[((v >> 4) & 0xF) as usize]);
                out.push(HEX[(v & 0xF) as usize]);
            }
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
    out.push(b'"');
}

/// Append valid JSON `raw` compacted the way Go marshals a `json.RawMessage`: insignificant white space dropped,
/// member order and string contents kept, `<`, `>`, `&`, U+2028 and U+2029 inside strings escaped.
fn compact_go_json(raw: &str, out: &mut Vec<u8>) {
    let mut in_string = false;
    let mut escaped = false;
    for c in raw.chars() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            } else if matches!(c, '<' | '>' | '&' | '\u{2028}' | '\u{2029}') {
                let v = c as u32;
                out.extend_from_slice(format!("\\u{v:04x}").as_bytes());
                continue;
            }
            let mut buf = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            continue;
        }
        match c {
            ' ' | '\t' | '\n' | '\r' => {}
            '"' => {
                in_string = true;
                out.push(b'"');
            }
            c => {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests;
