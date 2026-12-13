//! Thread list and thread read helpers: peer listing, status filters, ordering, paging and
//! line caps.

use goat2_contracts::{ThreadCard, ThreadKind};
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
        let after = match args.cursor.as_deref() {
            Some(raw) => match serde_json::from_str::<ThreadListCursor>(raw) {
                Ok(cursor) if !cursor.id.is_empty() => Some(cursor),
                _ => {
                    return err(
                        ErrorCode::InvalidRequest,
                        "invalid_params",
                        "Invalid cursor",
                    );
                }
            },
            None => None,
        };

        let title_needle = args.title_contains.as_deref().map(str::to_lowercase);
        let status_filters: Option<Vec<String>> = {
            let mut norm = Vec::new();
            if let Some(single) = args.status.as_deref() {
                let s = single.trim().to_ascii_lowercase();
                if !s.is_empty() {
                    norm.push(s);
                }
            }
            if let Some(list) = args.statuses.as_ref() {
                for raw in list {
                    let s = raw.trim().to_ascii_lowercase();
                    if !s.is_empty() && !norm.contains(&s) {
                        norm.push(s);
                    }
                }
            }
            (!norm.is_empty()).then_some(norm)
        };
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
        let is_unbound_caller = caller_project.is_none();

        // Scope resolution:
        // - Explicit `allProjects: true` => "all_projects"
        // - Explicit `projectId` => "project"
        // - Explicit `allProjects: false` => "project" (if bound) else "launched_by_self"
        // - Implicit (neither `projectId` nor `allProjects` passed):
        //   - Bot or unbound/scratch threads default to "all_projects"
        //   - Repo-bound non-bot threads keep "project" when workspace filters are present,
        //     otherwise "launched_by_self" (preserving existing repo-bound parent defaults).
        let (scope, target_project, include_own_children_in_all) =
            if args.all_projects == Some(true) {
                ("all_projects", None, false)
            } else if args.project_id.is_some() {
                ("project", args.project_id.as_ref(), false)
            } else if args.all_projects == Some(false) {
                if caller_project.is_some() {
                    ("project", caller_project.as_ref(), false)
                } else {
                    ("launched_by_self", None, true)
                }
            } else if is_bot_caller || is_unbound_caller {
                ("all_projects", None, !has_workspace_filters)
            } else if has_workspace_filters {
                ("project", caller_project.as_ref(), false)
            } else {
                ("launched_by_self", None, true)
            };

        let all_cards = self.inner.store.cards();
        let running = all_cards
            .iter()
            .filter(|c| {
                self.is_owned_child_or_launch(&caller.thread_id, c)
                    && self.runtime_of(&c.id).is_some_and(|rt| rt.busy)
            })
            .count();

        let matches_content = |c: &ThreadCard| -> bool {
            let title_ok = title_needle
                .as_deref()
                .is_none_or(|needle| c.title.to_lowercase().contains(needle));
            if !title_ok {
                return false;
            }
            if args
                .settled
                .is_some_and(|want| c.settled_at.is_some() != want)
            {
                return false;
            }
            if args
                .snoozed
                .is_some_and(|want| c.snoozed_until.is_some() != want)
            {
                return false;
            }
            let busy = self.runtime_of(&c.id).is_some_and(|rt| rt.busy);
            if !include_finished && !busy {
                return false;
            }
            status_filters
                .as_deref()
                .is_none_or(|wanted| card_matches_statuses(c, busy, wanted))
        };

        let visible_in_all_projects = |c: &ThreadCard| -> bool {
            match args.include_subagents {
                Some(true) => true,
                Some(false) => c.kind != ThreadKind::Worker,
                None => {
                    c.kind != ThreadKind::Worker
                        || (include_own_children_in_all
                            && self.is_owned_child_or_launch(&caller.thread_id, c))
                }
            }
        };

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
        let hint: Option<String> = if scope != "all_projects" && total_all_projects > total {
            let unit = |n: usize| if n == 1 { "thread" } else { "threads" };
            let message = match scope {
                "project" => {
                    if let Some(pid) = args.project_id.as_ref() {
                        format!(
                            "Showing project '{pid}' only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                            unit(total),
                            unit(total_all_projects),
                        )
                    } else {
                        format!(
                            "Showing current project only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                            unit(total),
                            unit(total_all_projects),
                        )
                    }
                }
                _ => format!(
                    "Showing threads launched by this thread only ({total} {}). Pass allProjects: true to list all {total_all_projects} {} across projects.",
                    unit(total),
                    unit(total_all_projects),
                ),
            };
            Some(message)
        } else {
            None
        };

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
    cap_thread_read_lines, card_matches_statuses, is_activity_view_event, is_message_view_event,
    log_event_run_id, sort_and_filter_thread_cards, thread_card_order, truncate_log_line_text,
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
