//! Managed Slack uses the socket tools' executor and native Web API without a Socket Mode session.
//! Only the supervisor acquires leases. Discovery and calls must not resurrect a stale connection.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{SlackChannelScope, SlackConnectionConfig, SlackToolGate};
use serde_json::Value;

use super::{RuntimeDeps, now_ms};
use crate::slack::SlackInboundEvent;
use crate::slack::tools::{
    self, RunningConnection, SlackCaller, SlackToolCall, SlackToolError, SlackToolIo,
    take_connection, workspace_mismatch,
};
use crate::slack_agent::Target;
use crate::slack_native::{
    self,
    error::{IpcError, SlackError},
    streams::StreamRegistry,
    token::SecretToken,
    validate::is_slack_id,
    web_api::{ApiCtx, SlackHttp},
};
use crate::slack_oauth::SlackOAuthTokenBundle;
use crate::slack_transport::SlackTransportError;
use crate::unified_manager::UnifiedBotChannelsManager;

/// The routing config and the independently sealed grant must identify the same installation.
pub(super) fn workspace(
    deps: &RuntimeDeps,
    id: &str,
) -> Option<(SlackConnectionConfig, SlackOAuthTokenBundle)> {
    installation(deps, id).filter(|(cfg, _)| cfg.enabled)
}

/// A disabled installation can still be revoked, but cannot serve tools.
pub(super) fn installation(
    deps: &RuntimeDeps,
    id: &str,
) -> Option<(SlackConnectionConfig, SlackOAuthTokenBundle)> {
    let cfg = deps.slack.get_connection(id, now_ms()).ok()??;
    if cfg.has_app_token || cfg.connection_id != id {
        return None;
    }
    let bundle = deps.slack_oauth.load(id).ok()??;
    if bundle.connection_id != id
        || !is_slack_id(&bundle.team_id)
        || cfg.team_id.as_ref() != Some(&bundle.team_id)
        || cfg
            .bot_user_id
            .as_ref()
            .zip(bundle.bot_user_id.as_ref())
            .is_some_and(|(a, b)| a != b)
        || bundle.bot_token.trim().is_empty()
    {
        return None;
    }
    // The grant is open anyway: keep the workspace name, so naming a message never reads it.
    if let Some(name) = &bundle.team_name {
        deps.slack.record_team_name(id, &bundle.team_id, name);
    }
    Some((cfg, bundle))
}

struct ActiveWorkspace {
    cfg: SlackConnectionConfig,
    grant: SlackOAuthTokenBundle,
    seq: u64,
}

fn active(deps: &RuntimeDeps, id: &str) -> Option<ActiveWorkspace> {
    let seq = *deps
        .leases
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .slack
        .get(id)?;
    let (cfg, grant) = workspace(deps, id)?;
    let now = now_ms();
    if grant.expires_at_ms.is_some_and(|expiry| expiry <= now) {
        return None;
    }
    deps.slack
        .leases()
        .verify_fence(id, &deps.holder_id, seq, now)
        .ok()?;
    Some(ActiveWorkspace { cfg, grant, seq })
}

impl UnifiedBotChannelsManager {
    pub fn managed_slack_running(&self) -> Vec<RunningConnection> {
        let deps = &self.supervisor().deps;
        let ids: Vec<_> = deps
            .leases
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .slack
            .keys()
            .cloned()
            .collect();
        ids.into_iter()
            .filter_map(|connection_id| {
                let lease_seq = active(deps, &connection_id)?.seq;
                Some(RunningConnection {
                    connection_id,
                    lease_seq,
                })
            })
            .collect()
    }

    pub fn managed_slack_gate(&self) -> SlackToolGate {
        self.managed_slack_running()
            .into_iter()
            .map(|c| self.slack().tool_gate(&c.connection_id, true))
            .fold(SlackToolGate::default(), SlackToolGate::union)
    }

    /// The transport of a one-click workspace and its lease, for the proactive reader. None while
    /// this host does not hold it.
    pub fn managed_slack_io(&self, connection_id: &str) -> Option<(Arc<dyn SlackToolIo>, u64)> {
        live_io(&self.supervisor().deps, connection_id)
    }

    pub fn managed_slack_gate_for(&self, target: &Target) -> SlackToolGate {
        active(&self.supervisor().deps, &target.connection_id)
            .filter(|w| self.slack().authorizes_tool_target(&w.cfg, target))
            .map(|w| SlackToolGate::new(true, &w.cfg.tool_opt_ins, w.cfg.has_user_token))
            .unwrap_or_default()
    }

    /// The read tools [Self::managed_slack_run] accepts for the conversation of `target`; None
    /// when this host does not serve it as a managed workspace. `owner` is the caller's own part.
    pub fn managed_slack_read_tools(
        &self,
        target: &Target,
        owner: bool,
    ) -> Option<Vec<&'static str>> {
        let deps = &self.supervisor().deps;
        let id = &target.connection_id;
        let ActiveWorkspace { cfg, grant, .. } = active(deps, id)?;
        if grant.team_id != target.team_id || !deps.slack.authorizes_tool_target(&cfg, target) {
            return None;
        }
        let owner = owner
            && deps
                .slack
                .is_owner_linked(id, &target.team_id, &target.user_id);
        Some(tools::own_read_tools(target, &cfg.tool_opt_ins, owner))
    }

    pub async fn managed_slack_run(
        &self,
        target: &Target,
        caller: &SlackCaller,
        path: &str,
        args: Value,
    ) -> Result<Value, SlackToolError> {
        if caller
            .lineage_connections
            .iter()
            .any(|id| id != &target.connection_id)
            || target.is_dm != target.channel_id.starts_with('D')
        {
            return Err(workspace_mismatch());
        }
        self.run_managed_slack(&target.connection_id, Some(target), caller, path, args)
            .await
    }

    pub async fn managed_slack_run_owner(
        &self,
        connection_id: &str,
        caller: &SlackCaller,
        path: &str,
        args: Value,
    ) -> Result<Value, SlackToolError> {
        if !caller.owner || !caller.lineage_connections.is_empty() {
            return Err(SlackToolError::refused(
                "slack_owner_only",
                "Selecting a Slack workspace requires an owner conversation outside Slack.",
            ));
        }
        self.run_managed_slack(connection_id, None, caller, path, args)
            .await
    }

    async fn run_managed_slack(
        &self,
        id: &str,
        target: Option<&Target>,
        caller: &SlackCaller,
        path: &str,
        mut args: Value,
    ) -> Result<Value, SlackToolError> {
        if take_connection(&mut args)?.is_some_and(|chosen| chosen != id) {
            return Err(workspace_mismatch());
        }
        let deps = &self.supervisor().deps;
        let ActiveWorkspace { cfg, grant, seq } =
            active(deps, id).ok_or_else(SlackToolError::not_connected)?;
        if target.is_some_and(|t| t.team_id != grant.team_id) {
            return Err(workspace_mismatch());
        }
        if target.is_some_and(|t| !deps.slack.authorizes_tool_target(&cfg, t)) {
            return Err(tools::source_denied());
        }
        let owner = caller.owner
            && target
                .is_none_or(|t| t.is_dm && deps.slack.is_owner_linked(id, &t.team_id, &t.user_id));
        let search_ok = owner && caller.search_ok;
        let user_token = if path == "slack.search" && search_ok && cfg.tool_opt_ins.search {
            deps.slack
                .user_token(id)
                .map_err(|_| {
                    SlackToolError::refused(
                        "slack_secret_unreadable",
                        "Cannot read the Slack user token. Check Settings > Channels > Slack.",
                    )
                })?
                .map(|token| Arc::new(SecretToken::new(token)))
        } else {
            None
        };
        let channels = crate::channel_scope::normalized_scope_ids(&cfg.allowed_channel_ids);
        let call = SlackToolCall {
            connection_id: id,
            team_id: &grant.team_id,
            lease_seq: seq,
            target,
            bot_name: caller.bot_name.as_deref(),
            no_customize: false,
            opt_ins: &cfg.tool_opt_ins,
            scope_listed: cfg.channel_scope == SlackChannelScope::Listed,
            allowed_channel_ids: &channels,
            owner,
            search_ok,
            user_token: user_token.as_ref().map(|t| t.expose()),
            fenced: caller.fenced.as_ref(),
        };
        let http = http(deps).ok_or_else(SlackToolError::not_connected)?;
        let io = ManagedIo::new(
            deps,
            http,
            cfg.clone(),
            seq,
            grant.bot_token,
            user_token.clone(),
            target.cloned().map(|t| (t, owner)),
        );
        let out = tools::run(&io, &call, path, args).await?;
        deps.slack.record_names_from_tool_output(id, &out);
        Ok(out)
    }
}

/// The Web API client one-click connections share.
fn http(deps: &RuntimeDeps) -> Option<Arc<SlackHttp>> {
    if let Some(http) = deps.slack_http.get() {
        return Some(http.clone());
    }
    let http = SlackHttp::new(&deps.slack_api_base).ok().map(Arc::new)?;
    Some(deps.slack_http.get_or_init(|| http).clone())
}

/// The way live progress reaches a one-click workspace, with its lease. None while this host may not use it.
pub(super) fn live_io(
    deps: &RuntimeDeps,
    connection_id: &str,
) -> Option<(Arc<dyn SlackToolIo>, u64)> {
    let ActiveWorkspace { cfg, grant, seq } = active(deps, connection_id)?;
    let io = ManagedIo::new(deps, http(deps)?, cfg, seq, grant.bot_token, None, None);
    Some((Arc::new(io), seq))
}

/// Learns the names an accepted event leaves out, in a task of its own: the message does not wait.
pub(super) fn learn_names(deps: &RuntimeDeps, event: &SlackInboundEvent) {
    let (id, open_deps) = (event.connection_id.clone(), deps.clone());
    let lookup = crate::slack::learn_names(deps.slack.clone(), event.clone(), move || {
        live_io(&open_deps, &id)
    });
    let mut lookups = deps
        .slack_name_lookups
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    while lookups.try_join_next().is_some() {}
    lookups.spawn(lookup);
}

struct ManagedIo {
    ctx: ApiCtx,
    streams: Arc<Mutex<StreamRegistry>>,
    connection_id: String,
    seq: u64,
}

impl ManagedIo {
    fn new(
        deps: &RuntimeDeps,
        http: Arc<SlackHttp>,
        cfg: SlackConnectionConfig,
        seq: u64,
        token: String,
        user_token: Option<Arc<SecretToken>>,
        target: Option<(Target, bool)>,
    ) -> Self {
        let token = Arc::new(SecretToken::new(token));
        let mut ctx = ApiCtx::new(http, token.clone());
        let connection_id = cfg.connection_id.clone();
        ctx.limiter = Some(
            deps.leases
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .slack_limiters
                .entry(connection_id.clone())
                .or_default()
                .clone(),
        );
        let streams = deps.slack_open_streams.clone();
        let deps = deps.clone();
        // ApiCtx runs this inside the limiter on every attempt, including 429 retries.
        ctx.fence = Some(Arc::new(move || {
            let id = &cfg.connection_id;
            if let Some(w) = active(&deps, id)
                && w.seq == seq
                && target.as_ref().is_none_or(|(t, owner)| {
                    deps.slack.authorizes_tool_target(&w.cfg, t)
                        && (!owner || deps.slack.is_owner_linked(id, &t.team_id, &t.user_id))
                })
                && w.cfg.team_id == cfg.team_id
                && w.cfg.bot_user_id == cfg.bot_user_id
                && w.cfg.tool_opt_ins == cfg.tool_opt_ins
                && w.cfg.auth_mode == cfg.auth_mode
                && w.cfg.channel_scope == cfg.channel_scope
                && w.cfg.allowed_channel_ids == cfg.allowed_channel_ids
                && w.grant.bot_token == token.expose()
                && user_token.as_ref().is_none_or(|t| {
                    deps.slack.user_token(id).ok().flatten().as_deref() == Some(t.expose())
                })
            {
                return Ok(());
            }
            Err(SlackError::fence(
                "The managed Slack workspace, grant or lease changed.",
            ))
        }));
        Self {
            ctx,
            streams,
            connection_id,
            seq,
        }
    }
}

#[async_trait]
impl SlackToolIo for ManagedIo {
    async fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, SlackTransportError> {
        if params["connectionId"] != self.connection_id || params["leaseSeq"] != self.seq {
            return Err(SlackTransportError::NotSent(
                "Slack connection or lease mismatch".into(),
            ));
        }
        let Value::Object(params) = params else {
            return Err(SlackTransportError::NotSent(
                "Invalid Slack parameters".into(),
            ));
        };
        tokio::time::timeout(timeout, async {
            match method {
                method if slack_native::AGENT_METHODS.contains(&method) => {
                    slack_native::dispatch_agent(
                        &|| Ok((self.ctx.clone(), self.streams.clone())),
                        method,
                        &params,
                    )
                    .await
                }
                _ => slack_native::tools::dispatch(&self.ctx, method, params)
                    .await
                    .map_err(IpcError::from),
            }
        })
        .await
        .map_err(|_| SlackTransportError::Timeout(timeout))?
        .map_err(IpcError::into_transport)
    }
}
