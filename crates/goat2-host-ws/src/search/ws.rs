//! The UI's `search_threads` frame (P5-S): a read served outside the host's command path, as the
//! workspace file reads are. Its `clientRequestId` is reserved with its arguments
//! ([WsHost::reserve_read]): another command or other arguments under the key are an
//! `idempotency_conflict`, an identical repeat searches again (nothing is replayed). The index is
//! read on a blocking thread. The frame's bounds (query, limit, projectIds) are serde's.

use std::sync::Arc;

use goat2_contracts::limits::CARD_TITLE_MAX_CHARS;
use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, ProjectId, RunId, SearchSnippet, THREAD_SEARCH_HOSTS_MAX,
    THREAD_SEARCH_LIMIT_MAX, ThreadId, ThreadKind, ThreadSearchContextLine, ThreadSearchHit,
    ThreadSearchHitContext, ThreadSearchProgress, ThreadSearchResults, ThreadSearchRole,
    ThreadSearchScope,
};
use serde_json::Value;

use super::federated::{PeerSearchClient, search_with_peers};
use super::scope::{subtree_thread_ids, time_bound};
use super::{ContextMessage, MessageRole, SearchIndex, SearchMatch, SearchRequest, SearchResults};
use crate::api::{Reason, WsHost, command_error};

/// v1 `buildSearchSnippet` length (SearchSnippet), in UTF-16 units.
const SNIPPET_MAX_UTF16: usize = 240;

/// A `search_threads` frame taken apart.
pub struct Taken {
    pub req_id: String,
    /// The key and the arguments it is reserved with (the frame without `reqId`).
    key: String,
    args: Value,
    pub request: SearchRequest,
    /// The frame's `scope` and `threadId`, resolved against the host's cards in [serve].
    scope: Option<ThreadSearchScope>,
    thread_id: Option<ThreadId>,
    since: Option<String>,
    until: Option<String>,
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
            kinds,
            exclude_side_chats,
            limit,
            offset,
            hosts,
            scope,
            thread_id,
            since,
            until,
            roles,
            hits_per_thread,
            context_messages,
        } => {
            let mut request = request(
                query.0,
                project_ids,
                include_archived,
                titles_only,
                kinds,
                exclude_side_chats,
                limit,
                offset,
                hosts,
            );
            request.roles = roles.map(|roles| {
                roles
                    .into_iter()
                    .map(|role| match role {
                        ThreadSearchRole::User => MessageRole::User,
                        ThreadSearchRole::Assistant => MessageRole::Assistant,
                    })
                    .collect()
            });
            request.hits_per_thread = hits_per_thread.unwrap_or(1) as usize;
            request.context = context_messages.unwrap_or(0) as usize;
            Ok(Taken {
                req_id,
                key: client_request_id,
                args,
                request,
                scope,
                thread_id,
                since,
                until,
            })
        }
        other => Err(other),
    }
}

#[allow(clippy::too_many_arguments)]
fn request(
    query: String,
    project_ids: Option<Vec<ProjectId>>,
    include_archived: Option<bool>,
    titles_only: Option<bool>,
    kinds: Option<Vec<ThreadKind>>,
    exclude_side_chats: Option<bool>,
    limit: Option<u32>,
    offset: Option<u32>,
    hosts: Option<Vec<String>>,
) -> SearchRequest {
    SearchRequest {
        for_person: true,
        query,
        project_ids,
        include_archived: include_archived == Some(true),
        titles_only: titles_only == Some(true),
        kinds,
        exclude_side_chats: exclude_side_chats == Some(true),
        hosts,
        limit: limit.unwrap_or(THREAD_SEARCH_LIMIT_MAX) as usize,
        offset: offset.unwrap_or(0) as usize,
        ..SearchRequest::default()
    }
}

/// Reserve the frame's key, then search: the `command_result` for one `search_threads` frame.
pub async fn serve(host: &dyn WsHost, mut taken: Taken) -> HostFrame {
    if let Err(error) = host.reserve_read(&taken.key, taken.args).await {
        return HostFrame::command_err(taken.req_id, error);
    }
    let scoped = apply_scope(
        &mut taken.request,
        taken.scope,
        taken.thread_id,
        taken.since,
        taken.until,
        &|| host.store().cards(),
    );
    if let Err(message) = scoped {
        return HostFrame::command_err(taken.req_id, command_error(Reason::InvalidParams, message));
    }
    reply_with_peers(
        host.search_index(),
        host.peer_search_client(),
        taken.req_id,
        taken.request,
    )
    .await
}

/// The frame's W4-1 fields onto `request`: a `thread` or `subtree` scope becomes the thread ids
/// (from `cards`), `project` needs `projectIds`, `all` takes none, and `since` / `until` become
/// message time bounds. Err is the `invalid_params` message.
pub(crate) fn apply_scope(
    request: &mut SearchRequest,
    scope: Option<ThreadSearchScope>,
    thread_id: Option<ThreadId>,
    since: Option<String>,
    until: Option<String>,
    cards: &dyn Fn() -> Vec<goat2_contracts::ThreadCard>,
) -> Result<(), &'static str> {
    let bound = |raw: Option<String>, until: bool| match raw {
        None => Ok(None),
        Some(raw) => time_bound(&raw, until)
            .map(Some)
            .ok_or("since and until take an RFC 3339 time or a YYYY-MM-DD date"),
    };
    request.message_after = bound(since, false)?;
    request.message_before = bound(until, true)?;
    if let (Some(after), Some(before)) = (&request.message_after, &request.message_before)
        && after >= before
    {
        return Err("since must be before until");
    }
    if request.hosts.is_some()
        && (request.roles.is_some()
            || request.message_after.is_some()
            || request.message_before.is_some()
            || request.hits_per_thread > 1
            || request.context > 0)
    {
        return Err(
            "since, until, roles, hitsPerThread and contextMessages search this machine only: no hosts",
        );
    }
    match scope {
        Some(scope @ (ThreadSearchScope::Thread | ThreadSearchScope::Subtree)) => {
            let Some(root) = thread_id else {
                return Err("scope thread and subtree need threadId");
            };
            if request.project_ids.is_some() || request.hosts.is_some() {
                return Err("scope thread and subtree take no projectIds or hosts");
            }
            let cards = cards();
            if !cards.iter().any(|c| c.id == root) {
                return Err("no such thread on this machine");
            }
            request.thread_ids = Some(if scope == ThreadSearchScope::Thread {
                vec![root]
            } else {
                subtree_thread_ids(&cards, &root).thread_ids
            });
        }
        _ if thread_id.is_some() => return Err("threadId needs scope thread or subtree"),
        Some(ThreadSearchScope::Project)
            if request.project_ids.as_ref().is_none_or(Vec::is_empty) =>
        {
            return Err("scope project needs projectIds");
        }
        Some(ThreadSearchScope::All) if request.project_ids.is_some() => {
            return Err("scope all takes no projectIds");
        }
        _ => {}
    }
    Ok(())
}

/// Search `index` (None: this host serves no search) and answer.
pub async fn reply(
    index: Option<Arc<SearchIndex>>,
    req_id: String,
    request: SearchRequest,
) -> HostFrame {
    let peers = index.as_ref().and_then(|idx| idx.peer_search_client());
    reply_with_peers(index, peers, req_id, request).await
}

/// Search `index` plus optional connected peers and answer.
pub async fn reply_with_peers(
    index: Option<Arc<SearchIndex>>,
    peers: Option<Arc<dyn PeerSearchClient>>,
    req_id: String,
    request: SearchRequest,
) -> HostFrame {
    let Some(index) = index else {
        return HostFrame::command_err(
            req_id,
            command_error(Reason::NotAvailable, "thread search is off on this host"),
        );
    };
    match search_with_peers(index, peers, request).await {
        Err(error) => {
            // The detail (SQLite or store text) stays in the host log, never on the wire.
            tracing::warn!(%error, "search_threads failed");
            HostFrame::command_err(
                req_id,
                command_error(Reason::Internal, "thread search failed"),
            )
        }
        Ok(results) => HostFrame::command_ok(
            req_id,
            CommandValue {
                search_threads: Some(Box::new(results_wire(results))),
                ..Default::default()
            },
        ),
    }
}

/// Thread searches running at once on one connection; later ones wait for a slot, so a UI
/// searching on every keystroke cannot pile up index reads.
pub const SEARCHES_IN_FLIGHT: usize = 2;
/// Searches that may wait for a slot on one connection; past that a search answers
/// `search_busy` (resource_exhausted, retryable) at once (lane C review P2).
pub const SEARCHES_WAITING: usize = 8;

/// One connection's search admission: at most [SEARCHES_IN_FLIGHT] running and
/// [SEARCHES_WAITING] waiting.
#[derive(Clone)]
pub struct Gate {
    slots: Arc<tokio::sync::Semaphore>,
    pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl Default for Gate {
    fn default() -> Self {
        Self {
            slots: Arc::new(tokio::sync::Semaphore::new(SEARCHES_IN_FLIGHT)),
            pending: Arc::default(),
        }
    }
}

/// A search let in: counts as pending until dropped.
pub struct Admitted {
    slots: Arc<tokio::sync::Semaphore>,
    pending: Arc<std::sync::atomic::AtomicUsize>,
}

impl Drop for Admitted {
    fn drop(&mut self) {
        self.pending
            .fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Admitted {
    /// Wait for a running slot.
    pub async fn slot(&self) -> Option<tokio::sync::OwnedSemaphorePermit> {
        self.slots.clone().acquire_owned().await.ok()
    }
}

impl Gate {
    /// Let a search in, or None when the connection has as many running and waiting as it may.
    pub fn admit(&self) -> Option<Admitted> {
        use std::sync::atomic::Ordering::SeqCst;
        self.pending
            .fetch_update(SeqCst, SeqCst, |n| {
                (n < SEARCHES_IN_FLIGHT + SEARCHES_WAITING).then_some(n + 1)
            })
            .ok()?;
        Some(Admitted {
            slots: self.slots.clone(),
            pending: self.pending.clone(),
        })
    }
}

/// The answer to a search the connection's [Gate] refused.
pub fn busy(req_id: String) -> HostFrame {
    HostFrame::command_err(
        req_id,
        command_error(
            Reason::SearchBusy,
            "too many thread searches on this connection; try again",
        ),
    )
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The answer, within its own bounds: at most [THREAD_SEARCH_LIMIT_MAX] hits, titles of at most
/// [CARD_TITLE_MAX_CHARS] characters, snippets of at most 240 UTF-16 units.
pub(crate) fn results_wire(results: SearchResults) -> ThreadSearchResults {
    ThreadSearchResults {
        matches: results
            .matches
            .into_iter()
            .take(THREAD_SEARCH_LIMIT_MAX as usize)
            .map(hit_wire)
            .collect(),
        total: count(results.total),
        has_more: results.next_offset.is_some(),
        next_offset: results.next_offset.map(count),
        truncated: results.truncated,
        index_complete: results.index_complete,
        index_progress: results.progress.map(|p| ThreadSearchProgress {
            indexed: count(p.indexed),
            total: count(p.total),
        }),
        unavailable_hosts: (!results.unavailable_hosts.is_empty()).then(|| {
            results
                .unavailable_hosts
                .into_iter()
                .take(THREAD_SEARCH_HOSTS_MAX)
                .collect()
        }),
        local_only: results.local_only.then_some(true),
    }
}

/// The longest prefix of `text` within `max` UTF-16 units (a whole character at the end).
fn clamp_utf16(text: String, max: usize) -> String {
    let mut used = 0;
    for (at, c) in text.char_indices() {
        used += c.len_utf16();
        if used > max {
            return text[..at].to_owned();
        }
    }
    text
}

pub(super) fn hit_wire(m: SearchMatch) -> ThreadSearchHit {
    ThreadSearchHit {
        thread_id: m.thread_id,
        project_id: m.project_id,
        title: m.title.chars().take(CARD_TITLE_MAX_CHARS).collect(),
        status: m.status,
        updated_at: m.updated_at,
        archived: m.archived,
        source: m.source,
        snippet: SearchSnippet(clamp_utf16(m.snippet, SNIPPET_MAX_UTF16)),
        message_id: m.message_id,
        message_created_at: m.message_created_at,
        run_id: m.run_id.map(|run| RunId::from(run.as_str())),
        host: m.host,
        host_name: m
            .host_name
            .map(|n| {
                n.trim()
                    .chars()
                    .take(CARD_TITLE_MAX_CHARS)
                    .collect::<String>()
            })
            .filter(|n| !n.is_empty()),
        kind: m.kind,
        side_chat: m.side_chat,
        context: m.context.map(|context| ThreadSearchHitContext {
            before: context.before.into_iter().map(context_line).collect(),
            after: context.after.into_iter().map(context_line).collect(),
        }),
    }
}

fn context_line(m: ContextMessage) -> ThreadSearchContextLine {
    ThreadSearchContextLine {
        message_id: m.message_id,
        role: match m.role {
            MessageRole::User => ThreadSearchRole::User,
            MessageRole::Assistant => ThreadSearchRole::Assistant,
        },
        created_at: m.created_at,
        text: m.text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_snippet_is_cut_to_240_utf16_units_at_a_whole_character() {
        // 239 units, then a character of two units: it does not fit and is left out whole.
        let text = format!("{}😀", "a".repeat(239));
        assert_eq!(clamp_utf16(text, SNIPPET_MAX_UTF16), "a".repeat(239));
        assert_eq!(
            clamp_utf16("😀".repeat(120), SNIPPET_MAX_UTF16),
            "😀".repeat(120)
        );
    }

    #[tokio::test]
    async fn a_connection_runs_two_searches_lets_eight_wait_and_refuses_the_next() {
        let gate = Gate::default();
        let admitted: Vec<Admitted> = (0..SEARCHES_IN_FLIGHT + SEARCHES_WAITING)
            .map(|_| gate.admit().expect("within the bound"))
            .collect();
        assert!(
            gate.admit().is_none(),
            "an eleventh search waits for nothing"
        );
        let first = admitted[0].slot().await.unwrap();
        let second = admitted[1].slot().await.unwrap();
        // Both running slots are taken: a third search waits.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(50), admitted[2].slot())
                .await
                .is_err()
        );
        drop((first, second));
        let mut admitted = admitted;
        admitted.pop();
        assert!(gate.admit().is_some(), "a finished search makes room");
    }
}
