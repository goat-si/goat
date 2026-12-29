//! UniFFI facade for groups of threads (`goat2_client_core::domains::thread_groups`): the counts of every group, the
//! requests for them, and the state of an open sheet. The apps keep the thread cards and pass only what orders them.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

mod bot_visibility_ffi;
mod partition_ffi;
mod partition_types_ffi;

pub use bot_visibility_ffi::*;
pub use partition_ffi::*;
pub use partition_types_ffi::*;

use crate::thread_list_ffi::{FfiMainGroups, main_groups_of};
use goat2_client_core::domains::thread_groups as core;
use goat2_client_core::{PRIORITY_FLAG_UNREAD, ShellCardKey, ShellCardRecord};

pub(crate) fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Start of the `subId` of every cards request made for an open sheet. Cards that answer it belong to the sheet, and
/// this library does not save them in the list.
pub(crate) const SHEET_SUB_ID_PREFIX: &str = "sheet:";

/// The `subId` for a page of an open sheet. `unique` tells requests of one connection apart.
#[uniffi::export]
pub fn sheet_page_sub_id(unique: String) -> String {
    format!("{SHEET_SUB_ID_PREFIX}{unique}")
}

/// One part of a group's line, in the order it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGroupSummaryPart {
    Threads { count: u64 },
    NeedsYou { count: u64 },
    Running { count: u64 },
    Unread { count: u64 },
    Job,
}

/// Counts of a group, for its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiGroupCounts {
    pub total: u64,
    pub running: u64,
    pub needs_you: u64,
    pub unread: u64,
}

/// The parts of a group's line. Empty when a group that is not a job has no threads.
#[uniffi::export]
pub fn group_summary_parts(is_job: bool, counts: FfiGroupCounts) -> Vec<FfiGroupSummaryPart> {
    let kind = if is_job {
        core::GroupKind::Job
    } else {
        core::GroupKind::Threads
    };
    let counts = core::GroupCounts {
        total: counts.total,
        running: counts.running,
        needs_you: counts.needs_you,
        unread: counts.unread,
    };
    core::group_summary(kind, counts)
        .into_iter()
        .map(|part| match part {
            core::SummaryPart::Threads(count) => FfiGroupSummaryPart::Threads { count },
            core::SummaryPart::NeedsYou(count) => FfiGroupSummaryPart::NeedsYou { count },
            core::SummaryPart::Running(count) => FfiGroupSummaryPart::Running { count },
            core::SummaryPart::Unread(count) => FfiGroupSummaryPart::Unread { count },
            core::SummaryPart::Job => FfiGroupSummaryPart::Job,
        })
        .collect()
}

/// `projectPage` of the first cards request, for what the host announced. Pass no capabilities before its hello.
#[uniffi::export]
pub fn initial_cards_page_json(capabilities: Vec<String>) -> String {
    core::initial_page_request(core::PagingSupport::from_capabilities(&capabilities)).to_string()
}

/// Which threads of a group a page holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGroupPageFilter {
    All,
    Active,
    Completed,
}

/// `projectPage` for one page of a group. `node_id` only names a linked machine.
#[uniffi::export]
pub fn group_page_json(
    group_key: String,
    node_id: Option<String>,
    filter: FfiGroupPageFilter,
    before: Option<String>,
) -> String {
    let filter = match filter {
        FfiGroupPageFilter::All => core::GroupPageFilter::All,
        FfiGroupPageFilter::Active => core::GroupPageFilter::Active,
        FfiGroupPageFilter::Completed => core::GroupPageFilter::Completed,
    };
    core::group_page_request(&group_key, node_id.as_deref(), filter, before.as_deref()).to_string()
}

/// A group of threads one thread started, as its machine counts it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadGroup {
    pub node_id: Option<String>,
    pub group_key: String,
    pub owner_thread_id: String,
    pub owner_node_id: Option<String>,
    pub counts: FfiGroupCounts,
    /// Where these counts end. Keep both with the counts on screen, for `mark_group_read_params_json`.
    pub epoch: String,
    pub latest_seq: u64,
    /// The machine is offline and these are its last known counts.
    pub is_stale: bool,
}

/// Parameters of `mark_group_read` for a group as it was on screen at the tap. Counts that arrived but were not drawn yet can
/// hold news the person did not see. After `invalid_request` wait for a new tap.
#[uniffi::export]
pub fn mark_group_read_params_json(shown: FfiThreadGroup, machine_name: Option<String>) -> String {
    let seen = core::SeenGroup {
        node_id: shown.node_id,
        group_key: shown.group_key,
        until_seq: shown.latest_seq,
        epoch: shown.epoch,
    };
    core::mark_group_read_request(&seen, machine_name.as_deref()).to_string()
}

/// The group counts of one paired host and the machines linked to it.
#[derive(uniffi::Object)]
pub struct ThreadGroupsHandle {
    inner: Mutex<core::GroupRollups>,
}

#[uniffi::export]
impl ThreadGroupsHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
        })
    }

    /// Takes a `group_rollups` frame. False when it changed nothing.
    pub fn apply_frame_json(&self, frame_json: String) -> bool {
        serde_json::from_str(&frame_json).is_ok_and(|frame| lock(&self.inner).apply(frame))
    }

    /// For a `cards_reset` that names a machine, and for a machine that was removed.
    pub fn clear_machine(&self, node_id: Option<String>) {
        lock(&self.inner).clear_machine(node_id.as_deref());
    }

    /// For a `cards_reset` without a machine.
    pub fn clear(&self) {
        lock(&self.inner).clear();
    }

    /// Whether the machine has reported its counts. Until then a count of zero is not known to be true.
    pub fn is_known(&self, node_id: Option<String>) -> bool {
        lock(&self.inner).is_known(node_id.as_deref())
    }

    /// The groups whose threads can have a row in the main list, on one machine.
    pub fn main_groups(&self, node_id: Option<String>) -> FfiMainGroups {
        main_groups_of(&lock(&self.inner), node_id.as_deref())
    }

    /// The same for every machine that has reported its groups, the paired host first.
    pub fn all_main_groups(&self) -> Vec<FfiMainGroups> {
        let held = lock(&self.inner);
        held.machines()
            .map(|node| main_groups_of(&held, node))
            .collect()
    }

    /// The groups of threads that a thread started, on one machine.
    pub fn thread_groups(&self, node_id: Option<String>) -> Vec<FfiThreadGroup> {
        let held = lock(&self.inner);
        let node = node_id.as_deref();
        held.rows(node)
            .filter(|row| row.kind == core::RollupKind::Thread)
            .filter_map(|row| {
                let seen = held.seen(node, &row.group_key)?;
                Some(FfiThreadGroup {
                    node_id: node_id.clone(),
                    group_key: row.group_key.clone(),
                    owner_thread_id: row.owner_thread_id.clone()?,
                    owner_node_id: row.owner_node_id.clone(),
                    counts: FfiGroupCounts {
                        total: row.total,
                        running: row.running,
                        needs_you: row.needs_you,
                        unread: row.unread,
                    },
                    epoch: seen.epoch,
                    latest_seq: seen.until_seq,
                    is_stale: held.is_stale(node),
                })
            })
            .collect()
    }
}

/// What orders and filters a thread in a sheet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSheetThread {
    pub machine_id: String,
    pub thread_id: String,
    pub running: bool,
    pub needs_you: bool,
    pub unread: bool,
    pub archived: bool,
    pub updated_at_ms: i64,
    pub card_seq: u64,
}

impl From<FfiSheetThread> for ShellCardRecord {
    fn from(thread: FfiSheetThread) -> Self {
        Self {
            machine_id: thread.machine_id,
            thread_id: thread.thread_id,
            project_id: String::new(),
            parent_thread_id: None,
            title: String::new(),
            status: String::new(),
            running: thread.running,
            needs_you: thread.needs_you,
            archived: thread.archived,
            updated_at_ms: thread.updated_at_ms,
            card_seq: thread.card_seq,
            payload: Vec::new(),
            launcher_key: None,
            is_root: false,
            priority_flags: if thread.unread {
                PRIORITY_FLAG_UNREAD
            } else {
                0
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSheetThreadKey {
    pub machine_id: String,
    pub thread_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiGroupFilter {
    Running,
    Unread,
    All,
}

impl From<FfiGroupFilter> for core::GroupFilter {
    fn from(filter: FfiGroupFilter) -> Self {
        match filter {
            FfiGroupFilter::Running => Self::Running,
            FfiGroupFilter::Unread => Self::Unread,
            FfiGroupFilter::All => Self::All,
        }
    }
}

/// A page to ask for. Hand the token back with the answer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSheetLoad {
    pub token: u64,
    pub cursor: Option<String>,
}

/// What a sheet shows now.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGroupSheetView {
    pub threads: Vec<FfiSheetThreadKey>,
    pub loaded: u32,
    pub remaining: u32,
    pub has_more: bool,
    pub is_loading: bool,
    pub load_failed: bool,
}

/// One open sheet of a group. Dismiss it with the sheet on screen: Kotlin objects already have a close() of their own.
#[derive(uniffi::Object)]
pub struct GroupSheetHandle {
    inner: Mutex<core::GroupSheet>,
}

#[uniffi::export]
impl GroupSheetHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            inner: Mutex::default(),
        })
    }

    pub fn view(&self, filter: FfiGroupFilter) -> FfiGroupSheetView {
        let mut sheet = lock(&self.inner);
        sheet.set_filter(filter.into());
        FfiGroupSheetView {
            threads: sheet
                .visible()
                .map(|card| FfiSheetThreadKey {
                    machine_id: card.machine_id.clone(),
                    thread_id: card.thread_id.clone(),
                })
                .collect(),
            loaded: u32::try_from(sheet.loaded_count()).unwrap_or(u32::MAX),
            remaining: sheet.remaining(),
            has_more: sheet.has_more(),
            is_loading: sheet.is_loading(),
            load_failed: sheet.load_failed(),
        }
    }

    pub fn begin_load(&self) -> Option<FfiSheetLoad> {
        lock(&self.inner).begin_load().map(|load| FfiSheetLoad {
            token: load.token,
            cursor: load.cursor,
        })
    }

    /// False when it is not the page being waited for. Drop its threads then.
    pub fn finish_load(
        &self,
        token: u64,
        threads: Vec<FfiSheetThread>,
        next_cursor: Option<String>,
        remaining: u32,
    ) -> bool {
        let page = core::GroupPage {
            cards: threads.into_iter().map(Into::into).collect(),
            next_cursor,
            remaining,
        };
        lock(&self.inner).finish_load(token, page)
    }

    pub fn fail_load(&self, token: u64) -> bool {
        lock(&self.inner).fail_load(token)
    }

    pub fn upsert(&self, threads: Vec<FfiSheetThread>) {
        lock(&self.inner).upsert(threads.into_iter().map(Into::into).collect());
    }

    pub fn remove(&self, key: FfiSheetThreadKey) {
        lock(&self.inner).remove(&ShellCardKey {
            machine_id: key.machine_id,
            thread_id: key.thread_id,
        });
    }

    pub fn dismiss(&self) {
        lock(&self.inner).close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_gives_the_rows_of_threads_and_the_request_to_read_one() {
        let groups = ThreadGroupsHandle::new();
        assert!(!groups.apply_frame_json("{".into()));
        let row = |key: &str, kind: &str| {
            format!(
                r#"{{"groupKey":"{key}","kind":"{kind}","ownerThreadId":"t1","total":1475,"running":13,"needsYou":0,"failedUnread":0,"unread":42,"latestSeq":7}}"#
            )
        };
        let frame = format!(
            r#"{{"type":"group_rollups","subId":"c","epoch":"e","seq":1,"reset":true,"rows":[{},{}],"totals":{{}},"groupCount":2}}"#,
            row("g", "thread"),
            row("p", "project")
        );
        assert!(groups.apply_frame_json(frame));
        let rows = groups.thread_groups(None);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].counts.total, 1475);
        assert_eq!(
            group_summary_parts(false, rows[0].counts),
            [
                FfiGroupSummaryPart::Threads { count: 1475 },
                FfiGroupSummaryPart::Running { count: 13 },
                FfiGroupSummaryPart::Unread { count: 42 },
            ]
        );
        // News that arrives after the row was drawn is not part of what the person read.
        let newer = format!(
            r#"{{"type":"group_rollups","subId":"c","epoch":"e","seq":2,"rows":[{}],"totals":{{}},"groupCount":2}}"#,
            row("g", "thread").replace(r#""latestSeq":7"#, r#""latestSeq":900"#)
        );
        assert!(groups.apply_frame_json(newer));
        assert_eq!(groups.thread_groups(None)[0].latest_seq, 900);
        let params = mark_group_read_params_json(rows[0].clone(), None);
        let params: serde_json::Value = serde_json::from_str(&params).expect("json");
        assert_eq!(
            params,
            serde_json::json!({"groupKey": "g", "untilSeq": 7, "epoch": "e"})
        );
    }
}
