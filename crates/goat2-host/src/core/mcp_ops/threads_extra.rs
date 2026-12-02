//! MCP `decision.request`, `task.read`, `task.cancel`, `thread.search`, and `thread.unwatch` handlers.

use goat2_contracts::limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{LogEvent, RequestId, RequestKind, RequestOpened, RequestOrigin, ThreadKind};
use serde_json::json;

use super::helpers::{card_json, err, internal};
use super::threads_selection::{
    THREAD_READ_PAGE_MAX_BYTES, cap_thread_read_lines, thread_card_order,
};
use crate::api::{
    Caller, DecisionRequestArgs, ErrorCode, Handoff, SurfaceResult, TaskCancelArgs, TaskReadArgs,
    ThreadSearchArgs, ThreadUnwatchArgs,
};
use crate::core::Host;
use crate::core::actor::Msg;
use crate::core::commands::ask;
use crate::util::new_id;

impl Host {
    pub(super) async fn op_decision_request(
        &self,
        caller: &Caller,
        args: DecisionRequestArgs,
    ) -> SurfaceResult {
        let title = args.title.trim();
        if title.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "title must not be empty",
            );
        }
        let context_raw = args.context.trim();
        if context_raw.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "context must not be empty",
            );
        }
        if args.options.is_empty() || args.options.len() > 20 {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "options must contain between 1 and 20 items",
            );
        }
        let mut seen_ids = std::collections::HashSet::with_capacity(args.options.len());
        for option in &args.options {
            let opt_id = option.id.trim();
            if opt_id.is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty id",
                );
            }
            if option.label.trim().is_empty() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "every decision option must have a non-empty label",
                );
            }
            if !seen_ids.insert(opt_id.to_owned()) {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    format!("duplicate decision option id '{opt_id}'"),
                );
            }
        }
        if let Some(ref rec) = args.recommended
            && !seen_ids.contains(rec.trim())
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!("recommended option '{rec}' does not match any option id"),
            );
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        let expires_at = match args.expires_at.as_deref().map(crate::bot::asks::expiry) {
            Some(Err(message)) => {
                return err(ErrorCode::InvalidRequest, "invalid_params", message);
            }
            Some(Ok(at)) => Some(at),
            None => None,
        };
        let summary = clamp_chars(title, NEEDS_YOU_SUMMARY_MAX_CHARS);
        let full_context = match args
            .required_profile
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty())
        {
            Some(profile) => format!("{context_raw}\n\nRequired profile: {profile}"),
            None => context_raw.to_owned(),
        };
        let expected_context = Some(clamp_chars(&full_context, REQUEST_CONTEXT_MAX_CHARS));
        let handoff = |request_id: &RequestId, state: &str| SurfaceResult::NeedsHuman {
            handoff: Handoff {
                handoff_id: request_id.to_string(),
                kind: "decision".to_owned(),
                title: summary.clone(),
                state: state.to_owned(),
                expires_at: expires_at.clone(),
                target_path: "decision.request".to_owned(),
            },
            next: None,
            cell_abort: None,
        };
        let request_id = match &args.client_request_id {
            Some(key) => RequestId::new(format!(
                "dec_{}",
                crate::util::stable_id(&[caller.thread_id.as_str(), "decision.request", key])
            )),
            None => RequestId::new(new_id("req")),
        };
        let matches_existing = |existing: &RequestOpened| {
            existing.summary == summary
                && existing.context == expected_context
                && existing.options.as_ref() == Some(&args.options)
                && existing.recommended == args.recommended
                && existing.expires_at == expires_at
        };
        if args.client_request_id.is_some() {
            if let Some(existing) = self.inner.store.fold(&caller.thread_id).and_then(|f| {
                f.open_requests
                    .into_iter()
                    .find(|r| r.request_id == request_id)
            }) {
                if matches_existing(&existing) {
                    return handoff(&request_id, "open");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
            let existing = match self.whole_log(&caller.thread_id).await {
                Ok(lines) => lines.into_iter().find_map(|l| match l.event {
                    LogEvent::RequestOpened(r) if r.request_id == request_id => Some(r),
                    _ => None,
                }),
                Err(e) => return *e,
            };
            if let Some(existing) = existing {
                if matches_existing(&existing) {
                    return handoff(&request_id, "resolved");
                }
                return err(
                    ErrorCode::Conflict,
                    "idempotency_mismatch",
                    "clientRequestId was already used with different decision arguments",
                );
            }
        }
        let opened = RequestOpened {
            computer_use_app: None,
            opened_at: None,
            request_id: request_id.clone(),
            run_id: None,
            item_id: None,
            kind: RequestKind::Decision,
            summary: summary.clone(),
            context: expected_context,
            options: Some(args.options),
            recommended: args.recommended,
            item: None,
            origin: Some(RequestOrigin::Agent),
            expires_at: expires_at.clone(),
            secret: None,
            handoff: None,
            code_cell_approval: None,
        };
        if let Err(e) = self.append(
            &caller.thread_id,
            vec![LogEvent::RequestOpened(opened.clone())],
        ) {
            return internal(e);
        }
        if caller.kind == ThreadKind::Worker {
            tokio::spawn(crate::bot::routing::opened(
                self.clone(),
                caller.thread_id.clone(),
                opened,
            ));
        }
        handoff(&request_id, "open")
    }

    pub(super) async fn op_task_read(&self, caller: &Caller, args: TaskReadArgs) -> SurfaceResult {
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if remote_host.is_some() {
            let status_res = crate::mcp::remote_dispatch::thread_status(
                self,
                caller,
                crate::api::ThreadStatusArgs {
                    thread_id: args.task_id.clone(),
                    host: args.host,
                },
            )
            .await;
            return match status_res {
                SurfaceResult::Ok {
                    mut value,
                    meta,
                    images,
                } => {
                    if let Some(obj) = value.as_object_mut() {
                        obj.entry("taskId".to_owned())
                            .or_insert_with(|| json!(args.task_id));
                    }
                    SurfaceResult::Ok {
                        value,
                        meta,
                        images,
                    }
                }
                other => other,
            };
        }
        let card = if args.task_id == caller.thread_id {
            match self.inner.store.card(&caller.thread_id) {
                Some(c) => c,
                None => {
                    return err(
                        ErrorCode::NotFound,
                        "thread_not_found",
                        format!("no thread {}", args.task_id),
                    );
                }
            }
        } else {
            match self.own_child_or_launch(caller, &args.task_id) {
                Ok(c) => c,
                Err(e) => return *e,
            }
        };
        let store = self.inner.store.clone();
        let id = card.id.clone();
        let lines =
            match tokio::task::spawn_blocking(move || store.read_page(&id, u64::MAX, 20)).await {
                Ok(Ok((lines, _))) => cap_thread_read_lines(lines, THREAD_READ_PAGE_MAX_BYTES).0,
                Ok(Err(e)) => return internal(e),
                Err(e) => return internal(e),
            };
        let rt = self.runtime_of(&card.id);
        let busy = rt.as_ref().is_some_and(|r| r.busy);
        let report_json = rt.and_then(|r| r.report).map(|(outcome, summary)| {
            json!({
                "outcome": outcome,
                "summary": summary,
            })
        });
        let status = if busy {
            json!("running")
        } else {
            json!(card.status)
        };
        let fenced_card = self.with_fence(card);
        SurfaceResult::ok(json!({
            "taskId": fenced_card.id,
            "threadId": fenced_card.id,
            "status": status,
            "running": busy,
            "card": card_json(&fenced_card),
            "lines": lines,
            "result": report_json,
        }))
    }

    pub(super) async fn op_task_cancel(
        &self,
        caller: &Caller,
        args: TaskCancelArgs,
    ) -> SurfaceResult {
        let card = match self.own_child_or_launch(caller, &args.task_id) {
            Ok(c) => c,
            Err(e) => return *e,
        };
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        match ask(self, &card.id, |tx| Msg::Stop {
            hold: false,
            reply: Some(tx),
        })
        .await
        {
            Ok(run) => SurfaceResult::ok(json!({
                "taskId": card.id,
                "threadId": card.id,
                "cancelled": true,
                "stoppedRunId": run,
                "reason": args.reason,
            })),
            Err(r) => internal(r.message),
        }
    }

    pub(super) async fn op_thread_search(
        &self,
        caller: &Caller,
        args: ThreadSearchArgs,
    ) -> SurfaceResult {
        let query = args.query.trim();
        if query.is_empty() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "query must not be empty",
            );
        }
        if query.chars().count() > goat2_contracts::THREAD_SEARCH_QUERY_MAX_CHARS {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                format!(
                    "query exceeds {} characters",
                    goat2_contracts::THREAD_SEARCH_QUERY_MAX_CHARS
                ),
            );
        }
        let offset = match args.cursor.as_deref() {
            Some(raw) => match raw.trim().parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "Invalid cursor",
                    );
                }
            },
            None => 0,
        };
        let limit = args
            .limit
            .unwrap_or(20)
            .clamp(1, goat2_contracts::THREAD_SEARCH_LIMIT_MAX) as usize;
        // Default to the caller's project unless allProjects: true is explicitly requested (v1 parity).
        let effective_project_id = if args.all_projects == Some(true) {
            None
        } else {
            args.project_id.clone().or_else(|| {
                self.inner
                    .store
                    .card(&caller.thread_id)
                    .and_then(|c| c.project_id)
            })
        };
        if let Some(search_result) = self
            .search_threads(crate::search::SearchRequest {
                query: query.to_owned(),
                project_ids: effective_project_id.clone().map(|p| vec![p]),
                limit,
                offset,
                ..Default::default()
            })
            .await
        {
            return match search_result {
                Ok(res) => {
                    let hits: Vec<_> = res
                        .matches
                        .iter()
                        .map(|m| {
                            let mut hit = json!({
                                "threadId": m.thread_id,
                                "title": m.title,
                                "status": m.status,
                                "updatedAt": m.updated_at,
                                "archived": m.archived,
                                "source": m.source,
                                "snippet": m.snippet,
                            });
                            if let Some(pid) = &m.project_id {
                                hit["projectId"] = json!(pid);
                            }
                            if let Some(mid) = &m.message_id {
                                hit["messageId"] = json!(mid);
                            }
                            if let Some(at) = &m.message_created_at {
                                hit["messageCreatedAt"] = json!(at);
                            }
                            if let Some(rid) = &m.run_id {
                                hit["runId"] = json!(rid);
                            }
                            hit
                        })
                        .collect();
                    let threads: Vec<_> = res
                        .matches
                        .iter()
                        .map(|m| match self.inner.store.card(&m.thread_id) {
                            Some(card) => card_json(&self.with_fence(card)),
                            None => json!({
                                "threadId": m.thread_id,
                                "title": m.title,
                                "status": m.status,
                                "updatedAt": m.updated_at,
                            }),
                        })
                        .collect();
                    let next_cursor = res.next_offset.map(|n| n.to_string());
                    SurfaceResult::ok(json!({
                        "hits": hits,
                        "threads": threads,
                        "total": res.total,
                        "truncated": res.truncated || next_cursor.is_some(),
                        "nextCursor": next_cursor,
                    }))
                }
                Err(e) => internal(e),
            };
        }
        let needle = query.to_lowercase();
        let mut matches: Vec<_> = self
            .inner
            .store
            .cards()
            .into_iter()
            .filter(|c| {
                effective_project_id
                    .as_ref()
                    .is_none_or(|pid| c.project_id.as_ref() == Some(pid))
            })
            .filter(|c| c.title.to_lowercase().contains(&needle))
            .collect();
        matches.sort_by(|a, b| {
            thread_card_order(&a.updated_at, a.id.as_str(), &b.updated_at, b.id.as_str())
        });
        let total = matches.len();
        let page: Vec<_> = matches.into_iter().skip(offset).take(limit).collect();
        let next_offset = offset.saturating_add(page.len());
        let next_cursor = (next_offset < total).then(|| next_offset.to_string());
        let hits: Vec<_> = page
            .iter()
            .map(|c| {
                let mut hit = json!({
                    "threadId": c.id,
                    "title": c.title,
                    "status": c.status,
                    "updatedAt": c.updated_at,
                    "archived": c.archived_at.is_some(),
                    "source": "title",
                    "snippet": c.title,
                });
                if let Some(pid) = &c.project_id {
                    hit["projectId"] = json!(pid);
                }
                hit
            })
            .collect();
        let threads: Vec<_> = page
            .into_iter()
            .map(|c| card_json(&self.with_fence(c)))
            .collect();
        SurfaceResult::ok(json!({
            "hits": hits,
            "threads": threads,
            "total": total,
            "truncated": next_cursor.is_some(),
            "nextCursor": next_cursor,
        }))
    }

    pub(super) async fn op_thread_unwatch(
        &self,
        caller: &Caller,
        args: ThreadUnwatchArgs,
    ) -> SurfaceResult {
        // Honest refusal: completion watch bindings live in `remote_dispatch.rs` (owned by another
        // lane), so claiming `unwatched: true` without cancelling the watcher would mislead callers.
        let _ = (caller, args);
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "not_supported",
            "thread.unwatch is not supported yet because completion watch cancellation is not wired in remote_dispatch.",
            false,
        )
    }
}
