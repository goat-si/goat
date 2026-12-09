//! Desktop-to-desktop Pen 2 pairing via single-use relay invite tokens (`op: "invite"` and `op: "join"`).
//! Shared by `machine_invite_create` / `machine_join_invite` and SSH bootstrap (`ssh_connect.rs`).
//! Never logs invite tokens or commands; scrubs Pen errors with secret redaction plus explicit token stripping.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{MachineInvite, MachineJoinResult};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

/// How long a single-use invite token stays valid (10 minutes).
pub const INVITE_TTL: Duration = Duration::from_secs(10 * 60);
const PEN_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const PEN_INVITE_TIMEOUT: Duration = Duration::from_secs(10);
const PEN_JOIN_TIMEOUT: Duration = Duration::from_secs(45);
const PEN_ANSWER_CAP: u64 = 64 * 1024;
const PEN_REASON_CAP: usize = 300;

/// Failure mode for machine invite creation or redemption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MachineInviteError {
    /// Pen daemon is not running or timed out (retryable).
    Unavailable(String),
    /// Pen refused the operation or input is invalid (e.g. no relay configured, already in a multi-member fleet).
    Refused(String),
}

impl MachineInviteError {
    pub fn message(&self) -> &str {
        match self {
            Self::Unavailable(m) | Self::Refused(m) => m,
        }
    }
}

/// Strip any embedded `goat2pen1_...` / `goat2devpen1_...` token substrings in addition to the shared secret redactor.
fn scrub_pen_tokens(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = ["goat2pen1_", "goat2devpen1_"]
        .iter()
        .filter_map(|prefix| rest.find(prefix).map(|idx| (idx, *prefix)))
        .min_by_key(|(idx, _)| *idx)
    {
        let (idx, prefix) = pos;
        out.push_str(&rest[..idx]);
        out.push_str("[REDACTED]");
        let after_prefix = &rest[idx + prefix.len()..];
        let token_len = after_prefix
            .bytes()
            .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            .count();
        rest = &after_prefix[token_len..];
    }
    out.push_str(rest);
    out
}

/// Format Pen's refusal as one short redacted line a person can act on.
pub fn pen_refusal(prefix: &str, error: &Value) -> String {
    let Some(text) = error.as_str() else {
        return prefix.to_owned();
    };
    let redacted = goat2_secret_redaction::redact_text(text);
    let scrubbed = scrub_pen_tokens(&redacted);
    let cleaned: String = scrubbed
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() {
        return prefix.to_owned();
    }
    let reason = if cleaned.chars().count() > PEN_REASON_CAP {
        let mut cut: String = cleaned.chars().take(PEN_REASON_CAP).collect();
        cut.push('…');
        cut
    } else {
        cleaned
    };
    format!("{prefix}: {reason}")
}

fn clean_command(value: Option<&Value>) -> Option<String> {
    let s = value?.as_str()?.trim();
    if s.is_empty()
        || s.len() > 1024
        || s.chars()
            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
    {
        return None;
    }
    Some(s.to_owned())
}

fn format_expires_at(value: Option<&Value>) -> String {
    let millis = value.and_then(Value::as_i64);
    let dt = millis
        .and_then(DateTime::<Utc>::from_timestamp_millis)
        .unwrap_or_else(|| Utc::now() + chrono::Duration::seconds(INVITE_TTL.as_secs() as i64));
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

async fn pen_roundtrip(
    data_dir: &Path,
    request: &Value,
    timeout: Duration,
) -> Result<Value, MachineInviteError> {
    let node = goat2_host_peer::pen::pen_node(data_dir);
    let stream = tokio::time::timeout(PEN_CONNECT_TIMEOUT, goat2_mesh::pen::connect(&node))
        .await
        .map_err(|_| MachineInviteError::Unavailable("this machine's Pen did not answer".into()))?
        .map_err(|_| MachineInviteError::Unavailable("this machine's Pen is not running".into()))?;
    let (read, mut write) = tokio::io::split(stream);
    let mut line =
        serde_json::to_vec(request).map_err(|e| MachineInviteError::Refused(e.to_string()))?;
    line.push(b'\n');
    let answer = tokio::time::timeout(timeout, async {
        write
            .write_all(&line)
            .await
            .map_err(|e| MachineInviteError::Unavailable(e.to_string()))?;
        let mut buf = Vec::new();
        BufReader::new(read)
            .take(PEN_ANSWER_CAP)
            .read_until(b'\n', &mut buf)
            .await
            .map_err(|e| MachineInviteError::Unavailable(e.to_string()))?;
        Ok::<_, MachineInviteError>(buf)
    })
    .await
    .map_err(|_| MachineInviteError::Unavailable("this machine's Pen did not answer".into()))??;
    serde_json::from_slice::<Value>(&answer).map_err(|_| {
        MachineInviteError::Unavailable("this machine's Pen gave an answer GOAT cannot read".into())
    })
}

/// Ask this machine's Pen node for a single-use invite token and install commands (`op: "invite"`).
pub async fn create_invite(data_dir: &Path) -> Result<MachineInvite, MachineInviteError> {
    const PREFIX: &str = "this machine's Pen refused to make an invite";
    let value = pen_roundtrip(
        data_dir,
        &json!({"op": "invite", "ttlMs": INVITE_TTL.as_millis() as u64}),
        PEN_INVITE_TIMEOUT,
    )
    .await?;
    if let Some(error) = value.get("error") {
        return Err(MachineInviteError::Refused(pen_refusal(PREFIX, error)));
    }
    let token = value
        .get("token")
        .or_else(|| value.get("code"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| s.len() >= 8 && s.len() <= 512 && s.bytes().all(|b| (33..=126).contains(&b)))
        .map(str::to_owned)
        .ok_or_else(|| {
            MachineInviteError::Refused("this machine's Pen gave an invite without a code".into())
        })?;
    let relay = value
        .get("relay")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 256
                && !s
                    .chars()
                    .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
        })
        .unwrap_or("relay")
        .to_owned();
    let expires_at = format_expires_at(value.get("expiresAt"));
    let command = clean_command(value.get("command"));
    let windows_command = clean_command(value.get("windowsCommand"));
    Ok(MachineInvite {
        token,
        relay,
        expires_at,
        command,
        windows_command,
    })
}

/// Convenience helper for SSH bootstrap (`ssh_connect.rs`): returns only the raw single-use invite token.
pub async fn create_invite_token(data_dir: &Path) -> Result<String, String> {
    create_invite(data_dir)
        .await
        .map(|invite| invite.token)
        .map_err(|err| err.message().to_owned())
}

/// Join another machine's Pen 2 fleet with a single-use invite token (`op: "join"`).
/// Refused by Pen if this node is already in a multi-member mesh; never leaves the mesh automatically.
pub async fn join_invite(
    data_dir: &Path,
    token: &str,
    name: Option<&str>,
) -> Result<MachineJoinResult, MachineInviteError> {
    const PREFIX: &str = "this machine's Pen refused to join with that invite";
    let trimmed = token.trim();
    if trimmed.len() < 8 || trimmed.len() > 512 || !trimmed.bytes().all(|b| (33..=126).contains(&b))
    {
        return Err(MachineInviteError::Refused(
            "Invalid invite code format.".into(),
        ));
    }
    let mut req = json!({"op": "join", "token": trimmed});
    if let Some(n) = name.map(str::trim).filter(|s| !s.is_empty()) {
        req["name"] = Value::String(n.to_owned());
    }
    let value = pen_roundtrip(data_dir, &req, PEN_JOIN_TIMEOUT).await?;
    if let Some(error) = value.get("error") {
        return Err(MachineInviteError::Refused(pen_refusal(PREFIX, error)));
    }
    let machines = crate::identity::pen_ls(data_dir).await.ok().and_then(|ls| {
        ls.get("members")
            .and_then(Value::as_array)
            .map(|a| a.len() as u32)
    });
    Ok(MachineJoinResult { machines })
}

#[cfg(all(test, unix))]
#[path = "machine_invite_tests.rs"]
mod tests;
