//! Cloud agents: agents that run on a provider's machines under one of this machine's accounts (`cloud_agent`).
//!
//! Requests are closed and bounded. Answers use open enums and optional fields, so an older client keeps reading.
//! Model slugs, machine presets, operating systems and effort levels are plain strings, because providers add them
//! without a GOAT release. No answer carries a token, an email or a local path.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::{MachineRef, ProviderAccountHealth, ProviderInstanceId, RunId};

/// Repositories in one preflight or start.
pub const CLOUD_AGENT_MAX_REPOS: usize = 16;
/// Characters in a prompt or a message to a session.
pub const CLOUD_AGENT_MAX_PROMPT: usize = 100_000;
/// Sessions in one `sessions` page.
pub const CLOUD_AGENT_MAX_PAGE: u32 = 100;

/// Text a client sends: not blank and at most MAX characters.
fn text<'de, const MAX: usize, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if value.trim().is_empty() || value.chars().count() > MAX || value.contains('\0') {
        return Err(serde::de::Error::custom("invalid text"));
    }
    Ok(value)
}

fn opt_text<'de, const MAX: usize, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    text::<MAX, D>(d).map(Some)
}

/// A Git remote's address without what can hold a credential: user info, query and fragment. Dropped while it is read, so
/// it reaches no cache, log or other machine.
fn remote_address<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let address = text::<2048, D>(d)?;
    let Some((scheme, rest)) = address.split_once("://") else {
        // git@host:owner/name stays. A user part with a password is no such address.
        let tail = (address.split_once('@')).filter(|(user, _)| user.contains(':'));
        return Ok(Some(
            tail.map_or(address.clone(), |(_, tail)| tail.to_owned()),
        ));
    };
    let rest = rest.split(['?', '#']).next().unwrap_or_default();
    let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
    let host = authority.rsplit('@').next().unwrap_or_default();
    Ok(Some(format!("{scheme}://{host}{path}")))
}

fn repos<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<CloudAgentRepoTarget>, D::Error> {
    let value = Vec::deserialize(d)?;
    if value.len() > CLOUD_AGENT_MAX_REPOS {
        return Err(serde::de::Error::custom("too many repositories"));
    }
    Ok(value)
}

fn some_repos<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<CloudAgentRepoTarget>, D::Error> {
    let value = repos(d)?;
    if value.is_empty() {
        return Err(serde::de::Error::custom("no repository"));
    }
    Ok(value)
}

fn page<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    match u32::deserialize(d)? {
        limit @ 1..=CLOUD_AGENT_MAX_PAGE => Ok(Some(limit)),
        _ => Err(serde::de::Error::custom("invalid limit")),
    }
}

fn cents<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    match u32::deserialize(d)? {
        0 => Err(serde::de::Error::custom("invalid cost limit")),
        value => Ok(value),
    }
}

fn opt_cents<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    cents(d).map(Some)
}

crate::open_enum! {
    /// A provider that runs agents in its cloud.
    pub enum CloudAgentProviderId => CloudAgentProviderIdKnown {
        Devin => "devinCloud",
        Grok => "grokCloud",
        Codex => "codexCloud",
        Claude => "claudeCloud",
        Antigravity => "antigravityCloud",
    }
}

crate::open_enum! {
    /// How the provider reaches a repository.
    pub enum CloudAgentGithubAccess {
        /// The provider's own GitHub App or connection.
        ProviderApp => "provider_app",
        /// GOAT's GitHub sign-in on the machine that holds the account.
        GoatForge => "goat_forge",
    }
}

/// A model the provider's cloud offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentModel {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub label: Option<String>,
    #[serde(default)]
    pub efforts: Vec<String>,
}

crate::open_enum! {
    /// How much of a session's conversation this machine gets.
    pub enum CloudAgentTimelineMode {
        /// Every message and step as the agent works.
        Stream => "stream",
        /// The agent's last message of a turn.
        Summary => "summary",
        /// Nothing. The conversation is on the provider's page.
        ExternalOnly => "external_only",
    }
}

/// A machine size the provider offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentVmPreset {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cpus: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_gb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disk_gb: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub gpu: Option<String>,
}

/// What a provider's cloud agents can do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentCapabilities {
    /// For example `linux`, `macos` or `windows`.
    pub operating_systems: Vec<String>,
    pub vm_presets: Vec<CloudAgentVmPreset>,
    pub models: Vec<CloudAgentModel>,
    pub github_access: CloudAgentGithubAccess,
    /// A person can send a message while the session works.
    pub steer: bool,
    /// The machine can sleep and wake.
    pub sleep: bool,
    pub keep_awake: bool,
    pub spending_limit: bool,
    pub resource_samples: bool,
    /// Whether a session takes messages from here. Absent: yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub send: Option<bool>,
    /// Whether a session can be stopped from here. Absent: yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stop: Option<bool>,
    /// How much of a session's conversation this machine gets. Absent: `summary`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub timeline: Option<CloudAgentTimelineMode>,
    /// Whether the provider tells this machine where a session is. Absent: yes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub read_status: Option<bool>,
}

crate::open_enum! {
    /// Whether cloud work can start on an account.
    pub enum CloudAgentAccountState {
        Ready => "ready",
        /// Paused, signed out, closed or at a limit: `health` says which.
        Closed => "closed",
        /// The provider's cloud takes an API key and the account has none saved.
        CredentialMissing => "credential_missing",
    }
}

/// One of this machine's accounts of a cloud provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentAccountAccess {
    pub provider_instance_id: ProviderInstanceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub display_name: Option<String>,
    pub state: CloudAgentAccountState,
    /// Why the account is closed or limited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub health: Option<ProviderAccountHealth>,
    /// What this account can do, when that differs from its provider's entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capabilities: Option<CloudAgentCapabilities>,
}

/// One provider in the `overview` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentProviderOverview {
    pub provider_id: CloudAgentProviderId,
    /// This GOAT version can start the provider's cloud agents.
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub capabilities: Option<CloudAgentCapabilities>,
    /// Empty: a person has to connect the provider first.
    pub accounts: Vec<CloudAgentAccountAccess>,
    /// The account a start that names none gets now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub selected_instance_id: Option<ProviderInstanceId>,
}

/// A repository a person wants to work in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudAgentRepoTarget {
    /// The Git remote's address. Absent: the folder has no remote. The host reads the repository from it and never
    /// answers it. User info, query and fragment are dropped as it is read, because they can hold a credential.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "remote_address"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 2048))]
    pub remote_url: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_text::<255, _>"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 255))]
    pub branch: Option<String>,
}

/// `preflight`: can this account reach these repositories.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudAgentPreflightRequest {
    pub provider_id: CloudAgentProviderIdKnown,
    /// Absent: the account a start would get.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderInstanceId")]
    pub provider_instance_id: Option<ProviderInstanceId>,
    #[serde(deserialize_with = "some_repos")]
    #[schemars(length(min = 1, max = 16))]
    pub repos: Vec<CloudAgentRepoTarget>,
    /// Ask the provider again. A provider that said to wait is not asked before then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub refresh: bool,
    /// Check the other accounts too, although this one reaches everything.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[ts(as = "Option<bool>", optional)]
    pub include_alternatives: bool,
}

crate::open_enum! {
    /// Whether an account reaches one repository.
    pub enum CloudAgentRepoAccess {
        Accessible => "accessible",
        ReauthOrInstallNeeded => "reauth_or_install_needed",
        SsoAuthorizationRequired => "sso_authorization_required",
        OrgMismatchOrRestricted => "org_mismatch_or_restricted",
        NoGithubRemote => "no_github_remote",
        BranchNotOnRemote => "branch_not_on_remote",
        ScratchOnly => "scratch_only",
        UnknownUnverified => "unknown_unverified",
    }
}

crate::open_enum! {
    /// Why an account reaches a repository.
    pub enum CloudAgentAccessBasis {
        InstallationSelected => "installation_selected",
        InstallationAll => "installation_all",
        PublicRepo => "public_repo",
        GoatForgeFallback => "goat_forge_fallback",
    }
}

crate::open_enum! {
    pub enum CloudAgentRepoVisibility {
        Private => "private",
        Public => "public",
        Unverified => "unknown",
    }
}

/// The answer for one repository, in the order they were asked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentRepoResult {
    /// `github.com/owner/name`, without the address it came from. Absent without a GitHub remote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    pub access: CloudAgentRepoAccess,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub access_basis: Option<CloudAgentAccessBasis>,
    pub visibility: CloudAgentRepoVisibility,
    /// The provider's or GitHub's page where a person can fix it. Always a checked https address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub action_url: Option<String>,
}

/// Another account that can be used instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentAlternative {
    pub provider_id: CloudAgentProviderId,
    pub provider_instance_id: ProviderInstanceId,
    pub covers_all: bool,
    pub missing_repos: Vec<String>,
}

/// The `preflight` answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentRepoPreflight {
    pub provider_id: CloudAgentProviderId,
    pub provider_instance_id: ProviderInstanceId,
    /// The machine that holds the account.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub holder_host: Option<MachineRef>,
    /// Set when every repository is reachable for the same reason.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub access_basis: Option<CloudAgentAccessBasis>,
    pub repo_visibility: CloudAgentRepoVisibility,
    /// The first repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub target_remote: Option<String>,
    pub repo_results: Vec<CloudAgentRepoResult>,
    pub suggested_alternatives: Vec<CloudAgentAlternative>,
    pub checked_at: String,
    /// Every result was already known.
    pub cached: bool,
    /// The provider is not asked again before this time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub retry_at: Option<String>,
}

crate::open_enum! {
    /// Why known preflight answers may no longer hold.
    pub enum CloudAgentInvalidateReason => CloudAgentInvalidateReasonKnown {
        /// The window came back to the front, maybe after a visit to the provider's page.
        WindowFocused => "window_focused",
        Refresh => "refresh",
        SignedIn => "signed_in",
        /// A clone or pull request was refused.
        AccessRefused => "access_refused",
    }
}

/// `spawn`: start a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CloudAgentSpawnRequest {
    pub provider_id: CloudAgentProviderIdKnown,
    /// Absent: the default account when it takes work, else the next open one.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "ProviderInstanceId")]
    pub provider_instance_id: Option<ProviderInstanceId>,
    #[serde(deserialize_with = "text::<CLOUD_AGENT_MAX_PROMPT, _>")]
    #[schemars(length(min = 1, max = 100000))]
    pub prompt: String,
    #[serde(default, deserialize_with = "repos")]
    #[schemars(length(max = 16))]
    pub repos: Vec<CloudAgentRepoTarget>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_text::<200, _>"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 200))]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_text::<200, _>"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 200))]
    pub model: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_text::<64, _>"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 64))]
    pub effort: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_text::<200, _>"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 200))]
    pub vm_preset: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_text::<64, _>"
    )]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 64))]
    pub operating_system: Option<String>,
    /// The most the session may cost, in US cents.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "opt_cents"
    )]
    #[ts(optional)]
    #[schemars(range(min = 1))]
    pub max_cost_cents: Option<u32>,
}

/// `control`: act on a session. Every step has its reverse. A step without fields is an empty struct, because serde
/// lets unknown fields pass on a unit variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CloudAgentControl {
    /// A message to the agent. A sleeping machine wakes, and may cost money, only with `allowWake`.
    Send {
        #[serde(deserialize_with = "text::<CLOUD_AGENT_MAX_PROMPT, _>")]
        #[schemars(length(min = 1, max = 100000))]
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        allow_wake: bool,
    },
    Sleep {},
    Wake {},
    KeepAwake {},
    CancelKeepAwake {},
    RaiseBudgetAndResume {
        #[serde(deserialize_with = "cents")]
        #[schemars(range(min = 1))]
        max_cost_cents: u32,
    },
    Stop {},
}

/// One `cloud_agent` step on the machine that holds the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CloudAgentRequest {
    /// The providers, what they can do and this machine's accounts.
    Overview {},
    Preflight {
        input: CloudAgentPreflightRequest,
    },
    /// Forget preflight answers of one account, one provider or all.
    InvalidatePreflight {
        reason: CloudAgentInvalidateReasonKnown,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "CloudAgentProviderIdKnown")]
        provider_id: Option<CloudAgentProviderIdKnown>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::serde_util::present_nonnull"
        )]
        #[ts(optional)]
        #[schemars(with = "ProviderInstanceId")]
        provider_instance_id: Option<ProviderInstanceId>,
    },
    /// The sessions this machine started, newest first.
    Sessions {
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "page"
        )]
        #[ts(optional)]
        #[schemars(range(min = 1, max = 100))]
        limit: Option<u32>,
        /// `nextCursor` of the page before.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "opt_text::<128, _>"
        )]
        #[ts(optional)]
        #[schemars(length(min = 1, max = 128))]
        cursor: Option<String>,
    },
    /// One session. Never wakes its machine.
    Session {
        #[serde(deserialize_with = "text::<128, _>")]
        #[schemars(length(min = 1, max = 128))]
        id: String,
        /// Ask the provider instead of answering what is known.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        #[ts(as = "Option<bool>", optional)]
        refresh: bool,
    },
    Spawn {
        input: CloudAgentSpawnRequest,
    },
    Control {
        #[serde(deserialize_with = "text::<128, _>")]
        #[schemars(length(min = 1, max = 128))]
        id: String,
        control: CloudAgentControl,
    },
}

impl CloudAgentRequest {
    /// A start or a control: runs once per request key and may cost money. Every other step runs again on a repeat.
    pub fn is_write(&self) -> bool {
        matches!(self, Self::Spawn { .. } | Self::Control { .. })
    }

    /// Changes something on this machine or at the provider.
    pub fn needs_operate(&self) -> bool {
        self.is_write() || matches!(self, Self::InvalidatePreflight { .. })
    }
}

crate::open_enum! {
    /// Where a session is.
    pub enum CloudAgentLifecycle {
        /// Sent to the provider, no answer yet.
        Submitting => "submitting",
        Booting => "booting",
        Running => "running",
        WaitingInput => "waiting_input",
        /// Stopped at its cost limit until a person raises it.
        BudgetPaused => "budget_paused",
        PrReady => "pr_ready",
        Sleeping => "sleeping",
        Expired => "expired",
        Failed => "failed",
        /// The provider may have started it. Look at its page before starting again.
        Unconfirmed => "unknown",
    }
}

impl CloudAgentLifecycle {
    /// The machine works for the session now. Only such a session has an `activeRunId`.
    pub fn is_active(&self) -> bool {
        matches!(self, Self::Booting | Self::Running)
    }
}

/// What a session's machine used at one moment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentResourceSample {
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cpu_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub memory_percent: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub disk_percent: Option<u32>,
}

/// What a session changed in its repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentDiffStats {
    pub files_changed: u32,
    pub lines_added: u32,
    pub lines_removed: u32,
}

crate::open_enum! {
    pub enum CloudAgentTimelineKind {
        /// What a person sent from GOAT.
        UserMessage => "user_message",
        AgentMessage => "agent_message",
        /// Steps the agent took between two messages. `count` says how many.
        ToolSummary => "tool_summary",
        PullRequest => "pull_request",
        Error => "error",
    }
}

/// One entry of a session's conversation, as this machine saw it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentTimelineEntry {
    /// Names the entry within its session, in the order the entries came.
    pub id: u32,
    pub kind: CloudAgentTimelineKind,
    /// When this machine learned of it.
    pub at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub text: Option<String>,
    /// The page of a pull request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub count: Option<u32>,
}

/// One session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct CloudAgentSessionState {
    /// GOAT's id of the session, set before the provider answers.
    pub id: String,
    pub provider_id: CloudAgentProviderId,
    pub provider_instance_id: ProviderInstanceId,
    /// The provider's id. Absent until it answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub session_id: Option<String>,
    pub lifecycle: CloudAgentLifecycle,
    /// Present only while `lifecycle` is `booting` or `running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub active_run_id: Option<RunId>,
    /// The session's page at the provider, or the provider's list of sessions while its id is not known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub repository: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub pull_request_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub keep_awake: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub spent_cents: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub max_cost_cents: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub resources: Option<CloudAgentResourceSample>,
    /// What the provider says about the state.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message: Option<String>,
    /// The message is GOAT's own note about the state. Absent: the agent said it, or the host is older than this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub message_is_note: Option<bool>,
    /// The model and effort the start named. Absent: the provider's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub effort: Option<String>,
    /// When a person last sent the session something from this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_prompt_at: Option<String>,
    /// When this machine saw the session's work end. Absent while it works.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub diff_stats: Option<CloudAgentDiffStats>,
    pub created_at: String,
    /// When this state was read from the provider.
    pub updated_at: String,
}

/// The answer to [CloudAgentRequest].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum CloudAgentResult {
    Overview {
        providers: Vec<CloudAgentProviderOverview>,
    },
    Preflight {
        preflight: Box<CloudAgentRepoPreflight>,
    },
    /// The number of accounts whose answers were dropped.
    PreflightInvalidated { accounts: u32 },
    Sessions {
        sessions: Vec<CloudAgentSessionState>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        next_cursor: Option<String>,
    },
    /// `session`, `spawn` and `control`.
    Session {
        session: Box<CloudAgentSessionState>,
        /// The session's conversation, oldest first. Only this answer has it. Absent: the host does not keep one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        timeline: Option<Vec<CloudAgentTimelineEntry>>,
    },
}
