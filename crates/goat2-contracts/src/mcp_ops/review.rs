//! Review ledger types and MCP `review.findings_record`.
use super::*;

// Insert in mcp_ops.rs; uses its serde, schemars and TS imports.
// v1 packages/contracts/src/reviewLedger.ts:20-61,86-108 and orchestratorMcp.ts:301-320 @916b5ccc1b2.
macro_rules! review_text {
    ($name:ident, $max:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, TS)]
        #[ts(type = "string")]
        pub struct $name(pub String);
        impl $name {
            fn normalized(&self) -> Option<&str> {
                let s = self.0.trim_matches(crate::serde_util::is_ecmascript_whitespace);
                (!s.is_empty() && $max.is_none_or(|max| utf16_len(s) <= max)).then_some(s)
            }
        }
        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                self.normalized().ok_or_else(|| serde::ser::Error::custom("invalid review contract"))?.serialize(s)
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = String::deserialize(d).map_err(|_| de::Error::custom("invalid review contract"))?;
                let v = Self(value);
                let normalized = v.normalized().ok_or_else(|| de::Error::custom("invalid review contract"))?.to_owned();
                Ok(Self(normalized))
            }
        }
        impl JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> { stringify!($name).into() }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                let mut s = schemars::json_schema!({"type":"string", "minLength":1, "pattern":"\\S", "description":"Trim ECMAScript whitespace before checking the UTF-16 code-unit bound; JSON Schema cannot express that bound exactly."});
                if let Some(max) = $max { s.insert("maxLength".into(), serde_json::json!(max)); }
                s
            }
        }
    };
}
review_text!(ReviewId, None::<usize>);
review_text!(ReviewFindingId, Some(512usize));
review_text!(ReviewText, Some(4000usize));
review_text!(ReviewRequestId, Some(256usize));

macro_rules! review_enum {
    ($name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS, JsonSchema)]
        pub enum $name { $(#[serde(rename = $wire)] $variant),+ }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = String::deserialize(d).map_err(|_| de::Error::custom("invalid review contract"))?;
                match value.as_str() { $($wire => Ok(Self::$variant),)+ _ => Err(de::Error::custom("invalid review contract")) }
            }
        }
    };
}
review_enum!(ReviewDecisionKind { Decision => "decision" });
review_enum!(ReviewOutcomeKind { Outcome => "outcome" });
review_enum!(ReviewSeverity { Critical => "critical", High => "high", Medium => "medium", Low => "low", Info => "info" });
review_enum!(ReviewDecision { Accepted => "accepted", Rebutted => "rebutted" });
review_enum!(ReviewEvidenceKind { Command => "command", Location => "location", Commit => "commit", Test => "test", Other => "other" });
review_enum!(ReviewLinkKind { Commit => "commit", Test => "test", Revert => "revert", Issue => "issue", Other => "other" });
review_enum!(ReviewOutcome { LaterConfirmed => "later_confirmed", Unneeded => "unneeded" });

/// JavaScript safe integer, including integral JSON numbers written with a decimal point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, TS)]
#[ts(type = "number")]
pub struct ReviewExitCode(pub i64);
impl JsonSchema for ReviewExitCode {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "ReviewExitCode".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"integer", "minimum":-9007199254740991_i64, "maximum":9007199254740991_i64})
    }
}
impl Serialize for ReviewExitCode {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if self.0.unsigned_abs() > crate::limits::MAX_SAFE_WIRE_INTEGER {
            return Err(serde::ser::Error::custom("invalid review contract"));
        }
        s.serialize_i64(self.0)
    }
}
impl<'de> Deserialize<'de> for ReviewExitCode {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl<'de> de::Visitor<'de> for Visitor {
            type Value = ReviewExitCode;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a safe integer")
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Self::Value, E> {
                if v.unsigned_abs() > crate::limits::MAX_SAFE_WIRE_INTEGER {
                    return Err(E::custom("invalid review contract"));
                }
                Ok(ReviewExitCode(v))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Self::Value, E> {
                if v > crate::limits::MAX_SAFE_WIRE_INTEGER {
                    return Err(E::custom("invalid review contract"));
                }
                Ok(ReviewExitCode(v as i64))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Self::Value, E> {
                if !v.is_finite()
                    || v.fract() != 0.0
                    || v.abs() > crate::limits::MAX_SAFE_WIRE_INTEGER as f64
                {
                    return Err(E::custom("invalid review contract"));
                }
                Ok(ReviewExitCode(v as i64))
            }
        }
        d.deserialize_any(Visitor)
            .map_err(|_| de::Error::custom("invalid review contract"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewEvidence {
    pub kind: ReviewEvidenceKind,
    #[serde(rename = "ref")]
    pub reference: ReviewText,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional, type = "number")]
    #[schemars(with = "ReviewExitCode")]
    pub exit_code: Option<ReviewExitCode>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ReviewLink {
    pub kind: ReviewLinkKind,
    #[serde(rename = "ref")]
    pub reference: ReviewText,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewDecisionInput {
    pub kind: ReviewDecisionKind,
    pub finding_id: ReviewFindingId,
    pub severity: ReviewSeverity,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewText>")]
    pub cites: Option<ReviewText>,
    pub summary: ReviewText,
    pub decision: ReviewDecision,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewEvidence>")]
    pub evidence: Option<ReviewEvidence>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewOutcomeInput {
    pub kind: ReviewOutcomeKind,
    pub finding_id: ReviewFindingId,
    pub link: ReviewLink,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ReviewEntryInput {
    Decision(ReviewDecisionInput),
    Outcome(ReviewOutcomeInput),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRecordedDecision {
    pub kind: ReviewDecisionKind,
    pub finding_id: ReviewFindingId,
    pub severity: ReviewSeverity,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewText>")]
    pub cites: Option<ReviewText>,
    pub summary: ReviewText,
    pub decision: ReviewDecision,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewEvidence>")]
    pub evidence: Option<ReviewEvidence>,
    pub entry_id: ReviewId,
    // v1 IsoDateTime is Schema.String, not an RFC3339 validator.
    pub recorded_at: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewId>")]
    pub recorded_by_run_id: Option<ReviewId>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewRecordedOutcome {
    pub kind: ReviewOutcomeKind,
    pub finding_id: ReviewFindingId,
    pub link: ReviewLink,
    pub entry_id: ReviewId,
    pub recorded_at: String,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewId>")]
    pub recorded_by_run_id: Option<ReviewId>,
    pub outcome: ReviewOutcome,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(untagged)]
pub enum ReviewRecordedEntry {
    Decision(ReviewRecordedDecision),
    Outcome(ReviewRecordedOutcome),
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFinding {
    pub decision: ReviewRecordedDecision,
    #[serde(deserialize_with = "crate::serde_util::required_nullable")]
    #[schemars(with = "crate::serde_util::Nullable<ReviewRecordedOutcome>")]
    pub latest_outcome: Option<ReviewRecordedOutcome>,
}

mod review_entries {
    use super::*;
    pub fn serialize<S: serde::Serializer>(
        v: &[ReviewEntryInput],
        s: S,
    ) -> Result<S::Ok, S::Error> {
        if !(1..=100).contains(&v.len()) {
            return Err(serde::ser::Error::custom("invalid review contract"));
        }
        v.serialize(s)
    }
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<ReviewEntryInput>, D::Error> {
        let v = Vec::<ReviewEntryInput>::deserialize(d)
            .map_err(|_| de::Error::custom("invalid review contract"))?;
        if !(1..=100).contains(&v.len()) {
            return Err(de::Error::custom("invalid review contract"));
        }
        Ok(v)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
/// Records findings for a review-role task; the host refuses other roles.
pub struct ReviewFindingsRecordMcpInput {
    pub task_id: ReviewId,
    #[serde(with = "review_entries")]
    #[ts(as = "Vec<ReviewEntryInput>")]
    #[schemars(with = "Vec<ReviewEntryInput>", length(min = 1, max = 100))]
    pub entries: Vec<ReviewEntryInput>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ReviewRequestId")]
    pub client_request_id: Option<ReviewRequestId>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewFindingsRecordInputRaw {
    task_id: ReviewId,
    #[serde(with = "review_entries")]
    entries: Vec<ReviewEntryInput>,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
    client_request_id: Option<ReviewRequestId>,
}
impl<'de> Deserialize<'de> for ReviewFindingsRecordMcpInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ReviewFindingsRecordInputRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid review contract"))?;
        Ok(Self {
            task_id: r.task_id,
            entries: r.entries,
            client_request_id: r.client_request_id,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReviewFindingsRecordMcpResult {
    pub task_id: ReviewId,
    pub review_ledger: Vec<ReviewRecordedEntry>,
    pub findings: Vec<ReviewFinding>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewFindingsRecordResultRaw {
    task_id: ReviewId,
    review_ledger: Vec<ReviewRecordedEntry>,
    findings: Vec<ReviewFinding>,
}
impl<'de> Deserialize<'de> for ReviewFindingsRecordMcpResult {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let r = ReviewFindingsRecordResultRaw::deserialize(d)
            .map_err(|_| de::Error::custom("invalid review contract"))?;
        Ok(Self {
            task_id: r.task_id,
            review_ledger: r.review_ledger,
            findings: r.findings,
        })
    }
}
