//! JSON-RPC message routing between client stdin/stdout and the managed MCP child process.

use crate::tool_catalog;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::io::{MAX_LINE_BYTES, OversizedMeta, error_reply, has_cursor, id_key};
use super::proxy::{
    ChildEvent, INTERNAL_ERROR, INVALID_REQUEST, Inflight, PROXY_ID_PREFIX, Phase, Proxy, Running,
    SERVER_ID_PREFIX,
};
use super::state::{Cache, load_quarantine_state};

impl Proxy {
    pub(super) fn on_client_too_long(&mut self, meta: OversizedMeta) -> std::io::Result<()> {
        self.last_activity = Instant::now();
        eprintln!("lazy-stdio: client line exceeded {MAX_LINE_BYTES} bytes");
        match meta {
            OversizedMeta::Notification => {}
            OversizedMeta::Request(id) => self.reply_error(
                id,
                INVALID_REQUEST,
                "Message exceeds the 16 MiB message limit.",
            ),
            OversizedMeta::Response(id) => self.on_client_response(
                id,
                error_reply(
                    Value::Null,
                    INVALID_REQUEST,
                    "Client response exceeded the 16 MiB message limit.",
                ),
            ),
            OversizedMeta::Unrecoverable => {
                // A null-id error cannot settle a request or release a pending server call.
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Cannot identify oversized client message.",
                ));
            }
        }
        Ok(())
    }

    pub(super) async fn on_client_line(&mut self, bytes: &[u8]) {
        self.last_activity = Instant::now();
        let Ok(raw) = std::str::from_utf8(bytes) else {
            return;
        };
        let Ok(value) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if let Err(err) = crate::tool_arg_repair::reject_duplicate_keys_in_json(raw) {
            match value {
                Value::Array(items) => {
                    for item in items {
                        if let Some(id) = item.get("id").filter(|v| !v.is_null()).cloned() {
                            self.send_client(&err.answer(id));
                        }
                    }
                }
                other => {
                    if let Some(id) = other.get("id").filter(|v| !v.is_null()).cloned() {
                        self.send_client(&err.answer(id));
                    }
                }
            }
            return;
        }
        match value {
            Value::Array(items) => {
                for item in items {
                    self.on_client_message(item).await;
                }
            }
            other => self.on_client_message(other).await,
        }
    }

    async fn on_client_message(&mut self, msg: Value) {
        let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = msg.get("id").filter(|v| !v.is_null()).cloned();
        match (method, id) {
            (Some(method), Some(id)) => self.on_client_request(method, id, msg).await,
            (Some(method), None) => self.on_client_notification(&method, msg),
            (None, Some(id)) => self.on_client_response(id, msg),
            (None, None) => {}
        }
    }

    async fn on_client_request(&mut self, method: String, id: Value, mut msg: Value) {
        if id.as_str().is_some_and(|s| s.starts_with(PROXY_ID_PREFIX)) {
            return self.reply_error(
                id,
                INVALID_REQUEST,
                "This request id is reserved by GOAT's MCP proxy.",
            );
        }
        if let Some(reason) = self.poisoned.clone() {
            if method == "ping" {
                return self.reply_result(id, json!({}));
            }
            return self.reply_error(id, INTERNAL_ERROR, &reason);
        }
        match method.as_str() {
            "initialize" => {
                if self.negotiated.is_some() || self.pending_client_init.is_some() {
                    return self.reply_error(id, INVALID_REQUEST, "initialize was already sent.");
                }
                let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
                self.client_init = Some(params.clone());
                if self.running.is_none()
                    && self.cache.params.as_ref() == Some(&params)
                    && let Some(init) = self.cache.init.clone()
                {
                    self.negotiated = Some(init.clone());
                    return self.reply_result(id, init);
                }
                if let Some(reason) = self.quarantined.clone() {
                    return self.reply_error(id, INTERNAL_ERROR, &reason);
                }
                if let Some(message) = self.retry_backoff_message() {
                    return self.reply_error(id, INTERNAL_ERROR, &message);
                }
                // No matching cache record: start now and let the client's own handshake reach the server.
                if self.running.is_none()
                    && let Err(message) = self.spawn(true).await
                {
                    return self.reply_error(id, INTERNAL_ERROR, &message);
                }
                self.pending_client_init = Some(id_key(&id));
                self.arm_startup_deadlines();
                self.forward_request(&id, &method, msg);
            }
            "ping" if self.running.is_none() => self.reply_result(id, json!({})),
            "tools/list"
                if self.running.as_ref().is_some_and(|r| {
                    r.package_grace_sent && matches!(r.phase, Phase::Starting { .. })
                }) =>
            {
                self.reply_result(id, json!({ "tools": [] }));
            }
            "tools/list"
                if self.running.is_none()
                    && !has_cursor(&msg)
                    && self.negotiated.is_some()
                    && self.cache.tools.is_some() =>
            {
                let mut tools = self.cache.tools.clone().unwrap_or_default();
                self.served_tools = Some(tools.clone());
                self.shorten(&mut tools, true);
                self.reply_result(id, tools);
            }
            "tools/call" => {
                match self.tools.sanitize_tool_call(&mut msg) {
                    Ok(reports) => {
                        for report in &reports {
                            for event in report.telemetry_events() {
                                eprintln!("lazy-stdio: {event}");
                                self.emit_spool_event(
                                    "tool_args_sanitized",
                                    Some("tools/call"),
                                    None,
                                    event,
                                );
                            }
                        }
                    }
                    Err(err) => {
                        self.send_client(&err.answer(id));
                        return;
                    }
                }
                if self.cfg.short_lists
                    && !self.describe_name_taken
                    && let Some(call) = tool_catalog::describe_call(&msg)
                {
                    return self.describe(id, call).await;
                }
                self.tools.strip_internal(&mut msg);
                // Before the server is started for a call it would refuse.
                match self.tools.check(&msg) {
                    Ok(()) => self.dispatch_request(id, method, msg).await,
                    Err(refusal) => self.send_client(&refusal.answer(id)),
                }
            }
            _ => self.dispatch_request(id, method, msg).await,
        }
    }

    pub(super) async fn dispatch_request(&mut self, id: Value, method: String, msg: Value) {
        if self.running.is_none() && self.quarantined.is_none() {
            let (_, disk_q) =
                load_quarantine_state(self.cfg.cache_path.as_ref(), self.cfg.crash_window, false);
            if let Some(reason) = disk_q {
                self.quarantined = Some(reason);
            }
        }
        if let Some(reason) = self.quarantined.clone() {
            return self.reply_error(id, INTERNAL_ERROR, &reason);
        }
        if self.running.is_none() {
            if let Some(message) = self.retry_backoff_message() {
                return self.reply_error(id, INTERNAL_ERROR, &message);
            }
            let replay = self.client_init.is_some() && self.negotiated.is_some();
            if let Err(message) = self.spawn(!replay).await {
                return self.reply_error(id, INTERNAL_ERROR, &message);
            }
            if replay {
                self.arm_startup_deadlines();
                if let Some(running) = self.running.as_ref() {
                    let generation = running.generation;
                    let params = self.client_init.clone().unwrap_or_else(|| json!({}));
                    self.send_child(&json!({
                        "jsonrpc": "2.0",
                        "id": format!("{PROXY_ID_PREFIX}init:{generation}"),
                        "method": "initialize",
                        "params": params,
                    }));
                }
            }
        }
        let nonblocking_grace = method == "tools/call"
            && self.running.as_ref().is_some_and(|r| {
                r.package_grace_sent
                    && (matches!(r.phase, Phase::Starting { .. })
                        || self.pending_client_init.is_some())
            });
        if nonblocking_grace {
            return self.reply_package_startup_grace(id);
        }
        match self.running.as_mut().map(|r| &mut r.phase) {
            Some(Phase::Starting {
                queue,
                queued_bytes,
            }) => Self::queue_starting_message(queue, queued_bytes, msg),
            Some(Phase::Ready) => self.forward_request(&id, &method, msg),
            None => self.reply_error(
                id,
                INTERNAL_ERROR,
                "The MCP server stopped while it was starting.",
            ),
        }
    }

    pub(super) fn forward_request(&mut self, id: &Value, method: &str, msg: Value) {
        let tools_first_page = method == "tools/list" && !has_cursor(&msg);
        self.inflight.insert(
            id_key(id),
            Inflight {
                tools_first_page,
                lists_tools: method == "tools/list",
                cancelled_at: None,
            },
        );
        if (method == "resources/subscribe" || method == "logging/setLevel")
            && let Some(running) = self.running.as_mut()
        {
            running.pinned = true;
        }
        self.send_child(&msg);
    }

    fn on_client_notification(&mut self, method: &str, msg: Value) {
        match method {
            "notifications/initialized" => {
                self.client_initialized = true;
                let send = self.running.as_ref().is_some_and(|r| {
                    !r.initialized_sent
                        && matches!(r.phase, Phase::Ready)
                        && self.negotiated.is_some()
                });
                if send {
                    if let Some(r) = self.running.as_mut() {
                        r.initialized_sent = true;
                    }
                    self.send_child(&msg);
                }
            }
            "notifications/cancelled" => {
                let Some(key) = msg
                    .get("params")
                    .and_then(|p| p.get("requestId"))
                    .map(id_key)
                else {
                    return;
                };
                self.describes.remove(&key);
                if let Some(Running {
                    phase:
                        Phase::Starting {
                            queue,
                            queued_bytes,
                        },
                    ..
                }) = self.running.as_mut()
                {
                    let before = queue.len();
                    queue.retain(|m| {
                        let keep = m.get("id").map(id_key).as_deref() != Some(key.as_str());
                        if !keep {
                            *queued_bytes = queued_bytes.saturating_sub(m.to_string().len());
                        }
                        keep
                    });
                    if queue.len() != before {
                        return;
                    }
                }
                if let Some(req) = self.inflight.get_mut(&key) {
                    req.cancelled_at.get_or_insert_with(Instant::now);
                    self.send_child(&msg);
                }
            }
            _ => match self.running.as_mut().map(|r| &mut r.phase) {
                Some(Phase::Ready) => self.send_child(&msg),
                Some(Phase::Starting {
                    queue,
                    queued_bytes,
                }) => Self::queue_starting_message(queue, queued_bytes, msg),
                None => {}
            },
        }
    }

    fn on_client_response(&mut self, id: Value, mut msg: Value) {
        let Some(text) = id.as_str() else {
            return;
        };
        let Some(rest) = text.strip_prefix(SERVER_ID_PREFIX) else {
            return;
        };
        let Some((generation, _)) = rest.split_once(':') else {
            return;
        };
        let current = self.running.as_ref().map(|r| r.generation.to_string());
        let Some(original) = self.server_pending.remove(text) else {
            return;
        };
        if current.as_deref() != Some(generation) {
            return;
        }
        msg["id"] = original;
        self.send_child(&msg);
    }

    pub(super) async fn on_child_event(&mut self, generation: u64, event: ChildEvent) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        match event {
            ChildEvent::Eof => self.on_server_gone(generation).await,
            ChildEvent::TooLong(meta) => self.on_child_too_long(generation, meta).await,
            ChildEvent::Line(bytes, _permit) => {
                self.last_activity = Instant::now();
                match serde_json::from_slice::<Value>(&bytes) {
                    Ok(Value::Array(items)) => {
                        for item in items {
                            self.on_child_message(generation, item).await;
                        }
                    }
                    Ok(msg @ Value::Object(_)) => self.on_child_message(generation, msg).await,
                    _ => {}
                }
            }
        }
    }

    async fn on_child_too_long(&mut self, generation: u64, meta: OversizedMeta) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        self.last_activity = Instant::now();
        eprintln!("lazy-stdio: MCP server line exceeded {MAX_LINE_BYTES} bytes");
        let id = match meta {
            OversizedMeta::Notification => return,
            OversizedMeta::Request(id) => {
                self.send_child(&error_reply(
                    id,
                    INVALID_REQUEST,
                    "Message exceeds the 16 MiB message limit.",
                ));
                return;
            }
            OversizedMeta::Unrecoverable => {
                self.fail_running("The MCP server sent a message larger than the 16 MiB limit.")
                    .await;
                return;
            }
            OversizedMeta::Response(id) => id,
        };
        if let Some(text) = id.as_str()
            && let Some(rest) = text.strip_prefix(PROXY_ID_PREFIX)
        {
            if rest == format!("init:{generation}") {
                self.fail_running(
                    "The MCP server's initialize response exceeded the 16 MiB message limit.",
                )
                .await;
            }
            return;
        }
        let key = id_key(&id);
        if self.pending_client_init.as_deref() == Some(key.as_str()) {
            self.fail_running(
                "The MCP server's initialize response exceeded the 16 MiB message limit.",
            )
            .await;
            return;
        }
        if let Some(req) = self.inflight.remove(&key) {
            self.describes.remove(&key);
            if req.cancelled_at.is_none() {
                self.reply_error(
                    id,
                    INTERNAL_ERROR,
                    "The MCP server response exceeded the 16 MiB message limit.",
                );
            }
        }
    }

    async fn on_child_message(&mut self, generation: u64, mut msg: Value) {
        if self.running.as_ref().map(|r| r.generation) != Some(generation) {
            return;
        }
        let method = msg.get("method").and_then(Value::as_str).map(str::to_owned);
        let id = msg.get("id").filter(|v| !v.is_null()).cloned();
        match (method, id) {
            (None, Some(id)) => {
                if let Some(text) = id.as_str()
                    && let Some(rest) = text.strip_prefix(PROXY_ID_PREFIX)
                {
                    if rest == format!("init:{generation}") {
                        return self.on_replayed_init(msg).await;
                    }
                    if rest == format!("tools:{generation}") {
                        return self.on_tools_refresh(msg);
                    }
                    return;
                }
                let key = id_key(&id);
                if self.grace_replied_ids.remove(&key) {
                    self.inflight.remove(&key);
                    return self.on_grace_init_ready(msg).await;
                }
                let req = self.inflight.remove(&key);
                if self.pending_client_init.as_deref() == Some(key.as_str()) {
                    self.pending_client_init = None;
                    if let Some(running) = self.running.as_mut() {
                        running.handshake_deadline = None;
                        running.package_grace_deadline = None;
                        running.package_grace_sent = false;
                    }
                    if let Some(result) = msg.get("result").filter(|r| r.is_object()) {
                        self.negotiated = Some(result.clone());
                        if self.cache.params != self.client_init
                            || self.cache.init.as_ref() != Some(result)
                        {
                            self.cache = Cache {
                                params: self.client_init.clone(),
                                init: Some(result.clone()),
                                tools: None,
                            };
                            self.cache.save(self.cfg.cache_path.as_ref());
                        }
                    }
                }
                let first_page = req.as_ref().is_some_and(|r| r.tools_first_page);
                if req.as_ref().is_some_and(|r| r.lists_tools)
                    && let Some(result) = msg.get_mut("result")
                {
                    self.ingest(result, first_page);
                }
                if first_page
                    && let Some(result) = msg.get("result").filter(|r| r.is_object()).cloned()
                {
                    self.store_tools(&result);
                }
                if let Some(call) = self.describes.remove(&key) {
                    return self.on_describe_page(id, call, msg).await;
                }
                if req.is_some_and(|r| r.lists_tools)
                    && let Some(result) = msg.get_mut("result")
                {
                    self.shorten(result, first_page);
                }
                self.send_client(&msg);
            }
            (Some(_), Some(id)) => {
                let rewritten = format!("{SERVER_ID_PREFIX}{generation}:{}", id_key(&id));
                self.server_pending.insert(rewritten.clone(), id);
                msg["id"] = Value::String(rewritten);
                self.send_client(&msg);
            }
            (Some(method), None) => {
                if method == "notifications/cancelled"
                    && let Some(request_id) = msg.get("params").and_then(|p| p.get("requestId"))
                {
                    let rewritten =
                        format!("{SERVER_ID_PREFIX}{generation}:{}", id_key(request_id));
                    if self.server_pending.remove(&rewritten).is_none() {
                        return;
                    }
                    msg["params"]["requestId"] = Value::String(rewritten);
                } else if method == "notifications/tools/list_changed" {
                    self.cache.tools = None;
                    self.tools.clear();
                    self.cache.save(self.cfg.cache_path.as_ref());
                    self.emit_spool_event(
                        "tools_list_changed",
                        Some(method.as_str()),
                        None,
                        msg.get("params").cloned().unwrap_or_else(|| json!({})),
                    );
                } else if matches!(
                    method.as_str(),
                    "notifications/resources/updated"
                        | "notifications/resources/list_changed"
                        | "notifications/prompts/list_changed"
                        | "notifications/message"
                ) {
                    let kind = match method.as_str() {
                        "notifications/resources/updated" => "resources_updated",
                        "notifications/resources/list_changed" => "resources_list_changed",
                        "notifications/prompts/list_changed" => "prompts_list_changed",
                        _ => "notification",
                    };
                    let uri = msg
                        .pointer("/params/uri")
                        .and_then(Value::as_str)
                        .map(str::to_owned);
                    self.emit_spool_event(
                        kind,
                        Some(method.as_str()),
                        uri.as_deref(),
                        msg.get("params").cloned().unwrap_or_else(|| json!({})),
                    );
                }
                self.send_client(&msg);
            }
            (None, None) => {}
        }
    }
}
