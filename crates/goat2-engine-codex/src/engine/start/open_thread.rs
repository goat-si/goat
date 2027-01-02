use super::super::*;
use super::config::{
    SKILLS_EXTRA_ROOTS_SET, SKILLS_EXTRA_ROOTS_TIMEOUT, collect_codex_skill_extra_roots,
    extract_codex_native_code_mode, extract_codex_user_mcp_servers, filter_external_mcp_servers,
};

pub(in crate::engine) struct CompactionContext<'a> {
    pub(in crate::engine) config_home: &'a Path,
    pub(in crate::engine) launch_args: &'a [OsString],
    pub(in crate::engine) env_opt_out: bool,
    pub(in crate::engine) instance_key: &'a str,
    pub(in crate::engine) latch: &'a crate::compaction::AsyncCompactionLatch,
    pub(in crate::engine) codex_config: &'a Map<String, Value>,
}

fn emit_diagnostic(
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    what: &'static str,
    text: String,
) {
    if let Some(sink) = &options.diagnostics {
        let _ = sink(CodexDiagnostic {
            id: diagnostic_id(),
            thread_id: spec.thread_id.to_string(),
            what,
            text,
        });
    }
}

/// initialize, initialized, config/read (when external MCP servers are present),
/// skills/extraRoots/set (when host skill directories are present), thread/start or thread/resume.
#[cfg(test)]
pub(in crate::engine) async fn open_thread(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    let initialized = initialize(conn, options)
        .await
        .map_err(|e| ("initialize", e.to_string()))?;
    open_initialized_thread(conn, initialized, options, spec, None, false, None).await
}

#[cfg(test)]
pub(in crate::engine) async fn open_thread_bot_api(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    let initialized = initialize(conn, options)
        .await
        .map_err(|e| ("initialize", e.to_string()))?;
    open_initialized_thread(conn, initialized, options, spec, None, true, None).await
}

pub(in crate::engine) async fn initialize(
    conn: &Connection,
    options: &CodexEngineOptions,
) -> Result<Value, CallError> {
    conn.request(
        methods::INITIALIZE,
        &InitializeParams::goat(&options.client_version),
    )
    .await
}

pub(super) async fn open_initialized_thread(
    conn: &Connection,
    initialized: Value,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    strict_mcp_only_tools: Option<&[String]>,
    bot_api_confined: bool,
    compaction: Option<&CompactionContext<'_>>,
) -> Result<(String, bool, Option<bool>), (&'static str, String)> {
    // The Codex version decides which subagent keys it accepts (v1 CodexAdapterV2.ts:951).
    let codex_version = initialized
        .get("userAgent")
        .and_then(Value::as_str)
        .and_then(crate::probe::version_from_user_agent);
    conn.notify(methods::INITIALIZED, &Value::Null)
        .map_err(|e| ("initialized", e.to_string()))?;
    let mut native_code_mode = None;
    let mut config_read_reply: Option<Value> = None;
    let mut disabled_user_mcp_servers = Vec::new();
    let isolate = strict_mcp_only_tools.is_some() || bot_api_confined;
    let external_mcp = if isolate {
        let configured_result = conn
            .request_value(
                methods::CONFIG_READ,
                &json!({ "cwd": spec.engine.cwd, "includeLayers": false }),
            )
            .await
            .map_err(|e| {
                (
                    "config/read",
                    format!("strict MCP sandbox requires reading Codex config: {e}"),
                )
            })?;
        let configured_map = extract_codex_user_mcp_servers(&configured_result).map_err(|()| {
            (
                "config/read",
                "strict MCP sandbox could not inspect user MCP servers".to_owned(),
            )
        })?;
        if let Some(map) = configured_map {
            for key in map.keys() {
                if !key.eq_ignore_ascii_case(crate::protocol::client::GOAT_MCP_SERVER)
                    && !key.eq_ignore_ascii_case(crate::protocol::client::GOAT_DIRECT_MCP_SERVER)
                    && (key.is_empty() || key.contains('.') || key.chars().any(char::is_whitespace))
                {
                    return Err((
                        "config/read",
                        "strict MCP sandbox cannot safely disable user MCP server with dotted/invalid key"
                            .to_owned(),
                    ));
                }
                disabled_user_mcp_servers.push(key.clone());
            }
        }
        Vec::new()
    } else if spec.external_mcp_servers.is_empty() {
        Vec::new()
    } else {
        let configured_result = conn
            .request_value(
                methods::CONFIG_READ,
                &json!({ "cwd": spec.engine.cwd, "includeLayers": false }),
            )
            .await;
        if let Ok(response) = &configured_result {
            native_code_mode = extract_codex_native_code_mode(response);
            config_read_reply = Some(response.clone());
        }
        let configured_map = match &configured_result {
            Ok(response) => extract_codex_user_mcp_servers(response).ok(),
            Err(_) => None,
        };
        let (kept, skipped) =
            filter_external_mcp_servers(&spec.external_mcp_servers, configured_map);
        if !skipped.is_empty() {
            // Log skipped provider names only — never log secret values or raw config bodies.
            emit_diagnostic(
                options,
                spec,
                "mcp_config",
                format!(
                    "GOAT MCP servers skipped (Codex configuration unavailable or name conflict): {}",
                    skipped.join(", ")
                ),
            );
        }
        kept
    };
    let extra_skill_roots = if isolate {
        Vec::new()
    } else {
        collect_codex_skill_extra_roots(&spec.skills)
    };
    if !extra_skill_roots.is_empty() {
        match tokio::time::timeout(
            SKILLS_EXTRA_ROOTS_TIMEOUT,
            conn.request_value(
                SKILLS_EXTRA_ROOTS_SET,
                &json!({ "extraRoots": extra_skill_roots }),
            ),
        )
        .await
        {
            Ok(Ok(_)) => {}
            Ok(Err(CallError::Rpc(_))) => {
                // Older Codex versions may not implement `skills/extraRoots/set`; log a fixed
                // non-path diagnostic and proceed with thread open.
                emit_diagnostic(
                    options,
                    spec,
                    "skills_config",
                    "Codex skills/extraRoots/set skipped (not supported by this Codex version)"
                        .to_string(),
                );
            }
            Err(_) => {
                emit_diagnostic(
                    options,
                    spec,
                    "skills_config",
                    "Codex skills/extraRoots/set timed out; continuing thread open".to_string(),
                );
            }
            Ok(Err(err)) => return Err((SKILLS_EXTRA_ROOTS_SET, err.to_string())),
        }
    }
    if strict_mcp_only_tools.is_none() && !spec.skills.skill_scope.is_all() {
        super::super::skill_scope::check_scope(conn, spec).await?;
    }
    let async_compaction_config = if !isolate && let Some(ctx) = compaction {
        let overrides = crate::compaction::resolve_user_overrides(
            ctx.config_home,
            Path::new(&spec.engine.cwd),
            ctx.launch_args,
            ctx.env_opt_out,
            config_read_reply.as_ref(),
        );
        crate::compaction::async_compaction_config(
            codex_version.as_deref(),
            &overrides,
            ctx.latch.is_latched_off(ctx.instance_key),
        )
        .config
    } else {
        Map::new()
    };
    let mut thread = ThreadOptions {
        runtime_workspace_roots: spec.engine.additional_workspace_roots.as_ref().map(
            |additional| {
                std::iter::once(spec.engine.cwd.clone())
                    .chain(additional.iter().cloned())
                    .collect()
            },
        ),
        model: Some(spec.engine.model_selection.model.clone()),
        service_tier: runtime::service_tier(&spec.engine.model_selection),
        cwd: spec.engine.cwd.clone(),
        approval_policy: bot_api_confined.then(|| "untrusted".to_string()),
        sandbox: bot_api_confined.then(|| "read-only".to_string()),
        // v1 never sets developerInstructions (model-catalog mode text overrides it): GOAT's
        // instructions go with every turn as additionalContext (crate::context).
        developer_instructions: None,
        goat_mcp: (!bot_api_confined)
            .then(|| (spec.mcp.url.clone(), spec.mcp.bearer_token.clone())),
        thread_id: Some(spec.thread_id.to_string()),
        external_mcp,
        native_subagent_limit: if strict_mcp_only_tools.is_some() || bot_api_confined {
            Some(0)
        } else {
            spec.native_subagent_limit
        },
        codex_version,
        async_compaction_config,
        strict_mcp_only_tools: strict_mcp_only_tools.map(<[String]>::to_vec),
        bot_api_confined,
        disabled_user_mcp_servers,
    };
    let empty_codex_config = Map::new();
    let codex_config = if isolate {
        &empty_codex_config
    } else {
        compaction.map_or(&empty_codex_config, |ctx| ctx.codex_config)
    };
    let opened = match open_thread_rpc(conn, options, spec, &thread, codex_config).await {
        Ok(opened) => opened,
        Err((_, OpenRpcError::Call(CallError::Rpc(rpc))))
        | Err((
            _,
            OpenRpcError::ActiveWriterForkFailed {
                cause: CallError::Rpc(rpc),
                ..
            },
        )) if !thread.async_compaction_config.is_empty()
            && crate::compaction::is_rejection_error(&rpc.message) =>
        {
            if let Some(ctx) = compaction {
                ctx.latch.latch_off(ctx.instance_key);
            }
            thread.async_compaction_config.clear();
            open_thread_rpc(conn, options, spec, &thread, codex_config)
                .await
                .map_err(|(stage, e)| format_open_error(stage, e))?
        }
        Err((stage, e)) => return Err(format_open_error(stage, e)),
    };
    if spec
        .external_mcp_servers
        .iter()
        .any(|server| goat2_contracts::google_workspace_connector(&server.name).is_some())
    {
        // Codex can write memories from its threads, and nothing could take a Google Workspace
        // connector's data out of those again. A Codex without this method, or with memories off,
        // changes nothing here, so an error is not one of the session.
        let _ = conn
            .request_value(
                methods::THREAD_MEMORY_MODE_SET,
                &json!({"threadId": opened.thread.id, "mode": "disabled"}),
            )
            .await;
    }
    let active = opened
        .thread
        .status
        .as_ref()
        .is_some_and(ThreadStatusWire::is_active);
    Ok((opened.thread.id, active, native_code_mode))
}

enum OpenRpcError {
    Call(CallError),
    ActiveWriterForkFailed {
        message: &'static str,
        cause: CallError,
    },
    Message(String),
}

async fn open_thread_rpc(
    conn: &Connection,
    options: &CodexEngineOptions,
    spec: &SessionSpec,
    thread: &ThreadOptions,
    codex_config: &Map<String, Value>,
) -> Result<ThreadOpenResponse, (&'static str, OpenRpcError)> {
    match &spec.resume {
        Some(engine_ref) => {
            let mut resume = thread.resume_params(&engine_ref.id);
            crate::config_merge::apply_codex_config_to_session(&mut resume.config, codex_config);
            match conn
                .request::<_, ThreadOpenResponse>(methods::THREAD_RESUME, &resume)
                .await
            {
                Ok(resumed) => Ok(resumed),
                Err(CallError::Rpc(rpc))
                    if crate::retry::is_model_provider_mismatch(&rpc)
                        || crate::retry::is_active_writer_conflict(&rpc) =>
                {
                    let active_writer_msg = crate::retry::active_writer_message(&rpc);
                    let text = if active_writer_msg.is_some() {
                        "Codex thread/resume returned an active writer conflict (-32600); falling back to thread/fork to preserve conversation history in a separate writer"
                    } else {
                        "Codex thread/resume returned modelProviderMismatch; falling back to thread/fork to preserve conversation history on the requested model/provider"
                    };
                    emit_diagnostic(options, spec, "resume_fallback", text.to_string());
                    let mut fork = thread.fork_params(&engine_ref.id);
                    crate::config_merge::apply_codex_config_to_session(
                        &mut fork.config,
                        codex_config,
                    );
                    let forked: ThreadOpenResponse = conn
                        .request(methods::THREAD_FORK, &fork)
                        .await
                        .map_err(|e| match active_writer_msg {
                            Some(message) => (
                                "thread/fork",
                                OpenRpcError::ActiveWriterForkFailed { message, cause: e },
                            ),
                            None => ("thread/fork", OpenRpcError::Call(e)),
                        })?;
                    if forked.thread.id.trim().is_empty() {
                        let msg = match active_writer_msg {
                            Some(message) => format!(
                                "{message} (automatic fork fallback failed: Codex answered thread/fork without a thread id)"
                            ),
                            None => "Codex answered thread/fork without a thread id".to_string(),
                        };
                        return Err(("thread/fork", OpenRpcError::Message(msg)));
                    }
                    Ok(forked)
                }
                Err(e) => Err(("thread/resume", OpenRpcError::Call(e))),
            }
        }
        None => {
            let mut start = thread.start_params();
            crate::config_merge::apply_codex_config_to_session(&mut start.config, codex_config);
            conn.request::<_, ThreadOpenResponse>(methods::THREAD_START, &start)
                .await
                .map_err(|e| ("thread/start", OpenRpcError::Call(e)))
        }
    }
}

fn format_open_error(stage: &'static str, error: OpenRpcError) -> (&'static str, String) {
    match error {
        OpenRpcError::Message(msg) => (stage, msg),
        OpenRpcError::ActiveWriterForkFailed { message, cause } => {
            let text = match &cause {
                CallError::Rpc(rpc) if crate::retry::is_active_writer_conflict(rpc) => {
                    message.to_owned()
                }
                _ => format!("{message} (automatic fork fallback failed: {cause})"),
            };
            (stage, text)
        }
        OpenRpcError::Call(err) if stage == "thread/resume" || stage == "thread/fork" => {
            let msg = match &err {
                CallError::Rpc(rpc) => crate::retry::active_writer_message(rpc)
                    .or_else(|| crate::retry::put_away_message(rpc))
                    .map(str::to_owned)
                    .unwrap_or_else(|| err.to_string()),
                _ => err.to_string(),
            };
            (stage, msg)
        }
        OpenRpcError::Call(err) => (stage, err.to_string()),
    }
}
