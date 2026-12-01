//! Reply-only subagent transcript detail. Producers redact text with goat2-secret-redaction,
//! skip system messages and never include tool arguments. Keep newest steps in oldest-first order;
//! stop before exceeding the byte budget and mark `truncated` if steps or text were dropped.
use crate::limits::{
    SUBAGENT_ACTIVITY_MAX_BYTES, SUBAGENT_ACTIVITY_MAX_STEPS, SUBAGENT_STEP_TEXT_MAX_UTF16,
};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use ts_rs::TS;

crate::open_enum! {
    /// Forward-compatible transcript step kind.
    pub enum SubagentStepKind {
        Input => "input",
        Model => "model",
        ToolOutput => "tool_output",
    }
}

fn valid_name(v: &str, max: usize) -> bool {
    !v.trim().is_empty()
        && v.encode_utf16().count() <= max
        && !v
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
}
macro_rules! optional_name {
    ($module:ident, $max:expr) => {
        pub(crate) mod $module {
            use super::*;
            pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
                if v.as_deref().is_some_and(|v| !valid_name(v, $max)) {
                    return Err(serde::ser::Error::custom("invalid subagent name"));
                }
                v.serialize(s)
            }
            pub fn deserialize<'de, D: Deserializer<'de>>(
                d: D,
            ) -> Result<Option<String>, D::Error> {
                let v = String::deserialize(d)?;
                if !valid_name(&v, $max) {
                    return Err(serde::de::Error::custom("invalid subagent name"));
                }
                Ok(Some(v))
            }
        }
    };
}
optional_name!(child_id, 256);
optional_name!(model, 200);
pub(crate) mod duration {
    use super::*;
    pub fn serialize<S: Serializer>(v: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
        crate::serde_util::safe_u64_opt::serialize(v, s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
        crate::serde_util::safe_u64::deserialize(d).map(Some)
    }
}
mod text {
    use super::*;
    pub fn serialize<S: Serializer>(v: &Option<String>, s: S) -> Result<S::Ok, S::Error> {
        if v.as_ref()
            .is_some_and(|v| v.encode_utf16().count() > SUBAGENT_STEP_TEXT_MAX_UTF16)
        {
            return Err(serde::ser::Error::custom("step text too long"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
        let v = String::deserialize(d)?;
        if v.encode_utf16().count() > SUBAGENT_STEP_TEXT_MAX_UTF16 {
            return Err(serde::de::Error::custom("step text too long"));
        }
        Ok(Some(v))
    }
}
mod tools {
    use super::*;
    fn valid(v: &[String]) -> bool {
        v.len() <= 16 && v.iter().all(|v| valid_name(v, 200))
    }
    pub fn serialize<S: Serializer>(v: &Option<Vec<String>>, s: S) -> Result<S::Ok, S::Error> {
        if v.as_deref().is_some_and(|v| !valid(v)) {
            return Err(serde::ser::Error::custom("invalid tools"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<String>>, D::Error> {
        let v = Vec::<String>::deserialize(d)?;
        if !valid(&v) {
            return Err(serde::de::Error::custom("invalid tools"));
        }
        Ok(Some(v))
    }
}
mod error_flag {
    use super::*;
    pub fn serialize<S: Serializer>(v: &Option<bool>, s: S) -> Result<S::Ok, S::Error> {
        if *v == Some(false) {
            return Err(serde::ser::Error::custom("false error flag"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
        if !bool::deserialize(d)? {
            return Err(serde::de::Error::custom("false error flag"));
        }
        Ok(Some(true))
    }
}
/// One redacted step; unknown properties are ignored for version skew.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubagentStep {
    pub kind: SubagentStepKind,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::IsoDateTime")]
    pub at: Option<crate::IsoDateTime>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "model")]
    #[ts(optional, as = "Option<String>")]
    #[schemars(
        with = "String",
        length(min = 1, max = 200),
        regex(
            pattern = r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*\S[^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"
        )
    )]
    pub model: Option<String>,
    /// Producer-redacted text; the shared truncation marker counts toward the limit.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "text")]
    #[ts(optional, as = "Option<String>")]
    #[schemars(with = "String", length(max = 4096))]
    pub text: Option<String>,
    /// Tool names only, never arguments.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "tools")]
    #[ts(optional, as = "Option<Vec<String>>")]
    #[schemars(schema_with = "tools_schema")]
    pub tools: Option<Vec<String>>,
    /// Only true is written; absence means false.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "error_flag")]
    #[ts(optional, as = "Option<bool>")]
    #[schemars(schema_with = "true_schema")]
    pub error: Option<bool>,
}
fn tools_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"type":"array","maxItems":16,"items":{"type":"string","minLength":1,"maxLength":200,"pattern":r"^[^\x00-\x1f\x7f-\x9f\u2028\u2029]*\S[^\x00-\x1f\x7f-\x9f\u2028\u2029]*$"}})
}
fn true_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({"const":true})
}

/// Reply-only activity, oldest first. Unknown fields are ignored for version skew.
#[derive(Debug, Clone, PartialEq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SubagentActivity {
    #[schemars(length(max = 200))]
    pub steps: Vec<SubagentStep>,
    pub truncated: bool,
}
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ActivityWire {
    steps: Vec<SubagentStep>,
    truncated: bool,
}
impl Serialize for SubagentActivity {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.steps.len() > SUBAGENT_ACTIVITY_MAX_STEPS {
            return Err(serde::ser::Error::custom("too many steps"));
        }
        let wire = ActivityWire {
            steps: self.steps.clone(),
            truncated: self.truncated,
        };
        let bytes = serde_json::to_vec(&wire).map_err(serde::ser::Error::custom)?;
        if bytes.len() > SUBAGENT_ACTIVITY_MAX_BYTES {
            return Err(serde::ser::Error::custom("activity too large"));
        }
        wire.serialize(s)
    }
}
impl<'de> Deserialize<'de> for SubagentActivity {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(d)?;
        let bytes = serde_json::to_vec(&value).map_err(serde::de::Error::custom)?;
        if bytes.len() > SUBAGENT_ACTIVITY_MAX_BYTES {
            return Err(serde::de::Error::custom("activity too large"));
        }
        let wire: ActivityWire = serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        if wire.steps.len() > SUBAGENT_ACTIVITY_MAX_STEPS {
            return Err(serde::de::Error::custom("too many steps"));
        }
        let bytes = serde_json::to_vec(&wire).map_err(serde::de::Error::custom)?;
        if bytes.len() > SUBAGENT_ACTIVITY_MAX_BYTES {
            return Err(serde::de::Error::custom("activity too large"));
        }
        Ok(Self {
            steps: wire.steps,
            truncated: wire.truncated,
        })
    }
}
