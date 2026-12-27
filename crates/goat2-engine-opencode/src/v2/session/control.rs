//! Configuration, MCP registration, interrupt, memory withdrawal, failure and shutdown of the
//! OpenCode 2 session (`apps/engine-helper/src/engines/opencode2/session.ts` `broken`,
//! `closeRuntime`, `waitForCancelledForm`, `ensureMcp`, `setConfig`, `withdrawMemory`,
//! `interrupt`, `shutdown`).

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::RuntimeMode;
use goat2_engine_api::{EngineError, Instructions, ResolvedExternalMcpServer, TurnOutcome};
use serde_json::Value;

use super::Inner;
use super::api::ApiError;
use super::mcp;
use super::state::{ChildStatus, State, is_in};
use crate::seam::{LogLevel, Settings};
use crate::v2::model_ref::{ModelRef, model_ref, same_model};
use crate::v2::runtime::Failure as RuntimeFailure;
use crate::v2::timing::{Cancelled, Signal, bounded};

/// How long shutdown waits for its interrupt and MCP removals before closing (`session.ts:29`).
const SHUTDOWN_PRE_CLOSE_TIMEOUT: Duration = Duration::from_millis(1_500);
const SECOND: Duration = Duration::from_secs(1);
/// External MCP servers registered at once: OpenCode connects each one before it answers.
const MCP_CONCURRENCY: usize = 8;

/// A failure the TS threw as a `HelperError` (its text is shown) or as anything else.
pub(super) enum Failure {
    Helper(String),
    Other,
}

impl From<ApiError> for Failure {
    fn from(_: ApiError) -> Self {
        Self::Other
    }
}

impl From<Cancelled> for Failure {
    fn from(_: Cancelled) -> Self {
        Self::Other
    }
}

/// The text of an engine error without its kind prefix.
pub(super) fn message_of(error: &EngineError) -> String {
    match error {
        EngineError::Unavailable(m)
        | EngineError::StartFailed(m)
        | EngineError::Transport(m)
        | EngineError::Unsupported(m)
        | EngineError::NotAllowed(m) => m.clone(),
        other => other.to_string(),
    }
}

fn transport(message: &str) -> EngineError {
    EngineError::Transport(message.to_owned())
}

impl Inner {
    /// `bounded(ms, this.shutdownSignal.signal, run)` over one API call, flattened.
    pub(super) async fn call<T>(
        &self,
        bound: Duration,
        work: impl std::future::Future<Output = Result<T, ApiError>>,
    ) -> Result<T, ApiError> {
        bounded(bound, Some(&self.shutdown), |_| work).await?
    }

    /// The model a turn's settings select, with the catalog's variants (`session.ts:159` `selection`).
    pub(super) fn selection(&self, st: &State, settings: &Settings) -> Option<ModelRef> {
        let listed = super::variants(&st.catalog, &settings.model_selection.model);
        model_ref(&settings.model_selection, listed.as_ref())
    }

    /// `session.ts:325-335` `broken`: the session fails for good, visibly.
    pub(super) fn broken(self: &Arc<Self>, st: &mut State, reason: &str) {
        if st.closed {
            return;
        }
        st.closed = true;
        self.shutdown.abort();
        if let Some(keys) = st
            .active
            .as_mut()
            .and_then(|turn| turn.taken_wake_keys.take())
        {
            for key in keys {
                self.sink.continuation_withdrawn(&key);
            }
        }
        for wake in std::mem::take(&mut st.wakes) {
            self.sink.continuation_withdrawn(&wake.key);
        }
        let ids: Vec<String> = st.detached.iter().map(|(id, _)| id.clone()).collect();
        for id in ids {
            self.finish_detached(st, &id, ChildStatus::Failed, None);
        }
        st.fatal_reason = Some(reason.to_owned());
        match st.active.as_mut() {
            Some(turn) if turn.admitted => {
                turn.stopping = false;
                let id = turn.id.clone();
                self.finish(
                    st,
                    &id,
                    TurnOutcome::Failed {
                        reason: reason.to_owned(),
                    },
                );
            }
            _ => {
                if let Some(turn) = st.active.take() {
                    turn.admission_cancelled.abort();
                }
                st.fatal_reason = None;
                self.sink.exited(reason);
            }
        }
        st.closing_started = true;
        let inner = self.clone();
        tokio::spawn(async move {
            if !inner.close_runtime().await {
                inner
                    .sink
                    .log(LogLevel::Warn, "OpenCode 2 runtime cleanup failed");
            }
        });
    }

    /// `session.ts:145`: an owned server that exits fails only this session.
    pub(super) fn watch_exit(self: &Arc<Self>, failure: RuntimeFailure) {
        let inner = self.clone();
        tokio::spawn(async move {
            tokio::select! {
                exited = failure.wait() => {
                    let mut st = inner.st();
                    if exited.is_some() && !st.closed {
                        inner.broken(&mut st, "OpenCode 2 server exited");
                    }
                }
                _ = inner.shutdown.cancelled() => {}
            }
        });
    }

    /// `session.ts:368-377` `waitForCancelledForm`: requests cancelled at resume (or an unsupported
    /// form) must reach their native terminal within 5 s before a new turn may start.
    pub(super) fn wait_for_cancelled_form(self: &Arc<Self>, kind: &'static str, ids: Vec<String>) {
        let controller = Signal::new();
        {
            let mut st = self.st();
            st.awaiting_cancelled_form = true;
            st.cancelled_request_ids.extend(ids);
            if let Some(previous) = st.cancelled_form_timer.replace(controller.clone()) {
                previous.abort();
            }
        }
        let inner = self.clone();
        tokio::spawn(async move {
            let waited = tokio::select! {
                waited = (inner.timer)(5 * SECOND, controller.clone()) => waited,
                _ = inner.shutdown.cancelled() => {
                    controller.abort();
                    Err(Cancelled)
                }
            };
            let mut st = inner.st();
            match waited {
                Ok(()) => {
                    if st.awaiting_cancelled_form && !st.closed {
                        inner.broken(
                            &mut st,
                            &format!("OpenCode 2 cancelled {kind} did not settle"),
                        );
                    }
                }
                Err(_) => {
                    if !controller.aborted() && !st.closed {
                        inner.broken(&mut st, "OpenCode 2 cancelled form recovery failed");
                    }
                }
            }
            if st
                .cancelled_form_timer
                .as_ref()
                .is_some_and(|current| current.same(&controller))
            {
                st.cancelled_form_timer = None;
            }
        });
    }

    /// `session.ts:707-765` `ensureMcp`: register external MCP servers (owned servers only) and,
    /// last so it always wins and stays fatal on failure, GOAT's own.
    pub(super) async fn ensure_mcp(self: &Arc<Self>) -> Result<(), ApiError> {
        if self.st().mcp_added {
            return Ok(());
        }
        let thread = &self.cfg.thread_id;
        let goat_name = mcp::goat_mcp_server_name(thread);
        let goat_lower = goat_name.to_lowercase();
        let cua_lower = mcp::cua_mcp_server_name(thread).to_lowercase();
        let reserved = |name: &str| {
            let lower = name.to_lowercase();
            mcp::reserved_name(name) || lower == goat_lower || lower == cua_lower
        };
        let mut added_any = false;
        if self.cfg.external {
            if self
                .cfg
                .external_mcp_servers
                .iter()
                .any(|ext| !reserved(&ext.provider_name))
            {
                self.sink.log(
                    LogLevel::Warn,
                    "Skipping external MCP servers on external OpenCode 2 server",
                );
            }
        } else {
            let mut servers: Vec<&ResolvedExternalMcpServer> = Vec::new();
            for ext in &self.cfg.external_mcp_servers {
                let name = &ext.provider_name;
                if reserved(name) {
                    let shown = Value::String(name.clone()).to_string();
                    self.sink.log(
                        LogLevel::Warn,
                        &format!(
                            "Skipping reserved or invalid OpenCode 2 external MCP server {shown}"
                        ),
                    );
                    continue;
                }
                let owned = self
                    .st()
                    .external_mcp_owned
                    .iter()
                    .any(|owned| owned == name);
                // One name is one registration: the first one counts.
                if !owned && !servers.iter().any(|other| other.provider_name == *name) {
                    servers.push(ext);
                }
            }
            let problems = self.register_external(&servers, &mut added_any).await;
            if !problems.is_empty() && (self.st().closed || self.shutdown.aborted()) {
                return Ok(());
            }
            for problem in problems {
                self.sink.log(LogLevel::Warn, &problem);
            }
        }
        if let Some(goat) = &self.cfg.mcp {
            let config =
                mcp::goat_remote_config(&goat.url, &format!("Bearer {}", goat.bearer_token));
            self.call(
                10 * SECOND,
                self.api.mcp_add(&goat_name, &self.cfg.cwd, config),
            )
            .await?;
            self.st().mcp_owned = true;
            added_any = true;
        }
        let mut st = self.st();
        st.mcp_added = true;
        if added_any {
            st.mcp_fresh = true;
        }
        Ok(())
    }

    /// Register the external MCP servers, at most [MCP_CONCURRENCY] at once, and own each one as soon as the server
    /// has it, so shutdown removes it. Returns what went wrong, in the order of the servers: a failed one never
    /// fails the turn.
    async fn register_external(
        self: &Arc<Self>,
        servers: &[&ResolvedExternalMcpServer],
        added_any: &mut bool,
    ) -> Vec<String> {
        let mut waiting = servers.iter().enumerate();
        let mut running = tokio::task::JoinSet::new();
        let mut problems: Vec<(usize, String)> = Vec::new();
        loop {
            while running.len() < MCP_CONCURRENCY
                && let Some((index, ext)) = waiting.next()
            {
                let inner = Arc::clone(self);
                let (name, cwd) = (ext.provider_name.clone(), self.cfg.cwd.clone());
                let config = mcp::external_config(ext);
                running.spawn(async move {
                    let added = inner
                        .call(10 * SECOND, inner.api.mcp_add(&name, &cwd, config))
                        .await;
                    if added.is_ok() {
                        inner.st().external_mcp_owned.push(name);
                    }
                    (index, added)
                });
            }
            match running.join_next().await {
                None => break,
                Some(Ok((_, Ok(())))) => *added_any = true,
                Some(Ok((index, Err(error)))) => problems.push((
                    index,
                    format!(
                        "OpenCode 2 could not add external MCP server \"{}\": {error:?}",
                        servers[index].provider_name
                    ),
                )),
                Some(Err(error)) => problems.push((
                    servers.len(),
                    format!("An OpenCode 2 external MCP registration ended early: {error}"),
                )),
            }
        }
        problems.sort_by_key(|(index, _)| *index);
        problems.into_iter().map(|(_, text)| text).collect()
    }

    /// `session.ts:766-778` `setConfig`.
    pub(super) async fn set_config(&self, settings: Settings) -> Result<(), EngineError> {
        let (model, permissions, mode_changed, model_changed) = {
            let st = self.st();
            if st.closed {
                return Err(transport("OpenCode 2 session is closed"));
            }
            if settings.model_selection.instance_id != self.cfg.instance_id {
                return Err(transport("OpenCode model belongs to a different instance"));
            }
            let Some(model) = self.selection(&st, &settings) else {
                return Err(transport("OpenCode model must use provider/model format"));
            };
            let grants = if settings.runtime_mode == RuntimeMode::FullAccess {
                Vec::new()
            } else {
                st.grants.get(&self.engine_ref).cloned().unwrap_or_default()
            };
            let permissions = self.rules(&settings, &grants);
            let mode_changed = settings.runtime_mode != st.settings.runtime_mode
                || settings.interaction_mode != st.settings.interaction_mode;
            let model_changed = !same_model(&model, st.native_model.as_ref());
            (model, permissions, mode_changed, model_changed)
        };
        let failed = || transport("OpenCode 2 configuration update failed");
        if mode_changed {
            self.call(
                10 * SECOND,
                self.api.session_update(&self.engine_ref, permissions),
            )
            .await
            .map_err(|_| failed())?;
        }
        if self.st().closed {
            return Err(transport("OpenCode 2 session is closed"));
        }
        if model_changed {
            let value = serde_json::to_value(&model).map_err(|_| failed())?;
            self.call(
                10 * SECOND,
                self.api.session_switch_model(&self.engine_ref, value),
            )
            .await
            .map_err(|_| failed())?;
            self.st().native_model = Some(model);
        }
        self.st().settings = settings;
        Ok(())
    }

    /// `session.ts:801-805` `withdrawMemory`: the server's background work reads the "goat"
    /// entry, so rewrite it now without memory ("" for none).
    pub(super) async fn withdraw_memory(
        &self,
        instructions: Option<Instructions>,
    ) -> Result<(), EngineError> {
        let value = instructions
            .as_ref()
            .and_then(|i| i.append_system_prompt.clone())
            .unwrap_or_default();
        {
            let mut st = self.st();
            st.instructions = instructions;
            if st.closed {
                return Err(transport("OpenCode 2 session is closed"));
            }
        }
        self.goat_entry
            .replace(&value, &self.timer, &self.shutdown)
            .await
    }

    /// Stop every running native child (`session.ts:913-937` `stopChildren`).
    async fn stop_children(&self, stopping_child: &mut bool) -> Result<(), Failure> {
        if self.st().children.is_empty() {
            return Ok(());
        }
        *stopping_child = true;
        for _ in 0..3 {
            let active = self.call(5 * SECOND, self.api.session_active()).await?;
            let children: Vec<String> = self
                .st()
                .children
                .iter()
                .filter(|id| is_in(&active, id))
                .cloned()
                .collect();
            if children.is_empty() {
                *stopping_child = false;
                return Ok(());
            }
            for session_id in children {
                let result = self
                    .call(10 * SECOND, self.api.session_interrupt(&session_id))
                    .await?;
                let interrupted = result.get("interrupted").and_then(Value::as_bool) == Some(true);
                bounded(10 * SECOND, Some(&self.shutdown), |signal| async move {
                    loop {
                        let current = self.api.session_active().await?;
                        if !is_in(&current, &session_id) {
                            self.st().remove_running_child(&session_id);
                            return Ok(());
                        }
                        if !interrupted {
                            return Err(Failure::Other);
                        }
                        (self.timer)(Duration::from_millis(250), signal.clone()).await?;
                    }
                })
                .await??;
            }
        }
        let remaining = self.call(5 * SECOND, self.api.session_active()).await?;
        if self.st().children.iter().any(|id| is_in(&remaining, id)) {
            return Err(Failure::Other);
        }
        *stopping_child = false;
        Ok(())
    }

    /// Stop the subagent of call `item_id` with the sessions it started. The rest of the turn goes on, and
    /// its end arrives like any other end of a child.
    pub(super) async fn stop_subagent(&self, item_id: &str) -> Result<(), EngineError> {
        let child = {
            let st = self.st();
            let runs = st.detached(item_id).is_some() && st.waiting(item_id).is_none()
                || (st.active.as_ref()).is_some_and(|turn| turn.tool(item_id).is_some())
                    && !st.early_ends.contains_key(item_id);
            (st.subagent(item_id)).filter(|_| runs && !st.closed)
        };
        let not_running =
            || EngineError::Unavailable("the OpenCode subagent is not working".into());
        let failed = |_| transport("OpenCode 2 could not stop the subagent");
        let (child, _) = child.ok_or_else(not_running)?;
        // Read before the stop: a session that ended is no longer listed.
        let active = self
            .call(5 * SECOND, self.api.session_active())
            .await
            .map_err(failed)?;
        let nested = self.running_under(&child, &active).await.map_err(failed)?;
        let mut stopped = false;
        let mut unconfirmed = Vec::new();
        for session in std::iter::once(child).chain(nested) {
            let answer = self
                .call(10 * SECOND, self.api.session_interrupt(&session))
                .await
                .map_err(failed)?;
            match answer.get("interrupted").and_then(Value::as_bool) {
                Some(true) => stopped = true,
                _ => unconfirmed.push(session),
            }
        }
        // It ended by itself meanwhile, or it still runs and this was no stop.
        if !unconfirmed.is_empty() {
            let active = self
                .call(5 * SECOND, self.api.session_active())
                .await
                .map_err(failed)?;
            if unconfirmed.iter().any(|id| is_in(&active, id)) {
                return Err(failed(ApiError::Transport));
            }
        }
        if stopped { Ok(()) } else { Err(not_running()) }
    }

    /// `session.ts:907-950` `interrupt`: never claims success before native confirmation.
    pub(super) async fn interrupt(self: &Arc<Self>, turn_id: &str) -> Result<(), EngineError> {
        {
            let mut st = self.st();
            let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) else {
                return Ok(());
            };
            if turn.stopping {
                return Err(transport("OpenCode 2 interrupt is already pending"));
            }
            turn.stopping = true;
        }
        let mut stopping_child = false;
        let result: Result<(), Failure> = async {
            self.stop_children(&mut stopping_child).await?;
            let answer = self
                .call(10 * SECOND, self.api.session_interrupt(&self.engine_ref))
                .await?;
            if answer.get("interrupted").and_then(Value::as_bool) != Some(true) {
                return Err(Failure::Helper(
                    "OpenCode 2 interrupt was not confirmed".into(),
                ));
            }
            self.stop_children(&mut stopping_child).await?;
            if let Some(turn) = self.st().active.as_mut().filter(|turn| turn.id == turn_id) {
                turn.interrupted = true;
            }
            Ok(())
        }
        .await;
        let mut st = self.st();
        let answer = match result {
            Ok(()) => Ok(()),
            Err(error) => {
                if stopping_child && !st.closed {
                    self.broken(&mut st, "OpenCode 2 could not stop native child work");
                }
                Err(match error {
                    Failure::Helper(message) => transport(&message),
                    Failure::Other => transport("OpenCode 2 interrupt failed"),
                })
            }
        };
        if let Some(turn) = st.active.as_mut().filter(|turn| turn.id == turn_id) {
            turn.stopping = false;
            if let Some(held) = turn.held.take() {
                let outcome = if matches!(held, TurnOutcome::Failed { .. }) || !turn.interrupted {
                    held
                } else {
                    TurnOutcome::Interrupted
                };
                self.finish(&mut st, turn_id, outcome);
            }
        }
        answer
    }

    /// `session.ts:976-998` `shutdown`.
    pub(super) async fn shutdown(self: &Arc<Self>) {
        let already = {
            let st = self.st();
            st.closed.then_some(st.closing_started)
        };
        if let Some(closing) = already {
            if closing {
                self.close_runtime().await;
            }
            return;
        }
        let (had_turn, finished, goat_owned, externals) = {
            let mut st = self.st();
            st.closed = true;
            self.shutdown.abort();
            if let Some(keys) = st
                .active
                .as_mut()
                .and_then(|turn| turn.taken_wake_keys.take())
            {
                for key in keys {
                    self.sink.continuation_withdrawn(&key);
                }
            }
            for wake in std::mem::take(&mut st.wakes) {
                self.sink.continuation_withdrawn(&wake.key);
            }
            let ids: Vec<String> = st.detached.iter().map(|(id, _)| id.clone()).collect();
            for id in ids {
                self.finish_detached(&mut st, &id, ChildStatus::Interrupted, None);
            }
            let mut finished = None;
            let had_turn = st.active.is_some();
            match st.active.as_mut() {
                Some(turn) if turn.admitted => {
                    turn.stopping = false;
                    let id = turn.id.clone();
                    self.finish(&mut st, &id, TurnOutcome::Interrupted);
                    finished = st
                        .active
                        .as_ref()
                        .filter(|turn| turn.id == id)
                        .map(|turn| turn.finished.clone());
                }
                Some(_) => {
                    if let Some(turn) = st.active.take() {
                        turn.admission_cancelled.abort();
                    }
                }
                None => {}
            }
            st.closing_started = true;
            (
                had_turn,
                finished,
                st.mcp_owned,
                st.external_mcp_owned.clone(),
            )
        };
        if let Some(finished) = finished {
            finished.cancelled().await;
        }
        if had_turn || goat_owned || !externals.is_empty() {
            let mut cleanup = tokio::task::JoinSet::new();
            if had_turn {
                let api = self.api.clone();
                let id = self.engine_ref.clone();
                cleanup.spawn(async move {
                    (
                        api.session_interrupt(&id).await.map(drop),
                        "OpenCode 2 could not confirm shutdown interruption".to_owned(),
                    )
                });
            }
            if goat_owned {
                let api = self.api.clone();
                let name = mcp::goat_mcp_server_name(&self.cfg.thread_id);
                let cwd = self.cfg.cwd.clone();
                cleanup.spawn(async move {
                    (
                        api.mcp_remove(&name, &cwd).await,
                        "OpenCode 2 could not remove its MCP registration".to_owned(),
                    )
                });
            }
            for server in externals {
                let api = self.api.clone();
                let cwd = self.cfg.cwd.clone();
                cleanup.spawn(async move {
                    let warning = format!(
                        "OpenCode 2 could not remove external MCP registration \"{server}\""
                    );
                    (api.mcp_remove(&server, &cwd).await, warning)
                });
            }
            let sink = self.sink.clone();
            let settled = tokio::time::timeout(SHUTDOWN_PRE_CLOSE_TIMEOUT, async {
                while let Some(done) = cleanup.join_next().await {
                    if let Ok((Err(_), warning)) = done {
                        sink.log(LogLevel::Warn, &warning);
                    }
                }
            })
            .await;
            if settled.is_err() {
                self.sink.log(
                    LogLevel::Warn,
                    "OpenCode 2 pre-close shutdown cleanup timed out",
                );
            }
        }
        if !self.close_runtime().await {
            self.sink
                .log(LogLevel::Warn, "OpenCode 2 runtime cleanup failed");
        }
    }
}
