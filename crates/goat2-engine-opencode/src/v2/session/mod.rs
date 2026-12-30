//! One OpenCode 2 session: one GOAT thread on one native runtime.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/session.ts:1-998` (adapted there from v1
//! `provider-opencode/server/v2/adapter.ts` at 916b5ccc1b), split by concern:
//!
//! - [state]: the TS session's fields and the event helpers,
//! - [consume]: the event pump, stream recovery and reconciliation (`consume`, `reconcile`),
//! - [route]: routing one bus event (`route`),
//! - [requests]: approvals and questions (`openPermission`, `openForm`, `answerRequest`),
//! - [turns]: turns, steering, continuations and their settlement,
//! - [control]: configuration, MCP, interrupt, memory withdrawal, failure and shutdown,
//! - [api], [mcp], [approval]: the HTTP routes, MCP registrations and approval copy.
//!
//! Concurrency: everything mutable sits in one [state::State] behind one mutex that is never held
//! across an `await`; each synchronous stretch of the TS code is one locked section. The sink only
//! queues, so emitting under the lock keeps the TS event order.

pub(crate) mod api;
mod approval;
mod consume;
mod control;
#[cfg(test)]
mod fake;
mod goal;
mod mcp;
#[cfg(test)]
#[path = "policy_tests.rs"]
mod policy_tests;
#[cfg(test)]
#[path = "recovery_resume_tests.rs"]
mod recovery_resume_tests;
#[cfg(test)]
#[path = "recovery_tests.rs"]
mod recovery_tests;
#[cfg(test)]
#[path = "redaction_tests.rs"]
mod redaction_tests;
mod requests;
mod route;
#[cfg(test)]
#[path = "schema_failure_tests.rs"]
mod schema_failure_tests;
#[cfg(test)]
#[path = "session_more_tests.rs"]
mod session_more_tests;
#[cfg(test)]
#[path = "session_rest_tests.rs"]
mod session_rest_tests;
#[cfg(test)]
#[path = "session_tests.rs"]
mod session_tests;
mod settle;
pub(super) mod state;
mod turns;
#[cfg(test)]
#[path = "wakes_reconnect_tests.rs"]
mod wakes_reconnect_tests;
#[cfg(test)]
#[path = "wakes_tests.rs"]
mod wakes_tests;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{
    GoalControlAction, ProviderCapabilities, ProviderInstanceId, ProviderInteractionMode,
};
use goat2_engine_api::{
    EngineError, EngineGoalControlResult, Instructions, McpEndpoint, ProgramStatus, RequestAnswer,
    ResolvedExternalMcpServer, RunningProgram, SteerResult, SubagentDetail, TurnStartResult,
};
use serde_json::{Value, json};

use super::goat_entry::GoatEntry;
use super::model_ref::{ModelRef, model_ref};
use super::permissions::{Rule, external_directory_rules, session_rules};
use super::project::subagent_detail;
use super::runtime::{Closer, Runtime};
use super::timing::{Delay, Signal, bounded};
use crate::runtime::server::SharedServer;
use crate::seam::{Backend, Input, Settings, Sink, StartParams};
use api::{Api, ApiError};
use state::State;

const SECOND: Duration = Duration::from_secs(1);
/// How much of a child's history a transcript reads, newest first: messages per page, and pages.
const DETAIL_PAGE: u32 = 100;
const DETAIL_PAGES: usize = 3;

/// What the session keeps from its start parameters.
pub(super) struct Config {
    pub thread_id: String,
    pub cwd: String,
    pub instance_id: ProviderInstanceId,
    pub mcp: Option<McpEndpoint>,
    pub external_mcp_servers: Vec<ResolvedExternalMcpServer>,
    /// A configured external server (`externalServerUrl(params)`).
    pub external: bool,
    /// `nativeSubagentLimit === 0`.
    pub subagents_off: bool,
    /// What opens the folders that the person gave the thread beside its work folder.
    pub folders: Vec<Rule>,
}

/// The session's shared core.
pub(super) struct Inner {
    pub engine_ref: String,
    pub api: Api,
    pub server: SharedServer,
    /// The owned server's process group (None for an external server).
    pub process_group: Option<i32>,
    /// Closes the runtime (`runtime.close()`): its stream and an owned server.
    pub closer: Closer,
    pub version: String,
    pub sink: Arc<dyn Sink>,
    pub cfg: Config,
    pub timer: Delay,
    /// `shutdownSignal`.
    pub shutdown: Signal,
    pub goat_entry: GoatEntry,
    state: Mutex<State>,
    closing: tokio::sync::OnceCell<bool>,
}

impl Inner {
    /// The state lock (a poisoned lock still yields the state: failing every later call would
    /// strand the turn).
    fn st(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(super) fn now(&self) -> String {
        self.sink.now()
    }

    /// The GOAT MCP server name the permission rules protect (`names` in the TS).
    pub(super) fn names(&self) -> Option<String> {
        self.cfg
            .mcp
            .as_ref()
            .map(|_| mcp::goat_mcp_server_name(&self.cfg.thread_id))
    }

    /// `sessionRules(...)` as the JSON rule list the server takes.
    pub(super) fn rules(&self, settings: &Settings, grants: &[Rule]) -> Value {
        let names = self.names();
        let plan = settings.interaction_mode == ProviderInteractionMode::Plan;
        rules_json(&session_rules(
            &settings.runtime_mode,
            plan,
            &self.cfg.folders,
            grants,
            names.as_deref().map(|goat| (goat, None)),
            self.cfg.subagents_off,
        ))
    }

    /// `closeRuntime`: close the server once, bounded at 10 s; later callers wait for the same close.
    pub(super) async fn close_runtime(&self) -> bool {
        *self
            .closing
            .get_or_init(|| async {
                tokio::time::timeout(Duration::from_secs(10), self.closer.close())
                    .await
                    .is_ok()
            })
            .await
    }

    /// The newest messages of session `id`, oldest first, and whether older ones were left out.
    async fn newest_messages(&self, id: &str) -> Result<(Vec<Value>, bool), ApiError> {
        let mut messages: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..DETAIL_PAGES {
            let read = self.api.message_list(id, DETAIL_PAGE, cursor.as_deref());
            let page = match self.call(5 * SECOND, read).await {
                Ok(page) => page,
                Err(error) if messages.is_empty() => return Err(error),
                Err(_) => break,
            };
            let Some(newest) = page["data"].as_array().filter(|page| !page.is_empty()) else {
                cursor = None;
                break;
            };
            messages.extend(newest.iter().cloned());
            cursor = settle::next_page(&page);
            if cursor.is_none() {
                break;
            }
        }
        messages.reverse();
        Ok((messages, cursor.is_some()))
    }
}

/// Rules as `[{action, resource, effect}]`.
pub(super) fn rules_json(rules: &[Rule]) -> Value {
    Value::Array(
        rules
            .iter()
            .map(|rule| json!({"action": rule.action, "resource": rule.resource, "effect": rule.effect}))
            .collect(),
    )
}

/// The variants the catalog lists for `slug` (`session.ts:155-158`).
pub(super) fn variants(catalog: &[Value], slug: &str) -> Option<HashSet<String>> {
    let slug = slug.trim();
    let entry = catalog.iter().find(|model| {
        let provider = model
            .get("providerID")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let id = model.get("id").and_then(Value::as_str).unwrap_or_default();
        format!("{provider}/{id}") == slug
    })?;
    Some(
        entry
            .get("variants")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|v| v.get("id").and_then(Value::as_str).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// A native `ModelRef` (`{providerID, id, variant?}`).
fn parse_model(value: &Value) -> Option<ModelRef> {
    Some(ModelRef {
        provider_id: value.get("providerID")?.as_str()?.to_owned(),
        id: value.get("id")?.as_str()?.to_owned(),
        variant: value
            .get("variant")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

/// A start failure the TS threw as a `HelperError` (kept as is) or as anything else (replaced by
/// a fixed text after cleanup).
enum StartError {
    Helper(EngineError),
    Other,
}

impl From<ApiError> for StartError {
    fn from(_: ApiError) -> Self {
        Self::Other
    }
}

/// `bounded(ms, undefined, run)` over one API call, flattened.
async fn call<T>(
    bound: Duration,
    work: impl std::future::Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    bounded(bound, None, |_| work).await?
}

/// The live session the core drives.
pub(super) struct Session {
    inner: Arc<Inner>,
}

impl Session {
    /// `session.ts:112-154` `fromRuntime`: create or resume the native session on an open runtime.
    pub(super) async fn from_runtime(
        runtime: Runtime,
        params: StartParams,
        sink: Arc<dyn Sink>,
        timer: Delay,
    ) -> Result<Self, EngineError> {
        let closer = runtime.closer();
        match Self::open(runtime, params, sink, timer).await {
            Ok(session) => Ok(session),
            Err(error) => {
                if tokio::time::timeout(10 * SECOND, closer.close())
                    .await
                    .is_err()
                {
                    return Err(EngineError::StartFailed(
                        "OpenCode 2 initialization cleanup failed".into(),
                    ));
                }
                Err(match error {
                    StartError::Helper(error) => error,
                    StartError::Other => {
                        EngineError::StartFailed("OpenCode 2 session initialization failed".into())
                    }
                })
            }
        }
    }

    async fn open(
        runtime: Runtime,
        params: StartParams,
        sink: Arc<dyn Sink>,
        timer: Delay,
    ) -> Result<Self, StartError> {
        let api = Api::new(runtime.http.clone());
        let cwd = params.cwd.to_string_lossy().into_owned();
        let selection = &params.settings.model_selection;
        let subagents_off = params.native_subagent_limit == Some(0);
        // The helper's `mcp: null` (no GOAT MCP for this thread) arrives as an endpoint without a URL.
        let goat_mcp = Some(params.mcp.clone()).filter(|endpoint| !endpoint.url.is_empty());
        let goat_name = goat_mcp
            .as_ref()
            .map(|_| mcp::goat_mcp_server_name(params.thread_id.as_str()));
        let plan = params.settings.interaction_mode == ProviderInteractionMode::Plan;
        let folders = external_directory_rules(&params.additional_workspace_roots);
        let permissions = rules_json(&session_rules(
            &params.settings.runtime_mode,
            plan,
            &folders,
            &[],
            goat_name.as_deref().map(|goat| (goat, None)),
            subagents_off,
        ));
        let fetch_catalog = || async {
            // v1 keeps the selected variant when the catalog is unavailable.
            match call(10 * SECOND, api.model_list(&cwd)).await {
                Ok(listed) => listed
                    .get("data")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        };
        let invalid_model = || {
            StartError::Helper(EngineError::StartFailed(
                "OpenCode model must use provider/model format".into(),
            ))
        };
        let (catalog, selected, native, active) = match &params.resume {
            Some(resume) => {
                // Parallelize independent read-only resume probes (model catalog, session metadata,
                // and active-session check) into a single round trip.
                let (catalog, native_res, active_res) = tokio::join!(
                    fetch_catalog(),
                    call(15 * SECOND, api.session_get(resume)),
                    call(5 * SECOND, api.session_active()),
                );
                let selected = model_ref(selection, variants(&catalog, &selection.model).as_ref())
                    .ok_or_else(invalid_model)?;
                let native = native_res?;
                (catalog, selected, native, Some(active_res))
            }
            None => {
                let no_variant = model_ref(selection, None).ok_or_else(invalid_model)?;
                if no_variant.variant.is_none() {
                    // Without an explicit variant, `selected` does not depend on the catalog, so
                    // `model.list` and `session.create` can run concurrently.
                    let body = json!({
                        "location": {"directory": cwd},
                        "model": no_variant,
                        "permissions": permissions,
                    });
                    let (catalog, native_res) =
                        tokio::join!(fetch_catalog(), call(15 * SECOND, api.session_create(body)),);
                    (catalog, no_variant, native_res?, None)
                } else {
                    let catalog = fetch_catalog().await;
                    let selected =
                        model_ref(selection, variants(&catalog, &selection.model).as_ref())
                            .ok_or_else(invalid_model)?;
                    let body = json!({
                        "location": {"directory": cwd},
                        "model": selected,
                        "permissions": permissions,
                    });
                    let native = call(15 * SECOND, api.session_create(body)).await?;
                    (catalog, selected, native, None)
                }
            }
        };
        let id = native
            .get("id")
            .and_then(Value::as_str)
            .filter(|id| !id.is_empty())
            .ok_or(StartError::Other)?
            .to_owned();
        let mut cancelled_request: Option<&'static str> = None;
        let mut cancelled_ids = Vec::new();
        if let Some(active_res) = active {
            let active = active_res?;
            if state::is_in(&active, &id) {
                return Err(StartError::Helper(EngineError::StartFailed(
                    "OpenCode session has unowned active work".into(),
                )));
            }
            // Parallelize independent resume cleanup listings (permissions, forms, durable inbox).
            let (pending, forms, inbox) = tokio::try_join!(
                call(5 * SECOND, api.permission_list(&cwd)),
                call(5 * SECOND, api.form_list(&id)),
                call(5 * SECOND, api.inbox_list(&id)),
            )?;
            let perm_ids: Vec<String> = pending
                .get("data")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter(|request| request.get("sessionID").and_then(Value::as_str) == Some(&id))
                .map(|request| {
                    request
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            let form_ids: Vec<String> = forms
                .as_array()
                .into_iter()
                .flatten()
                .map(|form| {
                    form.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_owned()
                })
                .collect();
            let inbox_ids: Vec<String> = inbox
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|entry| {
                    entry
                        .get("id")
                        .and_then(Value::as_str)
                        .filter(|i| route::is_own_steer(i))
                        .map(str::to_owned)
                })
                .collect();
            if !perm_ids.is_empty() {
                cancelled_request = Some("permission");
                cancelled_ids.extend(perm_ids.iter().cloned());
            }
            if !form_ids.is_empty() {
                cancelled_request = Some("form");
                cancelled_ids.extend(form_ids.iter().cloned());
            }
            let needs_move = native
                .get("location")
                .and_then(|l| l.get("directory"))
                .and_then(Value::as_str)
                .is_some_and(|directory| !directory.is_empty() && directory != cwd);
            // Parallelize independent cleanup mutations + session permission update + optional move.
            let cancel_perms = async {
                for request_id in &perm_ids {
                    let reply =
                        json!({"sessionID": id, "requestID": request_id, "decision": "reject"});
                    call(5 * SECOND, api.permission_reply(&reply)).await?;
                }
                Ok::<(), ApiError>(())
            };
            let cancel_forms = async {
                for form_id in &form_ids {
                    call(5 * SECOND, api.form_cancel(&id, form_id)).await?;
                }
                Ok::<(), ApiError>(())
            };
            let cancel_inbox = async {
                // OpenCode's inbox is durable: an accepted steer left unread by a broken session
                // was reported cancelled (the host requeues it), so take it back before any prompt
                // or it runs twice.
                for inbox_id in &inbox_ids {
                    call(5 * SECOND, api.inbox_cancel(&id, inbox_id)).await?;
                }
                Ok::<(), ApiError>(())
            };
            let update_and_move = async {
                // Keep session.update and session.move sequential so two mutations do not race on
                // the same session record, while running concurrently with cleanup cancellations.
                call(5 * SECOND, api.session_update(&id, permissions.clone())).await?;
                if needs_move {
                    call(5 * SECOND, api.session_move(&id, &cwd)).await?;
                }
                Ok::<(), ApiError>(())
            };
            tokio::try_join!(cancel_perms, cancel_forms, cancel_inbox, update_and_move)?;
        }
        let model = native
            .get("model")
            .and_then(parse_model)
            .unwrap_or(selected);
        let instructions: Option<Instructions> = params.instructions.clone();
        let goat = instructions
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        let inner = Arc::new(Inner {
            engine_ref: id.clone(),
            goat_entry: GoatEntry::new(api.clone(), id.clone()),
            api,
            process_group: runtime.process_group_id(),
            server: runtime.server.clone(),
            closer: runtime.closer(),
            version: runtime.version.clone(),
            sink,
            cfg: Config {
                thread_id: params.thread_id.as_str().to_owned(),
                cwd,
                instance_id: selection.instance_id.clone(),
                mcp: goat_mcp,
                external_mcp_servers: params.external_mcp_servers.clone(),
                external: params.external.is_some(),
                subagents_off,
                folders,
            },
            timer,
            shutdown: Signal::new(),
            state: Mutex::new(State::new(
                params.settings.clone(),
                instructions,
                params.resume.is_none(),
                Some(model),
                catalog,
            )),
            closing: tokio::sync::OnceCell::new(),
        });
        // P0-01.8 (review R1 P2-1): overwrite what an earlier session may have left in the "goat"
        // entry ("" without instructions). Without instructions there is nothing to withdraw on a
        // server without the entry endpoint: start anyway.
        let written = bounded(10 * SECOND, None, |signal| {
            let inner = inner.clone();
            let goat = goat.clone();
            async move { inner.goat_entry.write(&goat, &signal).await }
        })
        .await;
        match written {
            Ok(Ok(())) => {}
            Ok(Err(error)) if goat.is_empty() && error.missing_entry_endpoint() => {}
            _ => {
                return Err(StartError::Helper(EngineError::StartFailed(
                    "OpenCode 2 could not write GOAT's instructions".into(),
                )));
            }
        }
        if let Some(kind) = cancelled_request {
            inner.wait_for_cancelled_form(kind, cancelled_ids);
        }
        inner.watch_exit(runtime.failure());
        tokio::spawn(inner.clone().consume(runtime));
        if params.resume.is_some() {
            inner.refresh_goal();
        }
        Ok(Self { inner })
    }
}

impl Drop for Session {
    /// A session dropped without shutdown still stops its tasks and its owned server.
    fn drop(&mut self) {
        if self.inner.st().closed {
            return;
        }
        self.inner.shutdown.abort();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let inner = self.inner.clone();
            handle.spawn(async move {
                inner.close_runtime().await;
            });
        }
    }
}

#[async_trait]
impl Backend for Session {
    fn engine_ref(&self) -> String {
        self.inner.engine_ref.clone()
    }
    /// `session.ts:96`: resume cancels GOAT steers left in the durable inbox.
    fn unread_steers_cancelled_on_exit(&self) -> bool {
        true
    }
    fn live_capabilities(&self) -> Option<ProviderCapabilities> {
        super::capabilities::for_version(&self.inner.version)
    }
    fn process_group_id(&self) -> Option<i32> {
        self.inner.process_group
    }
    /// Everything that lives in this server only and that the host cannot see. A shell whose notice
    /// the event stream may have lost is looked up for the next time the host asks.
    fn has_pending_background_work(&self) -> bool {
        let mut st = self.inner.st();
        self.inner.check_shells(&mut st);
        !st.wakes.is_empty()
            || !st.detached.is_empty()
            || !st.waiting_reports.is_empty()
            || !st.running_children.is_empty()
            || !st.session_requests.is_empty()
            || st.awaiting_cancelled_form
            || st.recovered_request_events.is_some()
            || !st.shells.is_empty()
    }
    fn running_program(&self) -> Option<RunningProgram> {
        let program = self.inner.server.running_program()?;
        Some(RunningProgram {
            version: Some(self.inner.version.clone()),
            ..program
        })
    }
    fn program_status(&self) -> ProgramStatus {
        self.inner.server.program_status()
    }
    async fn read_subagent_detail(
        &self,
        item_id: &str,
    ) -> Result<Option<SubagentDetail>, EngineError> {
        let subagent = self.inner.st().subagent(item_id);
        let Some((child, texts)) = subagent else {
            return Ok(None);
        };
        let (messages, truncated) = match self.inner.newest_messages(&child).await {
            Ok(history) => history,
            // What it streamed is still something to show.
            Err(_) if texts.len() > 0 => (Vec::new(), true),
            Err(_) => {
                let message = "OpenCode 2 could not read the subagent";
                return Err(EngineError::Transport(message.into()));
            }
        };
        Ok(Some(subagent_detail(messages, &texts.0, truncated)))
    }
    async fn stop_subagent(&self, item_id: &str) -> Result<(), EngineError> {
        self.inner.stop_subagent(item_id).await
    }
    async fn goal_control(
        &self,
        action: GoalControlAction,
    ) -> Result<EngineGoalControlResult, EngineError> {
        self.inner.goal_control(action).await
    }
    async fn start_turn(&self, inputs: Vec<Input>, settings: Settings) -> TurnStartResult {
        self.inner.start_turn(inputs, settings).await
    }
    async fn steer(&self, turn_id: &str, inputs: Vec<Input>) -> SteerResult {
        self.inner.steer(turn_id, inputs).await
    }
    async fn interrupt(&self, turn_id: &str) -> Result<(), EngineError> {
        self.inner.interrupt(turn_id).await
    }
    async fn answer_request(&self, key: &str, answer: RequestAnswer) -> Result<(), EngineError> {
        self.inner.answer_request(key, answer).await
    }
    async fn set_config(&self, settings: Settings) -> Result<(), EngineError> {
        self.inner.set_config(settings).await
    }
    async fn start_continuation(
        &self,
        key: &str,
        inputs: Vec<Input>,
        settings: Settings,
    ) -> TurnStartResult {
        self.inner.start_continuation(key, inputs, settings).await
    }
    async fn withdraw_memory(&self, instructions: Option<Instructions>) -> Result<(), EngineError> {
        self.inner.withdraw_memory(instructions).await
    }
    async fn shutdown(&self) {
        self.inner.shutdown().await;
    }
    async fn force_shutdown(&self) {
        // One poll of the graceful shutdown ends the turn and withdraws the offers before the server
        // dies, so the lost stream is not reported as a failure. The kill replaces the rest of it:
        // the interrupt and MCP removals it would wait for.
        let _ = tokio::time::timeout(Duration::ZERO, self.inner.shutdown()).await;
        self.inner.server.force_close();
        self.inner.close_runtime().await;
    }
}
