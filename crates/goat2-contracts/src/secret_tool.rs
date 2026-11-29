//! The agent's secure-input ask (MCP `request_secret`), Part 3 lane P3-V.
//!
//! Source: GOAT v1 `packages/contracts/src/secretRequestTool.ts:6-71` @ 916b5ccc1b2
//! (`OrchestratorMcpRequestSecretInput`, `OrchestratorMcpRequestSecretResult`). GOAT 2 widens
//! `kind` to the four dock card kinds (PRD `secrets.md`; omitted still means one `secret`) and a
//! pending result names the dock request instead of a v1 handoff. The tool wiring is lane E's;
//! these are the argument and result shapes. No value ever appears in either.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::RequestId;
use crate::secret::SecretRequestKindKnown;

/// v1 `delivery`: how the agent receives a saved value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
pub enum RequestSecretDelivery {
    /// A one-use reference for a GOAT tool (default).
    #[serde(rename = "secretRef")]
    SecretRef,
    /// An owner-only file a shell command reads; not with `origin`.
    #[serde(rename = "file")]
    File,
}

/// Default ask timeout (v1 "Default 10 min").
pub const REQUEST_SECRET_DEFAULT_TIMEOUT_MS: u64 = 10 * 60 * 1000;
/// v1 `timeoutMs` lower bound.
pub const REQUEST_SECRET_MIN_TIMEOUT_MS: u64 = 1000;
/// v1 `timeoutMs` upper bound.
pub const REQUEST_SECRET_MAX_TIMEOUT_MS: u64 = 60 * 60 * 1000;

/// v1 `OrchestratorMcpRequestSecretInput`. Reading applies v1's checks: `label`, `reason`,
/// `placeholder`, `origin` and `clientRequestId` are trimmed (JavaScript `trim`) and not blank,
/// `origin` is at most 2048 and `clientRequestId` at most 256 characters, `timeoutMs` is 1 s to
/// 60 min. Unknown keys are ignored, as v1's decoder does. The host checks the rules between
/// fields (`origin` not with `file`; `wait: false` needs `clientRequestId`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestSecretInput {
    /// Omitted: one secret value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub kind: Option<SecretRequestKindKnown>,
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub label: String,
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1), regex(pattern = r"\S"))]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub delivery: Option<RequestSecretDelivery>,
    /// The sign-in page's origin, e.g. `https://github.com`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 2048), regex(pattern = r"\S"))]
    pub origin: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>", range(min = 1000, max = 3_600_000))]
    pub timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256), regex(pattern = r"\S"))]
    pub client_request_id: Option<String>,
    /// `false`: return `pending` at once; call again with the same `clientRequestId` to collect.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub wait: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawInput {
    #[serde(default)]
    kind: Option<SecretRequestKindKnown>,
    label: String,
    reason: String,
    #[serde(default)]
    placeholder: Option<String>,
    #[serde(default)]
    delivery: Option<RequestSecretDelivery>,
    #[serde(default)]
    origin: Option<String>,
    #[serde(default, deserialize_with = "integral_ms")]
    timeout_ms: Option<u64>,
    #[serde(default)]
    client_request_id: Option<String>,
    #[serde(default)]
    wait: Option<bool>,
}

/// JSON Schema's `integer` (and v1's `Schema.Int`) accepts any number with no fractional part, so
/// `1000.0` and `1e3` are read as 1000; a fractional, negative or unsafe number is refused.
fn integral_ms<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    use serde::de::Error;
    let Some(number) = Option::<serde_json::Number>::deserialize(deserializer)? else {
        return Ok(None);
    };
    let max = crate::limits::MAX_SAFE_WIRE_INTEGER;
    let value = match number.as_u64() {
        Some(v) => Some(v),
        None => number
            .as_f64()
            .filter(|f| f.is_finite() && f.fract() == 0.0 && *f >= 0.0 && *f <= max as f64)
            .map(|f| f as u64),
    };
    match value {
        Some(v) if v <= max => Ok(Some(v)),
        _ => Err(D::Error::custom(
            "timeoutMs must be a whole number of milliseconds",
        )),
    }
}

/// Trimmed and not blank. A length bound counts characters (Unicode scalar values), as the JSON
/// Schema's `maxLength` does, so every input the published schema accepts is accepted here (the
/// schema checks the untrimmed text, so it is the stricter one for padded input). v1 counts UTF-16
/// units, so an id made of characters outside the BMP may be up to twice v1's length; these
/// fields are an origin and an idempotency key.
fn trimmed(value: String, field: &str, max_chars: Option<usize>) -> Result<String, String> {
    let t = value.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    if t.is_empty() {
        return Err(format!("{field} is blank"));
    }
    if let Some(max) = max_chars
        && t.chars().count() > max
    {
        return Err(format!("{field} is longer than {max}"));
    }
    Ok(t.to_owned())
}

impl<'de> Deserialize<'de> for RequestSecretInput {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = RawInput::deserialize(deserializer)?;
        let check = || -> Result<Self, String> {
            if let Some(ms) = raw.timeout_ms
                && !(REQUEST_SECRET_MIN_TIMEOUT_MS..=REQUEST_SECRET_MAX_TIMEOUT_MS).contains(&ms)
            {
                return Err("timeoutMs must be 1000 to 3600000".into());
            }
            Ok(Self {
                kind: raw.kind,
                label: trimmed(raw.label, "label", None)?,
                reason: trimmed(raw.reason, "reason", None)?,
                placeholder: raw
                    .placeholder
                    .map(|v| trimmed(v, "placeholder", None))
                    .transpose()?,
                delivery: raw.delivery,
                origin: raw
                    .origin
                    .map(|v| trimmed(v, "origin", Some(2048)))
                    .transpose()?,
                timeout_ms: raw.timeout_ms,
                client_request_id: raw
                    .client_request_id
                    .map(|v| trimmed(v, "clientRequestId", Some(256)))
                    .transpose()?,
                wait: raw.wait,
            })
        };
        check().map_err(serde::de::Error::custom)
    }
}

crate::open_enum! {
    /// v1 result `status`.
    pub enum RequestSecretStatus {
    Saved => "saved",
    Pending => "pending",
    Declined => "declined",
    Cancelled => "cancelled",
    TimedOut => "timed_out",
    }
}

/// v1 `OrchestratorMcpRequestSecretResult`, flattened: `saved` carries `secretRef` or `file`,
/// `pending` the dock `requestId`, the rest an optional `note`. Never the value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestSecretResult {
    pub status: RequestSecretStatus,
    /// `saved` with delivery `secretRef`: one-use, for a tool that takes a secretRef.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub secret_ref: Option<String>,
    /// `saved` with delivery `file`: owner-only file holding the value, deleted after 24 hours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub file: Option<String>,
    /// `pending`: the dock request still waiting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub request_id: Option<RequestId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub note: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input(value: serde_json::Value) -> Result<RequestSecretInput, serde_json::Error> {
        serde_json::from_value(value)
    }

    #[test]
    fn v1_checks_apply() {
        let ok = input(
            json!({"label": " GitHub ", "reason": "sign in", "kind": "code",
            "timeoutMs": 1000, "origin": "https://github.com", "extra": 1}),
        )
        .unwrap();
        assert_eq!(ok.label, "GitHub");
        assert_eq!(ok.kind, Some(SecretRequestKindKnown::Code));
        for bad in [
            json!({"label": " ", "reason": "r"}),
            json!({"label": "l", "reason": ""}),
            json!({"label": "l", "reason": "r", "timeoutMs": 999}),
            json!({"label": "l", "reason": "r", "timeoutMs": 3_600_001}),
            json!({"label": "l", "reason": "r", "origin": "a".repeat(2049)}),
            json!({"label": "l", "reason": "r", "clientRequestId": "a".repeat(257)}),
            json!({"label": "l", "reason": "r", "kind": "future"}),
            json!({"label": "l", "reason": "r", "delivery": "env"}),
        ] {
            assert!(input(bad.clone()).is_err(), "{bad}");
        }
        assert!(input(json!({"label": "l", "reason": "r", "origin": "a".repeat(2048)})).is_ok());
    }
}
