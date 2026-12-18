//! Live-only screen-run input. No screen runtime is attached in this slice.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de, ser};
use ts_rs::TS;

pub const SCREEN_SOURCE_BYTES: u32 = 64 * 1024;
pub const SCREEN_ARG_BYTES: u32 = 64 * 1024;
pub const SCREEN_RETURN_BYTES: u32 = 64 * 1024;
pub const SCREEN_CONSOLE_BYTES: u32 = 16 * 1024;
pub const SCREEN_HEAP_BYTES: u32 = 16 * 1024 * 1024;
pub const SCREEN_STACK_BYTES: u32 = 1024 * 1024;
pub const SCREEN_CELL_WALL_MS: u32 = 30_000;
/// The longest wall clock a screen cell may ask for with `limits.cellWallMs` (the default stays
/// [`SCREEN_CELL_WALL_MS`]): one input on a physical phone with a busy app takes 5-20 s (#6352).
pub const SCREEN_CELL_WALL_MAX_MS: u32 = 120_000;
pub const SCREEN_CALLS_PER_CELL: u32 = 16;
pub const SCREEN_PENDING_CALLS: u32 = 4;
pub const SCREEN_TREE_BYTES: u32 = 128 * 1024;
pub const SCREEN_IMAGE_BYTES: u32 = 2 * 1024 * 1024;
pub const SCREEN_JOURNAL_ENTRIES: u32 = 64;
pub const SCREEN_ACTIVE_CHILDREN: u32 = 4;

pub const CODE_CALLS_PER_CELL_MAX: u32 = 128;
pub const CODE_PENDING_CALLS_MAX: u32 = 32;
pub const CODE_PARALLEL_MAX: u32 = 32;
pub const CODE_RETURN_BYTES: u32 = 512 * 1024;
pub const CODE_CONSOLE_BYTES: u32 = 64 * 1024;
pub const CODE_TASKS_PER_CELL_MAX: u32 = 4;
pub const CODE_TASKS_PER_TURN_MAX: u32 = 8;
pub const CODE_PER_TOOL_CALLS_MAX: u32 = 16;

fn non_null<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

mod source {
    use super::*;
    fn valid(s: &str) -> bool {
        !s.is_empty() && s.len() <= SCREEN_SOURCE_BYTES as usize
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
        let s = String::deserialize(d)?;
        if !valid(&s) {
            return Err(de::Error::custom("invalid screen source length"));
        }
        Ok(s)
    }
    pub fn serialize<S: Serializer>(s: &str, ser: S) -> Result<S::Ok, S::Error> {
        if !valid(s) {
            return Err(ser::Error::custom("invalid screen source length"));
        }
        ser.serialize_str(s)
    }
}

mod title {
    use super::*;
    fn valid(s: &str) -> bool {
        s.chars().count() <= 80
            && s.chars()
                .any(|c| !crate::serde_util::is_ecmascript_whitespace(c))
            && !s.contains([
                '\r', '\n', '\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}',
            ])
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let s = String::deserialize(d)?;
        if !valid(&s) {
            return Err(de::Error::custom("invalid screen title"));
        }
        Ok(Some(s))
    }
    pub fn serialize<S: Serializer>(s: &Option<String>, ser: S) -> Result<S::Ok, S::Error> {
        if s.as_deref().is_some_and(|s| !valid(s)) {
            return Err(ser::Error::custom("invalid screen title"));
        }
        s.serialize(ser)
    }
}

fn title_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    // Separate searches avoid the ECMAScript '$' match before a final newline. The explicit
    // whitespace set also has the same meaning in JavaScript and Go RE2.
    schemars::json_schema!({
        "type": "string",
        "maxLength": 80,
        "pattern": "[^\\t\\r\\n\\x0B\\x0C \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]",
        "not": {"pattern": "[\\r\\n\\x0B\\x0C\u{85}\u{2028}\u{2029}]"}
    })
}

mod token {
    use super::*;
    fn valid(s: &str) -> bool {
        let Some(body) = s.strip_prefix("scrnv1_") else {
            return false;
        };
        body.len() == 43
            && body.as_bytes()[..42]
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
            && b"AEIMQUYcgkosw048".contains(&body.as_bytes()[42])
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let s = String::deserialize(d)?;
        if !valid(&s) {
            return Err(de::Error::custom("invalid invocation token"));
        }
        Ok(Some(s))
    }
    pub fn serialize<S: Serializer>(s: &Option<String>, ser: S) -> Result<S::Ok, S::Error> {
        if s.as_deref().is_some_and(|s| !valid(s)) {
            return Err(ser::Error::custom("invalid invocation token"));
        }
        s.serialize(ser)
    }
}

mod bounded {
    use super::*;
    pub fn deserialize<'de, D: Deserializer<'de>, const MAX: u32>(
        d: D,
    ) -> Result<Option<u32>, D::Error> {
        let n = serde_json::Number::deserialize(d)?;
        let n = n.as_u64().or_else(|| {
            n.as_f64()
                .filter(|n| n.is_finite() && n.fract() == 0.0 && *n >= 0.0 && *n <= f64::from(MAX))
                .map(|n| n as u64)
        });
        match n {
            Some(n) if (1..=u64::from(MAX)).contains(&n) => Ok(Some(n as u32)),
            _ => Err(de::Error::custom(
                "screen limit is outside its allowed range",
            )),
        }
    }
    pub fn serialize<S: Serializer, const MAX: u32>(
        v: &Option<u32>,
        ser: S,
    ) -> Result<S::Ok, S::Error> {
        if v.is_some_and(|n| !(1..=MAX).contains(&n)) {
            return Err(ser::Error::custom(
                "screen limit is outside its allowed range",
            ));
        }
        v.serialize(ser)
    }
}

macro_rules! limit {
    ($name:ident, $max:expr) => {
        mod $name {
            use super::*;
            pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
                bounded::deserialize::<D, $max>(d)
            }
            pub fn serialize<S: Serializer>(v: &Option<u32>, s: S) -> Result<S::Ok, S::Error> {
                bounded::serialize::<S, $max>(v, s)
            }
        }
    };
}
limit!(source_bytes, SCREEN_SOURCE_BYTES);
limit!(arg_bytes, SCREEN_ARG_BYTES);
limit!(return_bytes, SCREEN_RETURN_BYTES);
limit!(console_bytes, SCREEN_CONSOLE_BYTES);
limit!(heap_bytes, SCREEN_HEAP_BYTES);
limit!(stack_bytes, SCREEN_STACK_BYTES);
limit!(cell_wall_ms, SCREEN_CELL_WALL_MS);
limit!(screen_cell_wall_ms, SCREEN_CELL_WALL_MAX_MS);
limit!(calls_per_cell, SCREEN_CALLS_PER_CELL);
limit!(pending_calls, SCREEN_PENDING_CALLS);
limit!(tree_bytes, SCREEN_TREE_BYTES);
limit!(image_bytes, SCREEN_IMAGE_BYTES);
limit!(journal_entries, SCREEN_JOURNAL_ENTRIES);
limit!(active_children, SCREEN_ACTIVE_CHILDREN);
limit!(code_calls_per_cell, CODE_CALLS_PER_CELL_MAX);
limit!(code_pending_calls, CODE_PENDING_CALLS_MAX);
limit!(code_return_bytes, CODE_RETURN_BYTES);
limit!(code_console_bytes, CODE_CONSOLE_BYTES);

mod lineage_id {
    use super::*;
    fn valid(s: &str) -> bool {
        !s.is_empty()
            && s.len() <= 128
            && s.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let s = String::deserialize(d)?;
        if !valid(&s) {
            return Err(de::Error::custom("invalid lineage id"));
        }
        Ok(Some(s))
    }
    pub fn serialize<S: Serializer>(s: &Option<String>, ser: S) -> Result<S::Ok, S::Error> {
        if s.as_deref().is_some_and(|s| !valid(s)) {
            return Err(ser::Error::custom("invalid lineage id"));
        }
        s.serialize(ser)
    }
}

// The doc line below is listed to every agent (prompt budget); `cellWallMs` alone may rise above
// its 30 s default, to [`SCREEN_CELL_WALL_MAX_MS`] (#6352).
/// Lower runtime ceilings (cellWallMs may rise to 120000). Values must be positive and at most the ceiling.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenRunLimitsInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "source_bytes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 65536))]
    pub source_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "arg_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 65536))]
    pub arg_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "return_bytes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 65536))]
    pub return_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "console_bytes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 16384))]
    pub console_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "heap_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 16777216))]
    pub heap_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "stack_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 1048576))]
    pub stack_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "screen_cell_wall_ms"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 120000))]
    pub cell_wall_ms: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "calls_per_cell"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 16))]
    pub calls_per_cell: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "pending_calls"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 4))]
    pub pending_calls: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "tree_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 131072))]
    pub tree_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "image_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 2097152))]
    pub image_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "journal_entries"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 64))]
    pub journal_entries: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "active_children"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 4))]
    pub active_children: Option<u32>,
}

// MCP request. The invocation token is deliberately redacted from Debug output. A plain comment so
// the listed tool schema carries no Rust-only root description.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScreenRunRequest {
    /// JavaScript source, at most 65536 UTF-8 bytes. Serde enforces the byte limit; JSON Schema
    /// counts Unicode characters and may accept a multibyte source that serde refuses.
    #[serde(with = "source")]
    #[ts(as = "String")]
    #[schemars(
        with = "String",
        length(min = 1, max = 65536),
        description = "JavaScript source, at most 65536 UTF-8 bytes."
    )]
    pub code: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub reset: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "title")]
    #[ts(as = "Option<String>", optional)]
    #[schemars(schema_with = "title_schema")]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    #[ts(optional)]
    #[schemars(with = "ScreenRunLimitsInput")]
    pub limits: Option<ScreenRunLimitsInput>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "token")]
    #[ts(as = "Option<String>", optional)]
    #[schemars(
        with = "String",
        length(min = 50, max = 50),
        regex(pattern = "^scrnv1_[A-Za-z0-9_-]{42}[AEIMQUYcgkosw048]$")
    )]
    pub invocation_token: Option<String>,
}

impl std::fmt::Debug for ScreenRunRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenRunRequest")
            .field("code_bytes", &self.code.len())
            .field("reset", &self.reset)
            .field("title", &self.title.as_ref().map(|_| "[REDACTED]"))
            .field("limits", &self.limits)
            .field(
                "invocation_token",
                &self.invocation_token.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

/// Lower one or more Code Mode (`goat_run`) runtime ceilings. All present values must be positive
/// and at most the ceiling.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeRunLimitsInput {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "source_bytes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 65536))]
    pub source_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "arg_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 65536))]
    pub arg_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "code_return_bytes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 524288))]
    pub return_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "code_console_bytes"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 65536))]
    pub console_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "heap_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 16777216))]
    pub heap_bytes: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "stack_bytes")]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 1048576))]
    pub stack_bytes: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "cell_wall_ms"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 30000))]
    pub cell_wall_ms: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "code_calls_per_cell"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 128))]
    pub calls_per_cell: Option<u32>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "code_pending_calls"
    )]
    #[ts(as = "Option<u32>", optional)]
    #[schemars(with = "u32", range(min = 1, max = 32))]
    pub pending_calls: Option<u32>,
}

// MCP request for Universal Code Mode (`goat_run` / `code.run`). Raw source code and title are
// redacted from Debug output. A plain comment so the listed tool schema carries no Rust-only root
// description.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodeRunRequest {
    /// JavaScript source, at most 65536 UTF-8 bytes.
    #[serde(with = "source")]
    #[ts(as = "String")]
    #[schemars(with = "String", length(min = 1, max = 65536))]
    pub code: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    #[ts(optional)]
    #[schemars(with = "bool")]
    pub reset: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "title")]
    #[ts(as = "Option<String>", optional)]
    #[schemars(schema_with = "title_schema")]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "non_null"
    )]
    #[ts(optional)]
    #[schemars(with = "CodeRunLimitsInput")]
    pub limits: Option<CodeRunLimitsInput>,
    /// Optional lineage identifier (1..=128 ASCII `[A-Za-z0-9_-]`) for deterministic replay
    /// across `needs_human` approval resumptions.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "lineage_id")]
    #[ts(as = "Option<String>", optional)]
    #[schemars(
        with = "String",
        length(min = 1, max = 128),
        regex(pattern = "^[A-Za-z0-9_-]{1,128}$")
    )]
    pub lineage_id: Option<String>,
}

impl std::fmt::Debug for CodeRunRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CodeRunRequest")
            .field("code_bytes", &self.code.len())
            .field("reset", &self.reset)
            .field("title", &self.title.as_ref().map(|_| "[REDACTED]"))
            .field("limits", &self.limits)
            .field("lineage_id", &self.lineage_id)
            .finish()
    }
}
