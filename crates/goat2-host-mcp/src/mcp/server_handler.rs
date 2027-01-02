//! [ServerHandler] for the circuit-guarded service; moved out of `mcp/mod.rs` unchanged (R3-SPLIT-HOST-CORE-MCP-MOD).

use super::*;
use goat2_host_ports::external_jobs::origin::{ACTIVE_CALLER_HEADERS, CallerHeaders};

impl ServerHandler for CircuitGuardedService {
    fn get_info(&self) -> ServerConfig {
        {
            let mut info = ServerConfig::default();
            // Resources: a thread's replies (goat://threads/{threadId}/replies), read and
            // subscriptions/listen (lane goat2_mcp_reply_delivery S2).
            // Tasks: SEP-2663 `io.modelcontextprotocol/tasks` bridged to thread-scoped `task.*`.
            info.capabilities = ServerCapabilities::builder()
                .enable_tools()
                .enable_resources()
                .enable_resources_subscribe()
                .enable_tasks()
                .build();
            info
        }
    }
    async fn initialize(
        &self,
        request: rmcp::model::InitializeRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::InitializeResult, ErrorData> {
        if let Some(grant) = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<McpGrant>())
        {
            let (client_name, has_native) = code_mode::detect_mcp_init_native_code_mode(&request);
            self.inner
                .host
                .record_mcp_initialize(grant, client_name.as_deref(), has_native);
        }
        if let Some(parts) = ctx.extensions.get::<axum::http::request::Parts>()
            && let Some(opened) = parts.extensions.get::<aside_turn::OpenedByAside>()
        {
            opened.note(&request.client_info.name);
        }
        ctx.peer.set_peer_info(request.clone());
        self.negotiate_initialize(&request)
    }
    async fn list_resource_templates(
        &self,
        _: Option<PaginatedRequestParams>,
        _: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ListResourceTemplatesResult, ErrorData> {
        Ok(rmcp::model::ListResourceTemplatesResult::with_all_items(
            vec![
                rmcp::model::ResourceTemplate::new(
                    goat2_contracts::THREAD_REPLIES_URI_TEMPLATE,
                    "thread_replies",
                )
                .with_description(REPLIES_RESOURCE_DESCRIPTION)
                .with_mime_type("application/json"),
                rmcp::model::ResourceTemplate::new(
                    events::MCP_EVENTS_URI,
                    "mcp_events",
                )
                .with_description(
                    "Redacted external MCP server notifications and supervisor lifecycle events. Subscribe with subscriptions/listen {resourceSubscriptions:[\"goat://mcp/events\"]} for push updates or call mcp.events to poll/long-poll.",
                )
                .with_mime_type("application/json"),
                rmcp::model::ResourceTemplate::new(
                    events::MCP_SERVER_EVENTS_URI_TEMPLATE,
                    "mcp_server_events",
                )
                .with_description(
                    "Redacted notifications and supervisor lifecycle events for one external MCP server. Subscribe with subscriptions/listen or call mcp.events.",
                )
                .with_mime_type("application/json"),
            ],
        ))
    }
    async fn read_resource(
        &self,
        request: rmcp::model::ReadResourceRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::ReadResourceResponse, ErrorData> {
        if let Some(target) = events::parse_mcp_events_uri(&request.uri) {
            let grant = replies_grant(&ctx)?;
            let host = self.inner.host.clone();
            let outside = grant.client.clone();
            let bus = Arc::clone(&self.inner.event_bus);
            let value = crate::auth::ACTIVE_OUTSIDE_CLIENT
                .scope(outside, async move {
                    let _caller = host.caller(&grant).await.map_err(surface_to_mcp)?;
                    let server = match target {
                        events::McpEventsSubscriptionTarget::All => None,
                        events::McpEventsSubscriptionTarget::Server(name) => Some(name),
                    };
                    let page = bus.poll(&events::McpEventsQuery {
                        server,
                        ..Default::default()
                    });
                    let mut page_json = json!(page);
                    host.redact_untrusted_value(&mut page_json);
                    let mut raw = SurfaceResult::ok(page_json);
                    redact_surface_result_client_tokens(&mut raw);
                    remote_mcp_policy::redact_surface_result_remote_tokens(&mut raw);
                    match raw {
                        SurfaceResult::Ok { value, .. } => Ok(value),
                        SurfaceResult::Error { error } => Err(surface_to_mcp(error)),
                        SurfaceResult::NeedsHuman { .. } => Err(ErrorData::internal_error(
                            "mcp events read needs a person",
                            None,
                        )),
                    }
                })
                .await?;
            let mut contents = rmcp::model::ResourceContents::text(value.to_string(), request.uri);
            if let rmcp::model::ResourceContents::TextResourceContents { mime_type, .. } =
                &mut contents
            {
                *mime_type = Some("application/json".into());
            }
            return Ok(rmcp::model::ReadResourceResponse::Complete(
                rmcp::model::ReadResourceResult::new(vec![contents]),
            ));
        }
        let thread = replies_thread(&request.uri)?;
        let grant = replies_grant(&ctx)?;
        let host = self.inner.host.clone();
        let outside = grant.client.clone();
        let result = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside, async move {
                let caller = host.caller(&grant).await.map_err(surface_to_mcp)?;
                let asked = json!({"threadId": thread});
                let mut raw = host.thread_replies_read(&caller, thread).await;
                // Reads as the tool of the same name does, which is screened where tools answer.
                if let SurfaceResult::Ok { value, .. } = &mut raw {
                    let whole = std::mem::take(value);
                    *value = host
                        .screen_tool_result(&grant, "thread.replies_read", &asked, whole)
                        .await;
                }
                redact_surface_result_client_tokens(&mut raw);
                remote_mcp_policy::redact_surface_result_remote_tokens(&mut raw);
                match raw {
                    SurfaceResult::Ok { value, .. } => Ok(value),
                    SurfaceResult::Error { error } => Err(surface_to_mcp(error)),
                    SurfaceResult::NeedsHuman { .. } => Err(ErrorData::internal_error(
                        "the replies read needs a person",
                        None,
                    )),
                }
            })
            .await?;
        let mut contents = rmcp::model::ResourceContents::text(result.to_string(), request.uri);
        if let rmcp::model::ResourceContents::TextResourceContents { mime_type, .. } = &mut contents
        {
            *mime_type = Some("application/json".into());
        }
        Ok(rmcp::model::ReadResourceResponse::Complete(
            rmcp::model::ReadResourceResult::new(vec![contents]),
        ))
    }
    /// MCP 2026-07-28 `subscriptions/listen`: only replies resource uris (at most
    /// [MAX_REPLY_SUBSCRIPTIONS]); who may read them is checked in [Self::listen], which has the caller.
    fn accepted_subscription_filter(
        &self,
        requested: &rmcp::model::SubscriptionFilter,
    ) -> Option<rmcp::model::SubscriptionFilter> {
        let uris: Vec<String> = requested
            .resource_subscriptions
            .iter()
            .flatten()
            .filter(|uri| {
                goat2_contracts::parse_thread_replies_uri(uri).is_some()
                    || events::parse_mcp_events_uri(uri).is_some()
            })
            .take(MAX_REPLY_SUBSCRIPTIONS)
            .cloned()
            .collect();
        let mut accepted = rmcp::model::SubscriptionFilter::new();
        accepted.resource_subscriptions = (!uris.is_empty()).then_some(uris);
        Some(accepted)
    }
    /// Sends `notifications/resources/updated` for each accepted replies uri when its thread's run
    /// ends or a request opens, until the client cancels. A uri the caller may not read ends the
    /// subscription with that error before anything is sent.
    async fn listen(&self, context: rmcp::service::SubscriptionContext) -> Result<(), ErrorData> {
        let grant = replies_grant(context.request_context())?;
        let host = self.inner.host.clone();
        let uris = context
            .accepted()
            .resource_subscriptions
            .clone()
            .unwrap_or_default();
        let outside = grant.client.clone();
        let caller = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside.clone(), host.caller(&grant))
            .await
            .map_err(surface_to_mcp)?;
        let _session_guard = self
            .inner
            .listen_sessions
            .try_acquire(caller.thread_id.as_str().to_owned())?;
        let watch_host = host.clone();
        let event_bus = Arc::clone(&self.inner.event_bus);
        let mut watches = crate::auth::ACTIVE_OUTSIDE_CLIENT
            .scope(outside.clone(), async move {
                let mut watches = Vec::with_capacity(uris.len());
                for uri in uris {
                    if let Some(target) = events::parse_mcp_events_uri(&uri) {
                        let rx = event_bus.watch_target(target);
                        watches.push((uri, rx));
                    } else {
                        let thread = replies_thread(&uri)?;
                        let rx = watch_host
                            .thread_replies_watch(&caller, &thread)
                            .map_err(|e| surface_to_mcp(*e))?;
                        watches.push((uri, rx));
                    }
                }
                Ok::<_, ErrorData>(watches)
            })
            .await?;
        // rmcp sends the acknowledgment before this runs, so a change between the two would
        // be lost: with every watch in place, invalidate each uri once and the client rereads.
        for (uri, _) in &watches {
            if context
                .sink()
                .notify_resource_updated(uri.clone())
                .await
                .is_err()
            {
                return Ok(());
            }
        }
        let mut auth_recheck = tokio::time::interval(LISTEN_AUTH_RECHECK_INTERVAL);
        auth_recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // Consume the immediate first tick; `grant` was just validated on open.
        auth_recheck.tick().await;
        loop {
            tokio::select! {
                biased;
                _ = context.cancelled() => return Ok(()),
                _ = auth_recheck.tick() => {
                    if let Err(err) = crate::auth::ACTIVE_OUTSIDE_CLIENT
                        .scope(outside.clone(), host.caller(&grant))
                        .await
                    {
                        return Err(surface_to_mcp(err));
                    }
                }
                uri = recv_any_watch(&mut watches) => match uri {
                    Some(uri) => {
                        if let Err(err) = crate::auth::ACTIVE_OUTSIDE_CLIENT
                            .scope(outside.clone(), host.caller(&grant))
                            .await
                        {
                            return Err(surface_to_mcp(err));
                        }
                        if context.sink().notify_resource_updated(uri).await.is_err() {
                            return Ok(());
                        }
                    }
                    // Every watched thread is gone (deleted) or host shut down its watches.
                    None => return Ok(()),
                },
            }
        }
    }
    async fn list_tools(
        &self,
        _: Option<PaginatedRequestParams>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let parts = ctx.extensions.get::<axum::http::request::Parts>();
        let grant = parts.and_then(|p| p.extensions.get::<McpGrant>()).cloned();
        let aside = parts
            .filter(|p| {
                let client = grant.as_ref().and_then(|grant| grant.client.as_ref());
                client.is_some_and(|client| client.is_aside_connection())
                    || aside_turn::is_opened_by_aside(&p.headers)
            })
            .and_then(|_| {
                self.inner
                    .host
                    .aside_tool_list(grant.as_ref()?.client.as_ref()?)
            });
        let screen_capable = aside.is_some() || grant.as_ref().is_some_and(|g| g.screen_capable);
        let code_mode_exposed = match (aside, grant.as_ref()) {
            (Some(list), _) => list.code_mode,
            (None, Some(g)) => self.inner.host.resolve_code_mode_exposed(g).await,
            (None, None) => false,
        };
        // HostSettings.agent_tool_listing, as fixed on the grant when the agent's token was issued.
        let listing = grant
            .as_ref()
            .map_or(goat2_contracts::AgentToolListing::Core, |g| {
                g.agent_tool_listing
            });
        let caller = match (listing, grant.as_ref()) {
            (goat2_contracts::AgentToolListing::Full, Some(g)) => {
                self.inner.host.caller(g).await.ok()
            }
            _ => None,
        };
        let switches = describe::Switches::resolve_for_listing(
            self.inner.host.as_ref(),
            caller.as_ref(),
            listing,
        )
        .await;
        let mut tools = listed_tools(registry(), listing, |e| {
            describe::listed_in_full(e, caller.as_ref(), &switches)
        });
        for tool in &mut tools {
            if let Some(path) = entry(tool.name.as_ref()).and_then(|e| e["path"].as_str())
                && super::media_gen::handles(path)
            {
                let mut schema = (*tool.input_schema).clone();
                switches.media.filter_listed_schema(path, &mut schema);
                tool.input_schema = std::sync::Arc::new(schema);
            }
        }
        // goat_screen_run is listed after the core pair, only for engines that may run cells and
        // only while a screen surface is on (0 B of schema when every one is off).
        if screen_capable && switches.screen_tools {
            tools.extend(
                registry()
                    .iter()
                    .filter(|e| e["listing"] == "screen")
                    .map(|e| {
                        let mut tool = Tool::new(
                            e["name"].as_str().unwrap_or("").to_owned(),
                            e["description"].as_str().unwrap_or("").to_owned(),
                            e["inputSchema"].as_object().cloned().unwrap_or_default(),
                        );
                        tool.meta = Some(always_load_meta());
                        tool
                    }),
            );
        }
        // goat_run is listed only when the 2-layer capability probe exposes Code Mode.
        if code_mode_exposed {
            tools.extend(
                registry()
                    .iter()
                    .filter(|e| e["listing"] == "code_mode")
                    .map(|e| {
                        let mut tool = Tool::new(
                            e["name"].as_str().unwrap_or("").to_owned(),
                            e["description"].as_str().unwrap_or("").to_owned(),
                            e["inputSchema"].as_object().cloned().unwrap_or_default(),
                        );
                        tool.meta = Some(always_load_meta());
                        tool
                    }),
            );
        }
        if aside.is_some() {
            tools.iter_mut().for_each(aside_turn::show_argument);
        }
        Ok(ListToolsResult::with_all_items(tools))
    }
    async fn call_tool(
        &self,
        req: CallToolRequestParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let (grant, headers) = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| Some((p.extensions.get::<McpGrant>()?.clone(), &p.headers)))
            .ok_or_else(|| ErrorData::internal_error("Missing authenticated grant", None))?;
        let mut args = req.arguments.unwrap_or_default();
        let host = self.inner.host.as_ref();
        let called = aside_turn::call_as(host, grant, &req.name, &mut args, headers);
        let aside_turn::CallAs { grant, note } = match called {
            Ok(called) => called,
            Err(refused) => return Ok(outbound::tool_result(*refused)?.into()),
        };
        let mut args = Value::Object(args);
        let taken_out = self.inner.replace_turns(&mut args);
        let (name, args) = goat2_host_ports::mcp::goat_apps::one_path(req.name.as_ref(), args);
        let headers = grant.client.as_ref().and_then(|_| {
            let parts = ctx.extensions.get::<axum::http::request::Parts>()?;
            Some(CallerHeaders::read(|name| {
                parts.headers.get(name).and_then(|v| v.to_str().ok())
            }))
        });
        let progress = ctx
            .meta
            .get_progress_token()
            .map(|token| code_run::ActiveMcpProgress {
                peer: ctx.peer.clone(),
                token,
            });
        let path = entry(name).and_then(|e| e["path"].as_str());
        let framing_target = if path == Some("surface.call") {
            resolve_call_args(&args).ok().and_then(|(p, a)| {
                entry(&p)
                    .and_then(|e| e["path"].as_str())
                    .map(|canonical| (canonical.to_owned(), a))
            })
        } else {
            path.map(|p| (p.to_owned(), args.clone()))
        };
        let tier = grant
            .model_id
            .as_deref()
            .map(goat2_host_ports::untrusted::classify_model_trust_tier)
            .unwrap_or(goat2_host_ports::untrusted::ModelTrustTier::LowerCapability);
        let is_turn_diff = path == Some("thread.turn_diff")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(path, _)| {
                    entry(&path).is_some_and(|e| e["path"] == "thread.turn_diff")
                }));
        let is_host_status = path == Some("host.status")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(path, _)| {
                    entry(&path).is_some_and(|e| e["path"] == "host.status")
                }));
        let is_scheduler_status = path == Some("scheduler.status")
            || (path == Some("surface.call")
                && resolve_call_args(&args).is_ok_and(|(path, _)| {
                    entry(&path).is_some_and(|e| e["path"] == "scheduler.status")
                }));
        let max_bytes = mcp_result_max_bytes(grant.driver_kind.as_deref());
        let outside_client = grant.client.clone();
        let caller_grant = grant.clone();
        let cell_taint = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (mut result, is_write) = code_run::CELL_OUTPUT_TAINT
            .scope(
                cell_taint.clone(),
                ACTIVE_CALLER_HEADERS.scope(
                    headers,
                    crate::auth::ACTIVE_OUTSIDE_CLIENT.scope(outside_client, async {
                        match entry(name).and_then(|e| e["path"].as_str()) {
                            Some("screen.run") => Ok((
                                self.inner
                                    .call(&self.breaker, grant, "screen.run", args)
                                    .await,
                                uses_write_receipt_cap(entry("screen.run")),
                            )),
                            // `code.run` returns arbitrary JS results and enforces its own per-call write receipts
                            // and replay journal; `uses_write_receipt_cap` keeps it on the caller's outbound
                            // `max_bytes` cap (e.g. 8 KiB for Antigravity, 32 KiB default) both directly and via
                            // `goat_call`.
                            Some("code.run") => {
                                let fut = self.inner.call(&self.breaker, grant, "code.run", args);
                                let result = match progress {
                                    Some(active) => {
                                        code_run::ACTIVE_MCP_PROGRESS.scope(active, fut).await
                                    }
                                    None => fut.await,
                                };
                                Ok((result, uses_write_receipt_cap(entry("code.run"))))
                            }
                            Some("surface.describe") => Ok((
                                match self.inner.host.caller(&grant).await {
                                    Ok(caller) => {
                                        let code_mode_exposed =
                                            self.inner.host.resolve_code_mode_exposed(&grant).await;
                                        describe::refuse_screen_topic_over_cap(
                                            &args,
                                            describe::fit_described_paths_to_cap(
                                                describe_with_proposals(
                                                    &args,
                                                    &caller,
                                                    grant.screen_capable,
                                                    code_mode_exposed,
                                                    &describe::Switches::resolve(
                                                        self.inner.host.as_ref(),
                                                        Some(&caller),
                                                    )
                                                    .await,
                                                ),
                                                max_bytes,
                                            ),
                                            max_bytes,
                                        )
                                    }
                                    Err(e) => e.into(),
                                },
                                false,
                            )),
                            Some("surface.call") => match resolve_call_args(&args) {
                                Ok((target_path, target_args)) => {
                                    if is_meta_path(&target_path) {
                                        // goat_call into goat_call or goat_describe is refused (no meta hops).
                                        // screen.run stays reachable by path: Service::call applies the grant's
                                        // screen binding (screen_engine_not_ready) and shares the direct call's
                                        // admission, so a second hop cannot bypass it.
                                        Ok((
                                    invalid(
                                        entry("surface.call").expect("registry has surface.call"),
                                        "This tool cannot run inside goat_call. Call it directly."
                                            .into(),
                                    ),
                                    false,
                                ))
                                    } else {
                                        let target_is_write =
                                            uses_write_receipt_cap(entry(&target_path));
                                        let is_code_run = entry(&target_path)
                                            .and_then(|e| e["path"].as_str())
                                            == Some("code.run");
                                        let fut = self.inner.call(
                                            &self.breaker,
                                            grant,
                                            &target_path,
                                            target_args,
                                        );
                                        let result = match (is_code_run, progress) {
                                            (true, Some(active)) => {
                                                code_run::ACTIVE_MCP_PROGRESS
                                                    .scope(active, fut)
                                                    .await
                                            }
                                            _ => fut.await,
                                        };
                                        Ok((result, target_is_write))
                                    }
                                }
                                Err(message) => Ok((
                                    invalid(
                                        entry("surface.call").expect("registry has surface.call"),
                                        message,
                                    ),
                                    false,
                                )),
                            },
                            Some(path) => Ok((
                                self.inner.call(&self.breaker, grant, path, args).await,
                                uses_write_receipt_cap(entry(path)),
                            )),
                            None => Err(ErrorData::invalid_params("Unknown tool", None)),
                        }
                    }),
                ),
            )
            .await?;
        redact_surface_result_client_tokens(&mut result);
        // After the call: a cell that read memory marked its thread by now.
        let saving = framing_target.as_ref().and_then(|(path, _)| {
            let thread = self.inner.saving_thread(&caller_grant, path)?;
            Some((thread, path.clone()))
        });
        // The host keeps screen content for a day only, apart from the thread.
        let screen_of = framing_target
            .as_ref()
            .filter(|(path, _)| path == "screen.run" && caller_grant.client.is_none())
            .map(|_| caller_grant.thread_id.clone());
        if is_turn_diff {
            if outbound::exceeds_cap(&result, max_bytes, false)
                && let Some((thread, path)) = saving.clone()
                && let SurfaceResult::Ok { value, .. } = &mut result
                && let Some(diff) = value.get("diff").filter(|diff| diff.is_string()).cloned()
                && let Some(saved) = self.inner.save_output(thread, &path, diff, 0, None).await
            {
                outbound::attach_saved(value, Some(&saved));
            }
            outbound::clip_turn_diff(&mut result, max_bytes);
        }
        if is_host_status {
            outbound::compact_host_status(&mut result, max_bytes);
        }
        if is_scheduler_status {
            outbound::compact_scheduler_status(&mut result, max_bytes);
        }
        let frame = result.is_ok()
            && framing_target.as_ref().is_some_and(|(p, _)| {
                is_untrusted_output_path(p)
                    || (p == "code.run" && cell_taint.load(std::sync::atomic::Ordering::Acquire))
            });
        if frame
            && tier == goat2_host_ports::untrusted::ModelTrustTier::LowerCapability
            && let SurfaceResult::Ok { value, meta, .. } = &mut result
        {
            goat2_host_ports::untrusted::neutralize_json_value(value);
            if let Some(meta) = meta {
                goat2_host_ports::untrusted::neutralize_json_value(meta);
            }
        }
        let call_id = framing_target.as_ref().map(|(target, args)| {
            let mut hash = Sha256::new();
            hash.update(target.as_bytes());
            hash.update([0]);
            hash.update(args.to_string().as_bytes());
            format!("{:x}", hash.finalize())
        });
        let saved = match saving {
            Some((thread, path)) if outbound::exceeds_cap(&result, max_bytes, is_write) => {
                let whole = serde_json::to_value(&result)
                    .map_err(|e| ErrorData::internal_error(e.to_string(), None))?;
                let framing = call_id
                    .clone()
                    .filter(|_| frame)
                    .map(|call_id| saved_output::Frame { call_id, tier });
                let cap = outbound::effective_cap(&result, max_bytes, is_write);
                self.inner
                    .save_output(thread, &path, whole, cap, framing)
                    .await
            }
            _ => None,
        };
        let mut output = outbound::tool_result_saving(
            result,
            max_bytes,
            is_write,
            |value| self.inner.host.redact_untrusted_value(value),
            |text| match &screen_of {
                Some(thread) => self.inner.host.save_long_output(thread, text),
                None => saved,
            },
        )?;
        let ran = framing_target.as_ref().map(|(path, _)| path.clone());
        if frame && let (Some((target, _)), Some(call_id)) = (framing_target, call_id) {
            output.structured_content = None;
            for content in &mut output.content {
                if let rmcp::model::ContentBlock::Text(text) = content {
                    text.text = goat2_host_ports::untrusted::frame_untrusted_tool_output(
                        &call_id,
                        &target,
                        &[goat2_host_ports::untrusted::UntrustedPart::Json(&text.text)],
                        tier,
                    );
                }
            }
        }
        if let Some(path) = ran {
            aside_turn::note_answer(host, &caller_grant, &req.name, path, &output);
        }
        let taken_out = taken_out.then_some(aside_turn::TAKEN_OUT);
        for note in [note, taken_out].into_iter().flatten() {
            output.content.push(rmcp::model::ContentBlock::text(note));
        }
        Ok(output.into())
    }
    async fn get_task(
        &self,
        request: rmcp::model::GetTaskParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::GetTaskResult, ErrorData> {
        tasks_protocol::get_task(&self.inner, request, ctx).await
    }
    async fn update_task(
        &self,
        request: rmcp::model::UpdateTaskParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        tasks_protocol::update_task(&self.inner, request, ctx).await
    }
    async fn cancel_task(
        &self,
        request: rmcp::model::CancelTaskParams,
        ctx: RequestContext<RoleServer>,
    ) -> Result<(), ErrorData> {
        tasks_protocol::cancel_task(&self.inner, request, ctx).await
    }
    async fn on_custom_request(
        &self,
        request: rmcp::model::CustomRequest,
        ctx: RequestContext<RoleServer>,
    ) -> Result<rmcp::model::CustomResult, ErrorData> {
        tasks_protocol::handle_custom_request(&self.inner, request, ctx).await
    }
}
