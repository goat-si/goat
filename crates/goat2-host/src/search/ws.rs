//! The UI's `search_threads` frame (P5-S): a read served outside the host's command path, as the
//! workspace file reads are. Its `clientRequestId` is reserved with its arguments
//! ([WsHost::reserve_read]): another command or other arguments under the key are an
//! `idempotency_conflict`, an identical repeat searches again (nothing is replayed). The index is
//! read on a blocking thread.

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, ProjectId, RunId, THREAD_SEARCH_LIMIT_MAX,
    THREAD_SEARCH_PROJECT_IDS_MAX, THREAD_SEARCH_QUERY_MAX_CHARS, ThreadSearchHit,
    ThreadSearchProgress, ThreadSearchResults,
};

use std::sync::Arc;

use serde_json::Value;

use super::{SearchIndex, SearchMatch, SearchRequest, SearchResults, run_search};
use crate::api::{CommandError, Reason, WsHost, command_error};

/// v1 `OrchestrationSearchThreadsInput.query`: at least 2 characters once trimmed.
const QUERY_MIN_CHARS: usize = 2;

/// A `search_threads` frame taken apart.
pub struct Taken {
    pub req_id: String,
    /// The key and the arguments it is reserved with (the frame without `reqId`).
    key: String,
    args: Value,
    pub request: Result<SearchRequest, CommandError>,
}

/// The frame's request, or the frame back when it is not `search_threads`.
#[allow(clippy::result_large_err)] // the frame back untouched, as vcs_refs::take_frame
pub fn take_frame(frame: ClientFrame) -> Result<Taken, ClientFrame> {
    if !matches!(frame, ClientFrame::SearchThreads { .. }) {
        return Err(frame);
    }
    let mut args = serde_json::to_value(&frame).unwrap_or(Value::Null);
    if let Some(obj) = args.as_object_mut() {
        obj.remove("reqId");
    }
    match frame {
        ClientFrame::SearchThreads {
            req_id,
            client_request_id,
            query,
            project_ids,
            include_archived,
            titles_only,
            limit,
            offset,
        } => Ok(Taken {
            req_id,
            key: client_request_id,
            args,
            request: request(
                query,
                project_ids,
                include_archived,
                titles_only,
                limit,
                offset,
            ),
        }),
        other => Err(other),
    }
}

/// Reserve the frame's key, then search: the `command_result` for one `search_threads` frame.
pub async fn serve(host: &dyn WsHost, taken: Taken) -> HostFrame {
    if let Err(error) = host.reserve_read(&taken.key, taken.args).await {
        return HostFrame::command_err(taken.req_id, error);
    }
    reply(host.search_index(), taken.req_id, taken.request).await
}

#[allow(clippy::result_large_err)] // the contracts CommandError, as core/commands.rs change()
fn request(
    query: String,
    project_ids: Option<Vec<ProjectId>>,
    include_archived: Option<bool>,
    titles_only: Option<bool>,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<SearchRequest, CommandError> {
    let query = query.trim().to_owned();
    let chars = query.chars().count();
    if !(QUERY_MIN_CHARS..=THREAD_SEARCH_QUERY_MAX_CHARS).contains(&chars) {
        return Err(command_error(
            Reason::InvalidRequest,
            format!(
                "query must be {QUERY_MIN_CHARS} to {THREAD_SEARCH_QUERY_MAX_CHARS} characters"
            ),
        ));
    }
    if project_ids
        .as_ref()
        .is_some_and(|ids| ids.len() > THREAD_SEARCH_PROJECT_IDS_MAX)
    {
        return Err(command_error(
            Reason::InvalidRequest,
            format!("at most {THREAD_SEARCH_PROJECT_IDS_MAX} projectIds"),
        ));
    }
    let limit = limit.unwrap_or(THREAD_SEARCH_LIMIT_MAX);
    if !(1..=THREAD_SEARCH_LIMIT_MAX).contains(&limit) {
        return Err(command_error(
            Reason::InvalidRequest,
            format!("limit must be 1 to {THREAD_SEARCH_LIMIT_MAX}"),
        ));
    }
    Ok(SearchRequest {
        query,
        project_ids,
        include_archived: include_archived == Some(true),
        titles_only: titles_only == Some(true),
        limit: limit as usize,
        offset: offset.unwrap_or(0) as usize,
        ..SearchRequest::default()
    })
}

/// The `command_result` for one `search_threads` frame.
pub async fn reply(
    index: Option<Arc<SearchIndex>>,
    req_id: String,
    request: Result<SearchRequest, CommandError>,
) -> HostFrame {
    let request = match request {
        Ok(request) => request,
        Err(error) => return HostFrame::command_err(req_id, error),
    };
    let Some(index) = index else {
        return HostFrame::command_err(
            req_id,
            command_error(Reason::NotAvailable, "thread search is off on this host"),
        );
    };
    match run_search(index, request).await {
        Err(error) => HostFrame::command_err(
            req_id,
            command_error(Reason::Internal, format!("thread search failed: {error}")),
        ),
        Ok(results) => HostFrame::command_ok(
            req_id,
            CommandValue {
                search_threads: Some(results_wire(results)),
                ..Default::default()
            },
        ),
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

pub(crate) fn results_wire(results: SearchResults) -> ThreadSearchResults {
    ThreadSearchResults {
        matches: results.matches.into_iter().map(hit_wire).collect(),
        total: count(results.total),
        has_more: results.next_offset.is_some(),
        next_offset: results.next_offset.map(count),
        truncated: results.truncated,
        index_complete: results.index_complete,
        index_progress: results.progress.map(|p| ThreadSearchProgress {
            indexed: count(p.indexed),
            total: count(p.total),
        }),
    }
}

fn hit_wire(m: SearchMatch) -> ThreadSearchHit {
    ThreadSearchHit {
        thread_id: m.thread_id,
        project_id: m.project_id,
        title: m.title,
        status: m.status,
        updated_at: m.updated_at,
        archived: m.archived,
        source: m.source,
        snippet: m.snippet,
        message_id: m.message_id,
        message_created_at: m.message_created_at,
        run_id: m.run_id.map(|run| RunId::from(run.as_str())),
    }
}
