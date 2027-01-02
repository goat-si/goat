//! GOAT 2 mobile FFI facade (Part 12 P12-8): `goat2-client-core` for Swift and Kotlin through UniFFI 0.33.
//!
//! The phone's native feed calls the reducer directly, so `text_append` deltas never cross into JavaScript:
//! [ClientCoreEngine] holds one `ClientCore` behind a lock, applies host frames in bounded batches
//! (`ingest_batch`), wakes a [ChangeListener] once per drain cycle, hands out bounded change batches
//! (`drain_changes`) and snapshot pages (`snapshot_window`), and emits a coalesced transport heartbeat so the
//! JavaScript wire's silence watchdog and the socket governor keep counting the socket as alive.
//!
//! This crate is the one Rust library the app links ("megazord"); later mobile Rust surfaces join it. Bindings:
//! `native/goat-pen-rs/scripts/generate-bindings.sh`.
//!
//! P12-9 adds the socket ingress: the phone's reader thread passes every raw host frame to
//! [ClientCoreEngine::classify_and_ingest_raw], which keeps routed `text_append` deltas in Rust (see `raw_ingress`),
//! and the child-card and follower indexes ([CardIndexes]).
//!
//! P12-15 adds the conversation cache ([ConversationCache], see `cache`): `goat2-client-cache` driven by the app's
//! suspension lifecycle, so no SQLite connection or file lock survives into a suspended app.

uniffi::setup_scaffolding!("goat_client_core");

mod activity;
mod batcher_ffi;
mod board_ffi;
mod bot_face_ffi;
pub use bot_face_ffi::*;
mod cache;
pub mod cache_shell_ffi;
pub mod card_sync_cursor_ffi;
pub use card_sync_cursor_ffi::*;
pub mod cloud_auth_ffi;
pub mod composer_outbox_ffi;
pub mod composer_subagent_ffi;
pub use composer_subagent_ffi::*;
pub mod cross_thread_ffi;
pub use cross_thread_ffi::*;
pub mod core_platform_ffi;
pub mod domains_mvp_ffi;
pub mod domains_parity_ffi;
pub mod dpop_signer_ffi;
mod engine;
mod error;
mod external_jobs_ffi;
mod fleet_ffi;
pub mod inbox_requests_ffi;
mod indexes;
mod project_sections_ffi;
pub mod prompt_suggestions_ffi;
pub mod quoted_reply_ffi;
pub use project_sections_ffi::*;
pub use prompt_suggestions_ffi::*;
pub use quoted_reply_ffi::*;
pub mod inline_marks_ffi;
pub use inline_marks_ffi::*;
pub mod internal_delivery_ffi;
mod listener;
pub mod markdown_ffi;
mod mobile_ui_contracts_ffi;
pub use mobile_ui_contracts_ffi::*;
pub mod mobile_wire_ffi;
pub use mobile_wire_ffi::wire_project_thread_page_json;
pub mod native_client_ffi;
pub mod notifications_ffi;
pub mod pen_http_media_ffi;
mod pen_outbox_ffi;
pub mod pen_pairing_ffi;
pub use pen_pairing_ffi::parse_pairing_link_json;
mod pen_sleep_ffi;
mod pen_transport_ffi;
mod raw_ingress;
mod records;
pub mod remote_catalog_ffi;
pub use remote_catalog_ffi::*;
pub mod reply_artifacts_ffi;
pub use reply_artifacts_ffi::*;
mod row_batch_ffi;
pub mod rpc_ffi;
pub mod secret_seal_ffi;
pub mod secret_store_ffi;
mod shell_store_ffi;
mod shell_store_methods;
pub mod side_chats_ffi;
pub use side_chats_ffi::*;
pub mod steer_order_ffi;
pub use steer_order_ffi::*;
pub mod supervisor_ffi;
pub mod thread_control_ffi;
pub use thread_control_ffi::*;
mod thread_groups_ffi;
mod thread_list_ffi;
mod thread_reads_ffi;
pub mod thread_session_ffi;
pub mod thread_window_ffi;
pub use thread_window_ffi::*;
mod time_util;
mod types;
pub mod usage_omitted_ffi;
pub use usage_omitted_ffi::*;
pub mod wire_rich_ffi;
pub use wire_rich_ffi::*;
mod workflows_ffi;
pub use workflows_ffi::*;
pub mod workspace_ffi;
pub mod zstd_bridge;
pub use zstd_bridge::{client_ws_zstd_offer, decode_client_ws_zstd};

pub use activity::{MonotonicClock, SystemClock};
pub use batcher_ffi::*;
pub use board_ffi::{
    BoardProjectorHandle, FfiBoardApplyResult, FfiBoardAttentionEntry, FfiBoardAttentionItem,
    FfiBoardAttentionKind, FfiBoardAuthor, FfiBoardChannelRow, FfiBoardDeliveryState,
    FfiBoardEventKind, FfiBoardEventRow, FfiBoardGoal, FfiBoardIgnoreReason, FfiBoardMemberRow,
    FfiBoardMembershipOrigin, FfiBoardOutcome, FfiBoardPatch, FfiBoardReceiptRow,
    FfiBoardRejection, FfiBoardScope, FfiBoardSummary, FfiBoardSystemNote, FfiBoardTrustPartition,
    MAX_BOARD_SNAPSHOT_JSON_BYTES, MAX_BOARD_UPDATE_JSON_BYTES,
};
pub use cache::{
    CacheCheckpoint, CacheLifecycleOutcome, CachePhase, CacheQuiesceOutcome, CacheQuiesceReport,
    CacheReadClass, CacheTransition, CacheTrimReport, CacheViolation, CacheWriteClass,
    CacheWriteOp, CacheWriteReceipt, CachedDelta, CachedScope, ConversationCache,
    ConversationCacheConfig, ConversationCacheError, ConversationCacheStats,
    DEFAULT_DRAIN_BUDGET_MS, MAX_CACHE_READERS, MAX_DRAIN_BUDGET_MS,
    default_conversation_cache_config,
};
pub use domains_parity_ffi::bot_session::{
    BotSessionStoreHandle, FfiBotSessionEnvelope, FfiBotSessionError,
};
pub use domains_parity_ffi::live_voice::*;
pub use domains_parity_ffi::usage_queue::UsageAndQueueOpsHandle;
pub use domains_parity_ffi::{
    ArtifactStoreHandle, FfiArtifactCacheLimits, FfiArtifactEnvelope, FfiArtifactError,
    FfiArtifactExportSpec, FfiArtifactWireFrame, artifact_default_cache_limits,
    artifact_resolve_export_spec, artifact_validate_wire_frame,
};
pub use dpop_signer_ffi::{
    DpopSignerBridge, DpopSignerBridgeAdapter, FfiDpopPublicJwk, FfiDpopSignerError,
};
pub use engine::ClientCoreEngine;
pub use error::ClientCoreError;
pub use external_jobs_ffi::*;
pub use fleet_ffi::*;
pub use inbox_requests_ffi::*;
pub use indexes::{CardIndexes, child_list_key};
pub use listener::{ActivityListener, ChangeListener, ListenerError};
pub use pen_outbox_ffi::*;
pub use pen_sleep_ffi::*;
pub use pen_transport_ffi::*;
pub use raw_ingress::{MAX_JS_ITEMS, NEVER_TAKEN_TYPES, TAKEN_TYPES, never_taken};
pub use records::{
    ChangeSignal, EngineConfig, EngineStats, EngineTrimReport, IngestFrame, IngestReport,
    MAX_ACTIVITY_INTERVAL_MS, MAX_BUDGET_BYTES, MAX_INGEST_FRAMES, MAX_LISTENERS, MAX_ROUTES,
    RawIngestAction, RawIngestDecision, ResyncRequest, ScopeWindow, SourceWindow,
    TransportActivity, WindowCursor, WindowEntry, WindowRequest,
};
pub use row_batch_ffi::{
    FeedReducerHandle, FfiApprovalDecision, FfiDrainOutcome, FfiEntryRow, FfiFeedAppliedBatch,
    FfiFeedApplyOutcome, FfiFeedEntry, FfiFeedRow, FfiFeedRowKind, FfiFeedViewCommands,
    FfiFollowTitle, FfiLiveBinding, FfiMediaItem, FfiMediaItemKind, FfiMessageAction, FfiOpCounts,
    FfiPlanItem, FfiPlanItemState, FfiProjectorOptions, FfiProjectorStats, FfiRowBatch,
    FfiRowBatchDiff, FfiRowBatchInput, FfiRowBatchLimits, FfiRowBatchRejection, FfiRowBody,
    FfiRowOp, FfiRowOpInput, FfiRowPosition, FfiStatusTone, FfiTextLane, FfiTextLaneDelta,
    FfiTextLaneName, FfiTextLaneUpdate, FfiWorkStatus, MAX_NESTED_ITEMS_PER_ROW,
    MAX_REMOVE_IDS_PER_OP, MAX_ROW_BATCH_BYTES, MAX_ROW_BATCH_OPS, MAX_ROW_BATCH_ROWS,
    RowProjectorError, RowProjectorHandle, feed_is_http_url, row_batch_limits,
};
pub use secret_store_ffi::{FfiSecretStoreError, SecretStoreBridge, SecretStoreBridgeAdapter};
pub use shell_store_ffi::{
    FfiCacheKvEntry, FfiCacheShellCardKey, FfiCardQueryCursor, FfiCardQueryFilter,
    FfiLauncherCardSummary, FfiMachineCardSummary, FfiProjectRootSummary, FfiShellCardRecord,
    FfiShellCardsPage, FfiShellSummary,
};
pub use thread_groups_ffi::*;
pub use thread_list_ffi::*;
pub use thread_reads_ffi::*;

/// The default limits (see [EngineConfig]).
#[uniffi::export]
pub fn default_engine_config() -> EngineConfig {
    EngineConfig::default()
}

/// Budget units each change or snapshot entry costs besides its text bytes.
pub fn change_overhead_bytes() -> u64 {
    goat2_client_core::CHANGE_OVERHEAD_BYTES
}
