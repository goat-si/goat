//! Stage 0 hand-off requests (lane P3-V, owner decision 2026-11-29).
//!
//! An agent asks a person to finish a step on the browser tab or desktop it drives (GOAT v1
//! `apps/server/src/preview/PreviewHandoffs.ts` @ 916b5ccc1b2). The request is
//! `request.opened` kind [crate::RequestKind::Handoff] carrying a [RequestHandoff]; its expiry is
//! `RequestOpened.expiresAt`, which the host sets 30 minutes out (v1 `REQUEST_MINUTES`, :45). v1's
//! desktop target carried its control's own `expiresAt` (:514-517); GOAT 2 keeps one expiry, on the
//! request.
//!
//! How it resolves (`request.resolved` outcome), from v1's handoff states (`handoff.ts:14-22`,
//! `PreviewHandoffs.ts`):
//! - `accept`: the person handed it back (v1 `completed`, :295-326); the dock sends it as
//!   `resolve_request {outcome: accept}`.
//! - `cancel`: the person stopped the agent there, or the tab or desktop closed or was replaced
//!   (v1 `cancelled`, :250-254, :386-422).
//! - `expired`: its `expiresAt` passed (v1 `expired`, `Handoffs.sweep`).
//! - `withdrawn`: the asking turn ended or its thread was put away (v1 cancels these as the
//!   agent's own end so no wake follows, :433-440).
//!
//! Value-free: no URL and no page text. Taking the screen over is `handoff_take_over` (no log
//! line; v1 `opened`, :341-355, which records nothing GOAT 2 needs to keep).

use std::borrow::Cow;

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use ts_rs::TS;

use crate::serde_util::is_ecmascript_whitespace;

/// ECMAScript `\s` (WhiteSpace and LineTerminator) as literal characters, so the schema regex and
/// serde's [is_ecmascript_whitespace] trim agree in every regex engine (Rust `\s` differs: it
/// includes U+0085 and excludes U+FEFF).
const ES_SPACE: &str = "\t\n\u{b}\u{c}\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";

/// One trimmed, non-blank line (no CR, LF, U+2028 or U+2029 inside) without "://" (value-free: never a URL). Shared by the text types.
fn check_line(raw: &str, max: usize) -> Result<String, &'static str> {
    let value = raw.trim_matches(is_ecmascript_whitespace);
    if value.is_empty()
        || value.contains(['\r', '\n', '\u{2028}', '\u{2029}'])
        || value.contains("://")
        || value.encode_utf16().count() > max
    {
        return Err("invalid handoff text");
    }
    Ok(value.to_owned())
}

fn line_schema(max: usize) -> schemars::Schema {
    // Optional surrounding ECMAScript whitespace (serde trims it), then a non-space first and last
    // character and no line break (CR, LF, U+2028, U+2029); "://" refused.
    let pattern = format!(
        "^[{ES_SPACE}]*[^{ES_SPACE}](?:[^\r\n\u{2028}\u{2029}]*[^{ES_SPACE}])?[{ES_SPACE}]*$"
    );
    schemars::json_schema!({
        "type": "string",
        "minLength": 1,
        "maxLength": max,
        "pattern": pattern,
        "not": {"pattern": "://"},
    })
}

macro_rules! handoff_text {
    ($(#[$meta:meta])* $name:ident, $max:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
        #[serde(transparent)]
        pub struct $name(String);

        impl $name {
            /// Trim and check, as the reader does.
            pub fn parse(raw: &str) -> Result<Self, &'static str> {
                check_line(raw, $max).map(Self)
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(d).map_err(|_| de::Error::custom("invalid handoff text"))?;
                Self::parse(&raw).map_err(de::Error::custom)
            }
        }

        impl TS for $name {
            type WithoutGenerics = Self;
            type OptionInnerType = Self;
            fn name(_: &ts_rs::Config) -> String {
                "string".to_owned()
            }
            fn inline(_: &ts_rs::Config) -> String {
                "string".to_owned()
            }
            fn decl(_: &ts_rs::Config) -> String {
                format!("type {} = string;", stringify!($name))
            }
            fn decl_concrete(cfg: &ts_rs::Config) -> String {
                <Self as TS>::decl(cfg)
            }
        }

        impl JsonSchema for $name {
            fn inline_schema() -> bool {
                true
            }
            fn schema_name() -> Cow<'static, str> {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                line_schema($max)
            }
        }
    };
}

handoff_text! {
    /// What the person is asked to do there: one line of at most 200 UTF-16 units (v1
    /// `resolveTarget` titles, `PreviewHandoffs.ts:485-523`: "Finish a step in <tab title>").
    HandoffTitle, 200
}
handoff_text! {
    /// Where the person finds it: one line of at most 300 UTF-16 units (v1 `location`,
    /// `PreviewHandoffs.ts:485-523`), without the page URL.
    HandoffLocation, 300
}
handoff_text! {
    /// A tab or computer use control id: one line of at most 256 UTF-16 units.
    HandoffTargetId, 256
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
    /// A phone the asking thread drives, paused on its own Face ID, Touch ID or passcode prompt
    /// (`phone.waitAuth`). The host opens and closes it; `device_id` is the device's id on this
    /// host (a UDID or serial), never a URL.
    Phone { device_id: HandoffTargetId },
    /// An external MCP server on this host that needs the person to sign in again. The host opens it when a call of the
    /// thread is refused, and closes it when that sign-in is done.
    #[serde(rename = "mcp_sign_in")]
    McpSignIn {
        /// The server's name in the host's settings.
        server: HandoffTargetId,
        /// The connector account to sign in, absent for a server with one sign-in.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        account_id: Option<HandoffTargetId>,
        /// The sign-in works, and the server asks for more permissions.
        #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
        #[ts(optional, as = "Option<bool>")]
        more_access: bool,
    },
}

const KNOWN_TARGET_KINDS: [&str; 4] = ["browser", "desktop", "phone", "mcp_sign_in"];

/// A target kind from a newer build. Never originated by this build (the store refuses an append
/// carrying one); preserved verbatim through checkpoints and caches like every `Unknown(raw)`
/// (3h-1 rule: the newer build that wrote it validated it). Its TypeScript `kind` is branded (as
/// the C5-2b unknown status unions), so a known kind with missing fields cannot pass as unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[schemars(transform = unknown_target_schema)]
pub struct HandoffTargetUnknown {
    #[ts(type = "string & { readonly __unknownHandoffTarget: unique symbol }")]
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

crate::open_enum! {
    /// Why only a person can do the step.
    pub enum HandoffNeed {
    Captcha => "captcha",
    AuthWall => "auth_wall",
    OAuth => "oauth",
    TwoFactor => "two_factor",
    Payment => "payment",
    /// Anything else. The title says what.
    Custom => "custom",
    }
}

/// The value-free card of a `handoff` request: what to do, where, and what is held.
///
/// The host builds `title` and `location` from v1's fixed copy (`PreviewHandoffs.ts:485-523`:
/// "Finish a step in ...", "Finish a step on this computer", "The agent's browser tab ...", "The
/// computer this environment runs on ...") and never from page content; a tab title, if used, is
/// the agent's own label. The contract refuses any text containing "://", so no URL is ever
/// stored; page text in general cannot be detected reliably and is the host's rule.
///
/// Bounds: `title` 200, `location` 300 and target ids 256, counted by serde in UTF-16 units after
/// ECMAScript trimming (authoritative); the JSON Schema's `maxLength` counts code points before
/// trimming, the closest bound it can state, so padded or astral text at a bound may differ (the
/// residual accepted in C5-1, C5-2b and host_status).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RequestHandoff {
    pub target: HandoffTarget,
    pub title: HandoffTitle,
    pub location: HandoffLocation,
    /// Absent when the host does not know it, and on requests written before this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub need: Option<HandoffNeed>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn schema_valid<T: JsonSchema>(value: &serde_json::Value) -> bool {
        let schema = serde_json::to_value(schemars::schema_for!(T)).unwrap();
        jsonschema::validator_for(&schema).unwrap().is_valid(value)
    }

    #[test]
    fn known_and_unknown_targets_round_trip() {
        for value in [
            json!({"kind": "browser", "tabId": "tab-1"}),
            json!({"kind": "desktop", "controlId": "control:1"}),
            json!({"kind": "phone", "deviceId": "00008110-001A"}),
            json!({"kind": "kiosk", "deviceId": "p-1", "extra": [1, 2]}),
        ] {
            let target: HandoffTarget = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(&target).unwrap(), value);
            assert!(schema_valid::<HandoffTarget>(&value), "{value}");
        }
        let unknown: HandoffTarget =
            serde_json::from_value(json!({"kind": "kiosk", "deviceId": "p-1"})).unwrap();
        assert!(matches!(unknown, HandoffTarget::Unknown(ref u) if u.kind() == "kiosk"));
        let phone: HandoffTarget =
            serde_json::from_value(json!({"kind": "phone", "deviceId": "p-1"})).unwrap();
        assert!(matches!(
            phone,
            HandoffTarget::Known(HandoffTargetKnown::Phone { ref device_id }) if device_id.as_str() == "p-1"
        ));
    }

    #[test]
    fn malformed_targets_are_refused_by_serde_and_schema() {
        for value in [
            json!({"kind": "browser"}),
            json!({"kind": "browser", "tabId": "  "}),
            json!({"kind": "browser", "tabId": "t", "controlId": "c"}),
            json!({"kind": "desktop", "tabId": "t"}),
            json!({"kind": "phone"}),
            json!({"kind": "phone", "deviceId": "d", "tabId": "t"}),
            json!({"kind": ""}),
            json!({"tabId": "t"}),
            json!("browser"),
        ] {
            assert!(
                serde_json::from_value::<HandoffTarget>(value.clone()).is_err(),
                "{value}"
            );
            assert!(
                !schema_valid::<HandoffTarget>(&value),
                "schema accepted {value}"
            );
        }
    }

    /// Serde and the schema accept and refuse the same text (lane C review: whitespace parity,
    /// "://" guard, one line, bounds).
    #[test]
    fn text_rules_agree_between_serde_and_schema() {
        let cases: [(&str, bool); 18] = [
            ("Finish a step in Sign in", true),
            ("  padded  ", true),
            ("\u{feff}x\u{feff}", true),
            ("\u{3000}x", true),
            // U+0085 is not ECMAScript whitespace: kept, so the text is not blank.
            ("\u{85}x", true),
            ("\u{85}", true),
            (" ", false),
            ("\u{feff}", false),
            ("\u{2028}", false),
            ("a\nb", false),
            ("a\r\nb", false),
            ("a\u{2028}", true),
            ("a\u{2028}b", false),
            ("a\u{2029}b", false),
            ("see https://evil.example", false),
            ("x://y", false),
            ("file:/no-double-slash", true),
            ("", false),
        ];
        for (text, ok) in cases {
            assert_eq!(HandoffTitle::parse(text).is_ok(), ok, "serde {text:?}");
            assert_eq!(
                schema_valid::<HandoffTitle>(&json!(text)),
                ok,
                "schema {text:?}"
            );
            assert_eq!(
                HandoffLocation::parse(text).is_ok(),
                ok,
                "location serde {text:?}"
            );
            assert_eq!(
                schema_valid::<HandoffLocation>(&json!(text)),
                ok,
                "location schema {text:?}"
            );
            assert_eq!(
                HandoffTargetId::parse(text).is_ok(),
                ok,
                "id serde {text:?}"
            );
            assert_eq!(
                schema_valid::<HandoffTargetId>(&json!(text)),
                ok,
                "id schema {text:?}"
            );
        }
        assert!(HandoffTitle::parse(&"t".repeat(200)).is_ok());
        assert!(HandoffTitle::parse(&"t".repeat(201)).is_err());
        assert!(!schema_valid::<HandoffTitle>(&json!("t".repeat(201))));
        assert!(HandoffLocation::parse(&"l".repeat(300)).is_ok());
        assert!(HandoffLocation::parse(&"l".repeat(301)).is_err());
    }

    #[test]
    fn errors_never_quote_the_text() {
        let error = serde_json::from_value::<RequestHandoff>(json!({
            "target": {"kind": "browser", "tabId": "tab-1"},
            "title": "marker://x",
            "location": "l",
        }))
        .unwrap_err()
        .to_string();
        assert!(!error.contains("marker"), "{error}");
    }
}
