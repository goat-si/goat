//! Background-work rollup & combined multi-agent awareness projection.
//!
//! Parity with RN `floating-working-status.ts`, iOS `ThreadBackgroundWorkPresentation.swift` /
//! `FloatingWorkingStatus.swift`.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::awareness::{
    AgentChildKind, AgentPillSegment, AgentRunInput, AgentSheetRow, AgentSnapshotInput,
    AgentTurnRoster, derive_agent_turn_roster, resolve_agent_pill_segment, resolve_agent_sheet_row,
};

const PULL_REQUEST_WATCH_PREFIX: &str = "pull-request-watch:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundWorkKind {
    Subagent,
    Command,
    Monitor,
    BackgroundTask,
    Workflow,
}

impl BackgroundWorkKind {
    fn sort_rank(self) -> usize {
        match self {
            Self::Subagent => 0,
            Self::Command => 1,
            Self::Monitor => 2,
            Self::BackgroundTask => 3,
            Self::Workflow => 4,
        }
    }

    fn kind_label(self) -> &'static str {
        match self {
            Self::Subagent => "Subagent",
            Self::Command => "Command",
            Self::Monitor => "Monitor",
            Self::BackgroundTask => "Background task",
            Self::Workflow => "Workflow",
        }
    }

    fn singular_noun(self) -> &'static str {
        match self {
            Self::Subagent => "subagent",
            Self::Command => "command",
            Self::Monitor => "monitor",
            Self::BackgroundTask => "background task",
            Self::Workflow => "workflow",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkItemInput {
    pub task_id: String,
    pub kind: BackgroundWorkKind,
    pub label: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub child_thread_id: Option<String>,
    #[serde(default)]
    pub waiting: bool,
    #[serde(default)]
    pub child_kind: Option<AgentChildKind>,
}

impl BackgroundWorkItemInput {
    /// Only `Subagent` work runs in a child thread; commands and monitors are `None`.
    fn resolved_child_kind(&self) -> AgentChildKind {
        match (self.kind, self.child_kind) {
            (BackgroundWorkKind::Subagent, Some(AgentChildKind::Subthread)) => {
                AgentChildKind::Subthread
            }
            (BackgroundWorkKind::Subagent, _) => AgentChildKind::Subagent,
            _ => AgentChildKind::None,
        }
    }

    fn singular_noun(&self) -> &'static str {
        match self.resolved_child_kind() {
            AgentChildKind::Subthread => "subthread",
            _ => self.kind.singular_noun(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkPrWatchInput {
    pub host: String,
    pub repository: String,
    pub number: i32,
    #[serde(default)]
    pub automatic: bool,
    #[serde(default)]
    pub dismissed: bool,
    #[serde(default)]
    pub closed_or_merged: bool,
    #[serde(default)]
    pub checks_pending: bool,
    #[serde(default)]
    pub review_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkRow {
    pub task_id: String,
    pub kind: BackgroundWorkKind,
    pub kind_label: String,
    pub symbol: String,
    pub label: String,
    pub child_thread_id: Option<String>,
    pub waiting: bool,
    pub child_kind: AgentChildKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundWorkRollup {
    pub title: String,
    pub capsule_label: String,
    pub primary_icon: String,
    pub waiting: bool,
    pub total_count: i32,
    pub rows: Vec<BackgroundWorkRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentAwarenessRollup {
    pub roster: Option<AgentTurnRoster>,
    pub pill: Option<AgentPillSegment>,
    pub sheet_rows: Vec<AgentSheetRow>,
    pub background_work: Option<BackgroundWorkRollup>,
}

/// Combines pending background tasks with active explicit PR watches (when `!active_thread_busy`),
/// orders them stably by kind (`Subagent -> Command -> Monitor -> BackgroundTask`), and builds
/// the shared title + compact floating capsule rollup.
pub fn project_background_work_rollup(
    items: &[BackgroundWorkItemInput],
    pr_watches: &[BackgroundWorkPrWatchInput],
    active_thread_busy: bool,
) -> Option<BackgroundWorkRollup> {
    let mut combined: Vec<BackgroundWorkItemInput> = items.to_vec();
    if !active_thread_busy && !pr_watches.is_empty() {
        let mut seen: HashSet<String> = combined.iter().map(|i| i.task_id.clone()).collect();
        for pr in pr_watches {
            if pr.automatic || pr.dismissed || pr.closed_or_merged {
                continue;
            }
            let task_id = format!(
                "{PULL_REQUEST_WATCH_PREFIX}{}/{}#{}",
                pr.host.to_ascii_lowercase(),
                pr.repository.to_ascii_lowercase(),
                pr.number
            );
            if !seen.insert(task_id.clone()) {
                continue;
            }
            let suffix = if pr.checks_pending {
                " checks"
            } else if pr.review_required {
                " review"
            } else {
                ""
            };
            combined.push(BackgroundWorkItemInput {
                task_id,
                kind: BackgroundWorkKind::Monitor,
                label: format!("PR #{}{suffix}", pr.number),
                description: None,
                child_thread_id: None,
                waiting: pr.checks_pending || pr.review_required,
                child_kind: None,
            });
        }
    }

    if combined.is_empty() {
        return None;
    }

    let mut indexed: Vec<(usize, BackgroundWorkItemInput)> =
        combined.into_iter().enumerate().collect();
    indexed.sort_by_key(|(idx, item)| (item.kind.sort_rank(), *idx));
    let ordered: Vec<BackgroundWorkItemInput> = indexed.into_iter().map(|(_, item)| item).collect();

    let waiting = ordered.iter().any(|i| i.waiting);
    let title = background_title(&ordered, waiting);

    let primary = ordered
        .iter()
        .find(|i| i.kind == BackgroundWorkKind::Subagent)
        .or_else(|| {
            ordered
                .iter()
                .find(|i| i.task_id.starts_with(PULL_REQUEST_WATCH_PREFIX))
        })
        .or_else(|| ordered.first());

    // RN `floating-working-status.ts:251-258` & iOS `FloatingWorkingStatus.swift:158`:
    // floating capsule icon is strictly `"eye"` (PR watch), else `"hourglass"` (waiting), else `"terminal"`.
    let primary_icon = if primary.is_some_and(|i| i.task_id.starts_with(PULL_REQUEST_WATCH_PREFIX))
    {
        "eye"
    } else if waiting {
        "hourglass"
    } else {
        "terminal"
    }
    .to_owned();
    let capsule_label = match primary {
        Some(item) => {
            let compact_label = compact_pr_watch_label(&item.label);
            let unnamed = compact_label.eq_ignore_ascii_case(item.singular_noun())
                || (item.kind == BackgroundWorkKind::BackgroundTask
                    && compact_label.eq_ignore_ascii_case("background_task"));
            if unnamed {
                title.clone()
            } else {
                let prefix = if waiting { "Waiting" } else { "Running" };
                let extra = ordered.len().saturating_sub(1);
                if extra > 0 {
                    format!("{prefix} · {compact_label} +{extra}")
                } else {
                    format!("{prefix} · {compact_label}")
                }
            }
        }
        None => title.clone(),
    };

    let rows: Vec<BackgroundWorkRow> = ordered
        .into_iter()
        .map(|item| {
            let symbol = background_item_symbol(&item).to_owned();
            let child_kind = item.resolved_child_kind();
            let kind_label = match child_kind {
                AgentChildKind::Subthread => "Subthread",
                _ => item.kind.kind_label(),
            };
            // RN keeps a child thread link only on subagent rows (`threadExecution.ts:814`).
            let child_thread_id = if item.kind == BackgroundWorkKind::Subagent {
                item.child_thread_id
            } else {
                None
            };
            BackgroundWorkRow {
                task_id: item.task_id,
                kind: item.kind,
                kind_label: kind_label.to_owned(),
                symbol,
                label: item.label,
                child_thread_id,
                waiting: item.waiting,
                child_kind,
            }
        })
        .collect();

    let total_count = i32::try_from(rows.len()).unwrap_or(i32::MAX);
    Some(BackgroundWorkRollup {
        title,
        capsule_label,
        primary_icon,
        waiting,
        total_count,
        rows,
    })
}

fn background_item_symbol(item: &BackgroundWorkItemInput) -> &'static str {
    if item.kind == BackgroundWorkKind::Subagent {
        "person.2"
    } else if item.task_id.starts_with(PULL_REQUEST_WATCH_PREFIX) {
        "eye"
    } else if item.kind == BackgroundWorkKind::Monitor {
        "clock"
    } else {
        "terminal"
    }
}

fn compact_pr_watch_label(label: &str) -> String {
    let lower = label.to_ascii_lowercase();
    if let Some(rest) = lower.strip_prefix("watching pull request #")
        && !rest.is_empty()
        && rest.bytes().all(|b| b.is_ascii_digit())
    {
        return format!("PR #{rest}");
    }
    label.to_owned()
}

fn background_title(items: &[BackgroundWorkItemInput], waiting: bool) -> String {
    let prefix = if waiting { "Waiting" } else { "Running" };
    if items.len() == 1
        && let Some(item) = items.first()
    {
        let noun = item.singular_noun();
        if item.label == noun {
            return format!("{prefix} {}a {noun}", if waiting { "on " } else { "" });
        }
        return format!("{prefix} · {}", item.label);
    }
    let mut groups = Vec::new();
    for noun in [
        "subagent",
        "subthread",
        "command",
        "monitor",
        "background task",
        "workflow",
    ] {
        let count = items.iter().filter(|i| i.singular_noun() == noun).count();
        if count == 0 {
            continue;
        }
        let plural = if count == 1 { "" } else { "s" };
        groups.push(format!("{count} {noun}{plural}"));
    }
    let joined = match groups.len() {
        0 => String::new(),
        1 => groups.into_iter().next().unwrap_or_default(),
        n => {
            let head = &groups[..n - 1];
            let tail = &groups[n - 1];
            format!("{} and {tail}", head.join(", "))
        }
    };
    format!(
        "{} {joined}",
        if waiting { "Waiting on" } else { "Running" }
    )
}

/// Projects the full multi-agent awareness badge, sheet rows, and background-work rollup.
#[allow(clippy::too_many_arguments)] // -- pure projection taking explicit host/turn inputs without hidden state
pub fn project_agent_awareness_rollup(
    environment_id: &str,
    runs: &[AgentRunInput],
    agents: &[AgentSnapshotInput],
    remote_host_envs: &BTreeMap<String, String>,
    background_items: &[BackgroundWorkItemInput],
    pr_watches: &[BackgroundWorkPrWatchInput],
    active_thread_busy: bool,
    now_ms: i64,
) -> AgentAwarenessRollup {
    let roster = derive_agent_turn_roster(runs, agents);
    let pill = resolve_agent_pill_segment(roster.as_ref());
    let sheet_rows = roster
        .as_ref()
        .map(|r| {
            r.agents
                .iter()
                .map(|a| resolve_agent_sheet_row(a, environment_id, remote_host_envs, now_ms))
                .collect()
        })
        .unwrap_or_default();
    let background_work =
        project_background_work_rollup(background_items, pr_watches, active_thread_busy);
    AgentAwarenessRollup {
        roster,
        pill,
        sheet_rows,
        background_work,
    }
}
