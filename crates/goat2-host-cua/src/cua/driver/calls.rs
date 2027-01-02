//! Tool calls on a [CuaDriver]: typed calls, raw calls, envelopes and the reply they build.

use super::*;
use crate::cua::windows_hosted::{
    CORE_WINDOW_REATTACH_TIMEOUT, check_windows_for_tool,
    verify_restored_frame_windows_cancellable, windows_of_call, windows_stay_bound,
};

/// The refusal for a frame window that no longer shows the app it was bound as. Nothing of it is returned.
fn frame_window_changed() -> EnvelopeReply {
    let message = "This window no longer shows the app it was bound as; bind the window again.";
    EnvelopeReply {
        envelope: serde_json::json!({
            "status": "not_started",
            "result": {
                "isError": true,
                "content": [{"type": "text", "text": message}],
                "structuredContent": {"refused": "unsupported", "detail": "frame_window_changed", "message": message},
            },
        }),
        images: Vec::new(),
    }
}

/// Arguments that tell the driver a person made this input. Agents choose arguments too, so every
/// call loses these on its way out, except [CuaDriver::call_person_input].
const PERSON_MARKS: [&str; 3] = ["owner_input", "ownerInput", "_input_origin"];

fn drop_person_marks(args: &mut Value) {
    match args {
        Value::Object(fields) => {
            fields.retain(|name, _| !PERSON_MARKS.contains(&name.as_str()));
            fields.values_mut().for_each(drop_person_marks);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_person_marks),
        _ => {}
    }
}

/// On whose behalf a call goes out, beyond what the capability manifest allows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CallFor {
    Agent,
    Person,
    SecretFill,
}

impl CuaDriver {
    /// Makes sure a call that is not a person's does not look like one. The embedded driver keeps
    /// the last origin for a session and hides the agent cursor after a person's input, so it is
    /// told when an agent acts again. A window read says nothing: the live pictures and the size check
    /// during a person's control must not bring the cursor back.
    fn mark_as_agent(&self, tool: &str, args: &mut Value) {
        drop_person_marks(args);
        if !cfg!(target_os = "macos")
            && tool != "get_window_state"
            && matches!(self.backend, DriverBackend::EmbeddedDaemon(_))
            && let Some(fields) = args.as_object_mut()
        {
            fields.insert("_input_origin".into(), "agent".into());
        }
    }

    /// One typed call: the contract's tool name, input validation and output record.
    pub async fn call<I: ToolInput, O: ToolOutput>(&self, input: &I) -> Result<O, CuaError> {
        input.validate().map_err(|reason| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason,
        })?;
        let args = serde_json::to_value(input).map_err(|e| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason: e.to_string(),
        })?;
        self.call_raw(I::TOOL_NAME, args).await?.typed()
    }

    /// [CuaDriver::call] that also returns the answer's images (get_window_state with
    /// `include_screenshot`, zoom): the typed record and the pictures it describes.
    pub async fn call_with_images<I: ToolInput, O: ToolOutput>(
        &self,
        input: &I,
    ) -> Result<(O, Vec<ToolImage>), CuaError> {
        input.validate().map_err(|reason| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason,
        })?;
        let args = serde_json::to_value(input).map_err(|e| CuaError::Invalid {
            tool: I::TOOL_NAME.into(),
            reason: e.to_string(),
        })?;
        let mut reply = self.call_raw(I::TOOL_NAME, args).await?;
        let images = std::mem::take(&mut reply.images);
        Ok((reply.typed()?, images))
    }

    /// A tool outside the contract's typed slice (`check_permissions`, `launch_app`, ...).
    /// Refused here, before anything is sent, when the manifest does not allow it.
    pub async fn call_raw(&self, tool: &str, mut args: Value) -> Result<ToolReply, CuaError> {
        self.mark_as_agent(tool, &mut args);
        let flags = self.mcp_flags();
        if !flags.allows_tool(tool, &args) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        let wire_tool = tool_names::wire_name(self.tool_set(), tool);
        if manifest::is_host_only_tool(tool) || !self.manifest_allows_tool(wire_tool) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        if tool == "menu_bar_extras" && !is_menu_bar_extras_read_only(&args) {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        }
        let Ok(restoring_frames) = check_windows_for_tool(tool, &windows_of_call(&args)) else {
            return Err(CuaError::NotAllowed { tool: tool.into() });
        };
        let Value::Object(mut arguments) = args else {
            return Err(CuaError::Invalid {
                tool: tool.into(),
                reason: "arguments must be a JSON object".into(),
            });
        };
        if flags.compact && tool == "get_window_state" {
            arguments
                .entry("compact_tree".to_owned())
                .or_insert(Value::Bool(true));
            arguments.insert("full_output".to_owned(), Value::Bool(false));
        }
        let arguments = tool_names::wire_args(self.tool_set(), tool, arguments);
        let reply = match &self.backend {
            DriverBackend::McpStdio(client) => {
                let params =
                    CallToolRequestParams::new(wire_tool.to_owned()).with_arguments(arguments);
                let result =
                    match tokio::time::timeout(CALL_TIMEOUT, client.call_tool(params)).await {
                        Ok(Ok(result)) => result,
                        Ok(Err(e)) => {
                            return Err(CuaError::Unverifiable {
                                tool: tool.into(),
                                reason: e.to_string(),
                            });
                        }
                        Err(_) => {
                            return Err(CuaError::Unverifiable {
                                tool: tool.into(),
                                reason: format!("no answer within {}s", CALL_TIMEOUT.as_secs()),
                            });
                        }
                    };
                let content = serde_json::to_value(&result.content).unwrap_or(Value::Null);
                reply_from_parts(
                    tool,
                    content,
                    result.structured_content,
                    result.is_error == Some(true),
                )
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                let session_id = arguments
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| HOST_CURSOR_SESSION.to_owned());
                let req = DaemonRequest {
                    method: "call".into(),
                    name: Some(wire_tool.to_owned()),
                    args: Some(Value::Object(arguments)),
                    session_id: Some(session_id),
                    observation_origin: Some(DaemonObservationOrigin::Direct),
                };
                let deadline = tokio::time::Instant::now() + CALL_TIMEOUT;
                let mut abort_rx = self.abort_rx.clone();
                let mut eof_rx = daemon.eof_rx.clone();
                let resp = daemon_exchange_cancellable(
                    &daemon.endpoint,
                    &req,
                    deadline,
                    &mut abort_rx,
                    &mut eof_rx,
                )
                .await
                .map_err(|err| match err {
                    DaemonExchangeError::TimedOut => CuaError::Unverifiable {
                        tool: tool.into(),
                        reason: format!("no answer within {}s", CALL_TIMEOUT.as_secs()),
                    },
                    DaemonExchangeError::Aborted => CuaError::Unverifiable {
                        tool: tool.into(),
                        reason: "driver stopped".into(),
                    },
                    DaemonExchangeError::Transport(reason)
                    | DaemonExchangeError::Protocol(reason) => CuaError::Unverifiable {
                        tool: tool.into(),
                        reason,
                    },
                })?;
                if !resp.ok {
                    return Err(CuaError::Tool {
                        tool: tool.into(),
                        code: None,
                        message: resp.error.unwrap_or_else(|| "daemon call failed".into()),
                        structured: None,
                    });
                }
                let result = resp.result.unwrap_or(Value::Null);
                let content = result.get("content").cloned().unwrap_or(Value::Null);
                let structured = result.get("structuredContent").cloned();
                let is_error = result.get("isError").and_then(Value::as_bool) == Some(true);
                reply_from_parts(tool, content, structured, is_error)
            }
        }?;
        let restore_succeeded = reply.structured.as_ref().is_none_or(|structured| {
            structured.get("effect").and_then(Value::as_str) != Some("refused")
                && structured.get("status").and_then(Value::as_str) != Some("refused")
        });
        if !restoring_frames.is_empty() && restore_succeeded {
            let mut abort_rx = self.abort_rx.clone();
            match verify_restored_frame_windows_cancellable(
                &restoring_frames,
                tokio::time::Instant::now() + CORE_WINDOW_REATTACH_TIMEOUT,
                &mut abort_rx,
            )
            .await
            {
                Some(true) => {}
                Some(false) => return Err(CuaError::NotAllowed { tool: tool.into() }),
                None => {
                    return Err(CuaError::Unverifiable {
                        tool: tool.into(),
                        reason: "driver stopped".into(),
                    });
                }
            }
        }
        Ok(reply)
    }
}

impl CuaDriver {
    /// One call answered as a structured driver envelope; never an Err: every outcome is an
    /// envelope the engine classifies consistently.
    pub async fn call_envelope(
        &self,
        tool: &str,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        if tool != "get_window_state" {
            let listed = matches!(tool, "list_windows" | "launch_app").then(|| args.clone());
            let reply = self
                .call_envelope_inner(tool, args, deadline, CallFor::Agent)
                .await;
            if let Some(asked) = listed {
                self.window_privacy.note_list(tool, &asked, &reply.envelope);
            }
            return reply;
        }
        self.window_privacy.read_starts(&args);
        let asked = args.clone();
        let reply = if args.get(tree_diff::PARAM).is_none() {
            self.read_window(args, deadline).await
        } else {
            self.read_window_difference(args, deadline).await
        };
        // The window can have gone to another app while the driver read it. Nothing of that read is kept.
        if !windows_stay_bound(&windows_of_call(&asked)) {
            return frame_window_changed();
        }
        self.window_privacy.note_read(&asked, &reply.envelope);
        reply
    }

    /// One input of the person who controls the app in live view, after the control gates.
    pub(crate) async fn call_person_input(
        &self,
        tool: &str,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        self.call_envelope_inner(tool, args, deadline, CallFor::Person)
            .await
    }

    /// A window read that asks for a tree difference (tree_diff.rs).
    async fn read_window_difference(
        &self,
        mut args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        let supported = self.probe_capabilities().await.ax_dsl_diff;
        let asked = args.as_object().cloned().unwrap_or_default();
        if !supported && let Some(request) = args.as_object_mut() {
            request.remove(tree_diff::PARAM);
        }
        let mut reply = self.read_window(args, deadline).await;
        let state = reply
            .envelope
            .pointer_mut("/result/structuredContent")
            .and_then(Value::as_object_mut);
        if let Some(state) = state {
            if supported {
                tree_diff::check(&asked, state);
            } else {
                tree_diff::refuse(state, tree_diff::UNSUPPORTED);
            }
        }
        reply
    }

    /// A window read that may get its picture through the daemon's frame file. The caller always gets the ordinary one,
    /// so every privacy check that follows sees what it always saw.
    async fn read_window(&self, args: Value, deadline: tokio::time::Instant) -> EnvelopeReply {
        const TOOL: &str = "get_window_state";
        if let DriverBackend::EmbeddedDaemon(daemon) = &self.backend
            && let Some(asked) = daemon.reads.ask(&args)
        {
            let reply = self
                .call_envelope_inner(TOOL, asked, deadline, CallFor::Agent)
                .await;
            if let Some(reply) = daemon.reads.expand(reply) {
                return reply;
            }
        }
        self.call_envelope_inner(TOOL, args, deadline, CallFor::Agent)
            .await
    }

    /// Host-only secret-typing RPC (`type_secret`, `GC-3`): the one path that may send a
    /// `manifest::HOST_ONLY_TOOLS` entry, and only when `host_authority` is present (`>= 32`
    /// chars). Never clones or forwards secret arguments into `mark_unverified`.
    pub(crate) async fn call_host_type_secret(
        &self,
        args: Value,
        deadline: tokio::time::Instant,
    ) -> EnvelopeReply {
        if self.mcp_flags().read_only {
            return EnvelopeReply {
                envelope: serde_json::json!({
                    "status": "not_started",
                    "result": {
                        "isError": true,
                        "content": [{"type": "text", "text": "type_secret is refused in --read-only mode; nothing was sent."}],
                        "structuredContent": {"dispatched": false, "effect": "refused", "code": "read_only_mode"},
                    },
                }),
                images: Vec::new(),
            };
        }
        let valid_authority = args
            .get("host_authority")
            .and_then(Value::as_str)
            .is_some_and(|k| k.len() >= 32);
        if !valid_authority {
            return EnvelopeReply {
                envelope: serde_json::json!({
                    "status": "not_started",
                    "result": {
                        "isError": true,
                        "content": [{"type": "text", "text": "type_secret requires host authority"}],
                        "structuredContent": {"dispatched": false, "effect": "refused", "code": "type_secret_host_only"},
                    },
                }),
                images: Vec::new(),
            };
        }
        self.call_envelope_inner("type_secret", args, deadline, CallFor::SecretFill)
            .await
    }

    /// Whether the window's app hangs, or None when the person stopped the driver meanwhile. On the heap, because every
    /// driver call waits here, and the futures around it nest so deep that a larger one can fill a thread's stack.
    pub(crate) fn hung_unless_stopped(
        &self,
        window_id: u64,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn Future<Output = Option<bool>> + Send>> {
        let mut abort_rx = self.abort_rx.clone();
        Box::pin(async move {
            tokio::select! {
                biased;
                _ = abort_rx.wait_for(|stopped| *stopped) => None,
                hung = window_liveness::is_hung(window_id, deadline) => Some(hung),
            }
        })
    }

    async fn call_envelope_inner(
        &self,
        tool: &str,
        mut args: Value,
        deadline: tokio::time::Instant,
        call_for: CallFor,
    ) -> EnvelopeReply {
        use base64::Engine as _;
        if call_for != CallFor::Person {
            self.mark_as_agent(tool, &mut args);
        }
        let host_only_type_secret = call_for == CallFor::SecretFill;
        let refused = |detail: &str, message: String| EnvelopeReply {
            envelope: serde_json::json!({
                "status": "not_started",
                "result": {
                    "isError": true,
                    "content": [{"type": "text", "text": message}],
                    "structuredContent": {"refused": "unsupported", "detail": detail, "message": message},
                },
            }),
            images: Vec::new(),
        };
        let flags = self.mcp_flags();
        if !flags.allows_tool(tool, &args) {
            let message =
                format!("{tool} is refused while --read-only mode is active; nothing was sent.");
            return EnvelopeReply {
                envelope: serde_json::json!({
                    "status": "not_started",
                    "result": {
                        "isError": true,
                        "content": [{"type": "text", "text": message}],
                        "structuredContent": {
                            "dispatched": false,
                            "effect": "refused",
                            "code": "read_only_mode",
                            "refused": "read_only_mode",
                            "detail": "read_only_mode",
                            "message": message,
                        },
                    },
                }),
                images: Vec::new(),
            };
        }
        let wire_tool = tool_names::wire_name(self.tool_set(), tool);
        if !host_only_type_secret
            && (manifest::is_host_only_tool(tool)
                || !(self.manifest_allows_tool(wire_tool) || self.helper_answers(tool)))
        {
            return refused(
                "outside_manifest",
                format!("{tool} is not in GOAT's capability manifest; nothing was sent."),
            );
        }
        if tool == "menu_bar_extras" && !is_menu_bar_extras_read_only(&args) {
            return refused(
                "outside_manifest",
                "menu_bar_extras is restricted to read-only system/list operations; nothing was sent."
                    .to_owned(),
            );
        }
        let sent_args = (!host_only_type_secret).then(|| args.clone());
        let named_windows = windows_of_call(&args);
        let window = window_liveness::target_of(tool, &args);
        let Value::Object(mut arguments) = args else {
            return refused(
                "invalid_target",
                format!("{tool} arguments must be a JSON object; nothing was sent."),
            );
        };
        if flags.compact && tool == "get_window_state" {
            arguments
                .entry("compact_tree".to_owned())
                .or_insert(Value::Bool(true));
            arguments.insert("full_output".to_owned(), Value::Bool(false));
        }
        let arguments = tool_names::wire_args(self.tool_set(), tool, arguments);
        let lost = |reason: String, transport_lost: bool, timed_out: bool| EnvelopeReply {
            envelope: serde_json::json!({
                "status": "unknown_outcome",
                "error": {
                    "code": -32000,
                    "message": reason,
                    "transportLost": transport_lost,
                    "timedOut": timed_out,
                },
            }),
            images: Vec::new(),
        };
        let mut abort_rx = self.abort_rx.clone();
        if *abort_rx.borrow() {
            return lost(format!("{tool}: driver stopped"), true, false);
        }
        if let Some(window_id) = window {
            match self.hung_unless_stopped(window_id, deadline).await {
                None => return lost(format!("{tool}: stopped by person"), true, false),
                Some(false) => {}
                Some(true) => {
                    return EnvelopeReply {
                        envelope: window_liveness::refusal(),
                        images: Vec::new(),
                    };
                }
            }
        }
        // Last, because the wait above is long enough for Windows to give the window to another app.
        let Ok(restoring_frames) = check_windows_for_tool(tool, &named_windows) else {
            return frame_window_changed();
        };

        let (content, structured_content, is_error) = match &self.backend {
            DriverBackend::McpStdio(client) => {
                let params =
                    CallToolRequestParams::new(wire_tool.to_owned()).with_arguments(arguments);
                #[cfg(target_os = "macos")]
                let mut eof_rx = self
                    .child_lifecycle
                    .as_ref()
                    .map(|lifecycle| lifecycle.subscribe_transport_eof());
                #[cfg(not(target_os = "macos"))]
                let mut eof_rx = self.transport_eof.clone();
                if eof_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
                    return lost(format!("{tool}: driver stdout closed"), true, false);
                }
                let call_fut = client.call_tool(params);
                let wait_eof = async {
                    if let Some(rx) = eof_rx.as_mut() {
                        let _ = rx.wait_for(|closed| *closed).await;
                        return;
                    }
                    std::future::pending::<()>().await;
                };
                let result = tokio::select! {
                    biased;
                    _ = abort_rx.wait_for(|stopped| *stopped) => {
                        return lost(format!("{tool}: stopped by person"), true, false);
                    }
                    _ = wait_eof => {
                        return lost(format!("{tool}: driver stdout closed"), true, false);
                    }
                    timed = tokio::time::timeout_at(deadline, call_fut) => {
                        match timed {
                            Ok(Ok(result)) => result,
                            Ok(Err(rmcp::ServiceError::McpError(ref error)))
                                if let Some(data) = &error.data
                                && let Some(code) = input_safety_code([
                                    data["code"].as_str(), data["refusal"]["code"].as_str(),
                                ]) => {
                                // Keep the unknown outcome, without copying raw RPC data or input.
                                let mut reply = lost(format!("{tool}: driver refused input"), false, false);
                                reply.envelope["error"]["data"] = serde_json::json!({"code":code});
                                return reply;
                            }
                            Ok(Err(e)) => {
                                let transport_lost = matches!(
                                    &e,
                                    rmcp::ServiceError::TransportClosed
                                        | rmcp::ServiceError::TransportSend(_)
                                        | rmcp::ServiceError::Cancelled { .. }
                                ) || self.is_connection_lost();
                                return lost(
                                    format!("{tool}: no answer from the driver ({e})"),
                                    transport_lost,
                                    false,
                                );
                            }
                            Err(_) => {
                                let transport_lost = self.is_connection_lost();
                                return lost(
                                    format!("{tool}: no answer before the call's deadline"),
                                    transport_lost,
                                    true,
                                );
                            }
                        }
                    }
                };
                (
                    serde_json::to_value(&result.content).unwrap_or(Value::Null),
                    result.structured_content,
                    result.is_error == Some(true),
                )
            }
            DriverBackend::EmbeddedDaemon(daemon) => {
                let session_id = arguments
                    .get("session")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| HOST_CURSOR_SESSION.to_owned());
                let req = DaemonRequest {
                    method: "call".into(),
                    name: Some(wire_tool.to_owned()),
                    args: Some(Value::Object(arguments)),
                    session_id: Some(session_id),
                    observation_origin: Some(DaemonObservationOrigin::Direct),
                };
                let mut eof_rx = daemon.eof_rx.clone();
                if *eof_rx.borrow() {
                    return lost(format!("{tool}: embedded daemon closed"), true, false);
                }
                let exchanged = if window_reads::is_control_tool(wire_tool) {
                    daemon
                        .exchange_control(&req, deadline, &mut abort_rx, &mut eof_rx)
                        .await
                } else {
                    daemon_exchange_cancellable(
                        &daemon.endpoint,
                        &req,
                        deadline,
                        &mut abort_rx,
                        &mut eof_rx,
                    )
                    .await
                };
                let resp = match exchanged {
                    Ok(resp) => resp,
                    Err(DaemonExchangeError::Aborted) => {
                        return lost(format!("{tool}: stopped by person"), true, false);
                    }
                    Err(DaemonExchangeError::TimedOut) => {
                        return lost(
                            format!("{tool}: no answer before the call's deadline"),
                            self.is_connection_lost(),
                            true,
                        );
                    }
                    Err(DaemonExchangeError::Transport(reason)) => {
                        return lost(
                            format!("{tool}: no answer from the driver ({reason})"),
                            true,
                            false,
                        );
                    }
                    Err(DaemonExchangeError::Protocol(reason)) => {
                        return lost(
                            format!("{tool}: invalid daemon reply ({reason})"),
                            self.is_connection_lost(),
                            false,
                        );
                    }
                };
                if !resp.ok {
                    let message = resp.error.unwrap_or_else(|| "daemon call failed".into());
                    let body = serde_json::json!({
                        "content": [{"type": "text", "text": message}],
                        "isError": true,
                    });
                    return EnvelopeReply {
                        envelope: crate::cua::driver_outcome::mark_unverified(
                            Some(tool),
                            serde_json::json!({"status": "settled", "result": body}),
                            sent_args.as_ref(),
                        ),
                        images: Vec::new(),
                    };
                }
                let result = resp.result.unwrap_or(Value::Null);
                (
                    result.get("content").cloned().unwrap_or(Value::Null),
                    result.get("structuredContent").cloned(),
                    result.get("isError").and_then(Value::as_bool) == Some(true),
                )
            }
        };
        let mut texts = Vec::new();
        let mut images = Vec::new();
        for item in content.as_array().into_iter().flatten() {
            match item.get("type").and_then(Value::as_str) {
                Some("image") => {
                    let (Some(mime), Some(data)) = (
                        item.get("mimeType").and_then(Value::as_str),
                        item.get("data").and_then(Value::as_str),
                    ) else {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": "GOAT withheld a screenshot from this result: its image fields are missing.",
                        }));
                        continue;
                    };
                    if let Some(reason) = withheld_screenshot_reason(mime, data) {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": format!("GOAT withheld a screenshot from this result: {reason}."),
                        }));
                        continue;
                    }
                    let size = base64::engine::general_purpose::STANDARD.decode(data).ok();
                    let Some(mut bytes) = size else {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": "GOAT withheld a screenshot from this result: its image header is incomplete.",
                        }));
                        continue;
                    };
                    let mut data_base64 = data.to_owned();
                    let normalized =
                        crate::cua::desktop::windows_confine::normalize_legacy_gdi_alpha(
                            &mut bytes,
                        ) || crate::cua::desktop::windows_confine::normalize_png_gdi_alpha(
                            &mut bytes,
                        ) || (mime.to_ascii_lowercase().contains("bgra")
                            && crate::cua::desktop::windows_confine::normalize_bgra_alpha(
                                &mut bytes,
                            ));
                    if normalized {
                        data_base64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    }
                    if let Some((width, height)) = image_size(&bytes)
                        .or_else(|| crate::cua::desktop::windows_confine::legacy_gdi_size(&bytes))
                    {
                        images.push(SizedImage {
                            mime_type: mime.to_owned(),
                            data_base64,
                            width,
                            height,
                        });
                    } else {
                        texts.push(serde_json::json!({
                            "type": "text",
                            "text": "GOAT withheld a screenshot from this result: its image header is incomplete.",
                        }));
                    }
                }
                _ => texts.push(item.clone()),
            }
        }
        let mut body = serde_json::Map::new();
        body.insert("content".into(), Value::Array(texts));
        if let Some(mut structured) = structured_content {
            // Before mark_unverified: its possibleCommit mark is sticky.
            normalize_reply(&mut structured);
            if let Some(map) = structured.as_object_mut() {
                crate::cua::desktop::windows_confine::strip_silent_foreground_promotion(map);
            }
            body.insert("structuredContent".into(), structured);
        }
        body.insert("isError".into(), Value::Bool(is_error));
        // Mark unverified replies: an input error that may have acted becomes effect
        // "unverifiable", so it reads back as unknown_outcome.
        let mut envelope = crate::cua::driver_outcome::mark_unverified(
            Some(tool),
            serde_json::json!({"status": "settled", "result": body}),
            sent_args.as_ref(),
        );
        let holder = if cfg!(target_os = "macos") {
            Some(if self.helper.is_some() {
                AutomationHolder::Helper
            } else {
                AutomationHolder::App
            })
        } else {
            None
        };
        let arg_bundle = sent_args.as_ref().and_then(|sa| {
            sa.get("bundle_id")
                .or_else(|| sa.get("bundleId"))
                .or_else(|| sa.get("app"))
                .and_then(Value::as_str)
        });
        type_automation_refusal(&mut envelope, holder, arg_bundle);
        type_manifest_refusal(&mut envelope);
        let restore_succeeded = !is_error
            && envelope.get("status").and_then(Value::as_str) == Some("settled")
            && envelope
                .pointer("/result/structuredContent/effect")
                .and_then(Value::as_str)
                != Some("refused")
            && envelope
                .pointer("/result/structuredContent/status")
                .and_then(Value::as_str)
                != Some("refused");
        if !restoring_frames.is_empty() && restore_succeeded {
            match verify_restored_frame_windows_cancellable(
                &restoring_frames,
                deadline,
                &mut abort_rx,
            )
            .await
            {
                Some(true) => {}
                Some(false) => return frame_window_changed(),
                None => return lost(format!("{tool}: stopped by person"), true, false),
            }
        }
        EnvelopeReply { envelope, images }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn owner_privacy_agent_arguments_cannot_opt_into_live_control() {
        let marks = serde_json::json!({"owner_input":true, "ownerInput":true, "_input_origin":"human", "x":1});
        let mut args = serde_json::json!({"steps":[{"args":marks}], "_input_origin":"human"});
        super::drop_person_marks(&mut args);
        assert_eq!(args.to_string(), r#"{"steps":[{"args":{"x":1}}]}"#);
    }
}
