//! Multi-agent / subagent awareness badge & background-work rollup projections.
//!
//! Parity with RN `floating-working-status.ts`, iOS `AgentAwarenessModels.swift` /
//! `ThreadBackgroundWorkPresentation.swift` / `FloatingWorkingStatus.swift`, and
//! Android `SubagentRosterModels.kt`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::find_text::clamp_utf16_safely;

const AGENT_PROMPT_TITLE_MAX_UTF16: usize = 80;
const AGENT_PROMPT_TITLE_TRUNCATED_UTF16: usize = 77;
const DETAIL_PREVIEW_PREFIX_UTF16: usize = 512;
const DETAIL_PREVIEW_MAX_UTF16: usize = 280;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Pending,
    Running,
    Waiting,
    Idle,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl AgentStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running | Self::Waiting)
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            Self::Completed | Self::Failed | Self::Cancelled | Self::Interrupted
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunStatus {
    Preparing,
    Starting,
    Running,
    Waiting,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    RolledBack,
}

impl AgentRunStatus {
    pub fn is_active(self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Starting | Self::Running | Self::Waiting
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentOrigin {
    AppOwned,
    ProviderNative,
}

/// What an awareness row or a new draft is to the thread that starts it. Same wire values as
/// `goat2_client_wire::priority::ThreadChildKind` (Layer 0 crates cannot share the type).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentChildKind {
    #[default]
    #[serde(alias = "root", alias = "side_chat")]
    None,
    Subagent,
    #[serde(alias = "launched_subthread")]
    Subthread,
}

impl AgentChildKind {
    /// Noun for sentences about the thread itself.
    pub fn noun(self) -> &'static str {
        match self {
            Self::None => "thread",
            Self::Subagent => "subagent",
            Self::Subthread => "subthread",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRunInput {
    pub id: String,
    pub status: AgentRunStatus,
    pub ordinal: i32,
    #[serde(default)]
    pub started_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSnapshotInput {
    pub id: String,
    pub thread_id: String,
    #[serde(default)]
    pub run_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub prompt: String,
    pub status: AgentStatus,
    #[serde(default)]
    pub progress: Option<String>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub child_thread_id: Option<String>,
    #[serde(default)]
    pub remote_host: Option<String>,
    #[serde(default)]
    pub remote_thread_id: Option<String>,
    #[serde(default)]
    pub workflow_name: Option<String>,
    #[serde(default)]
    pub is_workflow: bool,
    pub origin: AgentOrigin,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub native_task_id: Option<String>,
    #[serde(default)]
    pub native_ref_strong: bool,
    #[serde(default)]
    pub started_at_ms: Option<i64>,
    #[serde(default)]
    pub completed_at_ms: Option<i64>,
    pub updated_at_ms: i64,
    /// Omitted by clients that only list subagents.
    #[serde(default)]
    pub child_kind: Option<AgentChildKind>,
}

impl AgentSnapshotInput {
    /// Rows come from the agent roster, so an unlabelled row is a subagent.
    pub fn resolved_child_kind(&self) -> AgentChildKind {
        self.child_kind.unwrap_or(AgentChildKind::Subagent)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentTurnRoster {
    pub run_id: Option<String>,
    pub turn_active: bool,
    pub latest_turn: bool,
    pub agents: Vec<AgentSnapshotInput>,
    pub live_count: i32,
    pub settled_count: i32,
    pub failed_count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPillSegment {
    pub label: String,
    pub accessibility_label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRowTone {
    Working,
    Completed,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRowModel {
    pub title: String,
    pub detail: Option<String>,
    pub status_label: String,
    pub tone: AgentRowTone,
    pub live: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AgentStopTarget {
    Workflow {
        thread_id: String,
        subagent_id: String,
    },
    Agent {
        thread_id: String,
        subagent_id: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentStopConfirmation {
    pub title: String,
    pub message: String,
    pub confirm_label: String,
    pub failure_title: String,
    pub subject: String,
    pub is_workflow: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentOpenTarget {
    pub environment_id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSheetRow {
    pub id: String,
    pub child_kind: AgentChildKind,
    pub model: AgentRowModel,
    pub open_target: Option<AgentOpenTarget>,
    pub open_hint: String,
    pub elapsed_label: Option<String>,
    pub stop: Option<AgentStopTarget>,
    pub stop_confirmation: Option<AgentStopConfirmation>,
}

/// Derives the visible turn roster of subagents (`SubagentRosterModels.kt` / `AgentAwarenessModels.swift`).
pub fn derive_agent_turn_roster(
    runs: &[AgentRunInput],
    agents: &[AgentSnapshotInput],
) -> Option<AgentTurnRoster> {
    let rolled_back: HashSet<&str> = runs
        .iter()
        .filter(|r| r.status == AgentRunStatus::RolledBack)
        .map(|r| r.id.as_str())
        .collect();

    let eligible: Vec<&AgentSnapshotInput> = agents
        .iter()
        .filter(|a| match a.run_id.as_deref() {
            Some(rid) => !rolled_back.contains(rid),
            None => true,
        })
        .collect();
    let first = *eligible.first()?;

    let active_run = runs
        .iter()
        .rev()
        .find(|r| r.status.is_active() && !rolled_back.contains(r.id.as_str()));

    let latest_updated = eligible.iter().skip(1).fold(first, |best, candidate| {
        if candidate.updated_at_ms > best.updated_at_ms {
            *candidate
        } else {
            best
        }
    });

    let latest_started = runs.iter().fold(None::<&AgentRunInput>, |latest, run| {
        if run.started_at_ms.is_none() || rolled_back.contains(run.id.as_str()) {
            return latest;
        }
        match latest {
            None => Some(run),
            Some(prev) if run.ordinal > prev.ordinal => Some(run),
            _ => latest,
        }
    });

    let latest_started_has_agents = latest_started.is_some_and(|started| {
        eligible
            .iter()
            .any(|a| a.run_id.as_deref() == Some(started.id.as_str()))
    });

    let run_id = active_run.map(|r| r.id.clone()).or_else(|| {
        if latest_started_has_agents {
            latest_started.map(|r| r.id.clone())
        } else {
            latest_updated.run_id.clone()
        }
    });

    let mut visible: Vec<AgentSnapshotInput> = eligible
        .into_iter()
        .filter(|a| a.run_id == run_id || a.status.is_active() || a.is_workflow)
        .cloned()
        .collect();

    if visible.is_empty() {
        return None;
    }

    visible.sort_by(|a, b| {
        let ta = a.started_at_ms.unwrap_or(a.updated_at_ms);
        let tb = b.started_at_ms.unwrap_or(b.updated_at_ms);
        ta.cmp(&tb).then_with(|| a.id.cmp(&b.id))
    });

    let live_count =
        i32::try_from(visible.iter().filter(|a| a.status.is_active()).count()).unwrap_or(i32::MAX);
    let settled_count = i32::try_from(visible.iter().filter(|a| a.status.is_terminal()).count())
        .unwrap_or(i32::MAX);
    let failed_count = i32::try_from(
        visible
            .iter()
            .filter(|a| a.status == AgentStatus::Failed)
            .count(),
    )
    .unwrap_or(i32::MAX);

    let latest_turn = run_id.is_none()
        || latest_started.is_none()
        || run_id.as_deref() == latest_started.map(|r| r.id.as_str());

    Some(AgentTurnRoster {
        run_id,
        turn_active: active_run.is_some(),
        latest_turn,
        agents: visible,
        live_count,
        settled_count,
        failed_count,
    })
}

/// Projects the compact awareness badge / pill segment (`"1/3"` or `"2 done"`).
pub fn resolve_agent_pill_segment(roster: Option<&AgentTurnRoster>) -> Option<AgentPillSegment> {
    let roster = roster?;
    let has_workflow = roster.agents.iter().any(|a| a.is_workflow);
    if !roster.turn_active && !roster.latest_turn && roster.live_count == 0 && !has_workflow {
        return None;
    }
    let total = i32::try_from(roster.agents.len()).unwrap_or(i32::MAX);
    if roster.live_count > 0 {
        let noun = if total == 1 { "agent" } else { "agents" };
        return Some(AgentPillSegment {
            label: format!("{}/{total}", roster.live_count),
            accessibility_label: format!("{} of {total} {noun} working", roster.live_count),
        });
    }
    let noun = if roster.settled_count == 1 {
        "agent"
    } else {
        "agents"
    };
    Some(AgentPillSegment {
        label: format!("{} done", roster.settled_count),
        accessibility_label: format!("{} {noun} done", roster.settled_count),
    })
}

/// Formats a subagent title: strips `Subagent:` prefix and humanizes `/root/.../<name>/` paths.
pub fn format_subagent_display_title(title: &str) -> String {
    let stripped = strip_subagent_prefix(title);
    if let Some(rest) = stripped.strip_prefix("/root/") {
        let trimmed = rest.trim_end_matches('/');
        if let Some(last_segment) = trimmed.rsplit('/').next().filter(|s| !s.is_empty()) {
            let spaced = collapse_underscores_and_spaces(last_segment);
            let capitalized = capitalize_words(&spaced);
            if !capitalized.is_empty() {
                return capitalized;
            }
        }
    }
    stripped.to_owned()
}

fn strip_subagent_prefix(title: &str) -> &str {
    let lower_prefix = title.get(..9).map(str::to_ascii_lowercase);
    if lower_prefix.as_deref() == Some("subagent:") {
        title[9..].trim_start()
    } else {
        title
    }
}

fn collapse_underscores_and_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_sep = false;
    for ch in input.chars() {
        if ch == '_' || ch.is_whitespace() {
            if !in_sep {
                out.push(' ');
                in_sep = true;
            }
        } else {
            out.push(ch);
            in_sep = false;
        }
    }
    out.trim().to_owned()
}

fn capitalize_words(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut cap_next = true;
    for ch in input.chars() {
        if ch.is_whitespace() {
            out.push(ch);
            cap_next = true;
        } else if cap_next {
            for uc in ch.to_uppercase() {
                out.push(uc);
            }
            cap_next = false;
        } else {
            out.push(ch);
        }
    }
    out
}

fn agent_prompt_title(prompt: &str) -> String {
    if prompt.encode_utf16().count() <= AGENT_PROMPT_TITLE_MAX_UTF16 {
        return prompt.to_owned();
    }
    let mut prefix = clamp_utf16_safely(prompt, AGENT_PROMPT_TITLE_TRUNCATED_UTF16);
    prefix.push_str("...");
    prefix
}

fn subagent_detail_preview(
    status: AgentStatus,
    progress: Option<&str>,
    result: Option<&str>,
) -> Option<String> {
    let (preferred, fallback) = if status.is_terminal() {
        (result, progress)
    } else {
        (progress, result)
    };
    let pref = clamp_utf16_safely(preferred.unwrap_or_default(), DETAIL_PREVIEW_PREFIX_UTF16);
    let pref_trimmed = pref.trim();
    let owned_fallback;
    let source = if !pref_trimmed.is_empty() {
        pref_trimmed
    } else {
        owned_fallback =
            clamp_utf16_safely(fallback.unwrap_or_default(), DETAIL_PREVIEW_PREFIX_UTF16);
        owned_fallback.trim()
    };
    if source.is_empty() {
        return None;
    }
    let lowered = source.to_ascii_lowercase();
    if let Some(after) = lowered.strip_prefix("child task ended with status")
        && after
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
    {
        return None;
    }
    let flattened = collapse_inline_whitespace(source);
    if flattened.encode_utf16().count() > DETAIL_PREVIEW_MAX_UTF16 {
        let mut cut = clamp_utf16_safely(&flattened, DETAIL_PREVIEW_MAX_UTF16);
        let trimmed_end = cut.trim_end().to_owned();
        cut = trimmed_end;
        cut.push('…');
        Some(cut)
    } else {
        Some(flattened)
    }
}

fn collapse_inline_whitespace(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_ws = false;
    for ch in input.chars() {
        if ch.is_whitespace() {
            if !in_ws {
                out.push(' ');
                in_ws = true;
            }
        } else {
            out.push(ch);
            in_ws = false;
        }
    }
    out.trim().to_owned()
}

fn row_title(agent: &AgentSnapshotInput) -> String {
    if let Some(title) = agent
        .title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return format_subagent_display_title(title);
    }
    let prompt = agent.prompt.trim();
    if prompt.is_empty() {
        match agent.resolved_child_kind() {
            AgentChildKind::Subthread => "Subthread".into(),
            AgentChildKind::Subagent | AgentChildKind::None => "Subagent".into(),
        }
    } else {
        agent_prompt_title(prompt)
    }
}

/// Formats an elapsed agent duration in milliseconds (`AgentAwarenessModels.swift:150-163`).
pub fn format_agent_duration(milliseconds: i64) -> String {
    if milliseconds < 0 {
        return "0ms".into();
    }
    if milliseconds < 1_000 {
        return format!("{}ms", milliseconds.max(1));
    }
    if milliseconds < 10_000 {
        let scaled = milliseconds.saturating_add(50) / 100;
        if scaled >= 100 {
            return "10s".into();
        }
        return format!("{}.{}s", scaled / 10, scaled % 10);
    }
    let total_seconds = milliseconds.saturating_add(500) / 1_000;
    if total_seconds < 60 {
        return format!("{total_seconds}s");
    }
    let hours = total_seconds / 3_600;
    let minutes = (total_seconds % 3_600) / 60;
    let seconds = total_seconds % 60;
    let mut parts = Vec::new();
    if hours > 0 {
        parts.push(format!("{hours}h"));
    }
    if minutes > 0 {
        parts.push(format!("{minutes}m"));
    }
    if seconds > 0 || minutes > 0 {
        parts.push(format!("{seconds}s"));
    }
    parts.join(" ")
}

/// Resolves whether an active agent/workflow can be stopped and which stop RPC target applies.
pub fn resolve_agent_stop_target(agent: &AgentSnapshotInput) -> Option<AgentStopTarget> {
    // The stop RPC addresses subagents: a launched subthread is stopped from its own thread.
    if !agent.status.is_active() || agent.child_kind == Some(AgentChildKind::Subthread) {
        return None;
    }
    if agent.is_workflow {
        if agent.status == AgentStatus::Running
            && agent.origin == AgentOrigin::ProviderNative
            && agent.driver.as_deref() == Some("claudeAgent")
            && agent
                .native_task_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
        {
            return Some(AgentStopTarget::Workflow {
                thread_id: agent.thread_id.clone(),
                subagent_id: agent.id.clone(),
            });
        }
        return None;
    }
    if agent.origin == AgentOrigin::AppOwned && agent.child_thread_id.is_some() {
        return Some(AgentStopTarget::Agent {
            thread_id: agent.thread_id.clone(),
            subagent_id: agent.id.clone(),
        });
    }
    if agent.origin == AgentOrigin::ProviderNative
        && agent.driver.as_deref() == Some("claudeAgent")
        && agent.run_id.is_some()
        && agent.native_ref_strong
        && agent.native_task_id.is_some()
    {
        return Some(AgentStopTarget::Agent {
            thread_id: agent.thread_id.clone(),
            subagent_id: agent.id.clone(),
        });
    }
    None
}

/// Projects the row model (title, detail preview, status label, tone, live flag).
pub fn resolve_agent_row(agent: &AgentSnapshotInput) -> AgentRowModel {
    let tone = if agent.status.is_active() {
        AgentRowTone::Working
    } else if agent.status == AgentStatus::Completed {
        AgentRowTone::Completed
    } else if agent.status == AgentStatus::Failed {
        AgentRowTone::Failed
    } else {
        AgentRowTone::Stopped
    };
    let status_label = match agent.status {
        AgentStatus::Pending | AgentStatus::Running => "Working",
        AgentStatus::Waiting => "Waiting",
        AgentStatus::Idle => "Idle",
        AgentStatus::Completed => "Completed",
        AgentStatus::Failed => "Failed",
        AgentStatus::Cancelled => "Cancelled",
        AgentStatus::Interrupted => "Interrupted",
    };
    AgentRowModel {
        title: row_title(agent),
        detail: subagent_detail_preview(
            agent.status,
            agent.progress.as_deref(),
            agent.result.as_deref(),
        ),
        status_label: status_label.into(),
        tone,
        live: agent.status.is_active(),
    }
}

/// Projects one complete row for the Thread Agents sheet (open target, elapsed, stop dialog).
pub fn resolve_agent_sheet_row(
    agent: &AgentSnapshotInput,
    environment_id: &str,
    remote_host_envs: &BTreeMap<String, String>,
    now_ms: i64,
) -> AgentSheetRow {
    let open_target = if let Some(host) = agent.remote_host.as_deref() {
        match (
            agent.remote_thread_id.as_deref(),
            remote_host_envs.get(host),
        ) {
            (Some(tid), Some(env)) => Some(AgentOpenTarget {
                environment_id: env.clone(),
                thread_id: tid.to_owned(),
            }),
            _ => None,
        }
    } else {
        agent
            .child_thread_id
            .as_deref()
            .map(|child| AgentOpenTarget {
                environment_id: environment_id.to_owned(),
                thread_id: child.to_owned(),
            })
    };

    let child_kind = agent.resolved_child_kind();
    let open_hint = if open_target.is_some() && child_kind == AgentChildKind::Subthread {
        "Opens this subthread".into()
    } else if open_target.is_some() {
        "Opens this agent's thread".into()
    } else if let Some(host) = agent.remote_host.as_deref() {
        format!("Runs on {host}. Connect to it to open this agent's thread.")
    } else {
        "Provider-managed agent. Its work appears in the transcript.".into()
    };

    let elapsed_ms = agent.started_at_ms.and_then(|start| {
        let end = if agent.status.is_active() {
            Some(now_ms)
        } else {
            agent.completed_at_ms
        }?;
        Some(end.saturating_sub(start).max(0))
    });
    let elapsed_label = elapsed_ms.filter(|&ms| ms > 0).map(format_agent_duration);

    let stop = resolve_agent_stop_target(agent);
    let stop_confirmation = stop.as_ref().map(|target| {
        let is_workflow = matches!(target, AgentStopTarget::Workflow { .. });
        let subject = agent
            .workflow_name
            .clone()
            .unwrap_or_else(|| row_title(agent));
        AgentStopConfirmation {
            title: if is_workflow {
                "Stop workflow?".into()
            } else {
                "Stop agent?".into()
            },
            message: if is_workflow {
                format!("Every running agent in {subject} stops.")
            } else {
                format!("Stop {subject}?")
            },
            confirm_label: "Stop".into(),
            failure_title: if is_workflow {
                "Could not stop workflow".into()
            } else {
                "Could not stop agent".into()
            },
            subject,
            is_workflow,
        }
    });

    AgentSheetRow {
        id: agent.id.clone(),
        child_kind,
        model: resolve_agent_row(agent),
        open_target,
        open_hint,
        elapsed_label,
        stop,
        stop_confirmation,
    }
}
