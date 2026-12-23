//! Thin UniFFI handle for `MIG-08` (`goat2_client_core::domains::bot_session::BotSessionStore`).
//!
//! ABI Diet rules enforced:
//! - ZERO `u64`/`u32` on any UniFFI record, error, or method (strictly signed `i64`/`i32` only).
//! - Compact versioned JSON envelopes (`schema_version: 1`) on `BotSessionStoreHandle`.
//! - Zero production `.unwrap()`/`.expect()`; poisoned mutex fails closed with `FfiBotSessionError::Poisoned`.

use std::sync::{Arc, Mutex, MutexGuard};

use std::collections::BTreeMap;

use goat2_client_core::domains::bot_session::{
    BOT_OUTBOX_KV_NAMESPACE, BOT_SESSION_SCHEMA_VERSION, BotClientFrameRequest, BotOutboxError,
    BotOutboxKv, BotOutboxStore, BotOutboxView, BotSessionDomainError, BotSessionStore,
    CachedHotShellBot, HostRosterConnectionState, build_bot_client_frame,
};
use serde::{Deserialize, Serialize};

use crate::cache::{CacheReadClass, CacheWriteClass};
use crate::cache_shell_ffi::{
    CacheShellHandle,
    types::{CacheShellError, FfiKvDurability, FfiKvWrite},
};

/// Compact versioned JSON envelope returned by `BotSessionStoreHandle`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiBotSessionEnvelope {
    pub schema_version: i32,
    pub payload_json: String,
}

/// Typed UniFFI error surface for `BotSessionStoreHandle`.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiBotSessionError {
    #[error("invalid input `{field}`: {reason}")]
    InvalidInput { field: String, reason: String },
    #[error("invalid json payload: {reason}")]
    InvalidJson { reason: String },
    #[error("unsupported schema version: {version}")]
    UnsupportedSchemaVersion { version: i32 },
    #[error("bot not found: environment={environment_id} bot={bot_id}")]
    BotNotFound {
        environment_id: String,
        bot_id: String,
    },
    #[error("cannot close primary session thread `{thread_id}`")]
    CannotCloseSessionThread { thread_id: String },
    #[error("contract validation failed: {reason}")]
    ContractViolation { reason: String },
    #[error("bot session store poisoned; rebuild handle and resync")]
    Poisoned,
}

/// Why an outbox call did not happen. Separate from `FfiBotSessionError`, which shipped clients match completely.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiBotOutboxError {
    #[error("{reason}")]
    Refused { reason: String },
    /// The computer was removed. Call `reopen_bot_outbox` when it is added again.
    #[error("{reason}")]
    Removed { reason: String },
    /// Nothing was changed and nothing may be sent.
    #[error("{reason}")]
    Storage { reason: String },
    #[error("bot outbox poisoned; rebuild handle")]
    Poisoned,
}

impl From<BotOutboxError> for FfiBotOutboxError {
    fn from(err: BotOutboxError) -> Self {
        let reason = err.to_string();
        match err {
            BotOutboxError::Refused(_) => Self::Refused { reason },
            BotOutboxError::Removed { .. } => Self::Removed { reason },
            BotOutboxError::Storage { .. } => Self::Storage { reason },
        }
    }
}

const MAX_BATCH_ROWS: usize = 512;

/// Stores `puts` and removes `deletes` of one namespace in one transaction. A delete is a row that is already expired,
/// so reads stop seeing it together with the writes; dropping the row itself afterwards may fail.
pub(super) fn commit_shell_rows(
    class: CacheWriteClass,
    shell: &CacheShellHandle,
    namespace: &str,
    puts: Vec<FfiKvWrite>,
    deletes: &[String],
) -> Result<(), CacheShellError> {
    let expired = deletes.iter().map(|key| FfiKvWrite {
        namespace: namespace.to_owned(),
        key: key.clone(),
        value: String::new(),
        durability: FfiKvDurability::Volatile,
        expires_at_ms: Some(0),
        updated_at_ms: 0,
    });
    let mut rows: Vec<FfiKvWrite> = expired.chain(puts).collect();
    while !rows.is_empty() {
        let rest = rows.split_off(rows.len().min(MAX_BATCH_ROWS));
        shell.kv_set_batch(shell.generation(), class, rows)?;
        rows = rest;
    }
    for key in deletes {
        let _ = shell.kv_delete(shell.generation(), class, namespace.to_owned(), key.clone());
    }
    Ok(())
}

/// Unsent bot messages in `shell-store.sqlite`.
struct ShellBotKv(Arc<CacheShellHandle>);

fn storage_error(error: CacheShellError) -> BotOutboxError {
    BotOutboxError::Storage {
        reason: error.to_string(),
    }
}

impl BotOutboxKv for ShellBotKv {
    fn scan(&self, prefix: &str) -> Result<Vec<(String, String)>, BotOutboxError> {
        let (generation, class) = (self.0.generation(), CacheReadClass::Required);
        let namespace = BOT_OUTBOX_KV_NAMESPACE.to_owned();
        let rows = self
            .0
            .kv_prefix_scan(
                generation,
                class,
                namespace,
                prefix.to_owned(),
                Some(1_000),
                0,
            )
            .map_err(storage_error)?;
        Ok(rows.into_iter().map(|row| (row.key, row.value)).collect())
    }

    fn commit(&self, writes: &BTreeMap<String, Option<String>>) -> Result<(), BotOutboxError> {
        let (mut puts, mut deletes) = (Vec::new(), Vec::new());
        for (key, value) in writes {
            match value {
                Some(value) => puts.push(FfiKvWrite {
                    namespace: BOT_OUTBOX_KV_NAMESPACE.to_owned(),
                    key: key.clone(),
                    value: value.clone(),
                    durability: FfiKvDurability::Durable,
                    expires_at_ms: None,
                    updated_at_ms: 0,
                }),
                None => deletes.push(key.clone()),
            }
        }
        // The person's messages are kept even while the app is leaving the foreground.
        let class = CacheWriteClass::Essential;
        commit_shell_rows(class, &self.0, BOT_OUTBOX_KV_NAMESPACE, puts, &deletes)
            .map_err(storage_error)
    }
}

impl From<BotSessionDomainError> for FfiBotSessionError {
    fn from(err: BotSessionDomainError) -> Self {
        match err {
            BotSessionDomainError::InvalidInput { field, reason } => {
                Self::InvalidInput { field, reason }
            }
            BotSessionDomainError::InvalidJson { reason } => Self::InvalidJson { reason },
            BotSessionDomainError::UnsupportedSchemaVersion { version } => {
                Self::UnsupportedSchemaVersion { version }
            }
            BotSessionDomainError::BotNotFound {
                environment_id,
                bot_id,
            } => Self::BotNotFound {
                environment_id,
                bot_id,
            },
            BotSessionDomainError::CannotCloseSessionThread { thread_id } => {
                Self::CannotCloseSessionThread { thread_id }
            }
            BotSessionDomainError::InvalidState { reason } => Self::InvalidInput {
                field: "state".to_owned(),
                reason,
            },
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HydrateHotShellEnvelope {
    #[serde(default = "default_schema_version")]
    schema_version: i32,
    #[serde(default)]
    bots: Vec<CachedHotShellBot>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HydrateHotShellResultPayload {
    schema_version: i32,
    hydrated_count: i32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostStateEnvelope {
    #[serde(default = "default_schema_version")]
    schema_version: i32,
    #[serde(flatten)]
    host: HostRosterConnectionState,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct HostStateResultPayload {
    schema_version: i32,
    environment_id: String,
    is_bots_syncing: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClientFrameRequestEnvelope {
    #[serde(default = "default_schema_version")]
    schema_version: i32,
    #[serde(flatten)]
    request: BotClientFrameRequest,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct RoutinesEnvelopePayload {
    schema_version: i32,
    environment_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    bot_id: Option<String>,
    routines: Vec<goat2_client_core::domains::bot_session::BotRoutineProjection>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApprovalsEnvelopePayload {
    schema_version: i32,
    environment_id: String,
    thread_id: String,
    approvals: Vec<goat2_client_core::domains::bot_session::BotApprovalCard>,
}

pub(super) fn default_schema_version() -> i32 {
    BOT_SESSION_SCHEMA_VERSION
}

pub(super) fn validate_schema_version(version: i32) -> Result<(), FfiBotSessionError> {
    if version != BOT_SESSION_SCHEMA_VERSION {
        return Err(FfiBotSessionError::UnsupportedSchemaVersion { version });
    }
    Ok(())
}

pub(super) fn encode_envelope<T: Serialize>(
    value: &T,
) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
    let payload_json =
        serde_json::to_string(value).map_err(|e| FfiBotSessionError::InvalidJson {
            reason: e.to_string(),
        })?;
    Ok(FfiBotSessionEnvelope {
        schema_version: BOT_SESSION_SCHEMA_VERSION,
        payload_json,
    })
}

fn encode_outbox(view: &BotOutboxView) -> Result<FfiBotSessionEnvelope, FfiBotOutboxError> {
    encode_envelope(view).map_err(|error| FfiBotOutboxError::Refused {
        reason: error.to_string(),
    })
}

/// UniFFI handle exposing `BotSessionStore` via compact versioned JSON envelopes (`schema_version: 1`).
#[derive(uniffi::Object)]
pub struct BotSessionStoreHandle {
    state: Mutex<BotSessionStore>,
    outbox: Mutex<BotOutboxStore<ShellBotKv>>,
}

impl Default for BotSessionStoreHandle {
    fn default() -> Self {
        Self::with_outbox(None)
    }
}

impl BotSessionStoreHandle {
    fn with_outbox(shell_cache: Option<Arc<CacheShellHandle>>) -> Self {
        Self {
            state: Mutex::new(BotSessionStore::new()),
            outbox: Mutex::new(BotOutboxStore::new(shell_cache.map(ShellBotKv))),
        }
    }

    fn lock_outbox(&self) -> Result<MutexGuard<'_, BotOutboxStore<ShellBotKv>>, FfiBotOutboxError> {
        self.outbox.lock().map_err(|_| FfiBotOutboxError::Poisoned)
    }

    pub(super) fn lock_state(&self) -> Result<MutexGuard<'_, BotSessionStore>, FfiBotSessionError> {
        self.state.lock().map_err(|_| FfiBotSessionError::Poisoned)
    }
}

#[uniffi::export]
impl BotSessionStoreHandle {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Opens a store whose bot outbox is kept in the shared `shell-store.sqlite`.
    #[uniffi::constructor]
    pub fn open_with_shell_cache(shell_cache: Arc<CacheShellHandle>) -> Arc<Self> {
        Arc::new(Self::with_outbox(Some(shell_cache)))
    }

    /// Applies one outbox event, such as `{"kind":"begin_next","threadId":…}`, and returns the computer's outbox. When
    /// the result has `send`, that attempt is already stored: send it once and report `accepted`, `rejected` or
    /// `failed`. On an error nothing changed. A handle without a store answers `saved: false`.
    pub fn apply_bot_outbox_event_json(
        &self,
        environment_id: String,
        event_json: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotOutboxError> {
        let event =
            serde_json::from_str(&event_json).map_err(|error| FfiBotOutboxError::Refused {
                reason: format!("invalid outbox event: {error}"),
            })?;
        encode_outbox(&self.lock_outbox()?.apply(&environment_id, event)?)
    }

    /// Returns a computer's unsent messages, read from the store on first use.
    pub fn project_bot_outbox(
        &self,
        environment_id: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotOutboxError> {
        encode_outbox(&self.lock_outbox()?.project(&environment_id)?)
    }

    /// Deletes the unsent messages of a removed computer and refuses events for it until `reopen_bot_outbox`. After an
    /// error, call it again. Returns how many stored messages were deleted.
    pub fn clear_bot_outbox(&self, environment_id: String) -> Result<i32, FfiBotOutboxError> {
        let deleted = self.lock_outbox()?.clear(&environment_id)?;
        Ok(i32::try_from(deleted).unwrap_or(i32::MAX))
    }

    /// Lets a computer that was added again queue messages.
    pub fn reopen_bot_outbox(&self, environment_id: String) -> Result<(), FfiBotOutboxError> {
        Ok(self.lock_outbox()?.reopen(&environment_id)?)
    }

    /// Returns the active envelope schema version (`1`).
    pub fn schema_version(&self) -> i32 {
        BOT_SESSION_SCHEMA_VERSION
    }

    /// Hydrates cold-start cached hot-shell bots for `scope_key` (`"__all__"` or explicit `environment_id`).
    pub fn hydrate_hot_shell_bots_json(
        &self,
        scope_key: String,
        payload_json: String,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let env: HydrateHotShellEnvelope =
            serde_json::from_str(&payload_json).map_err(|e| FfiBotSessionError::InvalidJson {
                reason: e.to_string(),
            })?;
        validate_schema_version(env.schema_version)?;
        let mut guard = self.lock_state()?;
        let hydrated_count = guard.hydrate_hot_shell_bots(&scope_key, env.bots, now_ms)?;
        encode_envelope(&HydrateHotShellResultPayload {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            hydrated_count,
        })
    }

    /// Updates host online/auth/scope connection metadata and returns updated syncing status.
    pub fn set_host_state_json(
        &self,
        payload_json: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let env: HostStateEnvelope =
            serde_json::from_str(&payload_json).map_err(|e| FfiBotSessionError::InvalidJson {
                reason: e.to_string(),
            })?;
        validate_schema_version(env.schema_version)?;
        let env_id = env.host.environment_id.trim().to_owned();
        if env_id.is_empty() {
            return Err(FfiBotSessionError::InvalidInput {
                field: "environmentId".to_owned(),
                reason: "must not be empty".to_owned(),
            });
        }
        let mut guard = self.lock_state()?;
        guard.set_host_connection_state(env.host);
        let is_bots_syncing = guard.is_bots_syncing(&env_id);
        encode_envelope(&HostStateResultPayload {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id: env_id,
            is_bots_syncing,
        })
    }

    /// Ingests one host WebSocket frame JSON (`phone_hello`, `cards_reset`, `card_changed`,
    /// `bot_changed`, `bot_removed`, `bot_roster`, `cards_caught_up`, `request.opened/resolved`).
    pub fn ingest_host_frame_json(
        &self,
        environment_id: String,
        raw_frame_json: String,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let mut guard = self.lock_state()?;
        let outcome = guard.ingest_host_frame_json(&environment_id, &raw_frame_json, now_ms)?;
        encode_envelope(&outcome)
    }

    /// Applies a `bot_chat_tab` RPC response JSON and returns the updated `BotChatTabsProjection`.
    pub fn apply_bot_chat_tab_response_json(
        &self,
        environment_id: String,
        raw_response_json: String,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let mut guard = self.lock_state()?;
        let projected =
            guard.apply_bot_chat_tab_response_json(&environment_id, &raw_response_json, now_ms)?;
        encode_envelope(&projected)
    }

    /// Ingests `list_scheduled_tasks` / routine JSON for `environment_id`.
    pub fn ingest_routines_json(
        &self,
        environment_id: String,
        raw_json: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let mut guard = self.lock_state()?;
        let routines = guard.ingest_routines_json(&environment_id, &raw_json)?;
        encode_envelope(&RoutinesEnvelopePayload {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id,
            bot_id: None,
            routines,
        })
    }

    /// Ingests a `read_page` / `HostFrame::Page` JSON payload to project pending approval cards.
    pub fn ingest_thread_page_json(
        &self,
        environment_id: String,
        thread_id: String,
        raw_page_json: String,
        can_operate: bool,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let mut guard = self.lock_state()?;
        let approvals = guard.ingest_thread_page_json(
            &environment_id,
            &thread_id,
            &raw_page_json,
            can_operate,
        )?;
        encode_envelope(&ApprovalsEnvelopePayload {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id,
            thread_id,
            approvals,
        })
    }

    /// Selects an active chat tab for `(environment_id, bot_id)` and returns `BotChatTabsProjection`.
    pub fn select_chat_tab(
        &self,
        environment_id: String,
        bot_id: String,
        thread_id: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let mut guard = self.lock_state()?;
        let projected = guard.select_chat_tab(&environment_id, &bot_id, &thread_id)?;
        encode_envelope(&projected)
    }

    /// Computes deterministic `is_bots_syncing` boolean for `"__all__"` or an explicit `environment_id`.
    pub fn is_bots_syncing(&self, scope_key: String) -> Result<bool, FfiBotSessionError> {
        let guard = self.lock_state()?;
        Ok(guard.is_bots_syncing(&scope_key))
    }

    /// Returns the reconciled cold-start/live `BotRosterSnapshot` envelope for `scope_key`.
    pub fn project_roster(
        &self,
        scope_key: String,
        now_ms: i64,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let guard = self.lock_state()?;
        let snapshot = guard.project_roster(&scope_key, now_ms);
        encode_envelope(&snapshot)
    }

    /// Returns the complete `BotSessionProjection` envelope (tabs, routines, approvals, sync state).
    pub fn project_bot_session(
        &self,
        environment_id: String,
        bot_id: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let guard = self.lock_state()?;
        let session = guard.project_bot_session(&environment_id, &bot_id)?;
        encode_envelope(&session)
    }

    /// Returns routines for `environment_id`, optionally filtered to `bot_id`'s bound threads.
    pub fn project_routines(
        &self,
        environment_id: String,
        bot_id: Option<String>,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let guard = self.lock_state()?;
        let routines = guard.project_routines(&environment_id, bot_id.as_deref());
        encode_envelope(&RoutinesEnvelopePayload {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id,
            bot_id,
            routines,
        })
    }

    /// Returns pending approval cards for `(environment_id, thread_id)`.
    pub fn project_approvals(
        &self,
        environment_id: String,
        thread_id: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let guard = self.lock_state()?;
        let approvals = guard.project_approvals(&environment_id, &thread_id);
        encode_envelope(&ApprovalsEnvelopePayload {
            schema_version: BOT_SESSION_SCHEMA_VERSION,
            environment_id,
            thread_id,
            approvals,
        })
    }

    /// Builds a closed-schema `ClientFrame` JSON (`bot_chat_tab`, `reset_bot_memory`,
    /// `clear_session`, routine CRUD/run/toggle, approval respond) and validates it against
    /// `goat2_contracts::ClientFrame` before returning.
    pub fn build_client_frame_json(
        &self,
        request_json: String,
    ) -> Result<FfiBotSessionEnvelope, FfiBotSessionError> {
        let env: ClientFrameRequestEnvelope =
            serde_json::from_str(&request_json).map_err(|e| FfiBotSessionError::InvalidJson {
                reason: e.to_string(),
            })?;
        validate_schema_version(env.schema_version)?;
        let spec = build_bot_client_frame(&env.request)?;
        // Defense-in-depth contract verification against canonical `goat2_contracts::ClientFrame`.
        serde_json::from_str::<goat2_contracts::ClientFrame>(&spec.frame_json).map_err(|err| {
            FfiBotSessionError::ContractViolation {
                reason: err.to_string(),
            }
        })?;
        encode_envelope(&spec)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_client_core::domains::bot_session::{
        ALL_ENVIRONMENTS_SCOPE, BotClientFrameSpec, BotRosterSnapshot, BotSessionProjection,
    };
    use serde_json::json;

    #[test]
    fn ffi_handle_cold_start_img_3526_and_session_roundtrip() {
        let handle = BotSessionStoreHandle::new();
        assert_eq!(handle.schema_version(), 1);
        let now = 1_700_000_000_000i64;

        let host_res = handle
            .set_host_state_json(
                json!({
                    "schemaVersion": 1,
                    "environmentId": "env-studio",
                    "machineLabel": "Mac Studio",
                    "isOnline": true,
                    "canOperate": true,
                    "canManageRoutines": true
                })
                .to_string(),
            )
            .expect("set host");
        assert_eq!(host_res.schema_version, 1);
        assert!(
            handle
                .is_bots_syncing(ALL_ENVIRONMENTS_SCOPE.to_owned())
                .expect("syncing")
        );

        let hydrate_res = handle
            .hydrate_hot_shell_bots_json(
                ALL_ENVIRONMENTS_SCOPE.to_owned(),
                json!({
                    "schemaVersion": 1,
                    "bots": [{
                        "id": "goat",
                        "environmentId": "env-studio",
                        "name": "GOAT",
                        "isMain": true,
                        "sessionThreadId": "thr-goat"
                    }]
                })
                .to_string(),
                now,
            )
            .expect("hydrate");
        assert_eq!(hydrate_res.schema_version, 1);

        // Early card_changed never wipes cached bots or clears syncing.
        handle
            .ingest_host_frame_json(
                "env-studio".to_owned(),
                json!({
                    "type": "card_changed",
                    "card": { "threadId": "thr-goat", "botId": "goat", "isRunning": true }
                })
                .to_string(),
                now + 50,
            )
            .expect("early card_changed");
        let mid_env = handle
            .project_roster(ALL_ENVIRONMENTS_SCOPE.to_owned(), now + 50)
            .expect("project mid");
        let mid: BotRosterSnapshot = serde_json::from_str(&mid_env.payload_json).expect("decode");
        assert!(mid.is_bots_syncing);
        assert_eq!(mid.entries.len(), 1);
        assert!(mid.entries[0].from_cache);

        // Live bot_changed + cards_caught_up transitions cleanly to authoritative ready state.
        handle
            .ingest_host_frame_json(
                "env-studio".to_owned(),
                json!({
                    "type": "bot_changed",
                    "bot": {
                        "id": "goat",
                        "name": "GOAT Live",
                        "role": "main",
                        "sessionThreadId": "thr-goat",
                        "chatTabs": [{ "tabId": "t2", "threadId": "thr-2", "title": "Code" }]
                    }
                })
                .to_string(),
                now + 100,
            )
            .expect("bot_changed");
        handle
            .ingest_host_frame_json(
                "env-studio".to_owned(),
                r#"{"type":"cards_caught_up"}"#.to_owned(),
                now + 120,
            )
            .expect("caught_up");
        assert!(
            !handle
                .is_bots_syncing("env-studio".to_owned())
                .expect("not syncing")
        );

        // Ingest routine + approval page, select chat tab, project session.
        handle
            .ingest_routines_json(
                "env-studio".to_owned(),
                json!({
                    "tasks": [{
                        "scheduledTaskId": "st-morning",
                        "title": "Morning Brief",
                        "prompt": "Check overnight alerts",
                        "enabled": true,
                        "lastRunStatus": "failed",
                        "lastRunError": "disk full",
                        "boundThreadId": "thr-goat",
                        "schedule": { "type": "fixed_time", "timeOfDay": "08:30", "weekdays": [1,2,3,4,5] }
                    }]
                })
                .to_string(),
            )
            .expect("routines");
        handle
            .ingest_thread_page_json(
                "env-studio".to_owned(),
                "thr-2".to_owned(),
                json!({
                    "lines": [{
                        "seq": 10,
                        "type": "request.opened",
                        "requestId": "req-99",
                        "kind": "approval",
                        "approval": { "kind": "command", "command": "git push" }
                    }]
                })
                .to_string(),
                true,
            )
            .expect("page");
        handle
            .select_chat_tab(
                "env-studio".to_owned(),
                "goat".to_owned(),
                "thr-2".to_owned(),
            )
            .expect("select tab");

        let sess_env = handle
            .project_bot_session("env-studio".to_owned(), "goat".to_owned())
            .expect("session");
        let sess: BotSessionProjection =
            serde_json::from_str(&sess_env.payload_json).expect("decode session");
        assert_eq!(sess.schema_version, 1);
        assert_eq!(sess.tabs.active_thread_id, "thr-2");
        assert_eq!(sess.routines.len(), 1);
        assert_eq!(sess.routines[0].last_error.as_deref(), Some("disk full"));
        assert_eq!(sess.pending_approval_count, 1);
        assert_eq!(sess.approvals[0].request_id, "req-99");
    }

    #[test]
    fn bot_outbox_survives_restarts_and_never_repeats_an_attempt() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("s.sqlite").to_string_lossy().into_owned();
        let open = || {
            let config = crate::cache_shell_ffi::types::default_cache_shell_config();
            let shell = CacheShellHandle::new(path.clone(), config).expect("shell");
            let handle = BotSessionStoreHandle::open_with_shell_cache(Arc::clone(&shell));
            (shell, handle)
        };
        let read = |envelope: FfiBotSessionEnvelope| {
            serde_json::from_str::<serde_json::Value>(&envelope.payload_json).expect("json")
        };
        let env = || "env-1".to_owned();
        let begin = || json!({ "kind": "begin_next", "threadId": "t1" }).to_string();
        let submit = |key: &str| {
            let bot = json!({ "environmentId": "env-1", "threadId": "t1" });
            let record = json!({ "clientKey": key, "text": "hi", "createdAt": "2026-12-22T00:00:00Z", "bot": bot });
            json!({ "kind": "submit", "record": record }).to_string()
        };
        let (shell, handle) = open();
        for key in ["m1", "m2"] {
            let view = handle
                .apply_bot_outbox_event_json(env(), submit(key))
                .expect("submit");
            assert_eq!(read(view)["saved"], true);
        }
        let sent = read(
            handle
                .apply_bot_outbox_event_json(env(), begin())
                .expect("begin"),
        );
        assert_eq!(sent["send"]["clientKey"], "m1");
        // Unsent messages are not a cache.
        let class = crate::cache::CacheWriteClass::Essential;
        shell
            .kv_clear_volatile(shell.generation(), class)
            .expect("clear volatile");
        shell.shutdown();
        let stopped = handle.apply_bot_outbox_event_json(env(), submit("m3"));
        assert!(matches!(stopped, Err(FfiBotOutboxError::Storage { .. })));

        let (shell, handle) = open();
        let view = read(handle.project_bot_outbox(env()).expect("view"));
        let state = |at: usize| {
            (
                view["entries"][at]["state"].clone(),
                view["entries"][at]["record"]["clientKey"].clone(),
            )
        };
        assert_eq!(state(0), ("failed".into(), "m1".into()));
        assert_eq!(state(1), ("waiting".into(), "m2".into()));
        assert_eq!(handle.clear_bot_outbox(env()), Ok(2));
        let late = handle.apply_bot_outbox_event_json(env(), submit("m4"));
        assert!(matches!(late, Err(FfiBotOutboxError::Removed { .. })));
        shell.shutdown();
        let (shell, handle) = open();
        assert_eq!(
            read(handle.project_bot_outbox(env()).expect("view"))["entries"],
            json!([])
        );
        shell.will_resign_active();
        let view = handle.apply_bot_outbox_event_json(env(), submit("m5"));
        assert_eq!(read(view.expect("submit while leaving"))["saved"], true);
        assert!(
            handle
                .apply_bot_outbox_event_json(env(), "{}".to_owned())
                .is_err()
        );
    }

    #[test]
    fn ffi_build_client_frame_validates_all_actions_and_rejects_bad_schema_version() {
        let handle = BotSessionStoreHandle::new();

        let bad_ver = handle.build_client_frame_json(
            json!({
                "schemaVersion": 99,
                "kind": "clear_session",
                "reqId": "r1",
                "clientRequestId": "c1",
                "threadId": "thr-1"
            })
            .to_string(),
        );
        assert!(matches!(
            bad_ver,
            Err(FfiBotSessionError::UnsupportedSchemaVersion { version: 99 })
        ));

        let cases = [
            json!({
                "schemaVersion": 1,
                "kind": "bot_chat_tab",
                "reqId": "r1",
                "clientRequestId": "c1",
                "botId": "goat",
                "action": { "op": "open", "title": "Ops" }
            }),
            json!({
                "schemaVersion": 1,
                "kind": "bot_chat_tab",
                "reqId": "r1b",
                "clientRequestId": "c1b",
                "botId": "goat",
                "action": { "op": "close", "threadId": "thr-2", "sessionThreadId": "thr-1" }
            }),
            json!({
                "schemaVersion": 1,
                "kind": "bot_chat_tab",
                "reqId": "r1c",
                "clientRequestId": "c1c",
                "botId": "goat",
                "action": { "op": "reopen" }
            }),
            json!({
                "schemaVersion": 1,
                "kind": "reset_bot_memory",
                "reqId": "r2",
                "clientRequestId": "c2",
                "botId": "goat"
            }),
            json!({
                "schemaVersion": 1,
                "kind": "clear_session",
                "reqId": "r3",
                "clientRequestId": "c3",
                "threadId": "thr-1",
                "reason": "bot_session_reset"
            }),
            json!({
                "schemaVersion": 1,
                "kind": "list_scheduled_tasks",
                "reqId": "r3b",
                "clientRequestId": "c3b",
                "projectId": "proj-1"
            }),
            json!({
                "schemaVersion": 1,
                "kind": "create_scheduled_task",
                "reqId": "r3c",
                "clientRequestId": "c3c",
                "title": "Morning",
                "prompt": "Summarize overnight changes",
                "schedule": { "type": "fixed_time", "timeOfDay": "09:00", "weekdays": [1,2,3,4,5] },
                "notificationPolicy": "important_updates",
                "enabled": true
            }),
            json!({
                "schemaVersion": 1,
                "kind": "update_scheduled_task",
                "reqId": "r3d",
                "clientRequestId": "c3d",
                "scheduledTaskId": "st-1",
                "title": "Evening",
                "enabled": true
            }),
            json!({
                "schemaVersion": 1,
                "kind": "toggle_scheduled_task",
                "reqId": "r4",
                "clientRequestId": "c4",
                "scheduledTaskId": "st-1",
                "enabled": false
            }),
            json!({
                "schemaVersion": 1,
                "kind": "run_scheduled_task",
                "reqId": "r5",
                "clientRequestId": "c5",
                "scheduledTaskId": "st-1"
            }),
            json!({
                "schemaVersion": 1,
                "kind": "delete_scheduled_task",
                "reqId": "r6",
                "clientRequestId": "c6",
                "scheduledTaskId": "st-1"
            }),
            json!({
                "schemaVersion": 1,
                "kind": "respond_approval",
                "reqId": "r7",
                "clientRequestId": "c7",
                "threadId": "thr-1",
                "requestId": "req-1",
                "decision": "accept"
            }),
        ];

        for case in cases {
            let env = handle
                .build_client_frame_json(case.to_string())
                .expect("build frame");
            assert_eq!(env.schema_version, 1);
            let spec: BotClientFrameSpec =
                serde_json::from_str(&env.payload_json).expect("decode spec");
            let parsed: goat2_contracts::ClientFrame =
                serde_json::from_str(&spec.frame_json).expect("valid ClientFrame");
            let _ = parsed;
        }

        // P1-1: Verify explicit JSON null survives the FFI JSON envelope for update_scheduled_task.
        let clear_bound = handle
            .build_client_frame_json(
                json!({
                    "schemaVersion": 1,
                    "kind": "update_scheduled_task",
                    "reqId": "r8",
                    "clientRequestId": "c8",
                    "scheduledTaskId": "st-1",
                    "boundThreadId": null,
                    "gateScript": null,
                    "gateTimeoutMs": null
                })
                .to_string(),
            )
            .expect("explicit null update");
        let spec: BotClientFrameSpec =
            serde_json::from_str(&clear_bound.payload_json).expect("decode");
        let frame_val: serde_json::Value =
            serde_json::from_str(&spec.frame_json).expect("parse frame");
        assert_eq!(
            frame_val.get("boundThreadId"),
            Some(&serde_json::Value::Null)
        );
        assert_eq!(frame_val.get("gateScript"), Some(&serde_json::Value::Null));
        assert_eq!(
            frame_val.get("gateTimeoutMs"),
            Some(&serde_json::Value::Null)
        );
    }
}
