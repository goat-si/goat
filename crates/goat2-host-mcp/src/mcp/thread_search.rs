//! `thread.search` (W4-1): the argument checks, the scope (`thread`, `subtree`, `project`, `all`) and
//! the reply page of the MCP tool, host free. The host half in goat2-host-core
//! (`mcp_ops/thread_search.rs`) checks the capability, resolves `host`, runs the search and renders
//! its own thread cards through these.

use std::collections::HashSet;

use goat2_contracts::{
    ProjectId, THREAD_SEARCH_CONTEXT_MAX, THREAD_SEARCH_HITS_PER_THREAD_MAX,
    THREAD_SEARCH_LIMIT_MAX, THREAD_SEARCH_QUERY_MAX_CHARS, ThreadCard, ThreadId,
    ThreadSearchScope, ThreadSearchSource,
};
use goat2_host_search::rules::MATCH_SCAN_LIMIT;
use goat2_host_search::scope::{ScopeRoot, subtree_thread_ids, time_bound};
use goat2_host_search::{
    ContextMessage, MatchContext, MessageRole, SearchMatch, SearchRequest, SearchResults,
};
use serde_json::{Value, json};

use crate::api::{ErrorCode, ListDetail, SurfaceResult, ThreadSearchArgs};
use crate::outbound::MCP_LIST_PAGE_MAX_BYTES;

/// A summary title or snippet is cut to this many characters.
pub const SUMMARY_LINE_MAX_CHARS: usize = 160;
const DEFAULT_LIMIT: u32 = 20;
/// A `thread` / `subtree` search keeps this many hits per thread unless `hitsPerThread` says.
pub const SCOPED_HITS_PER_THREAD: u32 = 5;
/// A `thread` / `subtree` search returns this many neighbours each side unless `context` says.
pub const SCOPED_CONTEXT: u32 = 1;

/// The thread that searches.
pub struct SearchCaller {
    pub thread_id: ThreadId,
    pub project_id: Option<ProjectId>,
    pub is_bot: bool,
}

/// A checked `thread.search`.
#[derive(Debug, Clone)]
pub struct SearchPlan {
    pub request: SearchRequest,
    /// The reply's `scope`: `thread`, `subtree`, `project` or `all_projects`.
    pub scope: &'static str,
    pub detail: ListDetail,
    pub offset: usize,
    /// The thread a `thread` / `subtree` scope starts at.
    pub root: Option<ThreadId>,
    pub subtree_truncated: bool,
}

/// The first non-empty trimmed line of `text`, cut to `max_chars` characters.
pub fn compact_single_line(text: &str, max_chars: usize) -> Option<String> {
    let first = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    if first.chars().count() <= max_chars {
        return Some(first.to_owned());
    }
    let keep = max_chars.saturating_sub(1);
    let prefix: String = first.chars().take(keep).collect();
    Some(format!("{}…", prefix.trim_end()))
}

fn invalid(message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(ErrorCode::InvalidRequest, "invalid_params", message, false)
}

/// Check `args` and work out what to search. `remote` is the peer `host` names (None: this
/// machine); `cards` reads this machine's cards, for a `thread` or `subtree` scope.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
pub fn plan_search(
    args: &ThreadSearchArgs,
    caller: &SearchCaller,
    remote: Option<&str>,
    cards: &dyn Fn() -> Vec<ThreadCard>,
) -> Result<SearchPlan, SurfaceResult> {
    let query = args.query.trim();
    if query.is_empty() {
        return Err(invalid("query must not be empty"));
    }
    if query.chars().count() > THREAD_SEARCH_QUERY_MAX_CHARS {
        return Err(invalid(format!(
            "query exceeds {THREAD_SEARCH_QUERY_MAX_CHARS} characters"
        )));
    }
    if args.project_id.is_some() && args.all_projects == Some(true) {
        return Err(invalid("Cannot pass both projectId and allProjects: true"));
    }
    let offset = match args.cursor.as_deref() {
        Some(raw) => raw
            .trim()
            .parse::<usize>()
            .map_err(|_| invalid("Invalid cursor"))?,
        None => 0,
    };
    check_scope(args)?;
    let scoped_to_threads = matches!(
        args.scope,
        Some(ThreadSearchScope::Thread | ThreadSearchScope::Subtree)
    );
    let roles = match args.role.as_deref().map(str::trim) {
        None => None,
        Some("user") => Some(vec![MessageRole::User]),
        Some("assistant") => Some(vec![MessageRole::Assistant]),
        Some("tool") => {
            return Err(invalid(
                "tool output is not indexed; role takes user or assistant",
            ));
        }
        Some(other) => return Err(invalid(format!("role {other:?} is not user or assistant"))),
    };
    let bound = |raw: &Option<String>, until: bool, name: &str| match raw {
        None => Ok(None),
        Some(raw) => time_bound(raw, until).map(Some).ok_or_else(|| {
            invalid(format!(
                "{name} must be an RFC 3339 time or a YYYY-MM-DD date"
            ))
        }),
    };
    let since = bound(&args.since, false, "since")?;
    let until = bound(&args.until, true, "until")?;
    if let (Some(since), Some(until)) = (&since, &until)
        && since >= until
    {
        return Err(invalid("since must be before until"));
    }
    let hits_per_thread = args.hits_per_thread.unwrap_or(if scoped_to_threads {
        SCOPED_HITS_PER_THREAD
    } else {
        1
    });
    if !(1..=THREAD_SEARCH_HITS_PER_THREAD_MAX).contains(&hits_per_thread) {
        return Err(invalid(format!(
            "hitsPerThread must be 1..={THREAD_SEARCH_HITS_PER_THREAD_MAX}"
        )));
    }
    let context = args
        .context
        .unwrap_or(if scoped_to_threads { SCOPED_CONTEXT } else { 0 });
    if context > THREAD_SEARCH_CONTEXT_MAX {
        return Err(invalid(format!(
            "context must be 0..={THREAD_SEARCH_CONTEXT_MAX}"
        )));
    }
    if let Some(peer) = remote {
        remote_check(peer, args, caller.is_bot, query, offset)?;
    }

    let mut request = SearchRequest {
        query: query.to_owned(),
        limit: args
            .limit
            .unwrap_or(DEFAULT_LIMIT)
            .clamp(1, THREAD_SEARCH_LIMIT_MAX) as usize,
        offset,
        message_after: since,
        message_before: until,
        roles,
        hits_per_thread: hits_per_thread as usize,
        context: context as usize,
        ..SearchRequest::default()
    };
    let mut root = None;
    let mut subtree_truncated = false;
    let scope = match args.scope {
        Some(scope @ (ThreadSearchScope::Thread | ThreadSearchScope::Subtree)) => {
            let start = args
                .thread_id
                .clone()
                .unwrap_or_else(|| caller.thread_id.clone());
            let label = if remote.is_some() {
                // A thread of that machine: it walks its own lineage (search_threads.scoped/1).
                request.scope_root = Some(ScopeRoot {
                    thread_id: start.clone(),
                    subtree: scope == ThreadSearchScope::Subtree,
                });
                if scope == ThreadSearchScope::Thread {
                    "thread"
                } else {
                    "subtree"
                }
            } else if !cards().iter().any(|c| c.id == start) {
                return Err(SurfaceResult::err(
                    ErrorCode::NotFound,
                    "thread_not_found",
                    format!("No thread {start} on this machine"),
                    false,
                ));
            } else if scope == ThreadSearchScope::Thread {
                request.thread_ids = Some(vec![start.clone()]);
                "thread"
            } else {
                let subtree = subtree_thread_ids(&cards(), &start);
                subtree_truncated = subtree.truncated;
                request.thread_ids = Some(subtree.thread_ids);
                "subtree"
            };
            root = Some(start);
            label
        }
        Some(ThreadSearchScope::Project) => {
            let project = args
                .project_id
                .clone()
                .or_else(|| caller.project_id.clone())
                .ok_or_else(|| {
                    invalid("This thread has no project: pass projectId, or use scope all")
                })?;
            request.project_ids = Some(vec![project]);
            "project"
        }
        Some(ThreadSearchScope::All) => "all_projects",
        // As before W4-1: projectId, allProjects, else the caller's project (a bot: every project).
        None => {
            let project = if args.all_projects == Some(true) {
                None
            } else if args.project_id.is_some() {
                args.project_id.clone()
            } else if args.all_projects == Some(false) || !caller.is_bot {
                caller.project_id.clone()
            } else {
                None
            };
            request.project_ids = project.map(|p| vec![p]);
            if request.project_ids.is_some() {
                "project"
            } else {
                "all_projects"
            }
        }
    };
    Ok(SearchPlan {
        request,
        scope,
        detail: args.detail.unwrap_or_default(),
        offset,
        root,
        subtree_truncated,
    })
}

/// `scope` against `threadId`, `projectId` and `allProjects`.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn check_scope(args: &ThreadSearchArgs) -> Result<(), SurfaceResult> {
    let refusal = match args.scope {
        Some(ThreadSearchScope::Thread | ThreadSearchScope::Subtree)
            if args.project_id.is_some() || args.all_projects.is_some() =>
        {
            "scope thread or subtree takes threadId, not projectId or allProjects"
        }
        Some(ThreadSearchScope::Project | ThreadSearchScope::All) | None
            if args.thread_id.is_some() =>
        {
            "threadId needs scope thread or subtree"
        }
        Some(ThreadSearchScope::Project) if args.all_projects == Some(true) => {
            "scope project cannot take allProjects: true"
        }
        Some(ThreadSearchScope::All)
            if args.project_id.is_some() || args.all_projects == Some(false) =>
        {
            "scope all cannot take projectId or allProjects: false"
        }
        _ => return Ok(()),
    };
    Err(invalid(refusal))
}

/// The extra rules of a `thread.search` with `host`. A project id names a project of one machine,
/// so the caller's own project cannot be carried to another machine: a remote search names a
/// project of that machine (`projectId`) or asks for all its projects (`allProjects: true`,
/// `scope: "all"`, or a bot's default). For the same reason `thread` / `subtree` need
/// `threadId`, a thread of that machine, which walks its own lineage. Those scopes, message
/// filters, several hits and context travel as `search_threads.scoped/1`; a peer without it
/// answers `remote_outdated` before anything is searched. The peer also needs 2 or more
/// characters and answers from its first 1,000 matches.
#[allow(clippy::result_large_err)] // reason: SurfaceResult is the MCP handlers' answer type
fn remote_check(
    peer: &str,
    args: &ThreadSearchArgs,
    is_bot: bool,
    query: &str,
    offset: usize,
) -> Result<(), SurfaceResult> {
    if matches!(
        args.scope,
        Some(ThreadSearchScope::Thread | ThreadSearchScope::Subtree)
    ) && args.thread_id.is_none()
    {
        return Err(invalid(format!(
            "scope thread and subtree with host need threadId, a thread on {peer}"
        )));
    }
    let scoped = args.project_id.is_some()
        || args.all_projects == Some(true)
        || args.scope == Some(ThreadSearchScope::All)
        || args.thread_id.is_some()
        || (args.all_projects.is_none() && args.scope.is_none() && is_bot);
    if !scoped {
        return Err(invalid(format!(
            "Searching {peer} needs projectId (a project on that machine) or allProjects: true; this thread's own project is a project of this machine"
        )));
    }
    if query.chars().count() < 2 {
        return Err(invalid(
            "query must be at least 2 characters when searching another machine",
        ));
    }
    if offset >= MATCH_SCAN_LIMIT {
        return Err(invalid(format!(
            "cursor is past the first {MATCH_SCAN_LIMIT} matches another machine answers; narrow the query"
        )));
    }
    Ok(())
}

/// Title matches when the host serves no search index: every card in scope (archived too) whose
/// title holds the query, newest first. A message filter matches no title.
pub fn title_fallback(plan: &SearchPlan, mut cards: Vec<ThreadCard>) -> SearchResults {
    let req = &plan.request;
    let needle = req.query.to_lowercase();
    let only: Option<HashSet<&str>> = req
        .thread_ids
        .as_ref()
        .map(|ids| ids.iter().map(ThreadId::as_str).collect());
    cards.retain(|c| {
        !req.filters_messages()
            && req
                .project_ids
                .as_ref()
                .is_none_or(|projects| c.project_id.as_ref().is_some_and(|p| projects.contains(p)))
            && only.as_ref().is_none_or(|ids| ids.contains(c.id.as_str()))
            && c.title.to_lowercase().contains(&needle)
    });
    cards.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.id.as_str().cmp(b.id.as_str()))
    });
    let total = cards.len();
    let matches: Vec<SearchMatch> = cards
        .into_iter()
        .skip(req.offset)
        .take(req.limit.max(1))
        .map(|c| SearchMatch {
            snippet: c.title.clone(),
            thread_id: c.id,
            project_id: c.project_id,
            title: c.title,
            status: c.status,
            updated_at: c.updated_at,
            archived: c.archived_at.is_some(),
            source: ThreadSearchSource::Title,
            message_id: None,
            message_created_at: None,
            run_id: None,
            host: None,
            host_name: None,
            kind: Some(c.kind),
            side_chat: None,
            context: None,
        })
        .collect();
    let end = req.offset.saturating_add(matches.len());
    SearchResults {
        matches,
        total,
        truncated: false,
        next_offset: (end < total).then_some(end),
        index_complete: true,
        progress: None,
        peer_warnings: Vec::new(),
        unavailable_hosts: Vec::new(),
        local_only: false,
    }
}

fn line(text: &str, detail: ListDetail) -> String {
    match detail {
        ListDetail::Summary => {
            compact_single_line(text, SUMMARY_LINE_MAX_CHARS).unwrap_or_default()
        }
        ListDetail::Full => text.to_owned(),
    }
}

fn context_json(context: &MatchContext) -> Value {
    let lines = |messages: &[ContextMessage]| -> Vec<Value> {
        messages
            .iter()
            .map(|m| {
                json!({
                    "role": m.role.as_str(),
                    "messageId": m.message_id,
                    "createdAt": m.created_at,
                    "text": m.text,
                })
            })
            .collect()
    };
    json!({ "before": lines(&context.before), "after": lines(&context.after) })
}

/// One `hits` entry.
pub fn hit_json(m: &SearchMatch, detail: ListDetail) -> Value {
    let mut hit = json!({
        "threadId": m.thread_id,
        "title": line(&m.title, detail),
        "status": m.status,
        "updatedAt": m.updated_at,
        "source": m.source,
        "snippet": line(&m.snippet, detail),
    });
    if detail == ListDetail::Full || m.archived {
        hit["archived"] = json!(m.archived);
    }
    if let Some(host) = &m.host {
        hit["host"] = json!(host);
    }
    if let Some(project) = &m.project_id {
        hit["projectId"] = json!(project);
    }
    if let Some(message) = &m.message_id {
        hit["messageId"] = json!(message);
    }
    if detail == ListDetail::Full
        && let Some(at) = &m.message_created_at
    {
        hit["messageCreatedAt"] = json!(at);
    }
    if let Some(run) = &m.run_id {
        hit["runId"] = json!(run);
    }
    if let Some(context) = &m.context {
        hit["context"] = context_json(context);
    }
    hit
}

/// The `threads` entry of a hit from another machine (its card is not here).
fn remote_thread_json(m: &SearchMatch, host: &str, detail: ListDetail) -> Value {
    let mut entry = json!({
        "threadId": m.thread_id,
        "host": host,
        "title": line(&m.title, detail),
        "status": m.status,
        "updatedAt": m.updated_at,
    });
    if let Some(project) = &m.project_id {
        entry["projectId"] = json!(project);
    }
    entry
}

/// The reply page: `hits` and, once per thread in page order, `threads` (`local_thread` renders a
/// card of this machine), packed under the MCP list page budget with an offset cursor.
pub fn search_page(
    plan: &SearchPlan,
    results: &SearchResults,
    local_thread: &dyn Fn(&SearchMatch) -> Value,
) -> SurfaceResult {
    let detail = plan.detail;
    let mut seen: HashSet<(Option<&str>, &str)> = HashSet::new();
    let candidates: Vec<(Value, Option<Value>)> = results
        .matches
        .iter()
        .map(|m| {
            let first = seen.insert((m.host.as_deref(), m.thread_id.as_str()));
            let thread = first.then(|| match &m.host {
                Some(host) => remote_thread_json(m, host, detail),
                None => local_thread(m),
            });
            (hit_json(m, detail), thread)
        })
        .collect();
    let candidate_count = candidates.len();
    let build = |packed: &[(Value, Option<Value>)]| {
        let returned = packed.len();
        let truncated_by_budget = returned < candidate_count;
        let next_offset = if truncated_by_budget {
            Some(plan.offset.saturating_add(returned))
        } else {
            results.next_offset
        };
        let next_cursor = next_offset.map(|n| n.to_string());
        let has_more = next_cursor.is_some();
        let hits: Vec<&Value> = packed.iter().map(|(h, _)| h).collect();
        let threads: Vec<&Value> = packed.iter().filter_map(|(_, t)| t.as_ref()).collect();
        let mut value = json!({
            "scope": plan.scope,
            "detail": detail.as_str(),
            "hits": hits,
            "threads": threads,
            "returned": returned,
            "total": results.total,
            "hasMore": has_more,
            "truncated": results.truncated || has_more,
            "truncatedByBudget": truncated_by_budget,
            "nextCursor": next_cursor,
        });
        if let Some(root) = &plan.root {
            value["threadId"] = json!(root);
            if let Some(ids) = plan
                .request
                .thread_ids
                .as_ref()
                .filter(|_| plan.scope == "subtree")
            {
                value["threadCount"] = json!(ids.len());
            }
            if plan.subtree_truncated {
                value["subtreeTruncated"] = json!(true);
            }
        }
        if results.local_only {
            value["localOnly"] = json!(true);
            value["hint"] = json!(
                "Searched this machine only: scope thread/subtree, since, until, role, hitsPerThread and context do not fan out to other machines. Pass host to search one of them."
            );
        } else if plan.scope == "project" && results.total == 0 {
            value["hint"] = json!(
                "Showing matches in current project only (0 matches). Pass allProjects: true to search across all projects."
            );
        }
        value
    };
    let mut packed: Vec<(Value, Option<Value>)> = Vec::with_capacity(candidate_count);
    let mut used = build(&[]).to_string().len() + 48;
    for (hit, thread) in candidates {
        let comma = usize::from(!packed.is_empty()) * 2;
        let added =
            hit.to_string().len() + thread.as_ref().map_or(0, |t| t.to_string().len()) + comma;
        if !packed.is_empty() && used + added > MCP_LIST_PAGE_MAX_BYTES {
            break;
        }
        used += added;
        packed.push((hit, thread));
    }
    let mut payload = build(&packed);
    while packed.len() > 1 && payload.to_string().len() > MCP_LIST_PAGE_MAX_BYTES {
        packed.pop();
        payload = build(&packed);
    }
    SurfaceResult::ok(payload)
}
