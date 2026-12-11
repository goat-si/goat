//! UI commands (`ClientFrame` command variants) and the [WsHost] implementation.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use async_trait::async_trait;
use goat2_contracts::limits::BLOB_THRESHOLD_BYTES;
use goat2_contracts::{
    BotId, BotProfile, ChatAttachment, ChildStarted, EngineConfig, FollowUpMode, InputSource,
    ItemId, LogEvent, ModelSelection, ParentRef, ProviderInstanceId, RequestId, RunId, RuntimeMode,
    ThreadCard, ThreadChanged, ThreadCreated, ThreadId, ThreadKind, ThreadStatus, TurnItemBody,
};
use serde_json::Value;
use tokio::sync::{broadcast, oneshot};

use super::Host;
use super::actor::{InputAck, Msg, NewInput, QueueEdit, Refusal, Resolution};
use crate::api::{
    CardUpdate, Command, CommandError, CommandReply, CommandValue, Reason, StreamingItem,
    ThreadLive, WsHost, command_error,
};
use crate::providers::ProviderInstance;
use crate::store::{StoreError, ThreadStore};
use crate::thread_actions::OrganizeOp;
use crate::util::new_id;

// `require_local_thread_for_command` lives in goat2-host-ports (PART_HOT Wave 2 W2-ports): the WebSocket
// router refuses remote-owned threads with it.
pub(crate) use goat2_host_ports::core::commands::require_local_thread_for_command;

// The rest of the command handlers, by topic (PART_HOT W3 slice 2). Each module reads this one's
// names through `use super::*;` and its items are re-exported here, so `commands::<item>` paths hold.
pub mod artifact_ui;
mod computer_use;
mod create;
mod dedupe;
mod device_settings;
pub(crate) use device_settings::live_access_error;
mod execute_0_1;
mod execute_10_16;
mod execute_11_13;
mod execute_2_3;
mod execute_4_5;
mod execute_6_7;
#[cfg(any(test, feature = "test-support"))]
pub use execute_6_7::STALL_STOP_HOOK;
mod execute_8_9_14;
mod merge_back;
mod providers;
mod refresh;
pub(super) mod reset_bot_memory;
mod routing;
mod secrets;
mod send;
mod thread_change;
mod turn_item;
mod workspace;
pub mod worktree_handoff;
use self::computer_use::*;
pub use self::create::*;
pub(crate) use self::dedupe::*;
use self::execute_0_1::*;
pub(crate) use self::execute_2_3::*;
use self::execute_4_5::*;
#[cfg(not(test))]
use self::execute_6_7::*;
#[cfg(test)]
pub(crate) use self::execute_6_7::*;
use self::execute_8_9_14::*;
use self::execute_10_16::*;
use self::execute_11_13::*;
use self::merge_back::*;
pub(crate) use self::providers::*;
#[cfg(not(any(test, feature = "test-support")))]
use self::refresh::*;
#[cfg(any(test, feature = "test-support"))]
pub use self::refresh::*;
pub use self::routing::*;
use self::secrets::*;
pub(crate) use self::send::*;
pub use self::thread_change::*;
use self::turn_item::*;
use self::workspace::*;

// The command core, by topic, re-exported at its old paths.
mod admission;
mod dedupe_cache;
mod execute;
mod helpers;
mod ws_host;
mod ws_host_reads;
use admission::locked_admission;
pub(crate) use dedupe_cache::InFlight;
pub use dedupe_cache::{DedupeCache, DedupeEntry, RebuiltInput};
use execute::execute;
pub use execute::execute_part;
pub use helpers::{CallerRun, Executed, NewThread, Refused};
use helpers::{
    DetachedStart, FinishInFlight, LockedRest, PreLockCommand, PreLockOutcome, RefreshAdmission,
    box_handle_merge_back_pre_lock, hand_on, handle_merge_back_locked, route_remote_projects,
    thread_value,
};

#[cfg(any(test, feature = "test-support"))]
pub fn test_pause_memory(
    key: String,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (entered, entered_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release) = tokio::sync::oneshot::channel();
    MEMORY_TEST_PAUSE
        .lock()
        .unwrap()
        .insert(key, MergeTestPause { entered, release });
    (entered_rx, release_tx)
}

#[cfg(test)]
mod dedupe_tests;
