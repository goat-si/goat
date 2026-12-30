//! Subscriptions between the host and UI clients (WebSocket JSON frames).
//!
//! Two subscriptions only: `subscribeCards(after)` on the card index cursor `(epoch, cardSeq)`
//! and `subscribeThread(threadId, after)` on the thread cursor `(epoch, seq)`. A thread
//! subscription replays finished events, sends `thread.caught_up` once, then goes live,
//! including append-only text for items still streaming.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

#[path = "subscribe_pr.rs"]
mod subscribe_pr;
pub use subscribe_pr::valid_pull_request_search_cursor;
use subscribe_pr::{
    closed_pr_check_log, closed_pr_diff, closed_pr_diff_file_contents, closed_pr_linked_threads,
    closed_pr_search, closed_pr_timeline, closed_pr_workflow_runs,
};

#[path = "subscribe_pr_write.rs"]
mod subscribe_pr_write;
use subscribe_pr_write::*;

use crate::bot::{BotFace, BotProfile};
use crate::card::{FollowUpMode, FollowUpModeKnown, ThreadCard, ThreadKind, ThreadKindKnown};
use crate::ids::{BotId, Epoch, InputId, ItemId, RequestId, RunId, ThreadId};
use crate::log::{InputMode, InputModeKnown, LogLine, RequestOutcome, RequestOutcomeKnown};
use crate::memory::{
    MemoryEffectivePromptPreview, MemoryHistoryRun, MemoryHistoryRunKind, MemoryRevertResult,
    MemorySemanticStatus,
};
use crate::model::{
    ModelSelection, ProviderInteractionMode, ProviderInteractionModeKnown, RuntimeMode,
    RuntimeModeKnown,
};
use crate::turn_item::{BlobRef, ChatAttachment, ChatAttachmentTypeKnown, TurnItem};
use crate::{
    AcpRegistryManagedBinaryUninstallResult, AcpRegistryPrepareResult, AcpRegistrySearchResult,
    ChannelListBotNotesResult, ProviderAuthResponse, ProviderAuthState, ProviderConfigPatch,
    ProviderEnvironmentPatch, ProviderInstallState, ProviderInstanceId, ServerProviderEntry,
};

mod command_types;
mod cursors;
mod project_cards;
pub use command_types::*;
use cursors::remote_list;
pub use cursors::*;
pub use project_cards::*;

// `ClientFrame` is too large for one file, so its variants live in `subscribe/client_frame_*.rs`: each part is a
// macro that appends its variants in order, and the last part calls `client_frame_enum!` with all of them.
#[macro_use]
mod client_frame_machines;
#[macro_use]
mod client_frame_settings_projects;
#[macro_use]
mod client_frame_host_settings;
#[macro_use]
mod client_frame_bots_mcp;
#[macro_use]
mod client_frame_providers;
#[macro_use]
mod client_frame_providers_bots;
#[macro_use]
mod client_frame_vault;
#[macro_use]
mod client_frame_secret_intake;
#[macro_use]
mod client_frame_threads_git;
#[macro_use]
mod client_frame_thread_reads;
#[macro_use]
mod client_frame_forge_search;
#[macro_use]
mod client_frame_workspace_files;
#[macro_use]
mod client_frame_workspace_turns;
#[macro_use]
mod client_frame_thread_lifecycle;
#[macro_use]
mod client_frame_thread_edits;
#[macro_use]
mod client_frame_memory;
#[macro_use]
mod client_frame_thread_edits_memory;
#[macro_use]
mod client_frame_remote_access;
#[macro_use]
mod client_frame_pull_request_writes;
#[macro_use]
mod client_frame_queue_precompact;
#[macro_use]
mod client_frame_cloud_agent;
#[macro_use]
mod client_frame_project_servers;
#[macro_use]
mod client_frame_board;
#[macro_use]
mod client_frame_artifacts;
mod client_frame_impl;

macro_rules! client_frame_enum {
    ($($variants:tt)*) => {
        /// Frames a client sends: subscriptions, then commands. Every command carries `reqId` (matched by
        /// `command_result`) and `clientRequestId` (idempotency: the host applies one id once and replays
        /// its result, refusals included). One exception: a refusal that the host marks as a passing
        /// condition where it raises it, and that applied nothing (`not_available` / `unavailable` before
        /// any effect, the terminal UI hold and wait refusals, `child_budget`), is not replayed, so a
        /// retry with the same id runs again. A retry with the same id and different arguments is still
        /// `idempotency_conflict`. `start_thread` with `text` replays a refusal of its own first message,
        /// because the thread already exists by then. `handoff_take_over` and reads such as `list_refs`
        /// run again as their frames say. Client-sent `reqId`, `clientRequestId` and `subId` are
        /// non-empty and at most 256 UTF-16 units. Command responses echo `reqId`, so this keeps reply
        /// envelopes small. JSON Schema counts code points rather than UTF-16 units; serde is
        /// authoritative.
        #[allow(clippy::large_enum_variant)] // discipline-allow: suppression-reason Keep the established UpdateSettings Rust API without breaking struct-variant callers.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
        #[serde(
            tag = "type",
            rename_all = "snake_case",
            rename_all_fields = "camelCase"
        )]
        pub enum ClientFrame {
            $($variants)*
        }
    };
}
client_frame_machines! {}

// `CommandValue` fields live in `subscribe/command_value_*.rs`: each part appends its fields in order,
// and the last part calls `command_value_struct!` with all of them.
#[macro_use]
mod command_value_core;
#[macro_use]
mod command_value_ops;

macro_rules! command_value_struct {
    ($($fields:tt)*) => {
        #[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
        #[serde(rename_all = "camelCase")]
        pub struct CommandValue {
            $($fields)*
        }
    };
}
command_value_core! {}

/// Wire summary of a 7-day soft-delete recovery receipt for a deleted thread.
/// Host-internal snapshot paths never cross the wire.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ThreadDeleteReceipt {
    pub receipt_id: String,
    pub thread_id: ThreadId,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub title: Option<String>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "crate::ProjectId")]
    pub project_id: Option<crate::ProjectId>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub branch: Option<String>,
    pub deleted_at: String,
    pub expires_at: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::serde_util::present_nonnull"
    )]
    #[ts(optional)]
    #[schemars(with = "String")]
    pub restored_at: Option<String>,
}

// `HostFrame` variants live in `subscribe/host_frame_*.rs`: each part appends its variants in order,
// and the last part calls `host_frame_enum!` with all of them.
#[macro_use]
mod host_frame_status_parts;
#[macro_use]
mod host_frame_status;
#[macro_use]
mod host_frame_cards_threads;
#[macro_use]
mod host_frame_vcs_runtime;

macro_rules! host_frame_enum {
    ($($variants:tt)*) => {
        /// Frames the host sends.
        ///
        /// No frame is larger than [crate::limits::HOST_FRAME_MAX_BYTES] serialized (C5-28): a frame that
        /// would be is replaced by an `error` frame with code `payload_too_large` (a subscription) or a
        /// `command_result` error (a command), never sent cut.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
        #[serde(
            tag = "type",
            rename_all = "snake_case",
            rename_all_fields = "camelCase"
        )]
        // discipline-allow: suppression-reason keeps the established command_result Rust API.
        #[allow(clippy::large_enum_variant)] // Keep the established command_result Rust API.
        pub enum HostFrame {
            $($variants)*
        }
    };
}
host_frame_status! {}

// Variant-level deserializers keep the public enum shape and leave older frames open.
// Map every parse failure to the same message so rejected input cannot leak into errors.
macro_rules! closed_frame {
    ($fn_name:ident, $output:ty, { $($(#[$attr:meta])* $field:ident: $ty:ty),+ $(,)? }, $result:expr) => {
        pub(super) fn $fn_name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$output, D::Error> {
            #[derive(Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            struct Raw { $($(#[$attr])* $field: $ty),+ }
            let raw = Raw::deserialize(d)
                .map_err(|_| serde::de::Error::custom("invalid client frame"))?;
            Ok($result(raw))
        }
    };
}

mod closed_artifacts;
mod closed_forge;
mod closed_frames;
mod closed_frames_remote_ops;
mod closed_git;
mod closed_projects_threads;
mod closed_workspace;
use closed_artifacts::*;
pub use closed_forge::valid_pr_url;
use closed_forge::*;
use closed_frames::*;
pub(crate) use closed_frames::{
    ClosedMachineRef, client_frame_id, closed_optional_machine_ref, present_client_frame_id,
};
use closed_frames_remote_ops::*;
use closed_git::*;
use closed_projects_threads::*;
use closed_workspace::*;

impl HostFrame {
    pub fn command_ok(req_id: impl Into<String>, value: CommandValue) -> Self {
        Self::CommandResult {
            req_id: req_id.into(),
            ok: true,
            value: Some(value),
            error: None,
        }
    }

    pub fn command_err(req_id: impl Into<String>, error: CommandError) -> Self {
        Self::CommandResult {
            req_id: req_id.into(),
            ok: false,
            value: None,
            error: Some(error),
        }
    }

    pub fn computer_use_state(state: crate::ComputerUseControlState) -> Self {
        Self::ComputerUseState {
            emergency_stopped: state.emergency_stopped,
            reason: state.reason,
            stopped_at: state.stopped_at,
        }
    }

    pub fn appearance_updated(appearance: crate::ClientAppearanceSettings) -> Self {
        Self::AppearanceUpdated {
            appearance: Box::new(appearance),
        }
    }

    pub fn keybindings_updated(rules: Vec<crate::KeybindingEntry>) -> Self {
        Self::KeybindingsUpdated { rules }
    }

    pub fn sign_in_changed(kind: crate::SignInChangeKind) -> Self {
        Self::SignInChanged { kind }
    }
}

// Client input is strict while the log's attachment remains forward-compatible.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ChatAttachmentInput {
    #[serde(rename = "type")]
    pub kind: ChatAttachmentTypeKnown,
    pub id: String,
    pub name: String,
    pub mime_type: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub size_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional = nullable)]
    pub blob: Option<BlobRef>,
}
impl From<ChatAttachmentInput> for ChatAttachment {
    fn from(v: ChatAttachmentInput) -> Self {
        Self {
            kind: v.kind.into(),
            id: v.id,
            name: v.name,
            mime_type: v.mime_type,
            size_bytes: v.size_bytes,
            blob: v.blob,
            duration_ms: None,
            width: None,
            height: None,
        }
    }
}
fn start_project_id<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::ProjectId>, D::Error> {
    crate::ProjectText::deserialize(d).map(|id| Some(crate::ProjectId::new(id.as_str())))
}
fn known_attachments<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<Vec<ChatAttachment>>, D::Error> {
    Ok(Option::<Vec<ChatAttachmentInput>>::deserialize(d)?
        .map(|values| values.into_iter().map(Into::into).collect()))
}
fn workspace_strategy_input<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<crate::WorkspaceStrategy>, D::Error> {
    crate::WorkspaceStrategy::deserialize(d)
        .map(Some)
        .map_err(|_| serde::de::Error::custom("invalid client frame"))
}
macro_rules! known_field {
    ($name:ident, $open:ty, $known:ty) => {
        fn $name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<$open, D::Error> {
            Ok(<$known>::deserialize(d)?.into())
        }
    };
}
macro_rules! known_optional_field {
    ($name:ident, $open:ty, $known:ty) => {
        fn $name<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<$open>, D::Error> {
            Ok(Option::<$known>::deserialize(d)?.map(Into::into))
        }
    };
}
known_field!(known_input_mode, InputMode, InputModeKnown);
known_field!(known_thread_kind, ThreadKind, ThreadKindKnown);
known_field!(known_request_outcome, RequestOutcome, RequestOutcomeKnown);
known_optional_field!(known_runtime_mode, RuntimeMode, RuntimeModeKnown);
fn known_interaction_mode<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<ProviderInteractionMode>, D::Error> {
    Ok(Some(ProviderInteractionModeKnown::deserialize(d)?.into()))
}
known_optional_field!(known_followup_mode, FollowUpMode, FollowUpModeKnown);
/// Threads whose items an `inbox` list leaves out because they could not be read (C5-31, lane E):
/// a damaged thread (corrupt or replaced log, a line from a newer build, poisoned), which the store
/// keeps damaged until a restart. `threadIds` names up to [crate::limits::INBOX_UNREADABLE_IDS_MAX]
/// of them, sorted and unique; `total` counts all of them (at least `threadIds.len`, more when the
/// list is capped). Checked on read and on write. Only I/O or index failures fail the whole read
/// (`store_error`, C5-30).
#[derive(Debug, Clone, PartialEq, Eq, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InboxUnreadable {
    #[schemars(length(min = 1, max = 64), extend("uniqueItems" = true))]
    pub thread_ids: Vec<ThreadId>,
    #[schemars(range(min = 1))]
    pub total: u32,
}

impl InboxUnreadable {
    fn valid(&self) -> bool {
        let n = self.thread_ids.len();
        (1..=crate::limits::INBOX_UNREADABLE_IDS_MAX).contains(&n)
            && self.thread_ids.windows(2).all(|w| w[0] < w[1])
            && self.total as usize >= n
    }
}

impl Serialize for InboxUnreadable {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Out<'a> {
            thread_ids: &'a [ThreadId],
            total: u32,
        }
        if !self.valid() {
            return Err(serde::ser::Error::custom("invalid inbox unreadable list"));
        }
        Out {
            thread_ids: &self.thread_ids,
            total: self.total,
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for InboxUnreadable {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Raw {
            thread_ids: Vec<ThreadId>,
            total: u32,
        }
        let r = Raw::deserialize(d)?;
        let out = Self {
            thread_ids: r.thread_ids,
            total: r.total,
        };
        if !out.valid() {
            return Err(serde::de::Error::custom("invalid inbox unreadable list"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod link_pr_url_tests {
    use super::*;
    use serde_json::json;

    fn decode_link(url: Option<&str>) -> Result<ClientFrame, serde_json::Error> {
        let mut payload = json!({
            "type": "link_thread_pull_request",
            "reqId": "r1",
            "clientRequestId": "c1",
            "threadId": "thr-1",
            "pullRequest": {
                "host": "github.com",
                "repository": "acme/app",
                "number": 42
            }
        });
        if let Some(u) = url {
            payload["url"] = json!(u);
        }
        serde_json::from_value(payload)
    }

    #[test]
    fn link_thread_pull_request_accepts_valid_https_urls_and_absent_url() {
        assert!(decode_link(None).is_ok());
        for good in [
            "https://github.com/acme/app/pull/42",
            "https://GitHub.com:443/ACME/APP/pull/42",
            "https://github.com/acme/app/pulls/42",
            "https://github.com/acme/app/merge_requests/42",
            "https://github.com/acme/app/-/merge_requests/42",
            "https://github.com/acme/app/pull-requests/42",
            "https://github.com/acme/app/pull/42/files?w=1#diff-1",
        ] {
            assert!(
                decode_link(Some(good)).is_ok(),
                "expected valid URL: {good}"
            );
        }
    }

    #[test]
    fn link_thread_pull_request_rejects_unsafe_or_mismatched_urls() {
        for bad in [
            "javascript:alert(1)",
            "http://github.com/acme/app/pull/42",
            "data:text/html,<script>alert(1)</script>",
            "https://evil.example/acme/app/pull/42",
            "https://github.com@evil.example/acme/app/pull/42",
            "https://github.com:8443/acme/app/pull/42",
            "https://github.com/other/app/pull/42",
            "https://github.com/acme/app-extra/pull/42",
            "https://github.com/acme/app/pull/420",
            "https://github.com/acme/app/pull/41",
            "https://github.com/acme/app/42",
            "https://github.com/acme/app//42",
            "https://github.com/acme/app/pull/42 ",
            "",
        ] {
            let err =
                decode_link(Some(bad)).expect_err(&format!("expected URL to be rejected: {bad}"));
            assert!(
                err.to_string().contains("invalid pull request url"),
                "unexpected error for {bad}: {err}"
            );
        }
    }
}
