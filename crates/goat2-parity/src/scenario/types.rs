use std::collections::{BTreeMap, BTreeSet};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::step::Step;
use crate::trace::{ExpectedEvent, TraceKind};

/// GOAT paths whose call puts a message into a thread; the input is aliased by the call id.
pub const INPUT_CREATING_PATHS: &[&str] = &["task.create", "thread.send"];

/// The provider variants of a scenario: provider name -> the stream that stands in for the
/// scenario's own ([super::LoadedScenario::load_for_provider]).
pub const PROVIDERS_FILE: &str = "providers.json";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Scenario {
    #[schemars(range(min = 1, max = 1))]
    #[serde(deserialize_with = "crate::trace::version_one")]
    pub v: u32,
    pub name: String,
    pub summary: String,
    pub spec: Vec<String>,
    pub v1_refs: Vec<String>,
    pub streams: BTreeMap<String, Stream>,
    pub threads: BTreeMap<String, ThreadDecl>,
    pub steps: Vec<Step>,
    pub expect: Expect,
    pub targets: BTreeMap<String, TargetSupport>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    pub engine: Engine,
    pub transcript: String,
    pub provenance: Provenance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Provenance {
    pub source: String,
    pub commit: String,
    pub source_sha256: String,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform: Option<String>,
    /// Set for a session recorded by this crate's v1 runner (not lifted from a v1 fixture):
    /// `source` then names the recording driver in this crate and `sourceSha256` equals `sha256`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded: Option<Recording>,
    /// Set for an ACP session written by hand for GOAT 2 while no recording of the provider
    /// exists (recording needs a person with the signed-in CLI): `source` then names the
    /// transcript itself in this crate, `sourceSha256` equals `sha256`, and no v1 target may
    /// claim support for the scenario.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub authored: Option<Authored>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Authored {
    /// Writing date, `YYYY-MM-DD`.
    pub date: String,
    /// Code whose wire behaviour the frames follow (`path:line`), at least one.
    pub follows: Vec<String>,
    /// Why the session is written by hand and what would replace it.
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Recording {
    /// Engine binary and version that produced the frames, e.g. `codex-cli 0.167.0`.
    pub engine: String,
    pub model: String,
    /// Recording date, `YYYY-MM-DD`.
    pub date: String,
    /// What was scrubbed from the frames before committing.
    pub scrubbed: String,
}

/// The engine a stream's recording answers for: `"codex"` (Codex app-server frames, replayed by
/// crate::fake_codex) or `{"acp": {"flavor": ...}}` (ACP logical frames, replayed by
/// crate::fake_acp as that provider's agent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Engine {
    Codex,
    Acp {
        flavor: AcpFlavor,
    },
    /// Claude Code over its stream-json stdio protocol, replayed by crate::fake_claude as the
    /// program `GOAT2_CLAUDE_BIN` names.
    Claude,
    /// Pi over its `--mode rpc` JSON lines, replayed by crate::fake_claude (Pi dialect) as the
    /// binary the runner configures for the `pi` provider instance.
    Pi,
}

/// GOAT 2's built-in ACP providers the runner can stand in for (goat2-host-engines
/// engine/acp/builtin.rs: the program comes from `GOAT2_<FLAVOR>_BIN`, and the replay agent learns
/// which flavor it plays from `GOAT2_PARITY_ACP_FLAVOR` to accept that flavor's launch arguments).
/// Registry agents follow.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AcpFlavor {
    Fx,
    Antigravity,
    Grok,
}

impl AcpFlavor {
    /// The provider instance id (and driver) GOAT 2 registers for it.
    pub fn instance_id(self) -> &'static str {
        match self {
            Self::Fx => "fx",
            Self::Antigravity => "antigravity",
            Self::Grok => "grok",
        }
    }
    /// The host variable naming its program.
    pub fn bin_env(self) -> &'static str {
        match self {
            Self::Fx => "GOAT2_FX_BIN",
            Self::Antigravity => "GOAT2_ANTIGRAVITY_BIN",
            Self::Grok => "GOAT2_GROK_BIN",
        }
    }
}

impl Engine {
    /// The provider instance a thread on this engine starts with.
    pub fn instance_id(&self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Acp { flavor } => flavor.instance_id(),
            Self::Claude => "claudeAgent",
            Self::Pi => "pi",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ThreadDecl {
    pub kind: ThreadKind,
    /// The recording that answers this thread's engine turns. Absent for a thread that never
    /// runs one (a side chat that is only created and archived, a start the host refuses).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The alias names no thread: the runner hands the host an id it never created (a side
    /// chat of a missing main thread). No step may target it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThreadKind {
    User,
    Bot,
    Worker,
}

/// A thread's runtime mode, with GOAT 2's literals (v1 runtime modes carry the same names).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeMode {
    ApprovalRequired,
    AutoAcceptEdits,
    Auto,
    FullAccess,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SendMode {
    Start,
    Steer,
    Queue,
    Interrupt,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "until", rename_all = "snake_case", deny_unknown_fields)]
pub enum AwaitCond {
    RunStatus { run: String, status: String },
    Idle,
    Steerable { run: String },
}

/// How `restart_host` stops the host: `crash` (default) kills it without letting it settle
/// anything, as v1's restart scenarios model it; `clean` closes its stdin, so it stops itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HostStop {
    Crash,
    Clean,
}

/// The restarted host's auto-settle quiet time (GOAT 2 `GOAT2_AUTO_SETTLE_AFTER_SECS`): a
/// positive whole number of seconds, or `"off"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AutoSettleAfter {
    Secs(std::num::NonZeroU64),
    Off,
}

impl AutoSettleAfter {
    /// The value of the host's environment setting.
    pub fn env_value(&self) -> String {
        match self {
            Self::Secs(secs) => secs.to_string(),
            Self::Off => "off".into(),
        }
    }
}

impl Serialize for AutoSettleAfter {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Secs(secs) => s.serialize_u64(secs.get()),
            Self::Off => s.serialize_str("off"),
        }
    }
}

impl<'de> Deserialize<'de> for AutoSettleAfter {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        match Value::deserialize(d)? {
            Value::String(s) if s == "off" => Ok(Self::Off),
            Value::Number(n) => n
                .as_u64()
                .and_then(std::num::NonZeroU64::new)
                .map(Self::Secs)
                .ok_or(()),
            _ => Err(()),
        }
        .map_err(|()| {
            serde::de::Error::custom(
                "autoSettleAfterSecs: expected a positive whole number of seconds or \"off\"",
            )
        })
    }
}

impl JsonSchema for AutoSettleAfter {
    fn schema_name() -> String {
        "AutoSettleAfter".into()
    }
    fn json_schema(g: &mut schemars::r#gen::SchemaGenerator) -> schemars::schema::Schema {
        #[derive(JsonSchema)]
        #[allow(dead_code)]
        enum AutoSettleOff {
            #[serde(rename = "off")]
            Off,
        }
        #[derive(JsonSchema)]
        #[serde(untagged)]
        #[allow(dead_code)]
        enum Raw {
            Secs(std::num::NonZeroU64),
            Off(AutoSettleOff),
        }
        Raw::json_schema(g)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Expect {
    pub complete: bool,
    pub exhaustive: BTreeSet<TraceKind>,
    pub threads: BTreeMap<String, Vec<ExpectedEvent>>,
    pub happens_before: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetSupport {
    pub status: SupportStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expect: Option<Expect>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
    /// Steps this target cannot express, by step id, each with the reason. Only the v1 thread
    /// driver reads it (scenarios without streams), and only worker and bot starts may be listed.
    /// The runner skips them, so its expectation holds nothing they would cause, and the run
    /// result line names them.
    #[serde(
        default,
        rename = "unsupportedSteps",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub unsupported_steps: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SupportStatus {
    Supported,
    Unsupported,
    Pending,
}
