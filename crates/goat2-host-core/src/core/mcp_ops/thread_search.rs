//! thread.search: the [McpHost] effects behind the one-line delegates in `mcp_ops.rs` (PART_HOT W3 slice 8).

use super::*;

impl Host {
    /// The [McpHost::thread_search] effect.
    pub(super) async fn mcp_thread_search(
        &self,
        caller: &Caller,
        args: ThreadSearchArgs,
    ) -> SurfaceResult {
        if outside_client_for_caller(caller).is_none()
            && !crate::bot::capabilities::effective_thread_capabilities(self, &caller.thread_id)
                .history
        {
            return err(
                ErrorCode::PermissionDenied,
                "capability_denied",
                "This thread cannot search conversation history.",
            );
        }
        // A search of another machine runs on that machine's index (Host::search_peer_threads)
        // after the same argument checks as a local one.
        let remote =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(remote) => remote,
                Err(e) => return e,
            };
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
        if args.project_id.is_some() && args.all_projects == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Cannot pass both projectId and allProjects: true",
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
        let detail = args.detail.unwrap_or_default();
        let limit = args
            .limit
            .unwrap_or(20)
            .clamp(1, goat2_contracts::THREAD_SEARCH_LIMIT_MAX) as usize;
        let caller_card = self.inner.store.card(&caller.thread_id);
        let caller_project = caller_card.as_ref().and_then(|c| c.project_id.clone());
        let is_bot_caller = caller.kind == ThreadKind::Bot
            || caller_card
                .as_ref()
                .is_some_and(|c| c.kind == ThreadKind::Bot);
        if let Some(peer) = &remote
            && let Err(e) = remote_search_scope_check(
                peer,
                query,
                offset,
                args.project_id.is_some(),
                args.all_projects,
                is_bot_caller,
            )
        {
            return e;
        }
        let effective_project_id = if args.all_projects == Some(true) {
            None
        } else if args.project_id.is_some() {
            args.project_id.clone()
        } else if args.all_projects == Some(false) {
            caller_project
        } else if is_bot_caller {
            None
        } else {
            caller_project
        };
        let scope = if effective_project_id.is_some() {
            "project"
        } else {
            "all_projects"
        };

        let pack_search_page = |candidates: Vec<(serde_json::Value, serde_json::Value)>,
                                total: usize,
                                upstream_next_offset: Option<usize>,
                                upstream_truncated: bool| {
            let candidate_count = candidates.len();
            let build_payload = |packed: &[(serde_json::Value, serde_json::Value)]| {
                let returned = packed.len();
                let truncated_by_budget = returned < candidate_count;
                let next_offset = if truncated_by_budget {
                    Some(offset.saturating_add(returned))
                } else {
                    upstream_next_offset
                };
                let next_cursor = next_offset.map(|n| n.to_string());
                let has_more = next_cursor.is_some();
                let hits: Vec<serde_json::Value> = packed.iter().map(|(h, _)| h.clone()).collect();
                let threads: Vec<serde_json::Value> =
                    packed.iter().map(|(_, t)| t.clone()).collect();
                let mut value = json!({
                    "scope": scope,
                    "detail": detail.as_str(),
                    "hits": hits,
                    "threads": threads,
                    "returned": returned,
                    "total": total,
                    "hasMore": has_more,
                    "truncated": upstream_truncated || has_more,
                    "truncatedByBudget": truncated_by_budget,
                    "nextCursor": next_cursor,
                });
                if scope == "project" && total == 0 {
                    value["hint"] = json!(
                        "Showing matches in current project only (0 matches). Pass allProjects: true to search across all projects."
                    );
                }
                value
            };

            let mut packed: Vec<(serde_json::Value, serde_json::Value)> =
                Vec::with_capacity(candidate_count);
            let mut used_bytes = build_payload(&[]).to_string().len() + 48;
            for (hit, thread) in candidates {
                let hit_bytes = hit.to_string().len();
                let thread_bytes = thread.to_string().len();
                let comma = usize::from(!packed.is_empty()) * 2;
                let added = hit_bytes + thread_bytes + comma;
                if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                    break;
                }
                used_bytes += added;
                packed.push((hit, thread));
            }
            let mut payload = build_payload(&packed);
            while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
                packed.pop();
                payload = build_payload(&packed);
            }
            SurfaceResult::ok(payload)
        };

        let request = crate::search::SearchRequest {
            query: query.to_owned(),
            project_ids: effective_project_id.clone().map(|p| vec![p]),
            limit,
            offset,
            ..Default::default()
        };
        let searched = match &remote {
            Some(peer) => match self.search_peer_threads(peer, request).await {
                Ok(res) => Some(Ok(res)),
                Err(e) => return e,
            },
            None => self.search_threads(request).await,
        };
        if let Some(search_result) = searched {
            return match search_result {
                Ok(res) => {
                    let candidates: Vec<(serde_json::Value, serde_json::Value)> = res
                        .matches
                        .iter()
                        .map(|m| {
                            let snippet = match detail {
                                ListDetail::Summary => {
                                    compact_single_line(&m.snippet, SUMMARY_LINE_MAX_CHARS)
                                        .unwrap_or_default()
                                }
                                ListDetail::Full => m.snippet.clone(),
                            };
                            let mut hit = json!({
                                "threadId": m.thread_id,
                                "title": match detail {
                                    ListDetail::Summary => compact_single_line(&m.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
                                    ListDetail::Full => m.title.clone(),
                                },
                                "status": m.status,
                                "updatedAt": m.updated_at,
                                "source": m.source,
                                "snippet": snippet,
                            });
                            if detail == ListDetail::Full || m.archived {
                                hit["archived"] = json!(m.archived);
                            }
                            if let Some(ref h) = m.host {
                                hit["host"] = json!(h);
                            }
                            if let Some(pid) = &m.project_id {
                                hit["projectId"] = json!(pid);
                            }
                            if let Some(mid) = &m.message_id {
                                hit["messageId"] = json!(mid);
                            }
                            if detail == ListDetail::Full
                                && let Some(at) = &m.message_created_at
                            {
                                hit["messageCreatedAt"] = json!(at);
                            }
                            if let Some(rid) = &m.run_id {
                                hit["runId"] = json!(rid);
                            }
                            let thread = if let Some(ref h) = m.host {
                                let mut entry = json!({
                                    "threadId": m.thread_id,
                                    "host": h,
                                    "title": match detail {
                                        ListDetail::Summary => compact_single_line(&m.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default(),
                                        ListDetail::Full => m.title.clone(),
                                    },
                                    "status": m.status,
                                    "updatedAt": m.updated_at,
                                });
                                if let Some(pid) = &m.project_id {
                                    entry["projectId"] = json!(pid);
                                }
                                entry
                            } else {
                                match self.inner.store.card(&m.thread_id) {
                                    Some(card) => {
                                        let busy = self
                                            .runtime_of(&card.id)
                                            .is_some_and(|rt| rt.busy);
                                        let fenced = self.with_fence(card);
                                        match detail {
                                            ListDetail::Summary => {
                                                thread_summary_json(&fenced, busy)
                                            }
                                            ListDetail::Full => thread_full_json(&fenced, busy),
                                        }
                                    }
                                    None => json!({
                                        "threadId": m.thread_id,
                                        "title": m.title,
                                        "status": m.status,
                                        "updatedAt": m.updated_at,
                                    }),
                                }
                            };
                            (hit, thread)
                        })
                        .collect();
                    pack_search_page(candidates, res.total, res.next_offset, res.truncated)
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
        let upstream_next_offset = (next_offset < total).then_some(next_offset);
        let candidates: Vec<(serde_json::Value, serde_json::Value)> = page
            .into_iter()
            .map(|c| {
                let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
                let snippet = match detail {
                    ListDetail::Summary => {
                        compact_single_line(&c.title, SUMMARY_LINE_MAX_CHARS).unwrap_or_default()
                    }
                    ListDetail::Full => c.title.clone(),
                };
                let mut hit = json!({
                    "threadId": c.id,
                    "title": snippet,
                    "status": c.status,
                    "updatedAt": c.updated_at,
                    "source": "title",
                    "snippet": snippet,
                });
                if detail == ListDetail::Full || c.archived_at.is_some() {
                    hit["archived"] = json!(c.archived_at.is_some());
                }
                if let Some(pid) = &c.project_id {
                    hit["projectId"] = json!(pid);
                }
                let fenced = self.with_fence(c);
                let thread = match detail {
                    ListDetail::Summary => thread_summary_json(&fenced, busy),
                    ListDetail::Full => thread_full_json(&fenced, busy),
                };
                (hit, thread)
            })
            .collect();
        pack_search_page(candidates, total, upstream_next_offset, false)
    }
}

/// The extra rules of a `thread.search` with `host`. A project id names a project of one machine,
/// so the caller's own project cannot be carried to another machine: a remote search names a
/// project of that machine (`projectId`) or asks for all its projects (`allProjects: true`, or a
/// bot's default). The peer also needs 2 or more characters and answers from its first 1,000
/// matches.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn remote_search_scope_check(
    peer: &str,
    query: &str,
    offset: usize,
    has_project_id: bool,
    all_projects: Option<bool>,
    is_bot_caller: bool,
) -> Result<(), SurfaceResult> {
    let scoped =
        has_project_id || all_projects == Some(true) || (all_projects.is_none() && is_bot_caller);
    if !scoped {
        return Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            format!(
                "Searching {peer} needs projectId (a project on that machine) or allProjects: true; this thread's own project is a project of this machine"
            ),
        ));
    }
    if query.chars().count() < 2 {
        return Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "query must be at least 2 characters when searching another machine",
        ));
    }
    if offset >= crate::search::rules::MATCH_SCAN_LIMIT {
        return Err(err(
            ErrorCode::InvalidRequest,
            "invalid_params",
            format!(
                "cursor is past the first {} matches another machine answers; narrow the query",
                crate::search::rules::MATCH_SCAN_LIMIT
            ),
        ));
    }
    Ok(())
}
