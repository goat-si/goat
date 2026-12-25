//! `MIG-08`: GoatBotFull session, routines, approvals, closed-schema `ClientFrame` builders,
//! and cold-start bot roster reconciliation (`IMG_3526` regression guard).
//!
//! Pure, deterministic Layer-0 domain store with zero I/O, zero async, zero wall-clock calls,
//! and zero production `.unwrap()`/`.expect()`.

pub mod approvals;
pub mod exchange;
pub mod frames;
pub mod frames_routines;
mod message_delivery;
pub mod outbox;
pub mod outbox_store;
pub mod projections;
pub mod rooms;
pub mod roster;
pub mod roster_layout;
pub mod roster_view;
pub mod store;
mod store_ingest;
pub mod types;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_frames;
#[cfg(test)]
mod tests_message_delivery;
#[cfg(test)]
mod tests_outbox;
#[cfg(test)]
mod tests_roster_view;

pub use approvals::parse_approvals_from_page_json;
pub use exchange::{
    BotExchangeButton, BotExchangeCard, BotExchangeCardsInput, BotExchangeLine, BotExchangeMachine,
    BotExchangeRow, BotExchangeRowsInput, BotExchangeSide, BotExchangeTone, BotExchangeWhy,
    announces_bot_exchange, project_bot_exchange_cards, project_bot_exchange_rows,
};
pub use frames::{
    ApprovalRespondRequest, BotChatTabFrameRequest, BotChatTabOpRequest, BotClientFrameRequest,
    BotClientFrameSpec, BotWireExpectedPoolOwner, BotWireMachineRef, ClearSessionFrameRequest,
    ResetBotMemoryFrameRequest, build_bot_chat_tab_frame, build_bot_client_frame,
    build_clear_session_frame, build_reset_bot_memory_frame, build_respond_approval_frame,
};
pub use frames_routines::{
    CreateScheduledTaskFrameRequest, DeleteScheduledTaskFrameRequest,
    ListScheduledTasksFrameRequest, RunScheduledTaskFrameRequest, ScheduleCreateInput,
    ToggleScheduledTaskFrameRequest, UpdateScheduledTaskFrameRequest,
    build_create_scheduled_task_frame, build_delete_scheduled_task_frame,
    build_list_scheduled_tasks_frame, build_run_scheduled_task_frame,
    build_toggle_scheduled_task_frame, build_update_scheduled_task_frame,
};
pub use outbox::{
    BOT_OUTBOX_MAX_MESSAGE_BYTES, BOT_OUTBOX_MAX_MESSAGES, BOT_OUTBOX_MAX_TOTAL_BYTES,
    BOT_OUTBOX_NOT_ACCEPTED, BotOutbox, BotOutboxChange, BotOutboxEntry, BotOutboxEvent,
    BotOutboxFailure, BotOutboxRecord, BotOutboxRoute, BotOutboxStatus, BotOutboxStoredRow,
    BotOutboxStoredStatus, BotOutboxTarget,
};
pub use outbox_store::{
    BOT_OUTBOX_KV_NAMESPACE, BotOutboxError, BotOutboxKv, BotOutboxStore, BotOutboxView,
};
pub use projections::{
    normalize_raw_thread_id, parse_routines_from_json, project_bot_chat_tabs,
    routine_schedule_label, run_status_presentation,
};
pub use rooms::{
    BOT_ROOM_DEFAULT_FACES, BOT_ROOM_MAX_FACES, BotMachineSummary, BotRoomBoard, BotRoomBot,
    BotRoomFace, BotRoomMember, BotRoomProjection, BotRoomThread, BotRoomsInput, project_bot_rooms,
};
pub use roster::{
    ALL_ENVIRONMENTS_SCOPE, BOT_ROSTER_CACHE_MAX_SCOPES, BOT_ROSTER_CACHE_TTL_MS,
    normalize_scope_key, parse_bot_profile_value,
};
pub use roster_layout::{
    BotActivity, BotRosterLayoutInput, BotRosterRow, BotRosterSections, BotRosterStyle,
    change_phone_pins, layout_bot_roster,
};
pub use roster_view::{
    BotOnScreenThread, BotPinChange, BotRoomsRequest, BotRoomsSnapshot, BotRosterView,
    BotRosterViewRequest,
};
pub use store::BotSessionStore;
pub use types::{
    ApprovalDecision, ApprovalOption, ApprovalRequestKind, ApprovalResponseCapability,
    BOT_SESSION_SCHEMA_VERSION, BotApprovalCard, BotChatTabRecord, BotChatTabsProjection,
    BotFaceSummary, BotFrameIngestOutcome, BotMessageDelivery, BotMessageDeliveryState,
    BotModelSelection, BotProfileRecord, BotRosterEntryProjection, BotRosterSnapshot,
    BotRoutineProjection, BotSessionDomainError, BotSessionProjection, CachedHotShellBot,
    FullAccessOverride, HostRosterConnectionState, RoutineRunOrigin, RoutineRunRecord,
    RoutineRunTone, RoutineScheduleKind, ThreadCardSummary,
};
