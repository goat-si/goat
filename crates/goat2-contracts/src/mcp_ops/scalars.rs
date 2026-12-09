//! Shared bounded scalars, open enums and the `true` literal used by the MCP operation types.
use super::*;

text_type! { ContinuationPrompt { max: Some(120_000), raw_max: false, pattern: None } }
text_type! { SearchCursor { max: Some(16_384), raw_max: false, pattern: None } }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(transparent)]
pub struct GitRefName(String);
impl JsonSchema for GitRefName {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "GitRefName".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type":"string","minLength":1,"pattern":"[^\\u0009-\\u000d\\u0020]"})
    }
}
impl<'de> Deserialize<'de> for GitRefName {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        let s = s.trim_matches(|c: char| c == ' ' || ('\u{9}'..='\u{d}').contains(&c));
        if s.is_empty() {
            return Err(de::Error::custom("invalid git ref"));
        }
        Ok(Self(s.to_owned()))
    }
}
impl GitRefName {
    /// The name as the wire decoder reads it (ASCII whitespace trimmed, non-empty), or `None`.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim_matches(|c: char| c == ' ' || ('\u{9}'..='\u{d}').contains(&c));
        (!s.is_empty()).then(|| Self(s.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
crate::open_enum! { pub enum McpThreadStatus => McpThreadStatusKnown { Idle => "idle", Preparing => "preparing", Queued => "queued", Starting => "starting", Running => "running", Waiting => "waiting", Completed => "completed", Interrupted => "interrupted", Failed => "failed", Cancelled => "cancelled", RolledBack => "rolled_back", } }
crate::open_enum! { pub enum WorktreeMcpFailureCode { CapabilityDenied => "capability_denied", ThreadNotFound => "thread_not_found", ProjectNotFound => "project_not_found", AlreadyInWorktree => "already_in_worktree", HandoffInProgress => "handoff_in_progress", InvalidRequest => "invalid_request", OperationFailed => "operation_failed", ThreadCredentialRequired => "thread_credential_required", } }
crate::open_enum! { pub enum WorktreeSetupStatus { Started => "started", NoScript => "no-script", Skipped => "skipped", Failed => "failed", } }
crate::open_enum! { pub enum WorktreeContinuationState { Scheduled => "scheduled", Skipped => "skipped", Failed => "failed", } }
crate::open_enum! { pub enum WorktreeContinuationDelivery { Started => "started", Queued => "queued", Steered => "steered", Restarted => "restarted", } }
crate::open_enum! { pub enum ThreadSearchSource { User => "user", Assistant => "assistant", Title => "title", } }

// Input bounds use JavaScript UTF-16 length, matching v1.
macro_rules! scalar {
    ($name:ident, $ty:ty, $check:expr, $fix:expr, $schema:expr) => {
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
        #[serde(transparent)]
        pub struct $name(pub $ty);
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let value = <$ty>::deserialize(d)?;
                let value = ($fix)(value);
                if !($check)(&value) {
                    return Err(de::Error::custom("invalid input"));
                }
                Ok(Self(value))
            }
        }
        impl JsonSchema for $name {
            fn schema_name() -> std::borrow::Cow<'static, str> {
                stringify!($name).into()
            }
            fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
                $schema
            }
        }
    };
}
scalar!(
    SearchQuery,
    String,
    |s: &String| (2..=200).contains(&utf16_len(s)),
    |s: String| s
        .trim_matches(crate::serde_util::is_ecmascript_whitespace)
        .to_owned(),
    // JSON Schema counts Unicode code points and cannot express the UTF-16 bounds after trimming.
    schemars::json_schema!({"type":"string","minLength":1,"maxLength":200,"pattern":"\\S","description":"After trimming, Rust enforces 2–200 UTF-16 code units; JSON Schema counts Unicode code points and cannot express that bound exactly."})
);
scalar!(
    SearchSnippet,
    String,
    |s: &String| utf16_len(s) <= 240,
    |s: String| s,
    schemars::json_schema!({"type":"string","maxLength":240})
);
scalar!(
    IsoDateTime,
    String,
    |s: &String| crate::serde_util::is_rfc3339(s),
    |s: String| s,
    schemars::json_schema!({"type":"string","pattern":crate::serde_util::RFC3339_PATTERN})
);
scalar!(
    SafeInteger,
    u64,
    |n: &u64| *n <= crate::limits::MAX_SAFE_WIRE_INTEGER,
    |n: u64| n,
    schemars::json_schema!({"type":"integer","minimum":0,"maximum":9007199254740991_u64})
);
scalar!(
    SearchLimit,
    u32,
    |n: &u32| (1..=50).contains(n),
    |n: u32| n,
    schemars::json_schema!({"type":"integer","minimum":1,"maximum":50})
);
scalar!(
    SearchHosts,
    Vec<McpHost>,
    |v: &Vec<McpHost>| v.len() <= 16,
    |v: Vec<McpHost>| v,
    schemars::json_schema!({"type":"array","items":{"type":"string","minLength":1,"maxLength":255,"pattern":"\\S"},"maxItems":16})
);
scalar!(
    SearchStatuses,
    Vec<McpThreadStatusKnown>,
    |v: &Vec<McpThreadStatusKnown>| v.len() <= 10,
    |v: Vec<McpThreadStatusKnown>| v,
    schemars::json_schema!({"type":"array","items":{"enum":["idle","preparing","queued","starting","running","waiting","completed","interrupted","failed","cancelled","rolled_back"]},"maxItems":10})
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(try_from = "bool", into = "bool")]
#[ts(type = "true")]
#[schemars(with = "TrueSchema")]
pub struct TrueLiteral;
struct TrueSchema;
impl JsonSchema for TrueSchema {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "TrueLiteral".into()
    }
    fn json_schema(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"const":true})
    }
}
impl TryFrom<bool> for TrueLiteral {
    type Error = &'static str;
    fn try_from(b: bool) -> Result<Self, Self::Error> {
        if b { Ok(Self) } else { Err("expected true") }
    }
}
impl From<TrueLiteral> for bool {
    fn from(_: TrueLiteral) -> Self {
        true
    }
}
