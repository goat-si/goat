//! Strict validation and canonical length-prefixed SHA-256 fingerprinting for per-bot exact-match
//! approval card rules. Rejects wildcards, multiline/control values, and generic or sensitive cards.

use std::collections::BTreeMap;

use goat2_contracts::{BotId, CONTROL_APPROVAL_PREFIX, ESCALATION_REQUEST_PREFIX};
use goat2_host_kit::primitives::sha256_hex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const FINGERPRINT_DOMAIN: &[u8] = b"goat2.bot_approval_rule.v1\0";
const MAX_FIELD_BYTES: usize = 512;
const MAX_QUALIFIERS: usize = 16;

const GENERIC_TOKENS: &[&str] = &[
    "action",
    "all",
    "allow",
    "any",
    "approve",
    "card",
    "command",
    "confirm",
    "default",
    "everything",
    "general",
    "generic",
    "none",
    "ok",
    "permission",
    "prompt",
    "request",
    "tool",
    "unknown",
    "yes",
];

const DISALLOWED_REQUEST_KINDS: &[&str] = &[
    "control",
    "control_approval",
    "decision",
    "escalation",
    "handoff",
    "resend",
    "secret",
    "signin",
];

/// Identifying fields of a single approval card. Every field participates in exact fingerprinting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApprovalCardIdentity {
    pub bot_id: BotId,
    pub request_kind: String,
    pub action: String,
    pub target: String,
    #[serde(default)]
    pub qualifiers: BTreeMap<String, String>,
}

/// Specific reason a candidate approval card or rule identity was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleValidationError {
    InvalidBotId,
    EmptyField(&'static str),
    FieldTooLong(&'static str),
    SurroundingWhitespace(&'static str),
    WildcardNotAllowed(&'static str),
    MultilineOrControlNotAllowed(&'static str),
    DisallowedRequestKind(String),
    GenericCardRejected(&'static str),
    TooManyQualifiers,
    ReservedPrefix(&'static str),
}

impl std::fmt::Display for RuleValidationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidBotId => write!(f, "bot_id is empty or not a safe path segment"),
            Self::EmptyField(field) => write!(f, "{field} must not be empty"),
            Self::FieldTooLong(field) => write!(f, "{field} exceeds {MAX_FIELD_BYTES} bytes"),
            Self::SurroundingWhitespace(field) => {
                write!(f, "{field} must not have leading or trailing whitespace")
            }
            Self::WildcardNotAllowed(field) => {
                write!(f, "{field} must not contain wildcard or glob characters")
            }
            Self::MultilineOrControlNotAllowed(field) => {
                write!(
                    f,
                    "{field} must be a single line free of control/spoof characters"
                )
            }
            Self::DisallowedRequestKind(kind) => {
                write!(
                    f,
                    "request_kind '{kind}' cannot be matched by approval rules"
                )
            }
            Self::GenericCardRejected(field) => {
                write!(f, "generic approval card value rejected in {field}")
            }
            Self::TooManyQualifiers => {
                write!(f, "approval card has more than {MAX_QUALIFIERS} qualifiers")
            }
            Self::ReservedPrefix(field) => {
                write!(
                    f,
                    "{field} uses a reserved escalation or control approval prefix"
                )
            }
        }
    }
}

impl std::error::Error for RuleValidationError {}

/// Safe single path segment for `<dataDir>/bots/<botId>/...` storage.
pub fn is_safe_bot_segment(bot_id: &BotId) -> bool {
    let raw = bot_id.as_str();
    !raw.is_empty()
        && raw.len() <= 128
        && raw.trim() == raw
        && raw != "."
        && raw != ".."
        && !raw.contains('/')
        && !raw.contains('\\')
        && !raw.chars().any(char::is_control)
}

fn has_multiline_or_control(value: &str) -> bool {
    value.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '\u{0085}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{200B}'..='\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
            )
    })
}

fn has_wildcard_token(value: &str) -> bool {
    value
        .chars()
        .any(|c| matches!(c, '*' | '?' | '[' | ']' | '{' | '}'))
}

fn validate_field(field: &'static str, value: &str) -> Result<(), RuleValidationError> {
    if value.trim().is_empty() {
        return Err(RuleValidationError::EmptyField(field));
    }
    if value.len() > MAX_FIELD_BYTES {
        return Err(RuleValidationError::FieldTooLong(field));
    }
    if has_multiline_or_control(value) {
        return Err(RuleValidationError::MultilineOrControlNotAllowed(field));
    }
    if value.trim() != value {
        return Err(RuleValidationError::SurroundingWhitespace(field));
    }
    if has_wildcard_token(value) {
        return Err(RuleValidationError::WildcardNotAllowed(field));
    }
    Ok(())
}

fn is_generic_token(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    GENERIC_TOKENS.contains(&lower.as_str())
}

/// Validates that `identity` represents a specific, single-line, wildcard-free approval card.
pub fn validate_identity(identity: &ApprovalCardIdentity) -> Result<(), RuleValidationError> {
    if !is_safe_bot_segment(&identity.bot_id) {
        return Err(RuleValidationError::InvalidBotId);
    }
    validate_field("request_kind", &identity.request_kind)?;
    validate_field("action", &identity.action)?;
    validate_field("target", &identity.target)?;

    let lower_kind = identity.request_kind.to_ascii_lowercase();
    if DISALLOWED_REQUEST_KINDS.contains(&lower_kind.as_str()) {
        return Err(RuleValidationError::DisallowedRequestKind(
            identity.request_kind.clone(),
        ));
    }
    if identity.request_kind.starts_with(ESCALATION_REQUEST_PREFIX)
        || identity.request_kind.starts_with(CONTROL_APPROVAL_PREFIX)
    {
        return Err(RuleValidationError::ReservedPrefix("request_kind"));
    }
    if identity.action.starts_with(ESCALATION_REQUEST_PREFIX)
        || identity.action.starts_with(CONTROL_APPROVAL_PREFIX)
    {
        return Err(RuleValidationError::ReservedPrefix("action"));
    }
    if identity.target.starts_with(ESCALATION_REQUEST_PREFIX)
        || identity.target.starts_with(CONTROL_APPROVAL_PREFIX)
    {
        return Err(RuleValidationError::ReservedPrefix("target"));
    }
    if is_generic_token(&identity.action) {
        return Err(RuleValidationError::GenericCardRejected("action"));
    }
    if is_generic_token(&identity.target) {
        return Err(RuleValidationError::GenericCardRejected("target"));
    }
    if identity.qualifiers.len() > MAX_QUALIFIERS {
        return Err(RuleValidationError::TooManyQualifiers);
    }
    for (k, v) in &identity.qualifiers {
        validate_field("qualifier_key", k)?;
        validate_field("qualifier_value", v)?;
    }
    Ok(())
}

/// Computes the canonical `sha256:<hex>` fingerprint of a validated exact-match approval card.
pub fn compute_fingerprint(identity: &ApprovalCardIdentity) -> Result<String, RuleValidationError> {
    validate_identity(identity)?;
    let mut hasher = Sha256::new();
    hasher.update(FINGERPRINT_DOMAIN);
    let push = |h: &mut Sha256, part: &str| {
        let bytes = part.as_bytes();
        h.update((bytes.len() as u64).to_be_bytes());
        h.update(bytes);
    };
    push(&mut hasher, identity.bot_id.as_str());
    push(&mut hasher, &identity.request_kind);
    push(&mut hasher, &identity.action);
    push(&mut hasher, &identity.target);
    hasher.update((identity.qualifiers.len() as u64).to_be_bytes());
    for (k, v) in &identity.qualifiers {
        push(&mut hasher, k);
        push(&mut hasher, v);
    }
    let digest = hasher.finalize();
    Ok(format!("sha256:{}", sha256_hex_bytes(&digest)))
}

fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Short non-sensitive prefix of a rule fingerprint for audit correlation.
pub fn fingerprint_prefix(fingerprint: &str) -> String {
    let hex = fingerprint.strip_prefix("sha256:").unwrap_or(fingerprint);
    let prefix: String = hex.chars().take(12).collect();
    if prefix.is_empty() {
        sha256_hex(fingerprint.as_bytes())
            .chars()
            .take(12)
            .collect()
    } else {
        prefix
    }
}
