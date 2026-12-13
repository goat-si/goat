//! Thread groups (Part 15 P15-6, issue #5498): a named set of threads, possibly on several machines, kept by
//! the machine that made it (its owner). Agents make one with `thread_group.spawn` (a parent and the children
//! it starts in one batch) or `thread_group.create`; a person makes one as a sidebar section. A group holds
//! only ids: each member's status, usage, needs-you reason and pull requests come from the member's card,
//! which clients already receive (remote cards over the existing Pen 2 card subscription).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::{ProjectId, ThreadId};

/// Capability a host advertises (`host_status.threadGroups`) once it serves the thread group frames
/// (`subscribe_thread_groups`, `orchestration_change`) and the `thread_group.*` and `thread.force_stop` agent tools.
pub const THREAD_GROUPS_CAPABILITY: &str = "thread_groups/1";
/// Longest group title, in characters, after trimming.
pub const THREAD_GROUP_TITLE_MAX_CHARS: usize = 120;
/// Most members one group holds.
pub const THREAD_GROUP_MAX_MEMBERS: usize = 256;
/// Most groups one host keeps.
pub const THREAD_GROUPS_MAX_PER_HOST: usize = 1024;
/// Most tasks one `thread_group.spawn` starts.
pub const THREAD_GROUP_SPAWN_MAX_TASKS: usize = 8;
/// Longest force-stop reason, in characters.
pub const THREAD_FORCE_STOP_REASON_MAX_CHARS: usize = 500;
/// The `createdBy` of a group a person made in the UI (otherwise the id of the thread that made it).
pub const THREAD_GROUP_CREATED_BY_PERSON: &str = "person";
/// The machine id of a member when the owner has no Pen identity (Pen is off on that machine).
pub const THREAD_GROUP_LOCAL_MACHINE: &str = "local";

/// A thread group's id (`tg_<uuid>`).
#[derive(
    Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, TS, JsonSchema,
)]
pub struct ThreadGroupId(pub String);

impl ThreadGroupId {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for ThreadGroupId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

crate::open_enum! {
    /// What a member is to its group: the thread that started the batch, a child it started, or a thread a
    /// person or agent put there. Open on disk (a role from a newer build reads back).
    pub enum ThreadGroupRole => ThreadGroupRoleKnown {
    Parent => "parent",
    Child => "child",
    Member => "member",
    }
}

/// One thread of a group, named by the machine it runs on and its id there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroupMember {
    /// Pen node id of the machine the thread runs on ([THREAD_GROUP_LOCAL_MACHINE] when the owner has none).
    pub machine_id: String,
    pub thread_id: ThreadId,
    pub role: ThreadGroupRole,
}

/// A thread group as its owner machine keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroup {
    pub group_id: ThreadGroupId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub title: Option<String>,
    /// Pen node id of the machine that keeps this group.
    pub owner_machine: String,
    /// The project whose sidebar shows this group as a section; absent: shown under every project that holds
    /// a member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
    pub members: Vec<ThreadGroupMember>,
    /// [THREAD_GROUP_CREATED_BY_PERSON] or the id of the thread that made the group.
    pub created_by: String,
    /// Delete the group as soon as it has no member besides its parent (a batch whose children all failed or
    /// were removed). A person's sidebar section keeps this off, so an empty section stays.
    pub rollback_on_empty: bool,
    /// Sidebar order, lower first.
    pub position: u32,
    /// Bumped by every change; `expectedRevision` on an update or delete compares against it.
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub revision: u64,
    pub created_at: String,
    pub updated_at: String,
}

impl ThreadGroup {
    /// No member besides the parent: what [Self::rollback_on_empty] deletes.
    pub fn is_empty_batch(&self) -> bool {
        self.members
            .iter()
            .all(|m| m.role == ThreadGroupRole::Parent)
    }

    /// Whether `thread_id` on `machine_id` is a member.
    pub fn has_member(&self, machine_id: &str, thread_id: &ThreadId) -> bool {
        self.members
            .iter()
            .any(|m| m.machine_id == machine_id && &m.thread_id == thread_id)
    }
}

/// A member to add. Without `machineId` the thread is on the owner machine; without `role` it is a `member`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupMemberInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub machine_id: Option<String>,
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub role: Option<ThreadGroupRoleKnown>,
}

/// A member to remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupMemberRef {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub machine_id: Option<String>,
    pub thread_id: ThreadId,
}

/// `thread_group.create` and the `create` op of the `thread_group` frame.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupCreateInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 120))]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ThreadGroupMemberInput>>", optional)]
    #[schemars(length(max = 256))]
    pub members: Vec<ThreadGroupMemberInput>,
    /// Default: true for an agent (a batch), false for a person (a sidebar section).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rollback_on_empty: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
}

/// `thread_group.list`: every group on this machine, or those in a project or holding a thread.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupListInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thread_id: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub limit: Option<u32>,
}

/// `thread_group.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupReadInput {
    pub group_id: ThreadGroupId,
}

/// `thread_group.update` and the `update` op of the `thread_group` frame. With `expectedRevision` the
/// change applies only to that revision (`revision_conflict` otherwise, nothing changed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupUpdateInput {
    pub group_id: ThreadGroupId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub expected_revision: Option<u64>,
    /// New title; an empty string clears it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 120))]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ThreadGroupMemberInput>>", optional)]
    #[schemars(length(max = 256))]
    pub add_members: Vec<ThreadGroupMemberInput>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(as = "Option<Vec<ThreadGroupMemberRef>>", optional)]
    #[schemars(length(max = 256))]
    pub remove_members: Vec<ThreadGroupMemberRef>,
    /// Move the group to this place in the sidebar order (the others shift).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub position: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rollback_on_empty: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
}

impl ThreadGroupUpdateInput {
    /// An update of `group_id` that changes nothing yet.
    pub fn new(group_id: ThreadGroupId) -> Self {
        Self {
            group_id,
            expected_revision: None,
            title: None,
            add_members: Vec::new(),
            remove_members: Vec::new(),
            position: None,
            rollback_on_empty: None,
            client_request_id: None,
        }
    }
}

/// `thread_group.delete` and the `delete` op of the `thread_group` frame. Member threads are not touched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupDeleteInput {
    pub group_id: ThreadGroupId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::serde_util::safe_u64_opt"
    )]
    #[ts(as = "Option<u64>", optional)]
    #[schemars(with = "Option<u64>")]
    pub expected_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
}

/// What `thread_group.delete` (or a rollback) did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroupDeleteResult {
    pub group_id: ThreadGroupId,
    /// False when the group was already gone (a repeat answers the same way).
    pub deleted: bool,
}

/// `thread_group.list`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroupListResult {
    pub groups: Vec<ThreadGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub next_cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub has_more: Option<bool>,
}

/// `thread_group.spawn` (spawnGroup): start up to [THREAD_GROUP_SPAWN_MAX_TASKS] children in parallel, each
/// as `task.create` would (`target.host` starts one on another machine), and keep the caller and every child
/// that started as one group. When no child starts the group is removed again (compare-and-swap on the
/// revision the spawn wrote), so a failed batch leaves no group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadGroupSpawnInput {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 120))]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub project_id: Option<ProjectId>,
    /// Default true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub rollback_on_empty: Option<bool>,
    /// Each one a `task.create` argument object.
    #[schemars(length(min = 1, max = 8))]
    pub tasks: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
}

/// A child `thread_group.spawn` started.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroupSpawned {
    /// Index of its task in `tasks`.
    pub index: u32,
    pub machine_id: String,
    pub thread_id: ThreadId,
    /// The `task.create` answer as it came.
    pub task: serde_json::Value,
}

/// A task `thread_group.spawn` could not start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroupSpawnFailure {
    pub index: u32,
    pub code: String,
    pub message: String,
}

/// `thread_group.spawn`'s answer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadGroupSpawnResult {
    /// The group with every child that started; absent when it was rolled back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub group: Option<ThreadGroup>,
    pub spawned: Vec<ThreadGroupSpawned>,
    pub failed: Vec<ThreadGroupSpawnFailure>,
    /// True when no child started and the group was removed again.
    pub rolled_back: bool,
}

/// What the person's UI asks for in the `orchestration_change` frame: a thread group change or a force stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "op", content = "input", rename_all = "snake_case")]
pub enum OrchestrationRequest {
    CreateGroup(ThreadGroupCreateInput),
    UpdateGroup(ThreadGroupUpdateInput),
    DeleteGroup(ThreadGroupDeleteInput),
    ForceStop(ThreadForceStopInput),
}

/// `thread.force_stop`: end a thread's run at once, hold its queue and stop its engine process, on this
/// machine or on a remote Pen-linked machine (`host`). With `runId` only that run is stopped: a thread
/// already on another run answers `already_stopped`, untouched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThreadForceStopInput {
    pub thread_id: ThreadId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub run_id: Option<crate::RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 500))]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(min = 1, max = 256))]
    pub client_request_id: Option<String>,
}

crate::open_enum! {
    /// What a force stop found: something running that it stopped, nothing left to stop (a repeat), or a
    /// thread that did not answer in time (the stop waits in its mailbox and runs when the thread takes it).
    pub enum ThreadForceStopStatus => ThreadForceStopStatusKnown {
    Stopped => "stopped",
    AlreadyStopped => "already_stopped",
    Pending => "pending",
    }
}

/// One line of the force-stop audit (`<dataDir>/thread-groups/force-stop-audit.jsonl`), also returned by the call.
/// A `pending` stop gets a second line with the same `auditId` once the thread takes it (`stopped` or
/// `already_stopped`); the last line of an `auditId` is its outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForceStopAudit {
    pub audit_id: String,
    pub at: String,
    pub thread_id: ThreadId,
    /// [THREAD_GROUP_CREATED_BY_PERSON] or the id of the calling thread.
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub reason: Option<String>,
    pub status: ThreadForceStopStatus,
    /// A run was active when the stop arrived.
    pub had_run: bool,
    /// A run, a starting run or an engine process was live.
    pub had_session: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stopped_run_id: Option<crate::RunId>,
}

/// `thread.force_stop`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ThreadForceStopResult {
    pub thread_id: ThreadId,
    pub status: ThreadForceStopStatus,
    pub audit: ThreadForceStopAudit,
}

/// Trim a title; empty reads as none. `Err` past [THREAD_GROUP_TITLE_MAX_CHARS] or with a control character.
pub fn normalize_thread_group_title(title: Option<&str>) -> Result<Option<String>, String> {
    let Some(title) = title.map(str::trim).filter(|t| !t.is_empty()) else {
        return Ok(None);
    };
    if title.chars().count() > THREAD_GROUP_TITLE_MAX_CHARS {
        return Err(format!(
            "title is longer than {THREAD_GROUP_TITLE_MAX_CHARS} characters"
        ));
    }
    if title.chars().any(char::is_control) {
        return Err("title holds a control character".into());
    }
    Ok(Some(title.to_owned()))
}

/// Whether a machine id is a Pen node id shape (or [THREAD_GROUP_LOCAL_MACHINE]).
pub fn is_valid_thread_group_machine_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 256
        && id.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_group_round_trips_and_an_unknown_role_reads_back() {
        let raw = json!({
            "groupId": "tg_1", "title": "Release", "ownerMachine": "studio", "members": [
                {"machineId": "studio", "threadId": "p", "role": "parent"},
                {"machineId": "mini", "threadId": "c", "role": "observer"}
            ],
            "createdBy": "p", "rollbackOnEmpty": true, "position": 0, "revision": 3,
            "createdAt": "2026-12-12T00:00:00Z", "updatedAt": "2026-12-12T00:00:01Z"
        });
        let group: ThreadGroup = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(group.members[1].role.as_str(), "observer");
        assert!(!group.is_empty_batch());
        assert_eq!(serde_json::to_value(&group).unwrap(), raw);
    }

    #[test]
    fn inputs_refuse_unknown_fields_and_requests_are_adjacently_tagged() {
        assert!(
            serde_json::from_value::<ThreadGroupCreateInput>(json!({"title": "x", "bogus": 1}))
                .is_err()
        );
        let request: OrchestrationRequest = serde_json::from_value(json!({
            "op": "update_group", "input": {"groupId": "tg_1", "expectedRevision": 2, "title": ""}
        }))
        .unwrap();
        let OrchestrationRequest::UpdateGroup(update) = request else {
            panic!("update")
        };
        assert_eq!(update.expected_revision, Some(2));
        assert!(
            serde_json::from_value::<ThreadGroupMemberInput>(
                json!({"threadId": "t", "role": "observer"})
            )
            .is_err(),
            "an input takes known roles only"
        );
    }

    #[test]
    fn titles_are_trimmed_bounded_and_free_of_control_characters() {
        assert_eq!(normalize_thread_group_title(Some("  ")), Ok(None));
        assert_eq!(
            normalize_thread_group_title(Some(" Writing ")),
            Ok(Some("Writing".into()))
        );
        assert!(normalize_thread_group_title(Some(&"x".repeat(121))).is_err());
        assert!(normalize_thread_group_title(Some("a\nb")).is_err());
        assert!(is_valid_thread_group_machine_id("studio-1.local"));
        assert!(!is_valid_thread_group_machine_id("-x"));
        assert!(!is_valid_thread_group_machine_id("a/b"));
    }
}
