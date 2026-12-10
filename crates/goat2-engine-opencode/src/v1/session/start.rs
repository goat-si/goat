//! Creating or resuming an OpenCode 1.x session.
//!
//! Port of `OpenCodeSession.create`, `scanChildren`, `requireIdle` and `restoreChildren`
//! (`apps/engine-helper/src/engines/opencode/session.ts:102-204`).

use std::{
    collections::{HashSet, VecDeque},
    sync::{Arc, Mutex},
};

use goat2_engine_api::EngineError;
use serde_json::{Map, Value, json};
use tokio::{sync::watch, time::Instant};

use super::{
    Inner, Session,
    api::{Api, READ_TIMEOUT, within},
    state::{Shared, State, text},
};
use crate::{
    runtime::{http::Http, server::SharedServer},
    seam::{LogLevel, Sink, StartParams},
    v1::{
        goat_mcp::{external_config, goat_remote_config, reserved_name},
        permissions::{
            Rule, child_permission_rules, owns_subagent_deny, parent_permission_bases, parse_rules,
            permission_rules, permission_update_needed, resume_permission_rules, rules_json,
            subagent_deny,
        },
        redact::register_server_secrets,
    },
};

const MAX_CHILDREN: usize = 1024;
const INITIALIZATION_FAILED: &str = "OpenCode session initialization failed";

/// Why a start failed: a fixed message the TS threw as `HelperError('start_failed')`, or anything
/// else (shown as [INITIALIZATION_FAILED]).
enum StartError {
    Shown(&'static str),
    Other,
}

impl From<StartError> for EngineError {
    fn from(error: StartError) -> Self {
        EngineError::StartFailed(
            match error {
                StartError::Shown(message) => message,
                StartError::Other => INITIALIZATION_FAILED,
            }
            .into(),
        )
    }
}

/// A native child found on resume (`ChildSnapshot`).
struct Child {
    id: String,
    permission: Vec<Rule>,
    metadata: Option<Map<String, Value>>,
    parent_bases: Vec<Vec<Rule>>,
}

fn metadata_of(value: &Value) -> Option<Map<String, Value>> {
    value.get("metadata").and_then(Value::as_object).cloned()
}

impl Session {
    /// `session.ts:102-172` `create`: on an opened server, verify a resumed session and its children
    /// are idle, register external MCP servers (owned servers only) and GOAT's MCP server last,
    /// create the session with GOAT's permission base (or rewrite a resumed one's), restore child
    /// policies and start routing bus events. Any failure closes the server.
    pub(crate) async fn create(
        server: SharedServer,
        http: Http,
        params: StartParams,
        sink: Arc<dyn Sink>,
    ) -> Result<Session, EngineError> {
        register_server_secrets(sink.as_ref(), server.as_ref());
        let api = Api::new(http);
        let (stop, _) = watch::channel(false);
        match open(&server, api, params, sink, stop).await {
            Ok(inner) => Ok(Session { inner }),
            Err(error) => {
                server.close().await;
                Err(error.into())
            }
        }
    }
}

async fn open(
    server: &SharedServer,
    api: Api,
    params: StartParams,
    sink: Arc<dyn Sink>,
    stop: watch::Sender<bool>,
) -> Result<Arc<Inner>, StartError> {
    // The TS subscribed before anything else, lazily (the SDK connected on first read). Here the
    // first subscription must be live before the session exists: a turn accepted while no stream
    // is open could lose its terminal and approval events, so a failed first connect fails the
    // start (review R1 P1-2). Later drops reconnect with `Last-Event-ID` (control.rs).
    let events = api.subscribe(None).await.map_err(|_| StartError::Other)?;
    let mode = params.settings.runtime_mode.clone();
    let resumed = match &params.resume {
        Some(id) => {
            let found = api.session_get(id).await.map_err(|_| StartError::Other)?;
            text(&found, "id").ok_or(StartError::Other)?;
            Some(found)
        }
        None => None,
    };
    let children = match &resumed {
        Some(root) => {
            let native = parse_rules(root.get("permission")).map_err(|()| StartError::Other)?;
            let bases = parent_permission_bases(&native, metadata_of(root).as_ref());
            scan_children(&api, text(root, "id").unwrap_or(""), bases).await?
        }
        None => Vec::new(),
    };
    let ids = |root: &str| -> Vec<String> {
        std::iter::once(root.to_owned())
            .chain(children.iter().map(|child| child.id.clone()))
            .collect()
    };
    if let Some(root) = &resumed {
        require_idle(&api, &ids(text(root, "id").unwrap_or(""))).await?;
    }
    let warn = |message: &str| sink.log(LogLevel::Warn, message);
    if server.is_external() || params.external.is_some() {
        if params
            .external_mcp_servers
            .iter()
            .any(|ext| !reserved_name(&ext.provider_name))
        {
            warn("Skipping external MCP servers on external OpenCode server");
        }
    } else {
        for ext in &params.external_mcp_servers {
            let name = &ext.provider_name;
            if reserved_name(name) {
                let quoted = serde_json::to_string(name).unwrap_or_default();
                warn(&format!(
                    "Skipping reserved or invalid OpenCode external MCP server {quoted}"
                ));
                continue;
            }
            match api.mcp_add(name, external_config(ext)).await {
                Ok(added) => {
                    if let Some(status) = added
                        .get(name.as_str())
                        .and_then(|entry| entry.get("status"))
                        && status.as_str() != Some("connected")
                    {
                        let shown = status
                            .as_str()
                            .map_or_else(|| status.to_string(), str::to_owned);
                        warn(&format!(
                            "OpenCode external MCP server \"{name}\" is not connected (status: {shown})"
                        ));
                    }
                }
                Err(error) => warn(&format!(
                    "OpenCode could not add external MCP server \"{name}\": {error}"
                )),
            }
        }
    }
    if !params.mcp.url.is_empty() {
        // The built-in "goat" entry is added last so it always wins over any external entry.
        let config = goat_remote_config(
            &params.mcp.url,
            &format!("Bearer {}", params.mcp.bearer_token),
        );
        let added = api
            .mcp_add("goat", config)
            .await
            .map_err(|_| StartError::Other)?;
        if added.get("goat").and_then(|goat| text(goat, "status")) != Some("connected") {
            return Err(StartError::Shown(
                "OpenCode GOAT MCP server is not connected",
            ));
        }
    }
    let deny_subagents = params.native_subagent_limit == Some(0);
    let initial_base = permission_rules(&mode);
    let response = match resumed {
        Some(found) => found,
        None => {
            let mut permission = initial_base.clone();
            if deny_subagents {
                permission.push(subagent_deny());
            }
            api.create(json!({
                "permission": rules_json(&permission),
                "metadata": {"goatPermissionBase": rules_json(&initial_base), "goatSubagentDeny": deny_subagents},
            }))
            .await
            .map_err(|_| StartError::Other)?
        }
    };
    let engine_ref = text(&response, "id").ok_or(StartError::Other)?.to_owned();
    let mut subagents_denied = deny_subagents;
    if params.resume.is_some() {
        require_idle(&api, &ids(&engine_ref)).await?;
        let native = parse_rules(response.get("permission")).map_err(|()| StartError::Other)?;
        let policy = resume_permission_rules(&mode, &native, metadata_of(&response).as_ref());
        let already = owns_subagent_deny(&policy.permission, Some(&policy.metadata));
        let (mut permission, mut metadata) = (policy.permission, policy.metadata);
        if deny_subagents && !already {
            permission.push(subagent_deny());
            metadata.insert("goatSubagentDeny".into(), json!(true));
        }
        subagents_denied = deny_subagents || already;
        if policy.dropped_unverified_allows {
            warn(&format!(
                "OpenCode session {engine_ref}: unverified allow overrides were dropped"
            ));
        }
        if permission_update_needed(&native, &permission) {
            api.update(
                &engine_ref,
                rules_json(&permission),
                Value::Object(metadata),
            )
            .await
            .map_err(|_| StartError::Other)?;
        }
    }
    let config = params.settings.clone();
    let inner = Arc::new(Inner {
        engine_ref,
        api,
        server: Arc::clone(server),
        sink,
        instance_id: params.settings.model_selection.instance_id.to_string(),
        subagents_denied,
        state: Mutex::new(State {
            active: None,
            s: Shared::new(params.resume.is_none(), params.instructions.clone(), config),
        }),
        changed: watch::channel(0).0,
        stop,
        routed: watch::channel(0).0,
    });
    if params.resume.is_some() {
        restore_children(&inner, &children, &mode)
            .await
            .inspect_err(|_| {
                inner.stop.send_replace(true);
            })?;
    }
    tokio::spawn(Arc::clone(&inner).watch_exit());
    tokio::spawn(Arc::clone(&inner).consume(Some(events)));
    Ok(inner)
}

/// `session.ts:173-191` `scanChildren`: every native descendant (breadth first, at most 1024,
/// within 10 seconds) with its rules and its parent's recorded bases.
async fn scan_children(
    api: &Api,
    root: &str,
    root_bases: Vec<Vec<Rule>>,
) -> Result<Vec<Child>, StartError> {
    let deadline = Instant::now() + READ_TIMEOUT;
    let mut seen = HashSet::from([root.to_owned()]);
    let mut pending = VecDeque::from([(root.to_owned(), root_bases)]);
    let mut found = Vec::new();
    while let Some((parent, bases)) = pending.pop_front() {
        let listed = within(deadline, api.children(&parent))
            .await
            .map_err(|_| StartError::Other)?;
        for child in listed.as_array().ok_or(StartError::Other)? {
            let id = text(child, "id").ok_or(StartError::Other)?;
            if seen.contains(id) {
                continue;
            }
            if seen.len() >= MAX_CHILDREN {
                return Err(StartError::Other);
            }
            seen.insert(id.to_owned());
            let permission =
                parse_rules(child.get("permission")).map_err(|()| StartError::Other)?;
            let metadata = metadata_of(child);
            pending.push_back((
                id.to_owned(),
                parent_permission_bases(&permission, metadata.as_ref()),
            ));
            found.push(Child {
                id: id.to_owned(),
                permission,
                metadata,
                parent_bases: bases.clone(),
            });
        }
    }
    Ok(found)
}

/// `session.ts:192-196` `requireIdle`: a resumed session or descendant busy with work GOAT does not
/// own refuses the start.
async fn require_idle(api: &Api, ids: &[String]) -> Result<(), StartError> {
    let statuses = tokio::time::timeout(READ_TIMEOUT, api.status())
        .await
        .map_err(|_| StartError::Other)?
        .map_err(|_| StartError::Other)?;
    let Some(statuses) = statuses.as_object() else {
        return Err(StartError::Shown(
            "OpenCode session ownership could not be verified",
        ));
    };
    if ids.iter().any(|id| {
        statuses
            .get(id)
            .filter(|status| !status.is_null())
            .is_some_and(|status| text(status, "type") != Some("idle"))
    }) {
        return Err(StartError::Shown(
            "OpenCode session has unowned active work",
        ));
    }
    Ok(())
}

/// `session.ts:197-204` `restoreChildren`: give resumed children the current parent policy
/// (within 10 seconds), rewriting only those whose rules differ.
async fn restore_children(
    inner: &Arc<Inner>,
    children: &[Child],
    mode: &goat2_contracts::RuntimeMode,
) -> Result<(), StartError> {
    let deadline = Instant::now() + READ_TIMEOUT;
    for child in children {
        {
            let mut st = inner.lock();
            st.s.child_sessions.insert(child.id.clone());
            st.s.child_policies.insert(child.id.clone());
        }
        let permission = child_permission_rules(
            mode,
            &child.permission,
            &child.parent_bases,
            inner.subagents_denied,
            child.metadata.as_ref(),
        );
        let mut metadata = child.metadata.clone().unwrap_or_default();
        metadata.insert(
            "goatPermissionBase".into(),
            rules_json(&permission_rules(mode)),
        );
        metadata.insert("goatSubagentDeny".into(), json!(inner.subagents_denied));
        if permission_update_needed(&child.permission, &permission) {
            within(
                deadline,
                inner
                    .api
                    .update(&child.id, rules_json(&permission), Value::Object(metadata)),
            )
            .await
            .map_err(|_| StartError::Other)?;
        }
    }
    Ok(())
}
