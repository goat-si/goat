//! Search queries over the index (v1 `ThreadSearch.ts` hit rules; see the module docs).

use super::sqlite::ProgressHandlerGuard;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use goat2_contracts::{ProjectId, ThreadId, ThreadKind, ThreadSearchSource};
use goat2_host_kit::push::silence::is_no_reply_placeholder;
use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params_from_iter};

use super::rules::{
    self, MATCH_SCAN_LIMIT, MESSAGE_CANDIDATE_LIMIT, MESSAGE_HIT_LIMIT, MessageMatcher,
    MessageSearch,
};
use super::{
    CONTEXT_MAX, CONTEXT_TEXT_CHARS, ContextMessage, HITS_PER_THREAD_MAX, MatchContext,
    MessageRole, ROWID_SLOTS, SearchIndex, SearchMatch, SearchRequest, SearchResult, SearchResults,
    kind_from, kind_text, lock, parse_ms, parse_us, rowid_base, status_from, status_text,
};

/// Pieces of documents one search reads. A piece holds up to 16,000 characters.
const DOCUMENT_HIT_LIMIT: usize = 200;
/// Most time the query over documents may take, inside the search's own limit.
const DOCUMENT_QUERY_TIMEOUT: Duration = Duration::from_secs(1);
/// The title with curly apostrophes straight, for matching (the shown title keeps them).
const TITLE_STRAIGHT: &str = "replace(replace(t.title, '’', ''''), '‘', '''')";
/// Maximum wall-clock time a single SQLite search query may hold `SearchIndex::read`.
const SEARCH_QUERY_TIMEOUT: Duration = Duration::from_secs(5);
/// SQLite VM instruction interval between deadline checks in the progress handler.
const SEARCH_PROGRESS_OPCODES: i32 = 4_096;

impl SearchIndex {
    /// Search titles and finished messages (v1 `ThreadSearch.search` hit rules, `matchThreads`
    /// order): one best match per thread, threads newest first, at most 1,000 threads.
    pub fn search(&self, req: &SearchRequest) -> SearchResult<SearchResults> {
        self.search_with_budget(req, SEARCH_QUERY_TIMEOUT, SEARCH_PROGRESS_OPCODES)
    }

    pub(super) fn search_with_budget(
        &self,
        req: &SearchRequest,
        timeout: Duration,
        progress_ops: i32,
    ) -> SearchResult<SearchResults> {
        // A scope root names a thread of the machine that searches; resolved, it becomes thread ids.
        // Unresolved it would search every thread, so refuse it (fail closed).
        if req.scope_root.is_some() {
            return Err(super::SearchError::Store(
                "scope root not resolved to this machine's threads".into(),
            ));
        }
        // Writes made before this search are found: their index writes run on the indexer
        // thread, so wait for them (bounded; a timeout searches what is indexed).
        if !self.wait_indexed(super::SEARCH_WAITS_FOR_WRITES) {
            tracing::warn!("search ran before earlier index writes finished");
        }
        let conn = lock(&self.read);
        // One read transaction: completeness and every row come from the same snapshot, so a
        // rebuild emptying the index (one write transaction that also clears `complete`) is seen
        // either wholly or not at all.
        let snapshot = conn.unchecked_transaction()?;
        let (complete, pair_complete) = {
            let mut complete = false;
            let mut pair_complete = false;
            let mut stmt = snapshot.prepare_cached(
                "SELECT key, value FROM meta WHERE key IN ('complete', 'pairs_complete')",
            )?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let value: String = row.get(1)?;
                match key.as_str() {
                    "complete" => complete = value == "1",
                    "pairs_complete" => pair_complete = value == "1",
                    _ => {}
                }
            }
            (complete, pair_complete)
        };
        let index_complete = complete && pair_complete;
        let progress = (!index_complete).then(|| self.backfill_progress());
        let conn = &*snapshot;
        let empty = SearchResults {
            matches: Vec::new(),
            total: 0,
            truncated: false,
            next_offset: None,
            index_complete,
            progress,
            peer_warnings: Vec::new(),
            unavailable_hosts: Vec::new(),
            local_only: false,
        };
        let query = rules::bound_query(&req.query);
        let eligible = Eligibility::new(req);
        // Declared after `snapshot` so it drops (clearing the handler) BEFORE `snapshot` rolls back.
        let _deadline_guard = ProgressHandlerGuard::install(conn, timeout, progress_ops)?;
        let (mut found, message_rows_capped) = match rules::build_message_search(query, true) {
            Some(messages) => {
                let budget = Budget {
                    until: Instant::now() + timeout,
                    progress_ops,
                };
                word_matches(conn, query, req, &messages, &eligible, &budget)?
            }
            // v1 `matchThreads` (ThreadSearch.ts:703-771, 783): a query of at least two
            // characters with no word long enough for messages (two Latin letters such as
            // "CI") still finds titles holding it, ASCII case ignored. A message filter leaves
            // titles out, so such a query then finds nothing.
            None if query.trim().chars().count() >= 2 && !req.filters_messages() => {
                short_title_matches(conn, query.trim(), &eligible)?
            }
            None => return Ok(empty),
        };

        // Newest first, as goat_thread_list orders; card seq, then the id, break ties.
        found.sort_by(|a, b| b.key.cmp(&a.key));
        let truncated = message_rows_capped || found.len() > MATCH_SCAN_LIMIT;
        found.truncate(MATCH_SCAN_LIMIT);
        let total = found.len();
        let limit = req.limit.max(1);
        let context = req.context.min(CONTEXT_MAX);
        let mut matches: Vec<SearchMatch> = Vec::with_capacity(limit.min(total));
        for found in found.into_iter().skip(req.offset).take(limit) {
            let mut hit = found.hit;
            if context > 0
                && let Some(rowid) = found.rowid
            {
                hit.context = Some(neighbours(
                    conn,
                    hit.thread_id.as_str(),
                    rowid,
                    context,
                    hit.kind == Some(ThreadKind::Bot),
                )?);
            }
            matches.push(hit);
        }
        let next_offset = (req.offset + limit < total).then_some(req.offset + limit);
        Ok(SearchResults {
            matches,
            total,
            truncated,
            next_offset,
            index_complete,
            progress,
            peer_warnings: Vec::new(),
            unavailable_hosts: Vec::new(),
            local_only: false,
        })
    }
}

/// Matches with their order keys, and whether message rows were capped.
type Matches = (Vec<Found>, bool);

/// One match before paging.
struct Found {
    key: OrderKey,
    hit: SearchMatch,
    /// The matched message's rowid (None for a title hit), to read its neighbours.
    rowid: Option<i64>,
}

/// Newest first. One hit per thread: the thread's last update to the microsecond, then its card
/// seq (the store's single counter, for threads updated in the same microsecond), then the id.
/// Several hits per thread: the message's rowid (its time, see [super::alloc_rowid]); a title hit
/// takes its thread's last update on the same scale.
type OrderKey = (i64, i64, String);

#[cfg(test)]
thread_local! {
    /// The query over documents ends at once on this thread.
    pub(super) static NO_TIME_FOR_DOCUMENTS: std::cell::Cell<bool> =
        const { std::cell::Cell::new(false) };
}

/// The time a search has left, for the query over documents.
struct Budget {
    until: Instant,
    progress_ops: i32,
}

/// Message and title matches for a query with a long word (v1 `ThreadSearch.search` hit rules).
fn word_matches(
    conn: &Connection,
    query: &str,
    req: &SearchRequest,
    messages: &MessageSearch,
    eligible: &Eligibility,
    budget: &Budget,
) -> SearchResult<Matches> {
    let titles = rules::build_message_search(query, false)
        .expect("a query with a long token also has one without the index");
    let matcher = MessageMatcher::new(query);
    let (rows, scan_capped) = if req.titles_only {
        (Vec::new(), false)
    } else {
        message_hits(conn, &MESSAGES, messages, eligible, req)?
    };
    let mut message_rows_capped = scan_capped || rows.len() >= MESSAGE_HIT_LIMIT;
    // A time or role filter asks for messages: a title is neither.
    let title_rows = if req.filters_messages() {
        Vec::new()
    } else {
        title_hits(conn, &titles, eligible)?
    };
    // Last and with a time limit of its own, so documents never cost a match found above. The limit
    // ends with the query: what follows are lookups of single rows.
    let documents = if req.titles_only {
        Vec::new()
    } else {
        let left = budget.until.saturating_duration_since(Instant::now());
        let found = {
            let (limit, ops) = (left.min(DOCUMENT_QUERY_TIMEOUT), budget.progress_ops);
            #[cfg(test)]
            let (limit, ops) = if NO_TIME_FOR_DOCUMENTS.get() {
                (Duration::ZERO, 1)
            } else {
                (limit, ops)
            };
            let _limit = ProgressHandlerGuard::install(conn, limit, ops)?;
            message_hits(conn, &DOCUMENTS, messages, eligible, req)
        };
        match found {
            Ok((documents, capped)) => {
                message_rows_capped |= capped || documents.len() >= DOCUMENT_HIT_LIMIT;
                documents
            }
            Err(super::SearchError::Sql(why))
                if why.sqlite_error_code() == Some(rusqlite::ErrorCode::OperationInterrupted) =>
            {
                message_rows_capped = true;
                Vec::new()
            }
            Err(why) => return Err(why),
        }
    };
    let per_thread = req.hits_per_thread.clamp(1, HITS_PER_THREAD_MAX);
    let several = per_thread > 1;
    // Each thread's best hits, best first; an equal hit seen first (the newer one) stays first.
    let mut best: HashMap<String, Vec<Hit>> = HashMap::new();
    for row in rows.into_iter().chain(documents) {
        // Filter at read time so old indexes need no rebuild. Attached documents are not replies.
        if !within_times(req, &row.created_at)
            || (row.thread.kind == "bot"
                && row.role == "assistant"
                && row.file.is_empty()
                && is_no_reply_placeholder(&row.text))
        {
            continue;
        }
        let text: Vec<char> = rules::links_as_text(&row.text).chars().collect();
        let Some(m) = matcher.matches(&text) else {
            continue;
        };
        let hit = Hit {
            quality: m.quality,
            offset: m.offset,
            text,
            row,
        };
        let kept = best.entry(hit.row.thread.thread_id.clone()).or_default();
        // A message and the files it carries give one hit: the best of them.
        if !hit.row.file.is_empty()
            && let Some(same) = kept.iter().position(|h| {
                h.row.message_id == hit.row.message_id && h.row.run_id == hit.row.run_id
            })
        {
            if !hit.better_than(&kept[same]) {
                continue;
            }
            kept.remove(same);
        }
        let at = kept
            .iter()
            .position(|h| hit.better_than(h))
            .unwrap_or(kept.len());
        if at < per_thread {
            kept.insert(at, hit);
            kept.truncate(per_thread);
        }
    }
    let mut found: Vec<Found> = Vec::with_capacity(best.len());
    let mut seen: HashSet<String> = HashSet::new();
    for (id, hits) in best {
        seen.insert(id.clone());
        for hit in hits {
            let key = if several {
                (hit.row.rowid, hit.row.thread.card_seq, id.clone())
            } else {
                (
                    hit.row.thread.updated_us,
                    hit.row.thread.card_seq,
                    id.clone(),
                )
            };
            let source = if hit.row.role == "user" {
                ThreadSearchSource::User
            } else {
                ThreadSearchSource::Assistant
            };
            let rowid = if hit.row.file.is_empty() {
                hit.row.rowid
            } else {
                carrying_message(conn, &hit.row)?
            };
            let mut snippet = rules::build_search_snippet(&hit.text, hit.offset);
            if !hit.row.file.is_empty() {
                snippet = format!("{}: {snippet}", hit.row.file);
            }
            let hit = hit.row.thread.into_match(
                source,
                snippet,
                Some(hit.row.message_id),
                Some(hit.row.created_at),
                Some(hit.row.run_id).filter(|run| !run.is_empty()),
            );
            found.push(Found {
                key,
                hit,
                rowid: Some(rowid),
            });
        }
    }
    for thread in title_rows {
        if seen.contains(&thread.thread_id) {
            continue;
        }
        let title: Vec<char> = thread.title.chars().collect();
        let Some(m) = matcher.matches(&title) else {
            continue;
        };
        let mut key = thread.order_key();
        if several {
            key.0 = key.0.saturating_mul(ROWID_SLOTS);
        }
        let snippet = rules::build_search_snippet(&title, m.offset);
        found.push(Found {
            key,
            hit: thread.into_match(ThreadSearchSource::Title, snippet, None, None, None),
            rowid: None,
        });
    }
    Ok((found, message_rows_capped))
}

/// Titles holding `query`, ASCII case ignored (v1 `matchThreads` `LIKE '%query%'`).
fn short_title_matches(
    conn: &Connection,
    query: &str,
    eligible: &Eligibility,
) -> SearchResult<Matches> {
    let mut params: Vec<Value> = eligible.params.clone();
    params.push(Value::Text(query.to_owned()));
    let sql = format!(
        "SELECT {THREAD_COLUMNS} FROM threads AS t
         WHERE {} AND instr(lower(t.title), lower(?)) > 0",
        eligible.sql
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(params), thread_row)?
        .collect::<Result<Vec<_>, _>>()?;
    let needle: Vec<char> = query.chars().map(|c| c.to_ascii_lowercase()).collect();
    let mut found = Vec::with_capacity(rows.len());
    for thread in rows {
        let title: Vec<char> = thread.title.chars().collect();
        let folded: Vec<char> = title.iter().map(|c| c.to_ascii_lowercase()).collect();
        let at = (0..folded.len().saturating_sub(needle.len()) + 1)
            .find(|&i| folded[i..].starts_with(&needle))
            .unwrap_or(0);
        let key = thread.order_key();
        let snippet = rules::build_search_snippet(&title, at);
        found.push(Found {
            key,
            hit: thread.into_match(ThreadSearchSource::Title, snippet, None, None, None),
            rowid: None,
        });
    }
    Ok((found, false))
}

/// The rowid of the message that carries a document, for its neighbours; the document's own (the same
/// time) when the message has no text of its own.
fn carrying_message(conn: &Connection, piece: &MessageRow) -> SearchResult<i64> {
    Ok(conn
        .prepare_cached(
            "SELECT rowid FROM messages
             WHERE thread_id = ?1 AND message_id = ?2 AND run_id = ?3 AND indexed = 1",
        )?
        .query_row(
            [&piece.thread.thread_id, &piece.message_id, &piece.run_id],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(piece.rowid))
}

/// A best-match candidate: the best word match, then the message's own text before a file it carries,
/// then what the person wrote, then the newest
/// (ThreadSearch.ts:621 `compareHits`).
struct Hit {
    quality: f64,
    offset: usize,
    text: Vec<char>,
    row: MessageRow,
}

impl Hit {
    fn better_than(&self, other: &Hit) -> bool {
        if self.quality != other.quality {
            return self.quality > other.quality;
        }
        let own = |h: &Hit| h.row.file.is_empty();
        if own(self) != own(other) {
            return own(self);
        }
        let user = |h: &Hit| h.row.role == "user";
        if user(self) != user(other) {
            return user(self);
        }
        self.row.created_at > other.row.created_at
    }
}

struct ThreadRow {
    thread_id: String,
    title: String,
    project_id: Option<String>,
    status: String,
    updated_at: String,
    archived: bool,
    card_seq: i64,
    kind: String,
    side_chat: bool,
    updated_us: i64,
}

impl ThreadRow {
    fn order_key(&self) -> OrderKey {
        (self.updated_us, self.card_seq, self.thread_id.clone())
    }

    fn into_match(
        self,
        source: ThreadSearchSource,
        snippet: String,
        message_id: Option<String>,
        message_created_at: Option<String>,
        run_id: Option<String>,
    ) -> SearchMatch {
        SearchMatch {
            thread_id: ThreadId::from(self.thread_id.as_str()),
            project_id: self.project_id.as_deref().map(ProjectId::new),
            title: self.title,
            status: status_from(&self.status),
            updated_at: self.updated_at,
            archived: self.archived,
            source,
            snippet,
            message_id,
            message_created_at,
            run_id,
            host: None,
            host_name: None,
            kind: Some(kind_from(&self.kind)),
            side_chat: self.side_chat.then_some(true),
            context: None,
        }
    }
}

struct MessageRow {
    thread: ThreadRow,
    message_id: String,
    role: String,
    text: String,
    created_at: String,
    /// '' for a person's message.
    run_id: String,
    /// The message's rowid: its time (see [super::alloc_rowid]).
    rowid: i64,
    /// The file the text comes from; '' for the message's own text.
    file: String,
}

const THREAD_COLUMNS: &str = "t.thread_id, t.title, t.project_id, t.status, t.updated_at, \
     t.updated_us, t.archived, t.card_seq, t.kind, t.side_chat";

fn thread_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ThreadRow> {
    Ok(ThreadRow {
        thread_id: r.get(0)?,
        title: r.get(1)?,
        project_id: r.get(2)?,
        status: r.get(3)?,
        updated_at: r.get(4)?,
        updated_us: r.get(5)?,
        archived: r.get(6)?,
        card_seq: r.get(7)?,
        kind: r.get(8)?,
        side_chat: r.get(9)?,
    })
}

/// The thread filters, applied before every limit so other threads cannot use them up
/// (ThreadSearch.ts:225 `eligible`).
struct Eligibility {
    sql: String,
    params: Vec<Value>,
}

impl Eligibility {
    fn new(req: &SearchRequest) -> Self {
        let mut sql = String::from("1");
        let mut params = Vec::new();
        if !req.include_archived {
            sql.push_str(" AND t.archived = 0");
        }
        if let Some(kinds) = &req.kinds {
            sql.push_str(" AND t.kind IN (");
            sql.push_str(&vec!["?"; kinds.len()].join(", "));
            sql.push(')');
            params.extend(kinds.iter().map(|k| Value::Text(kind_text(k))));
            if kinds.is_empty() {
                sql.push_str(" AND 0");
            }
        }
        if req.exclude_side_chats {
            sql.push_str(" AND t.side_chat = 0");
        }
        if let Some(projects) = &req.project_ids {
            sql.push_str(" AND t.project_id IN (");
            sql.push_str(&vec!["?"; projects.len()].join(", "));
            sql.push(')');
            params.extend(projects.iter().map(|p| Value::Text(p.as_str().to_owned())));
            if projects.is_empty() {
                sql.push_str(" AND 0");
            }
        }
        if let Some(statuses) = &req.statuses {
            sql.push_str(" AND t.status IN (");
            sql.push_str(&vec!["?"; statuses.len()].join(", "));
            sql.push(')');
            params.extend(statuses.iter().map(|s| Value::Text(status_text(s))));
            if statuses.is_empty() {
                sql.push_str(" AND 0");
            }
        }
        for (bound, op) in [(&req.updated_after, ">="), (&req.updated_before, "<")] {
            if let Some(bound) = bound {
                sql.push_str(&format!(" AND t.updated_ms {op} ?"));
                params.push(Value::Integer(parse_ms(bound).unwrap_or(if op == ">=" {
                    i64::MAX
                } else {
                    i64::MIN
                })));
            }
        }
        if !req.exclude.is_empty() {
            sql.push_str(" AND t.thread_id NOT IN (");
            sql.push_str(&vec!["?"; req.exclude.len()].join(", "));
            sql.push(')');
            params.extend(
                req.exclude
                    .iter()
                    .map(|id| Value::Text(id.as_str().to_owned())),
            );
        }
        if let Some(ids) = &req.thread_ids {
            sql.push_str(" AND t.thread_id IN (");
            sql.push_str(&vec!["?"; ids.len()].join(", "));
            sql.push(')');
            params.extend(ids.iter().map(|id| Value::Text(id.as_str().to_owned())));
            if ids.is_empty() {
                sql.push_str(" AND 0");
            }
        }
        Self { sql, params }
    }
}

/// ` AND` clauses bounding `rowid` (a messages rowid column) to the request's message times.
/// The rowid only narrows ([within_times] decides): a rowid can step into the next microsecond,
/// and a message time that does not parse was given the time it was indexed.
fn time_bounds(req: &SearchRequest, rowid: &str, params: &mut Vec<Value>) -> String {
    let mut sql = String::new();
    // An unreadable bound matches nothing (the MCP and WS layers refuse one before this).
    if let Some(after) = &req.message_after {
        sql.push_str(&format!(" AND {rowid} >= ?"));
        params.push(Value::Integer(
            parse_us(after).map_or(i64::MAX, |_| rowid_base(after)),
        ));
    }
    if let Some(before) = &req.message_before {
        sql.push_str(&format!(" AND {rowid} < ?"));
        params.push(Value::Integer(
            parse_us(before).map_or(i64::MIN, |_| rowid_base(before)),
        ));
    }
    sql
}

/// The message time is inside the request's bounds (an unreadable time is outside any bound).
fn within_times(req: &SearchRequest, created_at: &str) -> bool {
    if req.message_after.is_none() && req.message_before.is_none() {
        return true;
    }
    let Some(at) = parse_us(created_at) else {
        return false;
    };
    let after = req.message_after.as_deref().map(parse_us);
    let before = req.message_before.as_deref().map(parse_us);
    after.is_none_or(|bound| bound.is_some_and(|b| at >= b))
        && before.is_none_or(|bound| bound.is_some_and(|b| at < b))
}

/// An ` AND` clause keeping the request's roles (`m` the messages alias).
fn role_filter(req: &SearchRequest, params: &mut Vec<Value>) -> String {
    let Some(roles) = &req.roles else {
        return String::new();
    };
    if roles.is_empty() {
        return " AND 0".to_owned();
    }
    params.extend(roles.iter().map(|r| Value::Text(r.as_str().to_owned())));
    format!(" AND m.role IN ({})", vec!["?"; roles.len()].join(", "))
}

/// Up to `n` messages of `thread_id` on each side of the message at `rowid`, oldest first. Only
/// messages that ran (`indexed = 1`): a queued input is not part of the conversation yet.
fn neighbours(
    conn: &Connection,
    thread_id: &str,
    rowid: i64,
    n: usize,
    bot: bool,
) -> SearchResult<MatchContext> {
    let read = |sql: &str| -> SearchResult<Vec<ContextMessage>> {
        let mut stmt = conn.prepare_cached(sql)?;
        let rows = stmt
            .query_map(rusqlite::params![thread_id, rowid, n as i64], |r| {
                let role: String = r.get(1)?;
                let text: String = r.get(3)?;
                if bot && role == "assistant" && is_no_reply_placeholder(&text) {
                    return Ok(None);
                }
                Ok(Some(ContextMessage {
                    message_id: r.get(0)?,
                    role: if role == "user" {
                        MessageRole::User
                    } else {
                        MessageRole::Assistant
                    },
                    created_at: r.get(2)?,
                    text: context_text(&text),
                }))
            })?
            .filter_map(Result::transpose)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    };
    let mut before = read(
        "SELECT message_id, role, created_at, text FROM messages
         WHERE thread_id = ?1 AND rowid < ?2 AND indexed = 1 ORDER BY rowid DESC LIMIT ?3",
    )?;
    before.reverse();
    let after = read(
        "SELECT message_id, role, created_at, text FROM messages
         WHERE thread_id = ?1 AND rowid > ?2 AND indexed = 1 ORDER BY rowid ASC LIMIT ?3",
    )?;
    Ok(MatchContext { before, after })
}

/// A neighbouring message on one line, cut to [CONTEXT_TEXT_CHARS] characters.
fn context_text(text: &str) -> String {
    let linked = rules::links_as_text(text);
    let flat = linked.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= CONTEXT_TEXT_CHARS {
        return flat;
    }
    let mut cut: String = flat.chars().take(CONTEXT_TEXT_CHARS - 1).collect();
    cut.push('…');
    cut
}

/// SQL that a `column` contains every substring and one spelling of every short non-ASCII word
/// (ThreadSearch.ts:308-324).
fn narrowing(column: &str, search: &MessageSearch, params: &mut Vec<Value>) -> String {
    let mut sql = String::from("1");
    let accented = rules::holds_accented_latin(column);
    for s in &search.substrings {
        sql.push_str(&format!(
            " AND (instr(lower({column}), ?) > 0 OR (({accented}) AND {column} GLOB ?))"
        ));
        params.push(Value::Text(s.token.clone()));
        params.push(Value::Text(s.accent_insensitive.clone()));
    }
    for spellings in &search.short_spellings {
        let any = vec![format!("instr({column}, ?) > 0"); spellings.len()].join(" OR ");
        sql.push_str(&format!(" AND ({any})"));
        params.extend(spellings.iter().map(|s| Value::Text(s.clone())));
    }
    sql
}

/// One set of rows a query reads: messages, or pieces of the documents they carry. Both have the
/// same columns, and each has its own limits, so a long document never hides an older message.
struct Source {
    rows: &'static str,
    search: &'static str,
    pairs: &'static str,
    /// SQL for the file name.
    name: &'static str,
    hit_limit: usize,
}

const MESSAGES: Source = Source {
    rows: "messages",
    search: "message_search",
    pairs: "pair_search",
    name: "''",
    hit_limit: MESSAGE_HIT_LIMIT,
};

const DOCUMENTS: Source = Source {
    rows: "document_text",
    search: "document_search",
    pairs: "document_pairs",
    name: "m.name",
    hit_limit: DOCUMENT_HIT_LIMIT,
};

/// The newest candidates of one source through its trigram or pair index.
fn message_hits(
    conn: &Connection,
    source: &Source,
    search: &MessageSearch,
    eligible: &Eligibility,
    req: &SearchRequest,
) -> SearchResult<(Vec<MessageRow>, bool)> {
    let Source {
        rows,
        search: fts_table,
        pairs: pair_table,
        name,
        hit_limit,
    } = source;
    let mut params: Vec<Value> = Vec::new();
    let mut scan_capped = false;
    let sql = if let Some((pairs, long)) = &search.pair_match {
        params.push(Value::Text(pairs.clone()));
        let bounds = time_bounds(req, &format!("{pair_table}.rowid"), &mut params);
        params.extend(eligible.params.iter().cloned());
        let roles = role_filter(req, &mut params);
        let intersection = if let Some(long) = long {
            params.push(Value::Text(long.clone()));
            format!("INTERSECT SELECT rowid FROM {fts_table} WHERE {fts_table} MATCH ?")
        } else {
            String::new()
        };
        let narrow = narrowing("m.text", search, &mut params);
        format!(
            "WITH candidates AS MATERIALIZED (
            SELECT {pair_table}.rowid FROM {pair_table} WHERE {pair_table} MATCH ?{bounds}
            AND EXISTS (SELECT 1 FROM {rows} AS m JOIN threads AS t ON t.thread_id = m.thread_id
                        WHERE m.rowid = {pair_table}.rowid AND {}{roles})
            {intersection} ORDER BY 1 DESC LIMIT {MESSAGE_CANDIDATE_LIMIT}
        ) SELECT {THREAD_COLUMNS}, m.message_id, m.role, m.text, m.created_at, m.run_id, m.rowid, {name}
        FROM candidates c JOIN {rows} m ON m.rowid = c.rowid
        JOIN threads t ON t.thread_id = m.thread_id
        WHERE {narrow} ORDER BY c.rowid DESC LIMIT {hit_limit}",
            eligible.sql
        )
    } else {
        match &search.fts_match {
            Some(fts) => {
                params.push(Value::Text(fts.clone()));
                let bounds = time_bounds(req, &format!("{fts_table}.rowid"), &mut params);
                // How many of the newest index hits the filters may pass over. A thread or subtree
                // search reads every hit of its few threads instead, so an older thread's messages
                // are not crowded out by newer hits elsewhere.
                let window = if req.thread_ids.is_some() {
                    String::new()
                } else {
                    params.push(Value::Text(fts.clone()));
                    let inner = time_bounds(req, "rowid", &mut params);
                    params.push(Value::Integer(MESSAGE_CANDIDATE_LIMIT as i64 - 1));
                    format!(
                        " AND {fts_table}.rowid >= coalesce((
                     SELECT rowid FROM {fts_table} WHERE {fts_table} MATCH ?{inner}
                     ORDER BY rowid DESC LIMIT 1 OFFSET ?), -9223372036854775808)"
                    )
                };
                params.extend(eligible.params.iter().cloned());
                let roles = role_filter(req, &mut params);
                let narrow = narrowing("m.text", search, &mut params);
                format!(
                    "SELECT {THREAD_COLUMNS}, m.message_id, m.role, m.text, m.created_at, m.run_id,
                   m.rowid, {name}
                 FROM {fts_table}
                 JOIN {rows} AS m ON m.rowid = {fts_table}.rowid
                 JOIN threads AS t ON t.thread_id = m.thread_id
                 WHERE {fts_table} MATCH ?{bounds}{window}
                   AND {}{roles} AND {narrow}
                 ORDER BY {fts_table}.rowid DESC
                 LIMIT {hit_limit}",
                    eligible.sql
                )
            }
            None => {
                // A lone Hangul syllable has no index term: scan the newest messages that pass the
                // thread, time and role filters, at most MESSAGE_CANDIDATE_LIMIT of them, and say
                // so when older ones were left out.
                let bounds = time_bounds(req, "m.rowid", &mut params);
                params.extend(eligible.params.iter().cloned());
                let roles = role_filter(req, &mut params);
                let filtered = format!(
                    "FROM {rows} AS m JOIN threads AS t ON t.thread_id = m.thread_id
                     WHERE m.indexed = 1{bounds} AND {}{roles}",
                    eligible.sql
                );
                scan_capped = conn.query_row(
                    &format!("SELECT EXISTS(SELECT 1 {filtered} ORDER BY m.rowid DESC LIMIT 1 OFFSET {MESSAGE_CANDIDATE_LIMIT})"),
                    params_from_iter(params.iter()),
                    |row| row.get::<_, bool>(0),
                )?;
                let narrow = narrowing("m.text", search, &mut params);
                format!("WITH candidates AS MATERIALIZED (
                    SELECT m.rowid {filtered} ORDER BY m.rowid DESC LIMIT {MESSAGE_CANDIDATE_LIMIT}
                ) SELECT {THREAD_COLUMNS}, m.message_id, m.role, m.text, m.created_at, m.run_id, m.rowid, {name}
                FROM candidates c JOIN {rows} m ON m.rowid = c.rowid
                JOIN threads t ON t.thread_id = m.thread_id
                WHERE {narrow} ORDER BY c.rowid DESC LIMIT {hit_limit}")
            }
        }
    };
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(params), |r| {
            Ok(MessageRow {
                thread: thread_row(r)?,
                message_id: r.get(10)?,
                role: r.get(11)?,
                text: r.get(12)?,
                created_at: r.get(13)?,
                run_id: r.get(14)?,
                rowid: r.get(15)?,
                file: r.get(16)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok((rows, scan_capped))
}

/// Threads whose title holds every token (checked again by the matcher).
fn title_hits(
    conn: &Connection,
    search: &MessageSearch,
    eligible: &Eligibility,
) -> SearchResult<Vec<ThreadRow>> {
    let mut params: Vec<Value> = eligible.params.clone();
    // Curly apostrophes straight, as the query and the stored message text have them.
    let narrow = narrowing(TITLE_STRAIGHT, search, &mut params);
    let sql = format!(
        "SELECT {THREAD_COLUMNS} FROM threads AS t WHERE {} AND {narrow}",
        eligible.sql
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(params), thread_row)?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}
