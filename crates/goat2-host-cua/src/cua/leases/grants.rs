//! Persistent per-agent read/write app grants, strict non-escalation invariant, and per-task
//! in-memory memoization (`declined_in_task` / `allowed_in_task`).
//!
//! Invariants:
//! - Wildcard (`*`) app grants NEVER authorize foreground takeover (`requires_foreground`),
//!   desktop-wide calls (`AppNeed::Every`), excluded apps, or unresolved/ephemeral PID targets.
//! - `declined_in_task` is fail-closed and strictly overrides `allowed_in_task` and all
//!   persistent grants for the lifetime of the task; memoized task state is never persisted.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use goat2_contracts::ThreadId;
use goat2_host_kit::durable_fs::write_json_atomic_private;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::super::approvals::{is_ephemeral_pid_key, is_excluded};
use super::super::manifest::app_key;
use super::{AppLeases, AppNeed, Refusal, ScreenPause, admit, need_for, requires_foreground};

/// Current on-disk schema version for persisted per-agent grants.
pub const AGENT_GRANT_SCHEMA_VERSION: u32 = 1;

/// Capability level of a per-agent desktop app grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GrantAccess {
    Read,
    Write,
}

impl GrantAccess {
    /// Whether holding `self` satisfies a request requiring `requested`.
    pub const fn satisfies(self, requested: Self) -> bool {
        match (self, requested) {
            (Self::Write, Self::Read | Self::Write) | (Self::Read, Self::Read) => true,
            (Self::Read, Self::Write) => false,
        }
    }
}

/// Target of a persistent per-agent app grant.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum GrantTarget {
    Exact(String),
    Wildcard,
}

/// Why a grant mutation or load failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GrantError {
    #[error("grant agent_id must be non-empty and free of control characters")]
    InvalidAgentId,
    #[error("grant task_id must be non-empty and free of control characters")]
    InvalidTaskId,
    #[error("grant target is empty, malformed, or contains disallowed glob/control characters")]
    InvalidTarget,
    #[error("excluded applications cannot be granted")]
    ExcludedApp,
    #[error("ephemeral PID targets cannot be persisted or memoized")]
    EphemeralPidTarget,
    #[error("wildcard targets cannot be memoized in allowed_in_task")]
    WildcardNotAllowedInTaskMemo,
    #[error("target was already declined in this task")]
    DeclinedInTask,
    #[error("unsupported agent grant schema version: {0}")]
    UnsupportedSchemaVersion(u32),
    #[error("grant store I/O error: {0}")]
    Io(String),
}

fn valid_id_segment(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 256
        && raw.trim() == raw
        && !raw.chars().any(char::is_control)
}

fn has_disallowed_target_chars(raw: &str) -> bool {
    raw.chars().any(|c| {
        c.is_control()
            || matches!(
                c,
                '*' | '?' | '[' | ']' | '{' | '}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
            )
    })
}

impl GrantTarget {
    /// Parses a persistent grant target: literal `"*"` becomes [Self::Wildcard]; any other
    /// valid non-excluded, non-ephemeral app identifier is canonicalized via `app_key`.
    pub fn parse(raw: &str) -> Result<Self, GrantError> {
        if raw.is_empty() || raw.len() > 512 || raw.trim() != raw {
            return Err(GrantError::InvalidTarget);
        }
        if raw == "*" {
            return Ok(Self::Wildcard);
        }
        if has_disallowed_target_chars(raw) {
            return Err(GrantError::InvalidTarget);
        }
        if is_excluded(raw) {
            return Err(GrantError::ExcludedApp);
        }
        if is_ephemeral_pid_key(raw) {
            return Err(GrantError::EphemeralPidTarget);
        }
        let key = app_key(raw);
        if key.is_empty() || key == "*" || is_excluded(&key) || is_ephemeral_pid_key(&key) {
            return Err(GrantError::InvalidTarget);
        }
        Ok(Self::Exact(key))
    }

    /// Parses a strictly exact (non-wildcard) app key.
    pub fn parse_exact(raw: &str) -> Result<String, GrantError> {
        match Self::parse(raw)? {
            Self::Exact(key) => Ok(key),
            Self::Wildcard => Err(GrantError::WildcardNotAllowedInTaskMemo),
        }
    }
}

/// One persistent per-agent grant entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentGrant {
    pub target: GrantTarget,
    pub access: GrantAccess,
    pub granted_at_ms: i64,
}

/// Versioned on-disk snapshot of persistent per-agent grants (excludes in-memory task memos).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentGrantSnapshot {
    pub schema_version: u32,
    pub grants: BTreeMap<String, Vec<AgentGrant>>,
}

impl Default for AgentGrantSnapshot {
    fn default() -> Self {
        Self {
            schema_version: AGENT_GRANT_SCHEMA_VERSION,
            grants: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TaskGrantKey {
    task_id: String,
    target: String,
    access: GrantAccess,
}

/// Per-task in-memory memoization of explicit allow/decline decisions. Never serialized to disk.
#[derive(Debug, Default, Clone)]
pub struct TaskGrantMemo {
    declined_in_task: HashSet<TaskGrantKey>,
    allowed_in_task: HashSet<TaskGrantKey>,
}

impl TaskGrantMemo {
    /// Records a decline for `(task_id, target, access)` and evicts any conflicting allow.
    /// Declining `Read` also evicts `Write` for the same target in that task.
    pub fn record_decline_in_task(
        &mut self,
        task_id: &str,
        raw_target: &str,
        access: GrantAccess,
    ) -> Result<(), GrantError> {
        if !valid_id_segment(task_id) {
            return Err(GrantError::InvalidTaskId);
        }
        let target = match GrantTarget::parse(raw_target)? {
            GrantTarget::Exact(k) => k,
            GrantTarget::Wildcard => "*".to_owned(),
        };
        if target == "*" {
            self.allowed_in_task.retain(|k| {
                k.task_id != task_id || (access == GrantAccess::Write && k.access == GrantAccess::Read)
            });
        } else {
            self.allowed_in_task.retain(|k| {
                k.task_id != task_id
                    || k.target != target
                    || (access == GrantAccess::Write && k.access == GrantAccess::Read)
            });
        }
        self.declined_in_task.insert(TaskGrantKey {
            task_id: task_id.to_owned(),
            target,
            access,
        });
        Ok(())
    }

    /// Records an in-task allow for an exact app target. Refuses if already declined in this task.
    pub fn record_allow_in_task(
        &mut self,
        task_id: &str,
        raw_target: &str,
        access: GrantAccess,
    ) -> Result<(), GrantError> {
        if !valid_id_segment(task_id) {
            return Err(GrantError::InvalidTaskId);
        }
        let target = GrantTarget::parse_exact(raw_target)?;
        if self.is_declined(task_id, Some(&target), access) {
            return Err(GrantError::DeclinedInTask);
        }
        self.allowed_in_task.insert(TaskGrantKey {
            task_id: task_id.to_owned(),
            target,
            access,
        });
        Ok(())
    }

    /// True if `(task_id, target, access)` is blocked by a prior decline in this task.
    pub fn is_declined(&self, task_id: &str, app_key: Option<&str>, access: GrantAccess) -> bool {
        let blocks = |declined_access: GrantAccess| match (declined_access, access) {
            (GrantAccess::Read, GrantAccess::Read | GrantAccess::Write) => true,
            (GrantAccess::Write, GrantAccess::Write) => true,
            (GrantAccess::Write, GrantAccess::Read) => false,
        };
        self.declined_in_task.iter().any(|k| {
            k.task_id == task_id
                && blocks(k.access)
                && (k.target == "*" || app_key.is_some_and(|a| k.target == a))
        })
    }

    /// True if `(task_id, app_key, access)` is memoized as allowed and not declined.
    pub fn is_allowed(&self, task_id: &str, app_key: &str, access: GrantAccess) -> bool {
        if self.is_declined(task_id, Some(app_key), access) {
            return false;
        }
        self.allowed_in_task
            .iter()
            .any(|k| k.task_id == task_id && k.target == app_key && k.access.satisfies(access))
    }

    /// Removes all in-memory task decisions when `task_id` ends.
    pub fn clear_task(&mut self, task_id: &str) {
        self.declined_in_task.retain(|k| k.task_id != task_id);
        self.allowed_in_task.retain(|k| k.task_id != task_id);
    }

    /// Clears only cached allows for `target` without ever weakening declines.
    pub fn revoke_allowed_target(&mut self, target_key: &str) {
        self.allowed_in_task.retain(|k| k.target != target_key);
    }

    pub fn declined_count(&self, task_id: &str) -> usize {
        self.declined_in_task
            .iter()
            .filter(|k| k.task_id == task_id)
            .count()
    }

    pub fn allowed_count(&self, task_id: &str) -> usize {
        self.allowed_in_task
            .iter()
            .filter(|k| k.task_id == task_id)
            .count()
    }
}

/// Which grant source authorized an allowed check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantSource {
    AllowedInTask,
    PersistentExact,
    PersistentWildcard,
}

/// Specific reason a non-escalation check refused a wildcard grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscalationReason {
    WildcardCannotEscalateForeground,
    WildcardCannotCoverDesktopWide,
    WildcardRequiresResolvedApp,
}

/// Result of evaluating a call against persistent per-agent grants and per-task memoization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantVerdict {
    Allowed { source: GrantSource },
    DeclinedInTask,
    EscalationDenied(EscalationReason),
    Excluded,
    Invalid,
    Ask,
}

/// Input to [AgentGrantStore::evaluate].
#[derive(Debug, Clone)]
pub struct GrantCheck<'a> {
    pub agent_id: &'a str,
    pub task_id: &'a str,
    pub need: AppNeed,
    pub access: GrantAccess,
    pub foreground_takeover: bool,
    /// True when the call targets a specific window/process/app and therefore requires a
    /// host-resolved, non-ephemeral app key before a wildcard `*` grant may authorize it.
    pub requires_resolved_app: bool,
    /// Optional host-resolved app identifier for read calls (`AppNeed::None`).
    pub read_app: Option<&'a str>,
}

const APP_TARGETED_READS: &[&str] = &[
    "get_window_state",
    "get_accessibility_tree",
    "zoom",
    "wait_for_window_settle",
];

fn args_name_app_or_window_target(args: &Value) -> bool {
    let Some(obj) = args.as_object() else {
        return false;
    };
    [
        "pid",
        "window_id",
        "windowId",
        "target",
        "app",
        "bundle_id",
        "bundleId",
        "app_id",
        "appId",
    ]
    .iter()
    .any(|key| obj.contains_key(*key))
}

fn batch_scope_requests_foreground(tool: &str, args: &Value) -> bool {
    tool == "run_steps"
        && args
            .get("app_scope")
            .and_then(Value::as_object)
            .and_then(|scope| scope.get("delivery"))
            .and_then(Value::as_str)
            .is_some_and(|mode| mode.eq_ignore_ascii_case("foreground"))
}

impl<'a> GrantCheck<'a> {
    /// Derives `need`, `foreground_takeover`, and `requires_resolved_app` directly from
    /// `leases::need_for` and `leases::requires_foreground`.
    pub fn for_tool_call(
        agent_id: &'a str,
        task_id: &'a str,
        tool: &str,
        args: &Value,
        host_app: Option<&'a str>,
        access: GrantAccess,
    ) -> Self {
        let need = need_for(tool, args, host_app);
        let foreground_takeover =
            requires_foreground(tool, args) || batch_scope_requests_foreground(tool, args);
        let requires_resolved_app = matches!(need, AppNeed::App { .. })
            || APP_TARGETED_READS.contains(&tool)
            || args_name_app_or_window_target(args);
        Self {
            agent_id,
            task_id,
            need,
            access,
            foreground_takeover,
            requires_resolved_app,
            read_app: host_app,
        }
    }
}

/// Unified store combining persistent per-agent read/write grants and in-memory per-task memos.
#[derive(Debug, Default, Clone)]
pub struct AgentGrantStore {
    grants: BTreeMap<String, Vec<AgentGrant>>,
    memo: TaskGrantMemo,
}

impl AgentGrantStore {
    /// Grants or upgrades a persistent per-agent read/write grant.
    pub fn grant_persistent(
        &mut self,
        agent_id: &str,
        raw_target: &str,
        access: GrantAccess,
        granted_at_ms: i64,
    ) -> Result<(), GrantError> {
        if !valid_id_segment(agent_id) {
            return Err(GrantError::InvalidAgentId);
        }
        let target = GrantTarget::parse(raw_target)?;
        let entries = self.grants.entry(agent_id.to_owned()).or_default();
        if let Some(existing) = entries.iter_mut().find(|g| g.target == target) {
            if access.satisfies(existing.access) {
                existing.access = access;
            }
            existing.granted_at_ms = existing.granted_at_ms.max(granted_at_ms);
        } else {
            entries.push(AgentGrant {
                target,
                access,
                granted_at_ms,
            });
        }
        Ok(())
    }

    /// Revokes a persistent grant for `(agent_id, target)` and clears matching in-task allows
    /// while preserving any `declined_in_task` entries.
    pub fn revoke_persistent(
        &mut self,
        agent_id: &str,
        raw_target: &str,
    ) -> Result<bool, GrantError> {
        if !valid_id_segment(agent_id) {
            return Err(GrantError::InvalidAgentId);
        }
        let target = GrantTarget::parse(raw_target)?;
        let mut removed = false;
        if let Some(entries) = self.grants.get_mut(agent_id) {
            let before = entries.len();
            entries.retain(|g| g.target != target);
            removed = entries.len() != before;
            if entries.is_empty() {
                self.grants.remove(agent_id);
            }
        }
        if let GrantTarget::Exact(key) = target {
            self.memo.revoke_allowed_target(&key);
        }
        Ok(removed)
    }

    pub fn memo(&self) -> &TaskGrantMemo {
        &self.memo
    }

    pub fn memo_mut(&mut self) -> &mut TaskGrantMemo {
        &mut self.memo
    }

    pub fn snapshot(&self) -> AgentGrantSnapshot {
        AgentGrantSnapshot {
            schema_version: AGENT_GRANT_SCHEMA_VERSION,
            grants: self.grants.clone(),
        }
    }

    /// Atomically persists only the durable per-agent grants (`0o600` / owner-only permissions).
    pub fn save_to_path(&self, path: &Path) -> Result<(), GrantError> {
        write_json_atomic_private(path, &self.snapshot(), true)
            .map_err(|e| GrantError::Io(e.to_string()))
    }

    /// Loads durable per-agent grants fail-closed: rejects unknown schema versions and drops
    /// any excluded, ephemeral, or malformed entries rather than trusting them.
    pub fn load_from_path(path: &Path) -> Result<Self, GrantError> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(GrantError::Io(e.to_string())),
        };
        let snap: AgentGrantSnapshot =
            serde_json::from_slice(&bytes).map_err(|e| GrantError::Io(e.to_string()))?;
        Self::from_snapshot(snap)
    }

    pub fn from_snapshot(snap: AgentGrantSnapshot) -> Result<Self, GrantError> {
        if snap.schema_version != AGENT_GRANT_SCHEMA_VERSION {
            return Err(GrantError::UnsupportedSchemaVersion(snap.schema_version));
        }
        let mut store = Self::default();
        for (agent_id, entries) in snap.grants {
            if !valid_id_segment(&agent_id) {
                continue;
            }
            for entry in entries {
                let raw = match &entry.target {
                    GrantTarget::Exact(k) => k.as_str(),
                    GrantTarget::Wildcard => "*",
                };
                let _ = store.grant_persistent(&agent_id, raw, entry.access, entry.granted_at_ms);
            }
        }
        Ok(store)
    }

    fn has_persistent_exact(&self, agent_id: &str, key: &str, access: GrantAccess) -> bool {
        self.grants.get(agent_id).is_some_and(|entries| {
            entries.iter().any(|g| {
                matches!(&g.target, GrantTarget::Exact(k) if k == key)
                    && g.access.satisfies(access)
            })
        })
    }

    fn has_persistent_wildcard(&self, agent_id: &str, access: GrantAccess) -> bool {
        self.grants.get(agent_id).is_some_and(|entries| {
            entries
                .iter()
                .any(|g| g.target == GrantTarget::Wildcard && g.access.satisfies(access))
        })
    }

    /// Evaluates whether a call is authorized under the strict non-escalation invariant and
    /// fail-closed task memoization rules.
    pub fn evaluate(&self, check: &GrantCheck<'_>) -> GrantVerdict {
        if !valid_id_segment(check.agent_id)
            || !valid_id_segment(check.task_id)
            || check.need == AppNeed::Invalid
        {
            return GrantVerdict::Invalid;
        }
        let raw_app = match &check.need {
            AppNeed::App { app, .. } => app.as_deref(),
            AppNeed::None => check.read_app,
            AppNeed::Every | AppNeed::Invalid => None,
        };
        if raw_app.is_some_and(is_excluded) {
            return GrantVerdict::Excluded;
        }
        let resolved_key = raw_app
            .filter(|a| !a.trim().is_empty() && !is_ephemeral_pid_key(a))
            .map(app_key);

        if self
            .memo
            .is_declined(check.task_id, resolved_key.as_deref(), check.access)
        {
            return GrantVerdict::DeclinedInTask;
        }

        let has_wildcard = self.has_persistent_wildcard(check.agent_id, check.access);

        // Strict non-escalation invariant: wildcard `*` grants NEVER authorize foreground
        // takeover or desktop-wide (`AppNeed::Every`) actions.
        if check.foreground_takeover {
            return if has_wildcard {
                GrantVerdict::EscalationDenied(EscalationReason::WildcardCannotEscalateForeground)
            } else {
                GrantVerdict::Ask
            };
        }
        if matches!(check.need, AppNeed::Every) {
            return if has_wildcard {
                GrantVerdict::EscalationDenied(EscalationReason::WildcardCannotCoverDesktopWide)
            } else {
                GrantVerdict::Ask
            };
        }
        if (matches!(check.need, AppNeed::App { .. }) || check.requires_resolved_app)
            && resolved_key.is_none()
        {
            return if has_wildcard {
                GrantVerdict::EscalationDenied(EscalationReason::WildcardRequiresResolvedApp)
            } else {
                GrantVerdict::Ask
            };
        }

        if let Some(key) = resolved_key.as_deref() {
            if self.memo.is_allowed(check.task_id, key, check.access) {
                return GrantVerdict::Allowed {
                    source: GrantSource::AllowedInTask,
                };
            }
            if self.has_persistent_exact(check.agent_id, key, check.access) {
                return GrantVerdict::Allowed {
                    source: GrantSource::PersistentExact,
                };
            }
        }

        if has_wildcard {
            let wildcard_ok = match &check.need {
                AppNeed::App { .. } => resolved_key.is_some(),
                AppNeed::None => {
                    check.access == GrantAccess::Read
                        && (!check.requires_resolved_app || resolved_key.is_some())
                }
                AppNeed::Every | AppNeed::Invalid => false,
            };
            if wildcard_ok {
                return GrantVerdict::Allowed {
                    source: GrantSource::PersistentWildcard,
                };
            }
        }

        GrantVerdict::Ask
    }
}

/// Combined refusal from [admit_with_grants].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmitWithGrantsError {
    Lease(Refusal),
    Grant(GrantVerdict),
}

/// Runs both lease/pause admission and per-agent grant evaluation before dispatch.
pub fn admit_with_grants(
    pause: &ScreenPause,
    leases: &AppLeases,
    grants: &AgentGrantStore,
    thread: &ThreadId,
    check: &GrantCheck<'_>,
    now: i64,
) -> Result<GrantSource, AdmitWithGrantsError> {
    admit(pause, leases, thread, &check.need, now).map_err(AdmitWithGrantsError::Lease)?;
    match grants.evaluate(check) {
        GrantVerdict::Allowed { source } => Ok(source),
        other => Err(AdmitWithGrantsError::Grant(other)),
    }
}
