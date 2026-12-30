//! Synchronous, panic-contained UniFFI exports for GOAT Bot visibility, observation closure,
//! running bot coding fold, dispatching-bot resolution, and post-run hold window.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};

use goat2_client_core::domains::thread_groups as core;

use super::partition_types_ffi::FfiThreadListStatus;

/// Launch origin metadata for bot visibility & launch folding.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotLaunchOrigin {
    pub kind: String,
    pub thread_id: String,
    pub environment_id: Option<String>,
    pub via: Option<String>,
    pub work_kind: Option<String>,
}

impl From<FfiBotLaunchOrigin> for core::BotLaunchOrigin {
    fn from(origin: FfiBotLaunchOrigin) -> Self {
        Self {
            kind: origin.kind,
            thread_id: origin.thread_id,
            environment_id: origin.environment_id,
            via: origin.via,
            work_kind: origin.work_kind,
        }
    }
}

/// Live bot roster entry for session-key collection and dispatching-bot resolution.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotRosterEntry {
    pub id: String,
    pub name: String,
    pub machine_id: String,
    pub active_thread_id: Option<String>,
    pub is_main: bool,
}

impl From<FfiBotRosterEntry> for core::BotRosterEntry {
    fn from(entry: FfiBotRosterEntry) -> Self {
        Self {
            id: entry.id,
            name: entry.name,
            machine_id: entry.machine_id,
            active_thread_id: entry.active_thread_id,
            is_main: entry.is_main,
        }
    }
}

/// Thread projection input for standalone bot visibility and Bots fold queries.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotVisibilityThread {
    pub id: String,
    pub machine_id: String,
    pub is_archived: bool,
    pub is_pinned: bool,
    pub is_snoozed: bool,
    pub side_chat_of_thread_id: Option<String>,
    pub parent_thread_id: Option<String>,
    pub lineage_parent_thread_id: Option<String>,
    pub lineage_relationship: Option<String>,
    pub launch_origin: Option<FfiBotLaunchOrigin>,
    pub launched_by: Option<String>,
    pub bot_session: bool,
    pub bot_work_kind: Option<String>,
    pub bot_id: Option<String>,
    pub is_hidden_bot_observation: bool,
    pub status: FfiThreadListStatus,
    pub is_working: bool,
    pub is_waiting: bool,
    pub active_run_started_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub last_prompt_at_ms: Option<i64>,
}

impl From<FfiBotVisibilityThread> for core::BotVisibilityThread {
    fn from(thread: FfiBotVisibilityThread) -> Self {
        Self {
            id: thread.id,
            machine_id: thread.machine_id,
            is_archived: thread.is_archived,
            is_pinned: thread.is_pinned,
            is_snoozed: thread.is_snoozed,
            side_chat_of_thread_id: thread.side_chat_of_thread_id,
            parent_thread_id: thread.parent_thread_id,
            lineage_parent_thread_id: thread.lineage_parent_thread_id,
            lineage_relationship: thread.lineage_relationship,
            launch_origin: thread.launch_origin.map(Into::into),
            launched_by: thread.launched_by,
            bot_session: thread.bot_session,
            bot_work_kind: thread.bot_work_kind,
            bot_id: thread.bot_id,
            is_hidden_bot_observation: thread.is_hidden_bot_observation,
            status: thread.status.into(),
            is_working: thread.is_working,
            is_waiting: thread.is_waiting,
            active_run_started_at_ms: thread.active_run_started_at_ms,
            updated_at_ms: thread.updated_at_ms,
            last_prompt_at_ms: thread.last_prompt_at_ms,
        }
    }
}

/// Dispatching-bot lookup result for a Bots fold row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDispatchingBotResolution {
    pub exact_bot_id: Option<String>,
    pub resolved_bot_id: Option<String>,
    pub resolved_bot_machine_id: Option<String>,
    pub bot_name: String,
}

impl From<core::DispatchingBotResolution> for FfiDispatchingBotResolution {
    fn from(res: core::DispatchingBotResolution) -> Self {
        Self {
            exact_bot_id: res.exact_bot_id,
            resolved_bot_id: res.resolved_bot_id,
            resolved_bot_machine_id: res.resolved_bot_machine_id,
            bot_name: res.bot_name,
        }
    }
}

/// One entry in the pure post-run Bots fold hold state.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotsFoldHoldEntry {
    pub thread_id: String,
    pub hold_until_ms: Option<i64>,
}

impl From<FfiBotsFoldHoldEntry> for core::BotsFoldHoldEntry {
    fn from(entry: FfiBotsFoldHoldEntry) -> Self {
        Self {
            thread_id: entry.thread_id,
            hold_until_ms: entry.hold_until_ms,
        }
    }
}

impl From<core::BotsFoldHoldEntry> for FfiBotsFoldHoldEntry {
    fn from(entry: core::BotsFoldHoldEntry) -> Self {
        Self {
            thread_id: entry.thread_id,
            hold_until_ms: entry.hold_until_ms,
        }
    }
}

#[uniffi::export]
pub fn bot_visibility_is_goat_bot_thread_id(id: String) -> bool {
    catch_unwind(AssertUnwindSafe(|| core::is_goat_bot_thread_id(&id))).unwrap_or(false)
}

#[uniffi::export]
pub fn bot_visibility_is_conversation_thread_id(id: String) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        core::is_goat_bot_conversation_thread_id(&id)
    }))
    .unwrap_or(false)
}

#[uniffi::export]
pub fn bot_visibility_is_channel_worker_thread_id(id: String) -> bool {
    catch_unwind(AssertUnwindSafe(|| core::is_channel_worker_thread_id(&id))).unwrap_or(false)
}

#[uniffi::export]
pub fn bot_visibility_is_promoted(
    origin_kind: Option<String>,
    launched_by: Option<String>,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        core::is_promoted_bot_thread(origin_kind.as_deref(), launched_by.as_deref())
    }))
    .unwrap_or(false)
}

#[uniffi::export]
pub fn bot_visibility_known_session_keys(bots: Vec<FfiBotRosterEntry>) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let bots: Vec<_> = bots.into_iter().map(Into::into).collect();
        core::known_bot_session_keys(&bots).into_iter().collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn bot_visibility_is_bot_dispatched_work(
    thread: FfiBotVisibilityThread,
    known_bot_sessions: Vec<String>,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let thread: core::BotVisibilityThread = thread.into();
        let known: BTreeSet<String> = known_bot_sessions.into_iter().collect();
        core::is_bot_dispatched_work(&thread, &known)
    }))
    .unwrap_or(false)
}

#[uniffi::export]
pub fn bot_visibility_is_own_work(
    thread: FfiBotVisibilityThread,
    known_bot_sessions: Vec<String>,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let thread: core::BotVisibilityThread = thread.into();
        let known: BTreeSet<String> = known_bot_sessions.into_iter().collect();
        core::is_goat_bot_own_work(&thread, &known)
    }))
    .unwrap_or(false)
}

#[uniffi::export]
pub fn bot_visibility_running_coding_threads(
    threads: Vec<FfiBotVisibilityThread>,
    machine_id: Option<String>,
    show_bot_threads: bool,
    held_thread_ids: Vec<String>,
) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let threads: Vec<_> = threads.into_iter().map(Into::into).collect();
        let held: BTreeSet<String> = held_thread_ids.into_iter().collect();
        core::running_bot_coding_threads(&threads, machine_id.as_deref(), show_bot_threads, &held)
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn bot_visibility_hidden_thread_ids(
    threads: Vec<FfiBotVisibilityThread>,
    known_bot_sessions: Vec<String>,
    hides_observation_threads: bool,
    folded_bot_thread_ids: Vec<String>,
) -> Vec<String> {
    catch_unwind(AssertUnwindSafe(|| {
        let threads: Vec<_> = threads.into_iter().map(Into::into).collect();
        let known: BTreeSet<String> = known_bot_sessions.into_iter().collect();
        let folded: BTreeSet<String> = folded_bot_thread_ids.into_iter().collect();
        core::hidden_bot_thread_ids(&threads, &known, hides_observation_threads, &folded)
            .into_iter()
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn bots_fold_resolve_dispatching_bot(
    thread_id: String,
    all_threads: Vec<FfiBotVisibilityThread>,
    bots: Vec<FfiBotRosterEntry>,
) -> FfiDispatchingBotResolution {
    catch_unwind(AssertUnwindSafe(|| {
        let threads: Vec<_> = all_threads.into_iter().map(Into::into).collect();
        let bots: Vec<_> = bots.into_iter().map(Into::into).collect();
        core::resolve_dispatching_bot(&thread_id, &threads, &bots).into()
    }))
    .unwrap_or_else(|_| FfiDispatchingBotResolution {
        exact_bot_id: None,
        resolved_bot_id: None,
        resolved_bot_machine_id: None,
        bot_name: "GOAT".to_owned(),
    })
}

#[uniffi::export]
pub fn bots_fold_hold_note(
    current: Vec<FfiBotsFoldHoldEntry>,
    running_ids: Vec<String>,
    now_ms: i64,
    hold_duration_ms: i64,
) -> Vec<FfiBotsFoldHoldEntry> {
    catch_unwind(AssertUnwindSafe(|| {
        let current: Vec<_> = current.into_iter().map(Into::into).collect();
        core::bots_fold_hold_note(&current, &running_ids, now_ms, hold_duration_ms)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn bots_fold_hold_expire(
    current: Vec<FfiBotsFoldHoldEntry>,
    now_ms: i64,
) -> Vec<FfiBotsFoldHoldEntry> {
    catch_unwind(AssertUnwindSafe(|| {
        let current: Vec<_> = current.into_iter().map(Into::into).collect();
        core::bots_fold_hold_expire(&current, now_ms)
            .into_iter()
            .map(Into::into)
            .collect()
    }))
    .unwrap_or_default()
}

#[uniffi::export]
pub fn bots_fold_hold_next_expiry(current: Vec<FfiBotsFoldHoldEntry>) -> Option<i64> {
    catch_unwind(AssertUnwindSafe(|| {
        let current: Vec<_> = current.into_iter().map(Into::into).collect();
        core::bots_fold_hold_next_expiry(&current)
    }))
    .unwrap_or(None)
}
