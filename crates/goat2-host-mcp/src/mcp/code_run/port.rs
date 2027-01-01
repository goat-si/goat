// discipline-allow: test-bloat-ratio end-to-end redaction tests cover shared goat2-host-kit::util sanitizer
//! The calls a code cell makes: each goes through the same Service::call pipeline as an outside call.

use super::*;
use goat2_host_ports::mcp::secret_save::takes_secret_value;

struct ReadInflightGuard<'a>(&'a AtomicU32);
impl Drop for ReadInflightGuard<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) struct ServiceGoatCallPort {
    pub(super) service: Service,
    /// Shared host circuit breaker so inner cell calls respect open circuits and contribute
    /// failures to the host breaker across cells and direct `goat_call` invocations.
    pub(super) breaker: crate::mcp::circuit_breaker::McpCircuitBreaker,
    pub(super) grant: McpGrant,
    pub(super) caller: api::Caller,
    pub(super) output_taint: Option<Arc<AtomicBool>>,
    pub(super) cell_id: String,
    pub(super) cell_title: Option<String>,
    pub(super) lineage_id: String,
    pub(super) redacted_script: std::sync::Mutex<Arc<String>>,
    pub(super) journal: Arc<CellJournalStore>,
    pub(super) recorded_calls: std::sync::Mutex<Vec<goat2_contracts::CodeRunInnerCall>>,
    pub(super) inner_calls: AtomicU32,
    pub(super) inflight_reads: AtomicU32,
    pub(super) parallel_max_inflight: AtomicU32,
    pub(super) task_calls: AtomicU32,
    pub(super) progress_queue: Option<OrderedProgressQueue>,
    pub(super) notifications: std::sync::Mutex<Vec<String>>,
    pub(super) notifications_dropped: std::sync::atomic::AtomicBool,
    pub(super) images: std::sync::Mutex<CellImages>,
}

impl ServiceGoatCallPort {
    fn format_inner_args_summary(&self, args: &Value) -> Option<String> {
        let raw = canonical_json(args);
        if raw == "{}" || raw == "null" || raw.trim().is_empty() {
            return None;
        }
        goat2_host_kit::util::sanitize_single_line_with(&raw, 160, |s| self.redact_text(s))
            .filter(|s| s != "{}" && s != "null")
    }

    fn format_ok_summary(&self, value: &Value) -> Option<String> {
        let hint = match value {
            Value::Object(map) => {
                if let Some(id) = map.get("threadId").and_then(Value::as_str) {
                    Some(format!("thread {id}"))
                } else if let Some(id) = map.get("taskId").and_then(Value::as_str) {
                    Some(format!("task {id}"))
                } else if let Some(id) = map.get("scheduledTaskId").and_then(Value::as_str) {
                    Some(format!("schedule {id}"))
                } else if let Some(id) = map.get("operationId").and_then(Value::as_str) {
                    Some(format!("operation {id}"))
                } else if let Some(arr) = map.get("threads").and_then(Value::as_array) {
                    let noun = if arr.len() == 1 { "thread" } else { "threads" };
                    Some(format!("{} {noun}", arr.len()))
                } else if let Some(arr) = ["hits", "results", "items", "entries", "matches"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_array))
                {
                    let noun = if arr.len() == 1 { "result" } else { "results" };
                    Some(format!("{} {noun}", arr.len()))
                } else if let Some(arr) = ["tools", "paths", "resources"]
                    .iter()
                    .find_map(|k| map.get(*k).and_then(Value::as_array))
                {
                    let noun = if arr.len() == 1 { "tool" } else { "tools" };
                    Some(format!("{} {noun}", arr.len()))
                } else if let Some(n) = map
                    .get("count")
                    .or_else(|| map.get("total"))
                    .and_then(Value::as_u64)
                {
                    Some(format!("{n} total"))
                } else if let Some(status) = map.get("status").and_then(Value::as_str) {
                    Some(status.to_owned())
                } else {
                    map.get("id").and_then(Value::as_str).map(str::to_owned)
                }
            }
            Value::Array(arr) => {
                let noun = if arr.len() == 1 { "item" } else { "items" };
                Some(format!("{} {noun}", arr.len()))
            }
            _ => None,
        }?;
        goat2_host_kit::util::sanitize_single_line_with(&hint, 160, |s| self.redact_text(s))
    }

    pub(super) async fn flush_progress(&self) {
        if let Some(queue) = self.progress_queue.as_ref() {
            queue.flush(PROGRESS_FLUSH_TIMEOUT).await;
        }
    }
    fn surface_to_outcome(res: SurfaceResult, is_read_only: bool) -> GoatCallOutcome {
        match res {
            SurfaceResult::Ok { value, .. } => GoatCallOutcome::Ok { value },
            SurfaceResult::NeedsHuman { handoff, next, .. } => {
                GoatCallOutcome::NeedsHuman { handoff, next }
            }
            SurfaceResult::Error { error } => {
                let code_str = serde_json::to_value(error.code)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_else(|| "internal".to_owned());
                let effect_started = match error.code {
                    ErrorCode::InvalidRequest
                    | ErrorCode::PermissionDenied
                    | ErrorCode::NotFound
                    | ErrorCode::FailedPrecondition
                    | ErrorCode::Unauthenticated => false,
                    ErrorCode::UnknownOutcome => true,
                    ErrorCode::Timeout => !is_read_only,
                    _ => !is_read_only && !error.retryable,
                };
                GoatCallOutcome::Error {
                    code: code_str,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    effect_started,
                }
            }
        }
    }
}

#[async_trait::async_trait]
impl GoatCallPort for ServiceGoatCallPort {
    fn canonical_call(&self, raw: &str, args: Value) -> (String, Value) {
        if matches!(raw, "goat.describe" | "surface.describe" | "goat_describe") {
            return ("goat.describe".to_owned(), args);
        }
        // Every app tool has the same entry: its own name says which one the cell means.
        if goat2_contracts::goat_app::split_app_tool(raw).is_some() {
            return (raw.to_owned(), args);
        }
        // `goat_apps.open` names an action, which the tool behind it takes as an argument.
        let (path, args) = goat2_host_ports::mcp::goat_apps::one_path(raw, args);
        let path = entry(path).and_then(|e| e["path"].as_str()).unwrap_or(path);
        (path.to_owned(), args)
    }

    fn is_read_only(&self, path: &str) -> Option<bool> {
        if matches!(path, "goat.describe" | "surface.describe") {
            return Some(true);
        }
        entry(path)
            .and_then(|e| e["effect"].as_str())
            .map(|effect| effect == "read")
    }

    fn redact_text(&self, text: &str) -> String {
        self.service.host.redact_text(text)
    }

    async fn is_plan_mode(&self) -> bool {
        self.service.host.is_plan_mode(&self.caller).await
    }

    async fn notify(&self, seq: u32, message: String) {
        {
            let mut list = self
                .notifications
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if list.len() < 32 {
                list.push(message.clone());
            }
        }
        if let Some(queue) = self.progress_queue.as_ref() {
            queue.enqueue(seq, message.clone());
        }
        if tokio::time::timeout(
            std::time::Duration::from_millis(10),
            self.service
                .host
                .emit_code_cell_notify(&self.caller, &self.cell_id, seq, &message),
        )
        .await
        .is_err()
        {
            self.notifications_dropped.store(true, Ordering::Release);
        }
    }

    async fn call(
        &self,
        path: &str,
        mut args: Value,
        idempotency_key: Option<String>,
        meta: CodeCellCallMeta,
    ) -> GoatCallOutcome {
        self.inner_calls.fetch_add(1, Ordering::AcqRel);
        // The progress and the journal show the arguments before the call runs.
        self.service.replace_turns(&mut args);

        let is_describe = matches!(path, "goat.describe" | "surface.describe" | "goat_describe");
        let resolved = (!is_describe).then(|| entry(path)).flatten();
        let canonical_path = if is_describe {
            "goat.describe"
        } else if goat2_contracts::goat_app::split_app_tool(path).is_some() {
            path
        } else {
            resolved.and_then(|e| e["path"].as_str()).unwrap_or(path)
        };

        // Only dispatch sees these arguments. Live progress is built before dispatch.
        let sensitive = goat2_contracts::is_vault_call(Some(canonical_path), &args);
        let private_args = sensitive.then(|| {
            *self.redacted_script.lock().unwrap() =
                Arc::new(goat2_contracts::VAULT_STORE_REDACTED.into());
            args.take()
        });
        if sensitive || crate::mcp::saved_output::is_private_path(canonical_path) {
            self.service.mark_private_cells(&self.caller.thread_id);
        }

        // The thread's log keeps these summaries.
        let inner_args_summary = (!takes_secret_value(canonical_path))
            .then(|| self.format_inner_args_summary(&args))
            .flatten();
        let (call_idx, start_snapshot, start_total) = {
            let mut calls = self
                .recorded_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let idx = calls.len();
            calls.push(goat2_contracts::CodeRunInnerCall {
                path: canonical_path.to_owned(),
                args_summary: inner_args_summary,
                status: "running".to_owned(),
                duration_ms: None,
                summary: None,
                error_code: None,
                parallel: meta.parallel.then_some(true),
                extra: std::collections::BTreeMap::new(),
            });
            let total = calls.len().min(u32::MAX as usize) as u32;
            (idx, calls.clone(), total)
        };
        self.service
            .host
            .update_code_run_progress(
                &self.caller,
                &self.cell_id,
                self.cell_title.clone(),
                start_snapshot,
                start_total,
            )
            .await;

        if let Some(private) = private_args {
            args = private;
        }
        let call_started = Instant::now();
        let outcome = if is_describe {
            match self.service.host.caller(&self.grant).await {
                Ok(fresh_caller) => {
                    // Hide `screen.run` and `code.run` inside a code cell since recursive calls to them
                    // are unconditionally refused below.
                    let switches = crate::mcp::describe::Switches::resolve(
                        self.service.host.as_ref(),
                        Some(&fresh_caller),
                    )
                    .await;
                    let res =
                        describe_with_proposals(&args, &fresh_caller, false, false, &switches);
                    Self::surface_to_outcome(res, true)
                }
                Err(err) => Self::surface_to_outcome(err.into(), true),
            }
        } else if canonical_path == "html.preview" {
            GoatCallOutcome::Error {
                code: "invalid_argument".to_owned(),
                reason: "not_callable_in_code_cell".to_owned(),
                message: "Call html.preview directly with goat_call; code cells cannot return its screenshot image.".to_owned(),
                retryable: false,
                effect_started: false,
            }
        } else if takes_secret_value(canonical_path) {
            GoatCallOutcome::Error {
                code: "invalid_argument".to_owned(),
                reason: "not_callable_in_code_cell".to_owned(),
                message: format!(
                    "Call {canonical_path} directly with goat_call: an approval card can show the code of a cell, and the value with it."
                ),
                retryable: false,
                effect_started: false,
            }
        } else if matches!(canonical_path, "code.run" | "screen.run" | "surface.call") {
            GoatCallOutcome::Error {
                code: "invalid_argument".to_owned(),
                reason: "not_callable_in_code_cell".to_owned(),
                message: format!(
                    "Tool '{canonical_path}' cannot be called recursively inside a goat_run cell."
                ),
                retryable: false,
                effect_started: false,
            }
        } else {
            if matches!(canonical_path, "task.create" | "thread.start") {
                self.task_calls.fetch_add(1, Ordering::AcqRel);
            }

            // Compute the call fingerprint BEFORE injecting `clientRequestId` so it stays identical
            // to the journal's `step_fingerprint(canonical_path, &args)` across approval resumes!
            let fingerprint = meta
                .fingerprint
                .unwrap_or_else(|| step_fingerprint(canonical_path, &args));
            let args_summary = (!sensitive).then(|| {
                truncate_args_summary(
                    &self.redact_text(&canonical_json(&args)),
                    MAX_ARGS_SUMMARY_BYTES,
                )
            });

            // Inject host-authoritative lineageId idempotency key when the target accepts
            // `clientRequestId` and the script did not supply one.
            if let (Some(key), Some(reg_entry)) = (idempotency_key.as_deref(), resolved) {
                let accepts_key = reg_entry["idempotency"] == "key"
                    || (reg_entry["idempotency"] == "domain"
                        && reg_entry["inputSchema"]["properties"]
                            .get("clientRequestId")
                            .is_some());
                if accepts_key
                    && let Some(obj) = args.as_object_mut()
                    && !obj.contains_key("clientRequestId")
                {
                    obj.insert("clientRequestId".to_owned(), Value::String(key.to_owned()));
                }
            }

            let is_read = resolved
                .and_then(|e| e["effect"].as_str())
                .is_some_and(|eff| eff == "read");

            let _read_guard = if is_read {
                let now = self.inflight_reads.fetch_add(1, Ordering::AcqRel) + 1;
                self.parallel_max_inflight.fetch_max(now, Ordering::AcqRel);
                Some(ReadInflightGuard(&self.inflight_reads))
            } else {
                None
            };

            let completed_steps = self
                .journal
                .completed_steps_meta(self.caller.thread_id.as_str(), &self.lineage_id);
            let script = self.redacted_script.lock().unwrap().clone();
            let active_call = ActiveCodeCellCall {
                cell_id: self.cell_id.clone(),
                lineage_id: self.lineage_id.clone(),
                step_index: meta.step_index.unwrap_or(0),
                path: canonical_path.to_owned(),
                fingerprint,
                call_line: meta
                    .call_line
                    .filter(|_| script.as_str() != goat2_contracts::VAULT_STORE_REDACTED),
                args_summary,
                completed_steps,
                redacted_script: script,
            };

            // Route directly through the exact same `Service::call` path as external `goat_call`,
            // scoped strictly to this single inner call's tokio task via `ACTIVE_CODE_CELL_CALL`
            // (for BOTH parallel reads and serialized writes).
            let mut res = ACTIVE_CODE_CELL_CALL
                .scope(
                    active_call,
                    Box::pin(self.service.call(
                        &self.breaker,
                        self.grant.clone(),
                        canonical_path,
                        args,
                    )),
                )
                .await;
            if res.is_ok()
                && crate::mcp::is_untrusted_output_path(canonical_path)
                && let Some(taint) = &self.output_taint
            {
                taint.store(true, Ordering::Release);
            }
            if let SurfaceResult::Ok { images, .. } = &mut res {
                let mut held = self
                    .images
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                std::mem::take(images)
                    .into_iter()
                    .for_each(|image| held.add(image));
            }
            Self::surface_to_outcome(res, is_read)
        };

        let elapsed_ms = call_started.elapsed().as_millis().min(u64::MAX as u128) as u64;
        let (status, error_code, summary) = match &outcome {
            GoatCallOutcome::Ok { value } => (
                "completed",
                None,
                (!sensitive)
                    .then(|| self.format_ok_summary(value))
                    .flatten(),
            ),
            GoatCallOutcome::NeedsHuman { .. } => {
                ("needs_human", None, Some("Approval required".to_owned()))
            }
            GoatCallOutcome::Error { code, message, .. } => (
                "failed",
                Some(code.clone()),
                (!sensitive)
                    .then(|| {
                        goat2_host_kit::util::sanitize_single_line_with(message, 160, |s| {
                            self.redact_text(s)
                        })
                    })
                    .flatten(),
            ),
        };
        let (done_snapshot, done_total) = {
            let mut calls = self
                .recorded_calls
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(record) = calls.get_mut(call_idx) {
                record.status = status.to_owned();
                record.duration_ms = Some(serde_json::Number::from(elapsed_ms));
                record.error_code = error_code;
                record.summary = summary;
            }
            let total = calls.len().min(u32::MAX as usize) as u32;
            (calls.clone(), total)
        };
        self.service
            .host
            .update_code_run_progress(
                &self.caller,
                &self.cell_id,
                self.cell_title.clone(),
                done_snapshot,
                done_total,
            )
            .await;

        outcome
    }
}

#[cfg(test)]
mod sanitize_single_line_redaction_tests {
    #[test]
    fn sanitize_single_line_with_redacts_line_bounded_split_and_multiline_approval_secrets() {
        let approvals =
            std::sync::Arc::new(goat2_host_secrets::approval_values::ApprovalValues::default());
        let multiline_secret = "approval-secret-line1\napproval-secret-line2";
        let _guard = approvals.register(multiline_secret);
        let redact = |text: &str| {
            let without_live = approvals.redact(text);
            let without_rules = goat2_host_secrets::redact::redact_text(&without_live);
            crate::auth::redact_client_tokens(&without_rules)
        };

        let ghp = format!("{}{}", "ghp_", "0123456789abcdefghij");
        let pem_body = "MIIEowIBAAKCAQEAn0123456789abcdef0123456789abcdef";
        let cases: [(&str, String, &str); 10] = [
            (
                "Cookie header on line 2",
                "failed\nCookie: session=supersecretvalue".to_owned(),
                "supersecretvalue",
            ),
            (
                "Set-Cookie header on line 2",
                "failed\nSet-Cookie: sid=supersecretvalue".to_owned(),
                "supersecretvalue",
            ),
            (
                "Authorization ApiKey header on line 2",
                "failed\nAuthorization: ApiKey supersecretvalue".to_owned(),
                "supersecretvalue",
            ),
            (
                "truncated PEM key",
                format!("-----BEGIN PRIVATE KEY-----\n{pem_body}"),
                pem_body,
            ),
            (
                "complete PEM key",
                format!("-----BEGIN PRIVATE KEY-----\n{pem_body}\n-----END PRIVATE KEY-----"),
                pem_body,
            ),
            ("newline then token", format!("line\n{ghp}"), &ghp),
            ("tab then token", format!("line\t{ghp}"), &ghp),
            ("BEL then token", format!("line\x07{ghp}"), &ghp),
            (
                "BEL-split token",
                "ghp_01234\x0756789abcdefghij".to_owned(),
                "56789abcdefghij",
            ),
            (
                "multi-line ApprovalValues secret",
                format!("err {multiline_secret} done"),
                "approval-secret-line1",
            ),
        ];
        for (label, input, secret) in cases {
            let cleaned = goat2_host_kit::util::sanitize_single_line_with(&input, 256, redact)
                .unwrap_or_default();
            assert!(
                !cleaned.contains(secret),
                "{label} leaked secret: {cleaned}"
            );
        }
    }
}
