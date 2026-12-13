//! Thread groups on the owner machine (Part 15 P15-6): one JSON file per data dir
//! (`<dataDir>/thread-groups/groups.json`, written to a temp file and renamed), a revision per group for
//! compare-and-swap, and a change counter clients wait on. Nothing is replicated: the machine that made a group
//! keeps it, and other machines' members are named by machine and thread id.
//!
//! [ThreadGroupStore::shared] hands every caller in this process the same store for a data dir, so the MCP
//! tools (goat2-host-mcp-dispatch) and the UI frames (goat2-host-ws) see one state and one change counter.
//!
//! The force-stop audit (`thread.force_stop`) is kept beside it, one JSON line per call
//! (`force-stop-audit.jsonl`, rotated to `force-stop-audit.1.jsonl` past [FORCE_STOP_AUDIT_MAX_BYTES]).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, Weak};

use goat2_contracts::{
    THREAD_GROUP_MAX_MEMBERS, THREAD_GROUPS_MAX_PER_HOST, ThreadForceStopAudit, ThreadGroup,
    ThreadGroupCreateInput, ThreadGroupId, ThreadGroupListInput, ThreadGroupMember,
    ThreadGroupMemberInput, ThreadGroupRole, ThreadGroupUpdateInput, ThreadId,
    is_valid_thread_group_machine_id, normalize_thread_group_title,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Folder under the data dir.
pub const THREAD_GROUPS_DIR: &str = "thread-groups";
const GROUPS_FILE: &str = "groups.json";
const AUDIT_FILE: &str = "force-stop-audit.jsonl";
const AUDIT_ROTATED: &str = "force-stop-audit.1.jsonl";
/// Size past which the force-stop audit is rotated (the previous rotation is replaced).
pub const FORCE_STOP_AUDIT_MAX_BYTES: u64 = 1024 * 1024;
/// Outcomes of keyed person requests kept for replay (`orchestration_change` `clientRequestId`).
const MAX_REMEMBERED_REQUESTS: usize = 256;

/// Why a thread group operation was refused. `code` is the wire reason.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{code}: {message}")]
pub struct ThreadGroupError {
    pub code: &'static str,
    pub message: String,
}

impl ThreadGroupError {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_params", message)
    }

    fn not_found(id: &ThreadGroupId) -> Self {
        Self::new("not_found", format!("thread group {id} not found"))
    }

    fn io(error: &std::io::Error) -> Self {
        Self::new(
            "internal",
            format!("thread groups could not be saved: {error}"),
        )
    }

    /// Whether a repeat of the same call could succeed (a write that failed on disk).
    pub fn retryable(&self) -> bool {
        self.code == "internal"
    }
}

/// What an update did: the group as it is now, or its removal because it was left without a child under
/// `rollbackOnEmpty`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThreadGroupUpdated {
    Changed(ThreadGroup),
    RolledBack(ThreadGroupId),
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileState {
    version: u32,
    groups: Vec<ThreadGroup>,
    #[serde(default)]
    requests: Vec<RememberedRequest>,
    #[serde(default)]
    pending_spawns: Vec<PendingSpawn>,
}

/// A spawn's group between its creation and the spawn's end: swept at the next open as the spawn's
/// rollback would have done (a host that stopped mid-spawn leaves no empty batch behind).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PendingSpawn {
    group_id: ThreadGroupId,
    revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RememberedRequest {
    key: String,
    outcome: Value,
}

#[derive(Debug, Default)]
struct State {
    groups: BTreeMap<ThreadGroupId, ThreadGroup>,
    requests: VecDeque<RememberedRequest>,
    pending_spawns: Vec<PendingSpawn>,
}

/// The thread groups of one data dir.
#[derive(Debug)]
pub struct ThreadGroupStore {
    dir: PathBuf,
    state: Mutex<State>,
    changes: tokio::sync::watch::Sender<u64>,
}

static SHARED: LazyLock<Mutex<HashMap<PathBuf, Weak<ThreadGroupStore>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

impl ThreadGroupStore {
    /// The one store of `data_dir` in this process: opened on first use, kept while anyone holds it.
    pub fn shared(data_dir: &Path) -> Result<Arc<Self>, ThreadGroupError> {
        let mut shared = SHARED.lock().unwrap_or_else(PoisonError::into_inner);
        shared.retain(|_, store| store.strong_count() > 0);
        if let Some(store) = shared.get(data_dir).and_then(Weak::upgrade) {
            return Ok(store);
        }
        let store = Arc::new(Self::open(data_dir)?);
        shared.insert(data_dir.to_path_buf(), Arc::downgrade(&store));
        Ok(store)
    }

    /// Open the groups of `data_dir`. A missing file is an empty store; an unreadable one is moved aside
    /// (`groups.json.unreadable`) so the feature keeps working, and the move is logged.
    pub fn open(data_dir: &Path) -> Result<Self, ThreadGroupError> {
        let dir = data_dir.join(THREAD_GROUPS_DIR);
        let path = dir.join(GROUPS_FILE);
        if let Err(error) = goat2_host_kit::durable_fs::sweep_stale_temps_if_pid_dead(
            &dir,
            &format!(".{GROUPS_FILE}."),
            ".tmp",
        ) {
            tracing::warn!(%error, "could not sweep stale thread groups temp files");
        }
        let file = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<FileState>(&bytes) {
                Ok(file) => file,
                Err(error) => {
                    let aside = dir.join(format!("{GROUPS_FILE}.unreadable"));
                    tracing::warn!(%error, "thread groups file unreadable; moved aside");
                    goat2_host_kit::durable_fs::rename_durable(&path, &aside)
                        .and_then(|()| goat2_host_kit::durable_fs::sync_parent_dir(&dir))
                        .map_err(|e| ThreadGroupError::io(&e))?;
                    FileState::default()
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => FileState::default(),
            Err(error) => return Err(ThreadGroupError::io(&error)),
        };
        let mut state = State {
            groups: file
                .groups
                .into_iter()
                .map(|g| (g.group_id.clone(), g))
                .collect(),
            requests: file.requests.into_iter().collect(),
            pending_spawns: Vec::new(),
        };
        let store = Self {
            dir,
            state: Mutex::new(State::default()),
            changes: tokio::sync::watch::channel(0).0,
        };
        if file.pending_spawns.is_empty() {
            *store.lock() = state;
        } else {
            let mut next = clone_state(&state);
            for pending in &file.pending_spawns {
                if next
                    .groups
                    .get(&pending.group_id)
                    .is_some_and(|g| g.revision == pending.revision && g.is_empty_batch())
                {
                    next.groups.remove(&pending.group_id);
                }
            }
            store.commit(&mut state, next)?;
            *store.lock() = state;
        }
        Ok(store)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Counts changes; a receiver wakes after each one.
    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Every group, in sidebar order (position, then creation).
    pub fn list(&self, filter: &ThreadGroupListInput) -> Vec<ThreadGroup> {
        let state = self.lock();
        let mut groups: Vec<ThreadGroup> = state
            .groups
            .values()
            .filter(|g| {
                filter
                    .project_id
                    .as_ref()
                    .is_none_or(|p| g.project_id.as_ref() == Some(p))
                    && filter
                        .thread_id
                        .as_ref()
                        .is_none_or(|t| g.members.iter().any(|m| &m.thread_id == t))
            })
            .cloned()
            .collect();
        sort_groups(&mut groups);
        groups
    }

    /// Paginated slice of groups in sidebar order (default page size 64, capped at 256).
    pub fn list_page(
        &self,
        filter: &ThreadGroupListInput,
    ) -> goat2_contracts::ThreadGroupListResult {
        let all = self.list(filter);
        let offset = filter
            .cursor
            .as_deref()
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0)
            .min(all.len());
        let limit = filter
            .limit
            .map(|l| (l as usize).clamp(1, 256))
            .unwrap_or(64);
        let end = offset.saturating_add(limit).min(all.len());
        let has_more = end < all.len();
        goat2_contracts::ThreadGroupListResult {
            groups: all[offset..end].to_vec(),
            next_cursor: has_more.then(|| end.to_string()),
            has_more: has_more.then_some(true),
        }
    }

    pub fn get(&self, id: &ThreadGroupId) -> Option<ThreadGroup> {
        self.lock().groups.get(id).cloned()
    }

    /// Keep `outcome` as the answer to a repeat of the keyed request `key` (on disk, the newest
    /// [MAX_REMEMBERED_REQUESTS]).
    pub fn remember_outcome(&self, key: &str, outcome: Value) -> Result<(), ThreadGroupError> {
        let mut state = self.lock();
        let mut next = clone_state(&state);
        remember(&mut next, Some(key), || outcome);
        self.commit(&mut state, next)
    }

    /// The outcome a keyed request already had.
    pub fn remembered(&self, key: &str) -> Option<Value> {
        self.lock()
            .requests
            .iter()
            .find(|r| r.key == key)
            .map(|r| r.outcome.clone())
    }

    /// Make a group. `owner_machine` names members without a machine; `default_rollback` applies when the
    /// input leaves `rollbackOnEmpty` out. With `request_key`, a repeat answers the group the first made.
    pub fn create(
        &self,
        owner_machine: &str,
        created_by: &str,
        input: ThreadGroupCreateInput,
        default_rollback: bool,
        now: &str,
        request_key: Option<&str>,
    ) -> Result<ThreadGroup, ThreadGroupError> {
        self.create_inner(
            owner_machine,
            created_by,
            input,
            default_rollback,
            now,
            request_key,
            false,
        )
        .map(|(group, _)| group)
    }

    /// [Self::create] for a spawn: the group is marked until [Self::finish_spawn] or
    /// [Self::rollback_if_empty], and a store opened with the mark still there rolls it back. A repeat with the
    /// same `request_key` answers the group the first call made while it is still kept, with `true`: that group
    /// belongs to the first call, which adds its children or rolls it back; a repeat does neither.
    pub fn create_spawn_group(
        &self,
        owner_machine: &str,
        created_by: &str,
        input: ThreadGroupCreateInput,
        now: &str,
        request_key: Option<&str>,
    ) -> Result<(ThreadGroup, bool), ThreadGroupError> {
        self.create_inner(
            owner_machine,
            created_by,
            input,
            true,
            now,
            request_key,
            true,
        )
    }

    /// The spawn of `id` ended (its children are in, or it was kept): drop its mark.
    pub fn finish_spawn(&self, id: &ThreadGroupId) -> Result<(), ThreadGroupError> {
        let mut state = self.lock();
        if !state.pending_spawns.iter().any(|p| &p.group_id == id) {
            return Ok(());
        }
        let mut next = clone_state(&state);
        next.pending_spawns.retain(|p| &p.group_id != id);
        self.commit(&mut state, next)
    }

    #[allow(clippy::too_many_arguments)] // reason: create and create_spawn_group share every input
    fn create_inner(
        &self,
        owner_machine: &str,
        created_by: &str,
        input: ThreadGroupCreateInput,
        default_rollback: bool,
        now: &str,
        request_key: Option<&str>,
        spawn: bool,
    ) -> Result<(ThreadGroup, bool), ThreadGroupError> {
        let title = normalize_thread_group_title(input.title.as_deref())
            .map_err(ThreadGroupError::invalid)?;
        let mut state = self.lock();
        if let Some(group) = replayed_group(&state, request_key) {
            return Ok((group, true));
        }
        if state.groups.len() >= THREAD_GROUPS_MAX_PER_HOST {
            return Err(ThreadGroupError::new(
                "limit_reached",
                format!("this machine already keeps {THREAD_GROUPS_MAX_PER_HOST} thread groups"),
            ));
        }
        let mut members = Vec::new();
        add_members(&mut members, owner_machine, &input.members)?;
        let position = state
            .groups
            .values()
            .map(|g| g.position.saturating_add(1))
            .max()
            .unwrap_or(0);
        let group = ThreadGroup {
            group_id: ThreadGroupId::new(format!("tg_{}", uuid::Uuid::new_v4().simple())),
            title,
            owner_machine: owner_machine.to_owned(),
            project_id: input.project_id,
            members,
            created_by: created_by.to_owned(),
            rollback_on_empty: input.rollback_on_empty.unwrap_or(default_rollback),
            position,
            revision: 1,
            created_at: now.to_owned(),
            updated_at: now.to_owned(),
        };
        let mut next = clone_state(&state);
        next.groups.insert(group.group_id.clone(), group.clone());
        if spawn {
            next.pending_spawns.push(PendingSpawn {
                group_id: group.group_id.clone(),
                revision: group.revision,
            });
        }
        remember(
            &mut next,
            request_key,
            || serde_json::json!({ "group": group }),
        );
        self.commit(&mut state, next)?;
        Ok((group, false))
    }

    /// Change a group. With `expectedRevision` the change applies only to that revision. Removing the last
    /// member besides the parent of a `rollbackOnEmpty` group deletes it. A member named without a machine is on the
    /// group's owner machine.
    pub fn update(
        &self,
        input: ThreadGroupUpdateInput,
        now: &str,
        request_key: Option<&str>,
    ) -> Result<ThreadGroupUpdated, ThreadGroupError> {
        let title = input
            .title
            .as_deref()
            .map(|t| normalize_thread_group_title(Some(t)))
            .transpose()
            .map_err(ThreadGroupError::invalid)?;
        let mut state = self.lock();
        if let Some(outcome) = request_key.and_then(|k| remembered_in(&state, k)) {
            return Ok(
                match serde_json::from_value::<ThreadGroup>(outcome["group"].clone()) {
                    Ok(group) => ThreadGroupUpdated::Changed(group),
                    Err(_) => ThreadGroupUpdated::RolledBack(input.group_id),
                },
            );
        }
        let Some(current) = state.groups.get(&input.group_id).cloned() else {
            return Err(ThreadGroupError::not_found(&input.group_id));
        };
        check_revision(&current, input.expected_revision)?;
        let owner_machine = current.owner_machine.clone();
        let mut group = current;
        if let Some(title) = title {
            group.title = title;
        }
        if let Some(rollback) = input.rollback_on_empty {
            group.rollback_on_empty = rollback;
        }
        let before = group.members.len();
        group.members.retain(|m| {
            !input.remove_members.iter().any(|r| {
                r.thread_id == m.thread_id
                    && r.machine_id.as_deref().unwrap_or(&owner_machine) == m.machine_id
            })
        });
        let removed = group.members.len() < before;
        // A member named without a machine is on the group's owner machine, even when this machine's id has changed
        // since (Pen turned on after the group was made).
        add_members(&mut group.members, &owner_machine, &input.add_members)?;
        group.revision += 1;
        group.updated_at = now.to_owned();
        let mut next = clone_state(&state);
        let outcome = if removed && group.rollback_on_empty && group.is_empty_batch() {
            next.groups.remove(&group.group_id);
            ThreadGroupUpdated::RolledBack(group.group_id.clone())
        } else {
            if let Some(position) = input.position {
                move_to(&mut next.groups, &mut group, position);
            }
            next.groups.insert(group.group_id.clone(), group.clone());
            ThreadGroupUpdated::Changed(group)
        };
        remember(&mut next, request_key, || match &outcome {
            ThreadGroupUpdated::Changed(group) => serde_json::json!({ "group": group }),
            ThreadGroupUpdated::RolledBack(id) => serde_json::json!({ "rolledBack": id }),
        });
        self.commit(&mut state, next)?;
        Ok(outcome)
    }

    /// Remove a group (its threads are not touched). False when it was already gone; with
    /// `expected_revision` a group at another revision is kept (`revision_conflict`).
    pub fn delete(
        &self,
        id: &ThreadGroupId,
        expected_revision: Option<u64>,
        request_key: Option<&str>,
    ) -> Result<bool, ThreadGroupError> {
        let mut state = self.lock();
        if let Some(outcome) = request_key.and_then(|k| remembered_in(&state, k)) {
            return Ok(outcome["deleted"].as_bool().unwrap_or(false));
        }
        let Some(current) = state.groups.get(id) else {
            return Ok(false);
        };
        check_revision(current, expected_revision)?;
        let mut next = clone_state(&state);
        next.groups.remove(id);
        remember(
            &mut next,
            request_key,
            || serde_json::json!({ "deleted": true }),
        );
        self.commit(&mut state, next)?;
        Ok(true)
    }

    /// The compare-and-swap rollback of a spawn: delete `id` only while it is still at `revision` and holds no
    /// member besides its parent. False (and the group kept) when anything changed it meanwhile.
    pub fn rollback_if_empty(
        &self,
        id: &ThreadGroupId,
        revision: u64,
    ) -> Result<bool, ThreadGroupError> {
        let mut state = self.lock();
        let rolled_back = matches!(state.groups.get(id),
            Some(group) if group.revision == revision && group.is_empty_batch());
        let marked = state.pending_spawns.iter().any(|p| &p.group_id == id);
        if !rolled_back && !marked {
            return Ok(false);
        }
        let mut next = clone_state(&state);
        next.pending_spawns.retain(|p| &p.group_id != id);
        if rolled_back {
            next.groups.remove(id);
        }
        self.commit(&mut state, next)?;
        Ok(rolled_back)
    }

    /// Write `next` to disk, then make it the state, and wake subscribers when a group changed (a remembered
    /// answer or a spawn mark alone sends nothing). On a write error nothing changes.
    fn commit(&self, state: &mut State, next: State) -> Result<(), ThreadGroupError> {
        let mut groups: Vec<ThreadGroup> = next.groups.values().cloned().collect();
        sort_groups(&mut groups);
        let file = FileState {
            version: 1,
            groups,
            requests: next.requests.iter().cloned().collect(),
            pending_spawns: next.pending_spawns.clone(),
        };
        let bytes = serde_json::to_vec(&file)
            .map_err(|e| ThreadGroupError::new("internal", e.to_string()))?;
        write_atomic(&self.dir, &self.dir.join(GROUPS_FILE), &bytes)
            .map_err(|e| ThreadGroupError::io(&e))?;
        let groups_changed = state.groups != next.groups;
        *state = next;
        if groups_changed {
            self.changes.send_modify(|n| *n += 1);
        }
        Ok(())
    }

    /// Append one force-stop audit line (rotating the file past [FORCE_STOP_AUDIT_MAX_BYTES]).
    pub fn append_force_stop_audit(
        &self,
        entry: &ThreadForceStopAudit,
    ) -> Result<(), ThreadGroupError> {
        let _state = self.lock();
        std::fs::create_dir_all(&self.dir).map_err(|e| ThreadGroupError::io(&e))?;
        let path = self.dir.join(AUDIT_FILE);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() >= FORCE_STOP_AUDIT_MAX_BYTES) {
            goat2_host_kit::durable_fs::rename_durable(&path, &self.dir.join(AUDIT_ROTATED))
                .and_then(|()| goat2_host_kit::durable_fs::sync_parent_dir(&self.dir))
                .map_err(|e| ThreadGroupError::io(&e))?;
        }
        let mut line = serde_json::to_vec(entry)
            .map_err(|e| ThreadGroupError::new("internal", e.to_string()))?;
        line.push(b'\n');
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|e| ThreadGroupError::io(&e))?;
        file.write_all(&line)
            .and_then(|()| file.sync_data())
            .map_err(|e| ThreadGroupError::io(&e))
    }

    /// The newest `limit` force-stop audit lines, oldest first (the current file only).
    pub fn force_stop_audit(&self, limit: usize) -> Vec<ThreadForceStopAudit> {
        let _state = self.lock();
        let Ok(text) = std::fs::read_to_string(self.dir.join(AUDIT_FILE)) else {
            return Vec::new();
        };
        let all: Vec<ThreadForceStopAudit> = text
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        let skip = all.len().saturating_sub(limit);
        all.into_iter().skip(skip).collect()
    }
}

fn sort_groups(groups: &mut [ThreadGroup]) {
    groups.sort_by(|a, b| {
        (a.position, &a.created_at, &a.group_id).cmp(&(b.position, &b.created_at, &b.group_id))
    });
}

fn clone_state(state: &State) -> State {
    State {
        groups: state.groups.clone(),
        requests: state.requests.clone(),
        pending_spawns: state.pending_spawns.clone(),
    }
}

fn remembered_in(state: &State, key: &str) -> Option<Value> {
    state
        .requests
        .iter()
        .find(|r| r.key == key)
        .map(|r| r.outcome.clone())
}

/// The group a remembered create made, as it is now; none once it is gone (a repeat then makes a new one).
fn replayed_group(state: &State, key: Option<&str>) -> Option<ThreadGroup> {
    let made: ThreadGroup =
        serde_json::from_value(remembered_in(state, key?)?["group"].clone()).ok()?;
    state.groups.get(&made.group_id).cloned()
}

fn remember(state: &mut State, key: Option<&str>, outcome: impl FnOnce() -> Value) {
    let Some(key) = key else { return };
    state.requests.retain(|r| r.key != key);
    state.requests.push_back(RememberedRequest {
        key: key.to_owned(),
        outcome: outcome(),
    });
    while state.requests.len() > MAX_REMEMBERED_REQUESTS {
        state.requests.pop_front();
    }
}

fn check_revision(group: &ThreadGroup, expected: Option<u64>) -> Result<(), ThreadGroupError> {
    match expected {
        Some(expected) if expected != group.revision => Err(ThreadGroupError::new(
            "revision_conflict",
            format!(
                "thread group {} is at revision {}, not {expected}; read it again",
                group.group_id, group.revision
            ),
        )),
        _ => Ok(()),
    }
}

/// Add `inputs` to `members` (a thread already there keeps its first role), bounded by
/// [THREAD_GROUP_MAX_MEMBERS].
fn add_members(
    members: &mut Vec<ThreadGroupMember>,
    owner_machine: &str,
    inputs: &[ThreadGroupMemberInput],
) -> Result<(), ThreadGroupError> {
    for input in inputs {
        let machine_id = input.machine_id.as_deref().unwrap_or(owner_machine);
        if !is_valid_thread_group_machine_id(machine_id) {
            return Err(ThreadGroupError::invalid(format!(
                "machineId {machine_id:?} is not a machine id"
            )));
        }
        if !valid_thread_id(&input.thread_id) {
            return Err(ThreadGroupError::invalid("threadId is not a thread id"));
        }
        if members
            .iter()
            .any(|m| m.machine_id == machine_id && m.thread_id == input.thread_id)
        {
            continue;
        }
        if members.len() >= THREAD_GROUP_MAX_MEMBERS {
            return Err(ThreadGroupError::new(
                "limit_reached",
                format!("a thread group holds at most {THREAD_GROUP_MAX_MEMBERS} threads"),
            ));
        }
        members.push(ThreadGroupMember {
            machine_id: machine_id.to_owned(),
            thread_id: input.thread_id.clone(),
            role: input
                .role
                .map(ThreadGroupRole::from)
                .unwrap_or(ThreadGroupRole::Member),
        });
    }
    Ok(())
}

fn valid_thread_id(id: &ThreadId) -> bool {
    let id = id.as_str();
    !id.is_empty()
        && id.len() <= 256
        && !id.chars().any(|c| c.is_control() || c == '/' || c == '\\')
}

/// Put `group` at `position` in the sidebar order and number every group again from 0. Only the moved
/// group's revision changes: the order is display state, so a neighbour's compare-and-swap still holds.
fn move_to(
    groups: &mut BTreeMap<ThreadGroupId, ThreadGroup>,
    group: &mut ThreadGroup,
    position: u32,
) {
    let mut ordered: Vec<ThreadGroup> = groups
        .values()
        .filter(|g| g.group_id != group.group_id)
        .cloned()
        .collect();
    sort_groups(&mut ordered);
    let at = (position as usize).min(ordered.len());
    ordered.insert(at, group.clone());
    for (index, entry) in ordered.into_iter().enumerate() {
        let index = u32::try_from(index).unwrap_or(u32::MAX);
        if entry.group_id == group.group_id {
            group.position = index;
        } else if let Some(other) = groups.get_mut(&entry.group_id) {
            other.position = index;
        }
    }
}

fn write_atomic(dir: &Path, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    goat2_host_kit::durable_fs::write_file_atomic(path, bytes)
}

#[cfg(test)]
#[path = "thread_groups_tests.rs"]
mod tests;
