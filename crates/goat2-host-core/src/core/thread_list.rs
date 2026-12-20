//! Thread list and thread read helpers: peer listing, status filters, ordering, paging and
//! line caps.

use goat2_contracts::{ThreadCard, ThreadId, ThreadKind};
use serde_json::json;

use crate::api::{Caller, ErrorCode, ListDetail, SurfaceResult, ThreadListArgs};
use crate::core::Host;
use crate::core::peer_exec::err;
use crate::mcp::outbound::MCP_LIST_PAGE_MAX_BYTES;
use goat2_host_mcp::thread_search::{SUMMARY_LINE_MAX_CHARS, compact_single_line};

impl Host {
    /// List implementation for a peer whose identity and scope were already checked.
    /// `tools` is the MCP surface the call came in on (none for a peer's call); `allHosts` lists
    /// this machine through it.
    pub async fn thread_list_peer_authorized(
        &self,
        tools: Option<&dyn crate::api::McpHost>,
        caller: &Caller,
        args: ThreadListArgs,
    ) -> SurfaceResult {
        self.thread_list_with_peer_scope(tools, caller, None, args)
            .await
    }

    /// Read-only candidate resolution for `thread.list(clientRequestId)`.
    ///
    /// Strictly caller- and peer-isolated: local calls derive only local `thread.start` /
    /// `thread.launch` IDs and read only `"local:{caller}:{key}"` receipts; remote peer calls
    /// derive only `"{peer}:{caller}:launch:{key}"` IDs and read only that peer's receipt.
    fn resolve_client_request_candidates(
        &self,
        caller: &Caller,
        peer_node_id: Option<&str>,
        key: &str,
    ) -> Vec<ThreadCard> {
        let (mut ids, receipt_key) =
            client_request_candidate_ids(&caller.thread_id, peer_node_id, key);
        {
            let guard = self
                .inner
                .mesh
                .remote_dispatch()
                .state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(receipt) = guard
                .persisted
                .launch_receipts
                .get(&receipt_key)
                .filter(|r| !goat2_host_peer::framing::receipt_pending(r))
                && let Some(tid) = receipt
                    .response
                    .get("threadId")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.is_empty())
            {
                let id = ThreadId::new(tid);
                if !ids.contains(&id) {
                    ids.push(id);
                }
            }
        }
        ids.into_iter()
            .filter_map(|id| self.inner.store.card(&id))
            .collect()
    }

    pub(crate) async fn thread_list_with_peer_scope(
        &self,
        tools: Option<&dyn crate::api::McpHost>,
        caller: &Caller,
        peer_node_id: Option<&str>,
        args: ThreadListArgs,
    ) -> SurfaceResult {
        if let Some(ref key) = args.client_request_id
            && !goat2_host_ports::mcp::remote_dispatch::valid_id_token(key)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "clientRequestId must be 1 to 256 non-control characters",
            );
        }
        if args.all_hosts == Some(true) {
            return crate::mcp::remote_dispatch::thread_list_everywhere(self, tools, caller, args)
                .await;
        }
        let remote_host =
            match crate::mcp::remote_dispatch::resolve_target_host(self, args.host.as_deref()) {
                Ok(h) => h,
                Err(e) => return e,
            };
        if let Some(peer_host) = remote_host {
            return crate::mcp::remote_dispatch::thread_list_remote(self, caller, &peer_host, args)
                .await;
        }
        if args.project_id.is_some() && args.all_projects == Some(true) {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Cannot pass both projectId and allProjects: true",
            );
        }
        let detail = args.detail.unwrap_or_default();
        let include_finished = args.include_finished.unwrap_or(true);
        let limit = args
            .limit
            .unwrap_or(THREAD_LIST_DEFAULT_LIMIT)
            .clamp(1, THREAD_LIST_MAX_LIMIT) as usize;
        let Ok(after) = parse_thread_list_cursor(args.cursor.as_deref()) else {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid cursor",
            );
        };

        let title_needle = args.title_contains.as_deref().map(str::to_lowercase);
        let status_filters = normalize_thread_list_statuses(&args);
        let has_workspace_filters = args.title_contains.is_some()
            || status_filters.is_some()
            || args.settled.is_some()
            || args.snoozed.is_some()
            || args.include_subagents.is_some();

        let caller_card = self.inner.store.card(&caller.thread_id);
        let caller_project = caller_card.as_ref().and_then(|c| c.project_id.clone());
        let is_bot_caller = caller.kind == ThreadKind::Bot
            || caller_card
                .as_ref()
                .is_some_and(|c| c.kind == ThreadKind::Bot);
        let (scope, target_project, include_own_children_in_all) = resolve_thread_list_scope(
            &args,
            caller_project.as_ref(),
            is_bot_caller,
            has_workspace_filters,
        );

        let all_cards = self.inner.store.cards();
        let running = all_cards
            .iter()
            .filter(|c| {
                self.is_owned_child_or_launch(&caller.thread_id, c)
                    && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
            })
            .count();

        let matches_content = |c: &ThreadCard| -> bool {
            let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
            card_matches_list_filters(
                c,
                busy,
                &args,
                title_needle.as_deref(),
                include_finished,
                status_filters.as_deref(),
            )
        };

        let visible_in_all_projects = |c: &ThreadCard| -> bool {
            card_visible_in_all_projects(
                c,
                args.include_subagents,
                include_own_children_in_all,
                self.is_owned_child_or_launch(&caller.thread_id, c),
            )
        };

        let (total_all_projects, matching, hint) = if let Some(key) =
            args.client_request_id.as_deref()
        {
            let candidates = self.resolve_client_request_candidates(caller, peer_node_id, key);
            let visible_for_key = |c: &ThreadCard| -> bool {
                args.include_subagents != Some(false) || c.kind != ThreadKind::Worker
            };
            let all_for_key: Vec<ThreadCard> = candidates
                .into_iter()
                .filter(|c| visible_for_key(c) && matches_content(c))
                .collect();
            let total_for_key = all_for_key.len();
            let filtered: Vec<ThreadCard> = if let Some(pid) = args.project_id.as_ref() {
                all_for_key
                    .into_iter()
                    .filter(|c| c.project_id.as_ref() == Some(pid))
                    .collect()
            } else {
                all_for_key
            };
            (total_for_key, filtered, None)
        } else {
            let total_all_projects = all_cards
                .iter()
                .filter(|c| visible_in_all_projects(c) && matches_content(c))
                .count();

            let matching: Vec<ThreadCard> = match scope {
                "all_projects" => all_cards
                    .into_iter()
                    .filter(|c| visible_in_all_projects(c) && matches_content(c))
                    .collect(),
                "project" => all_cards
                    .into_iter()
                    .filter(|c| {
                        target_project.is_none_or(|pid| c.project_id.as_ref() == Some(pid))
                            && visible_in_all_projects(c)
                            && matches_content(c)
                    })
                    .collect(),
                _ => all_cards
                    .into_iter()
                    .filter(|c| {
                        self.is_owned_child_or_launch(&caller.thread_id, c) && matches_content(c)
                    })
                    .collect(),
            };

            let total = matching.len();
            let hint =
                thread_list_scope_hint(scope, args.project_id.as_ref(), total, total_all_projects);
            (total_all_projects, matching, hint)
        };
        let total = matching.len();

        let remaining = sort_and_filter_thread_cards(matching, after.as_ref());
        let remaining_after_cursor = remaining.len();
        let candidates: Vec<ThreadCard> = remaining.into_iter().take(limit).collect();
        let candidate_count = candidates.len();

        let build_payload = |packed: &[(ThreadCard, serde_json::Value, bool)]| {
            let returned = packed.len();
            let has_more = returned < remaining_after_cursor;
            let truncated_by_budget = returned < candidate_count;
            let next_cursor = has_more
                .then(|| {
                    packed.last().map(|(card, _, _)| {
                        serde_json::to_string(&ThreadListCursor {
                            updated_at: card.updated_at.clone(),
                            id: card.id.as_str().to_owned(),
                        })
                        .expect("thread list cursor serialization")
                    })
                })
                .flatten();
            let threads: Vec<serde_json::Value> =
                packed.iter().map(|(_, item, _)| item.clone()).collect();
            let children: Vec<serde_json::Value> = packed
                .iter()
                .filter(|(_, _, owned)| *owned)
                .map(|(_, item, _)| item.clone())
                .collect();
            let mut value = json!({
                "scope": scope,
                "detail": detail.as_str(),
                "children": children,
                "threads": threads,
                "running": running,
                "returned": returned,
                "total": total,
                "totalAllProjects": total_all_projects,
                "hasMore": has_more,
                "truncated": has_more,
                "truncatedByBudget": truncated_by_budget,
                "nextCursor": next_cursor,
            });
            if let Some(ref h) = hint {
                value["hint"] = json!(h);
            }
            value
        };

        let mut packed: Vec<(ThreadCard, serde_json::Value, bool)> =
            Vec::with_capacity(candidate_count);
        // Reserve empty-envelope bytes plus cursor/counter headroom for O(N) packing.
        let mut used_bytes = build_payload(&[]).to_string().len() + 192;
        let mut children_count = 0usize;
        for card in candidates {
            let busy = self.runtime_of(&card.id).is_some_and(|rt| rt.busy);
            let owned = self.is_owned_child_or_launch(&caller.thread_id, &card);
            let fenced_card = self.with_fence(card);
            let item = match detail {
                ListDetail::Summary => thread_summary_json(&fenced_card, busy),
                ListDetail::Full => thread_full_json(&fenced_card, busy),
            };
            let item_bytes = item.to_string().len();
            let mut added = item_bytes + usize::from(!packed.is_empty());
            if owned {
                added += item_bytes + usize::from(children_count > 0);
            }
            if !packed.is_empty() && used_bytes + added > MCP_LIST_PAGE_MAX_BYTES {
                break;
            }
            used_bytes += added;
            if owned {
                children_count += 1;
            }
            packed.push((fenced_card, item, owned));
        }

        let mut payload = build_payload(&packed);
        while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
            packed.pop();
            payload = build_payload(&packed);
        }
        SurfaceResult::ok(payload)
    }
}

pub use goat2_host_ports::core::thread_list::{
    THREAD_LIST_DEFAULT_LIMIT, THREAD_LIST_MAX_LIMIT, THREAD_READ_PAGE_MAX_BYTES, ThreadListCursor,
    cap_thread_read_lines, card_matches_list_filters, card_matches_statuses,
    card_visible_in_all_projects, client_request_candidate_ids, is_activity_view_event,
    is_message_view_event, log_event_run_id, normalize_thread_list_statuses,
    parse_thread_list_cursor, resolve_thread_list_scope, sort_and_filter_thread_cards,
    thread_card_order, thread_list_scope_hint, truncate_log_line_text,
};

#[cfg(any(test, feature = "test-support"))]
pub fn paginate_thread_cards(
    cards: Vec<ThreadCard>,
    limit: usize,
    after: Option<&ThreadListCursor>,
) -> (Vec<ThreadCard>, bool, Option<String>) {
    let mut cards = sort_and_filter_thread_cards(cards, after);
    let truncated = cards.len() > limit;
    cards.truncate(limit);
    let next_cursor = truncated
        .then(|| {
            cards.last().map(|card| {
                serde_json::to_string(&ThreadListCursor {
                    updated_at: card.updated_at.clone(),
                    id: card.id.as_str().to_owned(),
                })
                .expect("thread list cursor serialization")
            })
        })
        .flatten();
    (cards, truncated, next_cursor)
}

/// Compact high-signal summary for `thread.list` / `thread.search` (`detail: "summary"`).
pub fn thread_summary_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
    goat2_host_ports::core::mcp_ops::thread_summary_json(
        card,
        busy,
        compact_single_line,
        SUMMARY_LINE_MAX_CHARS,
    )
}

/// Full thread record for `thread.list` / `thread.search` (`detail: "full"`).
pub fn thread_full_json(card: &ThreadCard, busy: bool) -> serde_json::Value {
    goat2_host_ports::core::mcp_ops::thread_full_json(
        card,
        busy,
        compact_single_line,
        SUMMARY_LINE_MAX_CHARS,
    )
}
