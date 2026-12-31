//! Typed arguments, validation, fingerprint formatting, receipts and secret scrubbing for the guided
//! pairing and VM attach/detach MCP tools (`pen.*`). The write tools pass the control-plane write gate.

use goat2_contracts::human_approval::MAX_AGENT_REASON_CHARS;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::api::SurfaceResult;

/// All MCP tool paths under the `pen.*` guided pairing namespace.
pub const PEN_PAIRING_PATHS: &[&str] = &[
    "pen.phone_pairings",
    "pen.pair_machine",
    "pen.unpair_machine",
    "pen.create_phone_invite",
    "pen.answer_phone_pairing",
    "pen.cancel_phone_invite",
];

/// The `pen.*` paths that change something.
const PEN_PAIRING_WRITE_PATHS: &[&str] = &[
    "pen.pair_machine",
    "pen.unpair_machine",
    "pen.create_phone_invite",
    "pen.answer_phone_pairing",
    "pen.cancel_phone_invite",
];

/// Returns `true` for any `pen.*` guided pairing MCP path.
pub fn handles(path: &str) -> bool {
    PEN_PAIRING_PATHS.contains(&path)
}

/// Returns `true` for the `pen.*` paths that change something.
pub fn is_write_path(path: &str) -> bool {
    PEN_PAIRING_WRITE_PATHS.contains(&path)
}

/// The paths whose answer can carry a one-time invite.
pub fn may_return_invite(path: &str) -> bool {
    matches!(path, "pen.pair_machine" | "pen.create_phone_invite")
}

/// What the receipt store keeps of a `pen.*` answer: all of it except the invite.
pub fn receipt(result: &SurfaceResult) -> SurfaceResult {
    let mut kept = result.clone();
    if let SurfaceResult::Ok { value, .. } = &mut kept {
        crate::api::drop_one_time_invite(value);
    }
    kept
}

/// Read-only arguments for `pen.phone_pairings`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PenPhonePairingsArgs {}

/// Arguments for `pen.pair_machine`.
///
/// Modes:
/// - `"enable"`: reattach/enable a disabled bound VM/machine (`target` required).
/// - `"retrust"`: re-trust a changed Pen node identity (`penNodeId` + `deviceId` required).
/// - `"invite"`: open a single-use 10-minute Pen 2 machine invite (`machineLabel` required).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PenPairMachineArgs {
    pub mode: String,
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub pen_node_id: Option<String>,
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub machine_label: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    pub client_request_id: String,
}

/// Arguments for `pen.unpair_machine`.
///
/// Modes:
/// - `"disable"` (default): reversible soft-detach (disables bound machine link; keeps binding).
/// - `"forget"`: hard-detach / unpair (drops Pen binding, link, and cached cards).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PenUnpairMachineArgs {
    pub target: String,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    pub client_request_id: String,
}

/// Arguments for `pen.create_phone_invite`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PenCreatePhoneInviteArgs {
    #[serde(default)]
    pub reason: Option<String>,
    pub client_request_id: String,
}

/// Arguments for `pen.answer_phone_pairing`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PenAnswerPhonePairingArgs {
    pub pairing_id: String,
    pub accept: bool,
    #[serde(default)]
    pub reason: Option<String>,
    pub client_request_id: String,
}

/// Arguments for `pen.cancel_phone_invite`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PenCancelPhoneInviteArgs {
    pub invite_id: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub client_request_id: String,
}

fn valid_id26(s: &str) -> bool {
    s.len() == 26
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

fn valid_invite_id(s: &str) -> bool {
    s.len() == 16
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn valid_label(s: &str, max: usize) -> bool {
    let trimmed = s.trim();
    !trimmed.is_empty()
        && trimmed.chars().count() <= max
        && !trimmed
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}

fn validate_optional_reason(reason: Option<&str>) -> Result<(), &'static str> {
    if let Some(r) = reason
        && !valid_label(r, MAX_AGENT_REASON_CHARS)
    {
        return Err("reason must be 1 to 500 non-control characters");
    }
    Ok(())
}

fn validate_client_key(key: &str) -> Result<(), &'static str> {
    if key.trim().is_empty()
        || key.encode_utf16().count() > 256
        || key.chars().any(char::is_control)
    {
        return Err("clientRequestId must be 1 to 256 non-control characters");
    }
    Ok(())
}

pub fn validate_pair_machine(args: &PenPairMachineArgs) -> Result<(), &'static str> {
    validate_client_key(&args.client_request_id)?;
    validate_optional_reason(args.reason.as_deref())?;
    match args.mode.as_str() {
        "enable" => {
            let Some(target) = args.target.as_deref() else {
                return Err("target is required when mode is 'enable'");
            };
            if !valid_label(target, 256) {
                return Err("target must be 1 to 256 non-control characters");
            }
            if args.pen_node_id.is_some()
                || args.device_id.is_some()
                || args.machine_label.is_some()
            {
                return Err("enable mode takes only target");
            }
            Ok(())
        }
        "retrust" => {
            let Some(pen_node_id) = args.pen_node_id.as_deref() else {
                return Err("penNodeId is required when mode is 'retrust'");
            };
            let Some(device_id) = args.device_id.as_deref() else {
                return Err("deviceId is required when mode is 'retrust'");
            };
            if !crate::control::machine::validate_pen_node_id(pen_node_id) {
                return Err("penNodeId must be 26 lowercase base32 characters (a-z, 2-7)");
            }
            if !crate::control::machine::validate_device_id(device_id) {
                return Err("deviceId has invalid format");
            }
            if args.target.is_some() || args.machine_label.is_some() {
                return Err("retrust mode takes only penNodeId and deviceId");
            }
            Ok(())
        }
        "invite" => {
            let Some(label) = args.machine_label.as_deref() else {
                return Err("machineLabel is required when mode is 'invite'");
            };
            if !valid_label(label, 64) {
                return Err("machineLabel must be 1 to 64 non-control characters");
            }
            if args.target.is_some() || args.pen_node_id.is_some() || args.device_id.is_some() {
                return Err("invite mode takes only machineLabel");
            }
            Ok(())
        }
        _ => Err("mode must be one of: enable, retrust, invite"),
    }
}

pub fn validate_unpair_machine(args: &PenUnpairMachineArgs) -> Result<(), &'static str> {
    validate_client_key(&args.client_request_id)?;
    validate_optional_reason(args.reason.as_deref())?;
    if !valid_label(&args.target, 256) {
        return Err("target must be 1 to 256 non-control characters");
    }
    if let Some(mode) = args.mode.as_deref()
        && !matches!(mode, "disable" | "forget")
    {
        return Err("mode must be 'disable' or 'forget'");
    }
    Ok(())
}

pub fn validate_create_phone_invite(args: &PenCreatePhoneInviteArgs) -> Result<(), &'static str> {
    validate_client_key(&args.client_request_id)?;
    validate_optional_reason(args.reason.as_deref())?;
    Ok(())
}

pub fn validate_answer_phone_pairing(args: &PenAnswerPhonePairingArgs) -> Result<(), &'static str> {
    validate_client_key(&args.client_request_id)?;
    validate_optional_reason(args.reason.as_deref())?;
    if !valid_id26(&args.pairing_id) {
        return Err("pairingId must be 26 lowercase base32 characters (a-z, 2-7)");
    }
    Ok(())
}

pub fn validate_cancel_phone_invite(args: &PenCancelPhoneInviteArgs) -> Result<(), &'static str> {
    validate_client_key(&args.client_request_id)?;
    validate_optional_reason(args.reason.as_deref())?;
    if !valid_invite_id(&args.invite_id) {
        return Err("inviteId must be 16 base64url characters");
    }
    Ok(())
}

/// The arguments of `pen.pair_machine` that name its action and target.
pub fn canonical_pair_machine_args(args: &PenPairMachineArgs) -> Value {
    match args.mode.as_str() {
        "enable" => json!({
            "mode": "enable",
            "target": args.target.as_deref().unwrap_or("").trim(),
        }),
        "retrust" => json!({
            "mode": "retrust",
            "penNodeId": args.pen_node_id.as_deref().unwrap_or(""),
            "deviceId": args.device_id.as_deref().unwrap_or(""),
        }),
        "invite" => json!({
            "mode": "invite",
            "machineLabel": args.machine_label.as_deref().unwrap_or("").trim(),
        }),
        other => json!({ "mode": other }),
    }
}

/// The arguments of `pen.unpair_machine` that name its action and target.
pub fn canonical_unpair_machine_args(args: &PenUnpairMachineArgs) -> Value {
    json!({
        "mode": args.mode.as_deref().unwrap_or("disable"),
        "target": args.target.trim(),
    })
}

/// The arguments of `pen.create_phone_invite` that name its action and target.
pub fn canonical_create_phone_invite_args() -> Value {
    json!({ "scope": "local_phone_invite", "ttlSeconds": 120 })
}

/// The arguments of `pen.answer_phone_pairing` that name its action and target.
pub fn canonical_answer_phone_pairing_args(args: &PenAnswerPhonePairingArgs) -> Value {
    json!({
        "pairingId": args.pairing_id,
        "accept": args.accept,
    })
}

/// The arguments of `pen.cancel_phone_invite` that name its action and target.
pub fn canonical_cancel_phone_invite_args(args: &PenCancelPhoneInviteArgs) -> Value {
    json!({ "inviteId": args.invite_id })
}

/// Deterministic human-verifiable SHA-256 identity fingerprint grouped into 8 four-hex blocks
/// (e.g., `8D65 E213 933E 02A1 9FE0 DB66 27B6 B56F`).
pub fn format_identity_fingerprint(domain: &str, material: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0u8]);
    hasher.update(material.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest[..16].iter().map(|b| format!("{b:02X}")).collect();
    hex.as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Scrub Pen invite tokens, QR pairing links, PEM private keys, and general secrets so they never
/// appear in MCP errors, approval cards, or logs.
pub fn scrub_pairing_secrets(text: &str) -> String {
    let out = goat2_secret_redaction::redact_text(text);
    if out.contains("BEGIN") && out.contains("PRIVATE KEY") {
        return "[REDACTED PRIVATE KEY]".to_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_pairing_secrets_strips_pen_tokens_qr_links_and_private_keys() {
        let token_err = "pen refused goat2pen1_secretToken1234567890 on relay";
        let cleaned = scrub_pairing_secrets(token_err);
        assert!(!cleaned.contains("secretToken"));
        assert!(cleaned.contains("[REDACTED]"));

        let qr_err = "failed link goat2://pair?s=SUPERSECRET&r=relay.trygoat.ai now";
        let cleaned_qr = scrub_pairing_secrets(qr_err);
        assert!(!cleaned_qr.contains("SUPERSECRET"));
        assert!(cleaned_qr.contains("[REDACTED]"));

        let pem = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0\n-----END PRIVATE KEY-----";
        let cleaned_pem = scrub_pairing_secrets(pem);
        assert!(!cleaned_pem.contains("MIIEvQ"));
        assert!(!cleaned_pem.contains("PRIVATE KEY"));
        assert!(cleaned_pem.contains("[REDACTED"));
    }

    #[test]
    fn fingerprint_is_stable_and_grouped() {
        let fp = format_identity_fingerprint("pen.node", "aaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert_eq!(fp.split(' ').count(), 8);
        assert_eq!(
            fp,
            format_identity_fingerprint("pen.node", "aaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_ne!(
            fp,
            format_identity_fingerprint("pen.node", "bbbbbbbbbbbbbbbbbbbbbbbbbb")
        );
    }
}
