//! Stage 0 hand-off requests (lane P3-V, owner decision 2026-11-29).
//!
//! An agent asks a person to finish a step on the browser tab or desktop it drives (GOAT v1
//! `apps/server/src/preview/PreviewHandoffs.ts` @ 916b5ccc1b2). The request is
//! `request.opened` kind [crate::RequestKind::Handoff] carrying a [RequestHandoff]; its expiry is
//! `RequestOpened.expiresAt`, which the host sets 30 minutes out (v1 `REQUEST_MINUTES`, :44).
//!
//! How it resolves (`request.resolved` outcome), from v1's handoff states (`handoff.ts:14-22`,
//! `PreviewHandoffs.ts`):
//! - `accept`: the person handed it back (v1 `completed`, :295-326); the dock sends it as
//!   `resolve_request {outcome: accept}`.
//! - `cancel`: the person stopped the agent there, or the tab or desktop closed or was replaced
//!   (v1 `cancelled`, :250-254, :386-422).
//! - `expired`: its `expiresAt` passed (v1 `expired`, `Handoffs.sweep`).
//! - `withdrawn`: the asking turn ended or its thread was put away (v1 cancels these as the
//!   agent's own end so no wake follows, :456-465).
//!
//! Value-free: no URL and no page text. Taking the screen over is `handoff_take_over` (no log
//! line; v1 `opened`, :357-384, which records nothing GOAT 2 needs to keep).

use std::sync::LazyLock;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::project::text_type;

fn utf16_len(value: &str) -> usize {
    value.encode_utf16().count()
}

text_type! {
    /// What the person is asked to do there, one line of at most 200 UTF-16 units (v1 titles,
    /// `PreviewHandoffs.ts:532-545`: "Finish a step in <tab title>").
    HandoffTitle { max: Some(200), raw_max: false, pattern: Some(r"^\S(?:[^\r\n]*\S)?$") }
}
text_type! {
    /// Where the person finds it, one line of at most 300 UTF-16 units (v1 `human.location`,
    /// `PreviewHandoffs.ts:533-546`), without the page URL.
    HandoffLocation { max: Some(300), raw_max: false, pattern: Some(r"^\S(?:[^\r\n]*\S)?$") }
}
text_type! {
    /// A tab or computer use control id: one line of at most 256 UTF-16 units.
    HandoffTargetId { max: Some(256), raw_max: false, pattern: Some(r"^\S(?:[^\r\n]*\S)?$") }
}

/// What the request holds (v1 `Target`, `PreviewHandoffs.ts:54-56`). Persisted, so open: a
/// target kind from a newer build round-trips as [HandoffTarget::Unknown] and is shown generically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum HandoffTarget {
    Known(HandoffTargetKnown),
    Unknown(HandoffTargetUnknown),
}

/// The target kinds this build knows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum HandoffTargetKnown {
    /// The agent's browser tab.
    Browser { tab_id: HandoffTargetId },
    /// The asking thread's computer use control on this machine.
    Desktop { control_id: HandoffTargetId },
}

const KNOWN_TARGET_KINDS: [&str; 2] = ["browser", "desktop"];

/// A target kind from a newer build, kept as written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_target_schema)]
pub struct HandoffTargetUnknown {
    #[ts(type = "string & {}")]
    kind: String,
    #[serde(flatten)]
    fields: std::collections::BTreeMap<String, serde_json::Value>,
}

impl HandoffTargetUnknown {
    pub fn kind(&self) -> &str {
        &self.kind
    }
}

impl<'de> Deserialize<'de> for HandoffTargetUnknown {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut value = serde_json::Map::<String, serde_json::Value>::deserialize(d)?;
        let kind = value
            .remove("kind")
            .and_then(|v| v.as_str().map(str::to_owned))
            .filter(|k| !k.is_empty())
            .ok_or_else(|| de::Error::custom("invalid handoff target"))?;
        if KNOWN_TARGET_KINDS.contains(&kind.as_str()) {
            return Err(de::Error::custom("invalid handoff target"));
        }
        Ok(Self {
            kind,
            fields: value.into_iter().collect(),
        })
    }
}

fn unknown_target_schema(schema: &mut schemars::Schema) {
    if let Some(properties) = schema.get_mut("properties").and_then(|p| p.as_object_mut()) {
        properties.insert(
            "kind".into(),
            serde_json::json!({"type": "string", "minLength": 1, "not": {"enum": KNOWN_TARGET_KINDS}}),
        );
    }
}

impl<'de> Deserialize<'de> for HandoffTarget {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)
            .map_err(|_| de::Error::custom("invalid handoff target"))?;
        match value.get("kind").and_then(|k| k.as_str()) {
            Some(kind) if KNOWN_TARGET_KINDS.contains(&kind) => serde_json::from_value(value)
                .map(Self::Known)
                .map_err(|_| de::Error::custom("invalid handoff target")),
            Some(_) => serde_json::from_value(value)
                .map(Self::Unknown)
                .map_err(|_| de::Error::custom("invalid handoff target")),
            None => Err(de::Error::custom("invalid handoff target")),
        }
    }
}

/// The value-free card of a `handoff` request: what to do, where, and what is held.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestHandoff {
    pub target: HandoffTarget,
    pub title: HandoffTitle,
    pub location: HandoffLocation,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_and_unknown_targets_round_trip() {
        for value in [
            json!({"kind": "browser", "tabId": "tab-1"}),
            json!({"kind": "desktop", "controlId": "control:1"}),
            json!({"kind": "phone", "deviceId": "p-1", "extra": [1, 2]}),
        ] {
            let target: HandoffTarget = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(&target).unwrap(), value);
        }
        let unknown: HandoffTarget =
            serde_json::from_value(json!({"kind": "phone", "deviceId": "p-1"})).unwrap();
        assert!(matches!(unknown, HandoffTarget::Unknown(ref u) if u.kind() == "phone"));
    }

    #[test]
    fn malformed_targets_and_text_are_refused() {
        for value in [
            json!({"kind": "browser"}),
            json!({"kind": "browser", "tabId": "  "}),
            json!({"kind": "browser", "tabId": "t", "controlId": "c"}),
            json!({"kind": "desktop", "tabId": "t"}),
            json!({"kind": ""}),
            json!({"tabId": "t"}),
            json!("browser"),
        ] {
            assert!(
                serde_json::from_value::<HandoffTarget>(value.clone()).is_err(),
                "{value}"
            );
        }
        let card = |title: &str, location: &str| {
            serde_json::from_value::<RequestHandoff>(json!({
                "target": {"kind": "browser", "tabId": "tab-1"},
                "title": title,
                "location": location,
            }))
        };
        assert!(
            card(
                "Finish a step in Sign in",
                "The agent's browser tab on this environment."
            )
            .is_ok()
        );
        assert!(card(" ", "x").is_err());
        assert!(card("a\nb", "x").is_err());
        assert!(card("x", "a\r\nb").is_err());
        assert!(card(&"t".repeat(201), "x").is_err());
        assert!(card(&"t".repeat(200), &"l".repeat(300)).is_ok());
        assert!(card("x", &"l".repeat(301)).is_err());
    }
}
