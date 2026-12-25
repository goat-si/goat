//! Field helpers that keep JSON `null` distinct from an absent field.

use serde::{Deserialize, Deserializer};

/// For `Option<serde_json::Value>` fields with `#[serde(default)]`: an absent field is `None`,
/// an explicit `null` is `Some(Value::Null)` (v1 `Schema.optional(Schema.Unknown)`).
pub fn present_value<'de, D>(deserializer: D) -> Result<Option<serde_json::Value>, D::Error>
where
    D: Deserializer<'de>,
{
    serde_json::Value::deserialize(deserializer).map(Some)
}

/// For `Option<Option<T>>` fields with `#[serde(default)]`: absent is `None`, `null` is
/// `Some(None)`, a value is `Some(Some(v))` (v1 `Schema.optional(Schema.NullOr(T))`).
pub fn present_nullable<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// As with [present_nullable], but require a nonblank thread identifier when given.
pub(crate) fn present_nullable_thread_id<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<crate::ThreadId>>, D::Error> {
    Option::<crate::ProjectText>::deserialize(d)
        .map(|v| Some(v.map(|id| crate::ThreadId::from(id.as_str()))))
}

/// [present_nullable_thread_id] for a project id.
pub(crate) fn present_nullable_project_id<'de, D: Deserializer<'de>>(
    d: D,
) -> Result<Option<Option<crate::ProjectId>>, D::Error> {
    Option::<crate::ProjectText>::deserialize(d)
        .map(|v| Some(v.map(|id| crate::ProjectId::new(id.as_str()))))
}

/// For v1 `Schema.NullOr(T)` fields (key required, value may be `null`): with
/// `deserialize_with` and no `default`, serde reports a missing key instead of reading `None`.
/// Pair with `#[schemars(required)]` so the schema requires the key too.
pub fn required_nullable<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer)
}

/// Schema stand-in for a required nullable field: the `Option<T>` schema (`T` or `null`), but
/// not reported as optional, so the key is listed in `required`. Use with
/// `#[schemars(with = "crate::serde_util::Nullable<T>")]` next to [required_nullable].
pub struct Nullable<T>(std::marker::PhantomData<T>);

impl<T: schemars::JsonSchema> schemars::JsonSchema for Nullable<T> {
    fn inline_schema() -> bool {
        true
    }

    fn schema_name() -> std::borrow::Cow<'static, str> {
        format!("Nullable_{}", T::schema_name()).into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        <Option<T> as schemars::JsonSchema>::json_schema(generator)
    }
}

/// ECMAScript `\s` (WhiteSpace and LineTerminator, ECMA-262), so serde and JSON Schema `\S` agree.
/// It differs from `char::is_whitespace`: it includes U+FEFF and excludes U+0085.
pub fn is_ecmascript_whitespace(c: char) -> bool {
    matches!(
        c,
        '\u{9}' | '\u{a}' | '\u{b}' | '\u{c}' | '\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Enforces [crate::limits::MAX_SAFE_WIRE_INTEGER] on a `u64` wire field in both directions, so
/// Rust never writes or accepts a counter JavaScript cannot represent exactly. Use with
/// `#[serde(with = "crate::serde_util::safe_u64")]`.
pub mod safe_u64 {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    use crate::limits::MAX_SAFE_WIRE_INTEGER;

    fn message(value: u64) -> String {
        format!("{value} is above the safe wire integer {MAX_SAFE_WIRE_INTEGER}")
    }

    pub fn serialize<S: Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        if *value > MAX_SAFE_WIRE_INTEGER {
            return Err(<S::Error as ser::Error>::custom(message(*value)));
        }
        serializer.serialize_u64(*value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        let value = u64::deserialize(deserializer)?;
        if value > MAX_SAFE_WIRE_INTEGER {
            return Err(<D::Error as de::Error>::custom(message(value)));
        }
        Ok(value)
    }
}

/// The signed counterpart of [safe_u64]: values stay within +/- [crate::limits::MAX_SAFE_WIRE_INTEGER].
pub mod safe_i64 {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    use crate::limits::MAX_SAFE_WIRE_INTEGER;

    fn in_range(value: i64) -> bool {
        value.unsigned_abs() <= MAX_SAFE_WIRE_INTEGER
    }

    pub fn serialize<S: Serializer>(value: &i64, serializer: S) -> Result<S::Ok, S::Error> {
        if !in_range(*value) {
            return Err(<S::Error as ser::Error>::custom(format!(
                "{value} is outside the safe wire integer range"
            )));
        }
        serializer.serialize_i64(*value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
        let value = i64::deserialize(deserializer)?;
        if !in_range(value) {
            return Err(<D::Error as de::Error>::custom(format!(
                "{value} is outside the safe wire integer range"
            )));
        }
        Ok(value)
    }
}

/// [safe_u64] for `Option<u64>` fields (combine with `default` and `skip_serializing_if`).
macro_rules! bounded_f64 {
    ($(#[$meta:meta])* $module:ident, $min:expr, $max:expr) => {
        $(#[$meta])*
        pub mod $module {
            use serde::{Deserialize, Deserializer, Serializer, de::Error, ser};

            fn check(value: f64) -> Result<f64, String> {
                if value.is_finite() && ($min..=$max).contains(&value) {
                    Ok(value)
                } else {
                    Err(format!("expected a number from {} to {}, got {value}", $min, $max))
                }
            }

            pub fn serialize<S: Serializer>(value: &f64, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_f64(check(*value).map_err(<S::Error as ser::Error>::custom)?)
            }

            pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
                check(f64::deserialize(deserializer)?).map_err(D::Error::custom)
            }
        }
    };
}

bounded_f64!(
    /// A finite fraction from 0 to 1 in both directions (v1 `Fraction`, `computerUseOverlay.ts:20`).
    fraction, 0.0, 1.0
);
bounded_f64!(
    /// A finite percentage from 0 to 100 in both directions (v1 `usedPercent`).
    percent, 0.0, 100.0
);

/// [safe_u64] for `Option<u64>` fields (combine with `default` and `skip_serializing_if`).
pub mod safe_u64_opt {
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        match value {
            Some(v) => super::safe_u64::serialize(v, serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        #[derive(Deserialize)]
        struct Wrap(#[serde(with = "super::safe_u64")] u64);
        Ok(Option::<Wrap>::deserialize(deserializer)?.map(|Wrap(v)| v))
    }
}

/// [safe_u64] for absent-only `Option<u64>` fields (rejects explicit `null` to match JSON Schema).
pub mod safe_u64_nonnull {
    use serde::{Deserializer, Serializer};

    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        super::safe_u64_opt::serialize(value, serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        super::safe_u64::deserialize(deserializer).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use crate::limits::MAX_SAFE_WIRE_INTEGER;
    use crate::turn_item::PlanStep;
    use crate::*;
    use serde_json::json;

    fn line(seq: u64) -> LogLine {
        LogLine::new(
            seq,
            "2026-11-28T00:00:00Z",
            LogEvent::RunFinished(RunFinished {
                stopped_by: None,
                run_id: RunId::from("run-1"),
                outcome: RunOutcome::Completed,
                reason: None,
                token_usage: None,
                model_unavailable: None,
            }),
        )
    }

    #[test]
    fn max_safe_seq_round_trips_and_one_more_is_refused_both_ways() {
        let encoded = serde_json::to_value(line(MAX_SAFE_WIRE_INTEGER)).unwrap();
        assert_eq!(encoded["seq"], json!(9_007_199_254_740_991u64));
        let decoded: LogLine = serde_json::from_value(encoded.clone()).unwrap();
        assert_eq!(decoded, line(MAX_SAFE_WIRE_INTEGER));

        assert!(serde_json::to_value(line(MAX_SAFE_WIRE_INTEGER + 1)).is_err());
        let mut too_big = encoded;
        too_big["seq"] = json!(MAX_SAFE_WIRE_INTEGER + 1);
        assert!(serde_json::from_value::<LogLine>(too_big).is_err());
    }

    #[test]
    fn optional_counters_keep_absent_and_enforce_the_bound() {
        let base = json!({"id": "s1", "text": "step", "status": "pending"});
        let step: PlanStep = serde_json::from_value(base.clone()).unwrap();
        assert_eq!(step.duration_ms, None);
        assert_eq!(serde_json::to_value(&step).unwrap(), base);

        let mut ok = base.clone();
        ok["durationMs"] = json!(MAX_SAFE_WIRE_INTEGER);
        let step: PlanStep = serde_json::from_value(ok.clone()).unwrap();
        assert_eq!(serde_json::to_value(&step).unwrap(), ok);

        let mut bad = base;
        bad["durationMs"] = json!(MAX_SAFE_WIRE_INTEGER + 1);
        assert!(serde_json::from_value::<PlanStep>(bad).is_err());
        let step = PlanStep {
            duration_ms: Some(MAX_SAFE_WIRE_INTEGER + 1),
            ..step
        };
        assert!(serde_json::to_value(&step).is_err());
    }
}

/// v1 `BotInstructions` character limit ([crate::limits::BOT_INSTRUCTIONS_MAX_CHARS]), checked when
/// reading and writing, the same rule as the JSON Schema `maxLength`. v1's UTF-8 byte cap is the
/// host bot store's ([crate::limits::BOT_INSTRUCTIONS_MAX_BYTES]).
pub mod instructions {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    use crate::limits::BOT_INSTRUCTIONS_MAX_CHARS;

    fn check(value: &str) -> Result<(), String> {
        if value.chars().count() > BOT_INSTRUCTIONS_MAX_CHARS {
            return Err(format!(
                "bot instructions must fit in {BOT_INSTRUCTIONS_MAX_CHARS} characters"
            ));
        }
        Ok(())
    }

    pub fn serialize<S: Serializer>(
        value: &Option<String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(text) => {
                check(text).map_err(<S::Error as ser::Error>::custom)?;
                serializer.serialize_some(text)
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        let value = Option::<String>::deserialize(deserializer)?;
        if let Some(text) = &value {
            check(text).map_err(<D::Error as de::Error>::custom)?;
        }
        Ok(value)
    }
}

/// v1 `SignInUrl` (`providerSetup.ts`): trimmed, non-empty, at most 16384 characters, and
/// `http(s)://` only, because clients open it. Checked when reading and writing; the JSON Schema
/// carries the same rule as a pattern (http(s) prefix, no trailing ECMAScript whitespace, the set
/// JavaScript `trim` removes) and length.
pub mod sign_in_url {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub const MAX_CHARS: usize = 16_384;

    pub fn check(value: &str) -> Result<(), String> {
        let lower = value.get(..8).unwrap_or(value).to_ascii_lowercase();
        let http = lower.starts_with("http://") || lower.starts_with("https://");
        if value.is_empty()
            || value.trim_matches(super::is_ecmascript_whitespace) != value
            || value.chars().count() > MAX_CHARS
            || !http
        {
            return Err(
                "a sign-in URL must be a trimmed http(s) URL of at most 16384 characters".into(),
            );
        }
        Ok(())
    }

    pub fn serialize<S: Serializer>(value: &str, serializer: S) -> Result<S::Ok, S::Error> {
        check(value).map_err(<S::Error as ser::Error>::custom)?;
        serializer.serialize_str(value)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
        let value = String::deserialize(deserializer)?;
        check(&value).map_err(<D::Error as de::Error>::custom)?;
        Ok(value)
    }
}

/// [sign_in_url] for nullable fields (combine with `default`).
pub mod sign_in_url_opt {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    pub fn serialize<S: Serializer>(
        value: &Option<String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(url) => {
                super::sign_in_url::check(url).map_err(<S::Error as ser::Error>::custom)?;
                serializer.serialize_some(url)
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        let value = Option::<String>::deserialize(deserializer)?;
        if let Some(url) = &value {
            super::sign_in_url::check(url).map_err(<D::Error as de::Error>::custom)?;
        }
        Ok(value)
    }
}

/// `RequestOpened.context`: at most [crate::limits::REQUEST_CONTEXT_MAX_CHARS] characters, checked
/// when reading and writing; the JSON Schema carries the same `maxLength`.
pub mod request_context {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};

    use crate::limits::REQUEST_CONTEXT_MAX_CHARS;

    fn check(value: &str) -> Result<(), String> {
        if value.chars().count() > REQUEST_CONTEXT_MAX_CHARS {
            return Err(format!(
                "context must be at most {REQUEST_CONTEXT_MAX_CHARS} characters"
            ));
        }
        Ok(())
    }

    pub fn serialize<S: Serializer>(
        value: &Option<String>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        match value {
            Some(text) => {
                check(text).map_err(<S::Error as ser::Error>::custom)?;
                serializer.serialize_some(text)
            }
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<String>, D::Error> {
        let value = Option::<String>::deserialize(deserializer)?;
        if let Some(text) = &value {
            check(text).map_err(<D::Error as de::Error>::custom)?;
        }
        Ok(value)
    }
}

#[cfg(test)]
mod part2_tests {
    use crate::*;

    fn bot(instructions: Option<String>) -> BotProfile {
        BotProfile {
            default_work_machine_id: None,
            fast_routing: None,
            cache_policy: None,
            runtime_mode: None,
            tools: None,
            connectors: None,
            bot_id: BotId::from("bot-1"),
            name: "Bot".into(),
            purpose: String::new(),
            face: BotFace {
                shape: "round".into(),
                color: "blue".into(),
                goat: false,
                image_url: None,
                image_crop: None,
            },
            role: BotRole::Member,
            session_thread_id: ThreadId::from("thr-1"),
            default_model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("codex"),
                model: "gpt".into(),
                options: None,
            },
            instructions,
            archived_at: None,
            exclude_shared_memory: false,
            capabilities: None,
            trust_origin: Default::default(),
            approved_fallbacks: Vec::new(),
            final_confirm: false,
            chat_tabs: Vec::new(),
        }
    }

    #[test]
    fn instructions_enforce_the_character_limit_both_ways() {
        use crate::limits::BOT_INSTRUCTIONS_MAX_CHARS;
        // Multibyte text at the character limit is accepted (the byte cap is the host store's).
        let at_limit = "\u{e9}".repeat(BOT_INSTRUCTIONS_MAX_CHARS);
        let json = serde_json::to_value(bot(Some(at_limit.clone()))).unwrap();
        assert_eq!(
            serde_json::from_value::<BotProfile>(json)
                .unwrap()
                .instructions,
            Some(at_limit)
        );
        let over = "a".repeat(BOT_INSTRUCTIONS_MAX_CHARS + 1);
        assert!(serde_json::to_value(bot(Some(over.clone()))).is_err());
        let mut json = serde_json::to_value(bot(None)).unwrap();
        json["instructions"] = serde_json::Value::String(over);
        assert!(serde_json::from_value::<BotProfile>(json).is_err());
    }

    #[test]
    fn sign_in_urls_are_http_only_both_ways() {
        use crate::serde_util::sign_in_url::check;
        assert!(check("https://auth.example.com/x").is_ok());
        assert!(check("HTTP://auth.example.com/x").is_ok());
        assert!(check("javascript:alert(1)").is_err());
        assert!(check(" https://padded.example.com").is_err());
        assert!(check("").is_err());
        let state = ProviderAuthState {
            instance_id: ProviderInstanceId::from("codex"),
            phase: ProviderAuthPhase::Waiting,
            flow_id: None,
            authorization_url: Some("javascript:alert(1)".into()),
            expires_at: None,
            message: None,
            methods: None,
            interaction: None,
            credential_owner: None,
            loopback_relay: None,
            failure: None,
        };
        assert!(serde_json::to_value(&state).is_err());
    }
}

/// Positive safe wire integer, optional.
pub mod positive_safe_u64_opt {
    use serde::{Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(value: &Option<u64>, serializer: S) -> Result<S::Ok, S::Error> {
        if *value == Some(0) {
            return Err(<S::Error as ser::Error>::custom("must be positive"));
        }
        super::safe_u64_opt::serialize(value, serializer)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Option<u64>, D::Error> {
        let value = super::safe_u64_opt::deserialize(deserializer)?;
        if value == Some(0) {
            return Err(<D::Error as de::Error>::custom("must be positive"));
        }
        Ok(value)
    }
}
pub mod currency {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    fn valid(v: &str) -> bool {
        !v.is_empty()
            && v.chars().count() <= 32
            && v.trim_matches(super::is_ecmascript_whitespace) == v
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        if !valid(v) {
            return Err(<S::Error as ser::Error>::custom("invalid currency"));
        }
        s.serialize_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?;
        if !valid(&v) {
            return Err(<D::Error as de::Error>::custom("invalid currency"));
        }
        Ok(v)
    }
}

/// v1 setup response validation; lengths are JavaScript UTF-16 code units.
pub mod auth_terminal_data {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    fn check(v: &str) -> Result<(), &'static str> {
        if v.encode_utf16().count() > 4096 {
            Err("terminal data too long")
        } else {
            Ok(())
        }
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        check(v).map_err(ser::Error::custom)?;
        s.serialize_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?;
        check(&v).map_err(de::Error::custom)?;
        Ok(v)
    }
}
pub mod auth_values {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    use std::collections::BTreeMap;
    fn check(v: &BTreeMap<String, String>) -> Result<(), &'static str> {
        if v.len() > 16 {
            return Err("too many credential fields");
        }
        for (k, value) in v {
            if k.is_empty()
                || k.trim_matches(super::is_ecmascript_whitespace) != k
                || k.encode_utf16().count() > 128
            {
                return Err("invalid credential field name");
            }
            if value.encode_utf16().count() > 16384 {
                return Err("credential value too long");
            }
        }
        Ok(())
    }
    pub fn serialize<S: Serializer>(v: &BTreeMap<String, String>, s: S) -> Result<S::Ok, S::Error> {
        check(v).map_err(ser::Error::custom)?;
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, String>, D::Error> {
        // v1 decodes each key as a SetupOperationId (TrimmedNonEmptyString): trim first, as
        // JavaScript `trim` does. Two keys that trim to the same name are refused rather than one
        // silently winning.
        let raw = BTreeMap::<String, String>::deserialize(d)?;
        let mut v = BTreeMap::new();
        for (k, value) in raw {
            let k = k.trim_matches(super::is_ecmascript_whitespace).to_owned();
            if v.insert(k, value).is_some() {
                return Err(de::Error::custom("duplicate credential field name"));
            }
        }
        check(&v).map_err(de::Error::custom)?;
        Ok(v)
    }
}
macro_rules! bounded_auth_dimension {
    ($module:ident, $max:expr) => {
        pub mod $module {
            use serde::{Deserialize, Deserializer, Serializer, de, ser};
            pub fn serialize<S: Serializer>(v: &u16, s: S) -> Result<S::Ok, S::Error> {
                if !(1..=$max).contains(v) {
                    return Err(ser::Error::custom("invalid terminal dimension"));
                }
                s.serialize_u16(*v)
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u16, D::Error> {
                let v = u16::deserialize(d)?;
                if !(1..=$max).contains(&v) {
                    return Err(de::Error::custom("invalid terminal dimension"));
                }
                Ok(v)
            }
        }
    };
}
bounded_auth_dimension!(auth_cols, 500);
bounded_auth_dimension!(auth_rows, 200);

/// An optional key whose present value must not be null.
pub fn present_nonnull<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// A trimmed nonempty v1 SetupOperationId.
pub mod auth_operation_id {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    fn check(v: &str) -> Result<(), &'static str> {
        if v.is_empty()
            || v.trim_matches(super::is_ecmascript_whitespace) != v
            || v.encode_utf16().count() > 128
        {
            Err("invalid setup operation id")
        } else {
            Ok(())
        }
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        check(v).map_err(ser::Error::custom)?;
        s.serialize_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        // v1 TrimmedNonEmptyString trims before checking; serde returns the trimmed id.
        let v = String::deserialize(d)?
            .trim_matches(super::is_ecmascript_whitespace)
            .to_owned();
        check(&v).map_err(de::Error::custom)?;
        Ok(v)
    }
}

/// `set_provider_instance.config` (v1 `ProviderUpdateInput.config`, providerManagement.ts:28-31): at
/// most 32 keys, each a nonblank key of at most 128 UTF-16 units, each value a string of at most
/// 4096 UTF-16 units or `null` (removes the key). The host validates keys per driver.
pub mod provider_config {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    use std::collections::BTreeMap;
    pub const MAX_KEYS: usize = 32;
    pub(crate) fn check(v: &BTreeMap<String, Option<String>>) -> Result<(), &'static str> {
        if v.len() > MAX_KEYS {
            return Err("too many config keys");
        }
        for (k, value) in v {
            if !k.chars().any(|c| !super::is_ecmascript_whitespace(c))
                || k.encode_utf16().count() > 128
            {
                return Err("invalid config key");
            }
            if value
                .as_ref()
                .is_some_and(|s| s.encode_utf16().count() > 4096)
            {
                return Err("config value too long");
            }
        }
        Ok(())
    }
    pub fn serialize<S: Serializer>(
        v: &BTreeMap<String, Option<String>>,
        s: S,
    ) -> Result<S::Ok, S::Error> {
        check(v).map_err(ser::Error::custom)?;
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<BTreeMap<String, Option<String>>, D::Error> {
        let v = BTreeMap::<String, Option<String>>::deserialize(d)?;
        check(&v).map_err(de::Error::custom)?;
        Ok(v)
    }
}

/// v1 `ProviderInstanceEnvironmentVariableName` (providerInstance.ts:33-36): a
/// `TrimmedNonEmptyString` matching `^[a-zA-Z_][a-zA-Z0-9_]*$`, at most 128. Serde trims ECMAScript
/// whitespace first and returns the trimmed name, as v1 decodes it.
pub mod provider_env_name {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub(crate) fn valid(v: &str) -> bool {
        let mut chars = v.chars();
        v.len() <= 128
            && chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }
    pub fn serialize<S: Serializer>(v: &str, s: S) -> Result<S::Ok, S::Error> {
        if !valid(v) {
            return Err(ser::Error::custom("invalid environment variable name"));
        }
        s.serialize_str(v)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let v = String::deserialize(d)?
            .trim_matches(super::is_ecmascript_whitespace)
            .to_owned();
        if !valid(&v) {
            return Err(de::Error::custom("invalid environment variable name"));
        }
        Ok(v)
    }
}

/// An environment variable value: a string of at most 16384 UTF-16 units, or `null` (removes the
/// variable). The key is required, as in v1 `EnvironmentPatch`.
pub mod provider_env_value {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    fn too_long(v: &Option<String>) -> bool {
        v.as_ref().is_some_and(|s| s.encode_utf16().count() > 16384)
    }
    pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        if too_long(v) {
            return Err(ser::Error::custom("environment variable value too long"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let v = Option::<String>::deserialize(d)?;
        if too_long(&v) {
            return Err(de::Error::custom("environment variable value too long"));
        }
        Ok(v)
    }
}

/// `set_provider_instance.environment`: at most 32 entries; two entries naming the same variable
/// (after trimming) are refused rather than one silently winning.
pub mod provider_env_patch {
    use crate::ProviderEnvironmentPatch;
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    pub const MAX_ENTRIES: usize = 32;
    fn check(v: &[ProviderEnvironmentPatch]) -> Result<(), &'static str> {
        if v.len() > MAX_ENTRIES {
            return Err("too many environment variables");
        }
        let mut seen = std::collections::BTreeSet::new();
        if v.iter().any(|e| !seen.insert(e.name.as_str())) {
            return Err("duplicate environment variable name");
        }
        Ok(())
    }
    pub fn serialize<S: Serializer>(
        v: &[ProviderEnvironmentPatch],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        check(v).map_err(ser::Error::custom)?;
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(
        d: D,
    ) -> Result<Vec<ProviderEnvironmentPatch>, D::Error> {
        let v = Vec::<ProviderEnvironmentPatch>::deserialize(d)?;
        check(&v).map_err(de::Error::custom)?;
        Ok(v)
    }
}

/// Read-back of set names (config keys or environment variable names): at most 32, each a
/// nonblank name of at most 128 UTF-16 units. Names only, never values.
pub mod provider_set_names {
    use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
    fn check(v: &[String]) -> Result<(), &'static str> {
        if v.len() > 32
            || v.iter().any(|k| {
                !k.chars().any(|c| !super::is_ecmascript_whitespace(c))
                    || k.encode_utf16().count() > 128
            })
        {
            Err("invalid set names")
        } else {
            Ok(())
        }
    }
    pub fn serialize<S: Serializer>(v: &[String], s: S) -> Result<S::Ok, S::Error> {
        check(v).map_err(ser::Error::custom)?;
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        check(&v).map_err(de::Error::custom)?;
        Ok(v)
    }
}

/// A pin order key (v1 orchestrationV2.ts:2998, :3009 `orderKey: TrimmedNonEmptyString`), bounded
/// here to 128 UTF-16 units like the other v1 operation ids: serde trims ECMAScript whitespace and
/// returns the trimmed key; the schema describes the trimmed form.
pub mod pin_order_key {
    pub use super::auth_operation_id::{deserialize, serialize};
}

/// [pin_order_key] for an optional field: absent or null reads as no key (the crate's rule for
/// Option-backed optional fields, packages/contracts-rs/README.md); a present key is validated.
pub mod pin_order_key_opt {
    use serde::{Deserialize, Deserializer, Serializer, de};
    pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(key) => super::auth_operation_id::serialize(key, s),
            None => s.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let Some(raw) = Option::<String>::deserialize(d)? else {
            return Ok(None);
        };
        let key = raw.trim_matches(super::is_ecmascript_whitespace).to_owned();
        if key.is_empty() || key.encode_utf16().count() > 128 {
            return Err(de::Error::custom("invalid pin order key"));
        }
        Ok(Some(key))
    }
}

/// An RFC 3339 UTC-or-offset timestamp as the host writes them: `YYYY-MM-DDTHH:MM:SS`, optional
/// fraction, then `Z` or `+HH:MM` / `-HH:MM`, with field ranges checked. [RFC3339_PATTERN] is
/// the schema's form (ranges are serde's alone).
pub fn is_rfc3339(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| {
        b.get(r.clone())
            .is_some_and(|d| d.iter().all(u8::is_ascii_digit))
    };
    let num = |r: std::ops::Range<usize>| s[r].parse::<u32>().unwrap_or(u32::MAX);
    if b.len() < 20
        || !digits(0..4)
        || b[4] != b'-'
        || !digits(5..7)
        || b[7] != b'-'
        || !digits(8..10)
        || b[10] != b'T'
        || !digits(11..13)
        || b[13] != b':'
        || !digits(14..16)
        || b[16] != b':'
        || !digits(17..19)
    {
        return false;
    }
    let (year, month) = (num(0..4), num(5..7));
    let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
    let days_in_month = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => 0,
    };
    if !(1..=days_in_month).contains(&num(8..10))
        || num(11..13) > 23
        || num(14..16) > 59
        || num(17..19) > 60
    {
        return false;
    }
    let mut i = 19;
    if b[i] == b'.' {
        i += 1;
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    match &b[i..] {
        [b'Z'] => true,
        [sign, ..] if (*sign == b'+' || *sign == b'-') && b.len() == i + 6 => {
            digits(i + 1..i + 3)
                && b[i + 3] == b':'
                && digits(i + 4..i + 6)
                && num(i + 1..i + 3) <= 23
                && num(i + 4..i + 6) <= 59
        }
        _ => false,
    }
}

/// [is_rfc3339] for JSON Schema.
pub const RFC3339_PATTERN: &str =
    r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]+)?(Z|[+-][0-9]{2}:[0-9]{2})$";

/// An optional [is_rfc3339] timestamp: absent or null reads as none; a present value is checked.
pub mod rfc3339_opt {
    use serde::{Deserialize, Deserializer, Serializer, de, ser};
    pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(t) if super::is_rfc3339(t) => s.serialize_str(t),
            Some(_) => Err(ser::Error::custom("not an RFC 3339 timestamp")),
            None => s.serialize_none(),
        }
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        match Option::<String>::deserialize(d)? {
            Some(t) if super::is_rfc3339(&t) => Ok(Some(t)),
            Some(_) => Err(de::Error::custom("not an RFC 3339 timestamp")),
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod rfc3339_tests {
    use super::is_rfc3339;

    #[test]
    fn calendar_dates_and_offsets_are_checked() {
        for ok in [
            "2026-11-30T09:00:00Z",
            "2026-11-30T09:00:00.123Z",
            "2028-02-29T00:00:00Z",
            "2000-02-29T00:00:00+09:00",
            "2026-12-31T23:59:60-05:30",
        ] {
            assert!(is_rfc3339(ok), "{ok}");
        }
        for bad in [
            "2026-02-29T00:00:00Z",
            "1900-02-29T00:00:00Z",
            "2026-02-31T12:00:00Z",
            "2026-04-31T12:00:00Z",
            "2026-13-01T00:00:00Z",
            "2026-00-10T00:00:00Z",
            "2026-11-00T00:00:00Z",
            "2026-11-30T24:00:00Z",
            "2026-11-30T09:00:00",
            "2026-11-30T09:00:00.Z",
            "2026-11-30T09:00:00+0900",
            "2026-11-30 09:00:00Z",
            "tomorrow",
        ] {
            assert!(!is_rfc3339(bad), "{bad}");
        }
    }
}

/// For an absent-only flag: omitted when false.
pub(crate) fn is_false(v: &bool) -> bool {
    !*v
}

pub(crate) fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

/// An absent-only flag that is only ever written as `true`: `false` and null are refused.
pub(crate) fn true_when_present<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    match Option::<bool>::deserialize(d)? {
        Some(true) => Ok(true),
        _ => Err(serde::de::Error::custom("must be true when present")),
    }
}

/// JSON Schema for [true_when_present].
pub(crate) fn true_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({ "const": true })
}
