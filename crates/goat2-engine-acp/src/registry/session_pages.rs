//! ACP `session/list` pagination hardening, empty `nextCursor` preservation, and literal-whitespace
//! path retention.
//!
//! Ported from T3Code:
//! - `#48338` (`packages/provider-acp-registry/src/server/sessionPages.ts` + `probe.ts`): preserve
//!   native sessions past 256 on a single agent page via short-lived opaque continuation cursors.
//! - `#48476` (`probe.ts`): preserve an empty string `nextCursor: ""` as `Some("")` rather than
//!   coercing it to `None`, so "Load more" stays active for agents that emit empty-string cursors.
//! - `#48340` (`probe.ts` + `acpRegistry.ts`): preserve literal leading/trailing whitespace in
//!   `cwd` and `additionalDirectories` while still rejecting blank-only paths.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::contracts::{AcpRegistryListSessionsResult, AcpRegistrySession};
use super::schema::{js_len, js_trim};

/// Maximum sessions emitted per `AcpRegistryListSessionsResult` page (matches contract `max_items`).
pub const MAX_LISTED_SESSIONS: usize = 256;
/// Maximum live continuation pages held in memory at once.
pub const MAX_CONTINUATIONS: usize = 16;
/// Expired or evicted tokens a store still recognizes as its own.
pub const MAX_RETIRED_TOKENS: usize = 256;
/// Time-to-live for an in-memory continuation page.
pub const CONTINUATION_TTL: Duration = Duration::from_secs(10 * 60);
/// Legacy cursor length limit on `AcpRegistryListSessionsResult.next_cursor`.
pub const LEGACY_SESSION_CURSOR_MAX_LENGTH: usize = 2_048;
/// Hard ceiling on any agent-returned `nextCursor` (matches v1 `probe.ts` cap).
pub const MAX_AGENT_SESSION_CURSOR_LENGTH: usize = 65_536;
/// Maximum `sessionId` UTF-16 length.
const MAX_SESSION_ID_LENGTH: usize = 1_024;
/// Maximum `cwd` / `additionalDirectories` entry UTF-16 length.
const MAX_SESSION_PATH_LENGTH: usize = 4_096;
/// Maximum `additionalDirectories` entries per session.
const MAX_ADDITIONAL_DIRECTORIES: usize = 32;
/// Maximum `title` UTF-16 length.
const MAX_TITLE_LENGTH: usize = 1_024;
/// Maximum `updatedAt` UTF-16 length.
const MAX_UPDATED_AT_LENGTH: usize = 128;
/// Prefix for store-generated continuation cursors.
const CONTINUATION_PREFIX: &str = "goat-sessions-";
/// Prefix for store-generated tokens standing for an over-long agent cursor.
const LONG_CURSOR_PREFIX: &str = "goat-cursor-";

/// Uncapped result parsed from one raw ACP `session/list` JSON response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawSessionPage {
    pub sessions: Vec<AcpRegistrySession>,
    /// Agent-supplied `nextCursor` when it fits within [LEGACY_SESSION_CURSOR_MAX_LENGTH].
    /// Preserves `Some("")` verbatim (`#48476`); `None` only when absent, `null`, or moved to
    /// `long_next_cursor`.
    pub next_cursor: Option<String>,
    /// Agent-supplied `nextCursor` longer than [LEGACY_SESSION_CURSOR_MAX_LENGTH] (up to
    /// [MAX_AGENT_SESSION_CURSOR_LENGTH]).
    pub long_next_cursor: Option<String>,
    pub can_load: bool,
    pub can_resume: bool,
    pub can_delete: bool,
}

impl RawSessionPage {
    /// Effective agent cursor regardless of length.
    pub fn effective_next_cursor(&self) -> Option<&str> {
        self.long_next_cursor
            .as_deref()
            .or(self.next_cursor.as_deref())
    }

    fn into_list_result(self) -> AcpRegistryListSessionsResult {
        AcpRegistryListSessionsResult {
            sessions: self.sessions,
            truncated: None,
            next_cursor: self.next_cursor,
            continuation: None,
            can_load: self.can_load,
            can_resume: self.can_resume,
            can_delete: self.can_delete,
        }
    }
}

/// Errors produced while parsing or paginating ACP `session/list` responses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionPageError {
    CursorTooLong,
    ContinuationExpired,
    RepeatedCursor(String),
}

impl std::fmt::Display for SessionPageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::CursorTooLong => {
                f.write_str("The ACP agent returned a session page cursor that is too long.")
            }
            Self::ContinuationExpired => {
                f.write_str("The ACP session list expired. List sessions again.")
            }
            // The cursor is the agent's opaque data: kept out of the message.
            Self::RepeatedCursor(_) => {
                f.write_str("The ACP agent repeated the same session list cursor.")
            }
        }
    }
}

impl std::error::Error for SessionPageError {}

fn bounded_opaque_value(value: Option<&str>, max_len: usize) -> Option<String> {
    let value = value?;
    if !value.is_empty() && value == js_trim(value) && js_len(value) <= max_len {
        Some(value.to_owned())
    } else {
        None
    }
}

/// T3Code `#48340`: preserve literal leading/trailing whitespace in directory paths while
/// rejecting blank-only strings and oversized paths.
pub fn bounded_non_blank_path(value: Option<&str>, max_len: usize) -> Option<String> {
    let value = value?;
    if js_len(value) <= max_len && !js_trim(value).is_empty() {
        Some(value.to_owned())
    } else {
        None
    }
}

fn bounded_optional_text(value: Option<&str>, max_len: usize) -> Option<String> {
    let trimmed = js_trim(value?);
    if trimmed.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut utf16 = 0;
    for ch in trimmed.chars() {
        let len = ch.len_utf16();
        if utf16 + len > max_len {
            break;
        }
        out.push(ch);
        utf16 += len;
    }
    (!out.is_empty()).then_some(out)
}

/// Parse one raw ACP `session/list` JSON response without truncating past 256 sessions (`#48338`),
/// while preserving an empty string `nextCursor: ""` (`#48476`) and literal edge whitespace in
/// session directory paths (`#48340`).
pub fn parse_list_sessions_page(
    raw: &Value,
    can_load: bool,
    can_resume: bool,
    can_delete: bool,
) -> Result<RawSessionPage, SessionPageError> {
    let raw_cursor = match raw.get("nextCursor") {
        Some(Value::String(cursor)) => Some(cursor.as_str()),
        _ => None,
    };
    if let Some(cursor) = raw_cursor
        && js_len(cursor) > MAX_AGENT_SESSION_CURSOR_LENGTH
    {
        return Err(SessionPageError::CursorTooLong);
    }

    let sessions = raw
        .get("sessions")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let session_id = bounded_opaque_value(
                        entry.get("sessionId").and_then(Value::as_str),
                        MAX_SESSION_ID_LENGTH,
                    )?;
                    let cwd = bounded_non_blank_path(
                        entry.get("cwd").and_then(Value::as_str),
                        MAX_SESSION_PATH_LENGTH,
                    )?;
                    let additional_directories = entry
                        .get("additionalDirectories")
                        .and_then(Value::as_array)
                        .map(|dirs| {
                            dirs.iter()
                                .filter_map(|dir| {
                                    bounded_non_blank_path(dir.as_str(), MAX_SESSION_PATH_LENGTH)
                                })
                                .take(MAX_ADDITIONAL_DIRECTORIES)
                                .collect()
                        })
                        .unwrap_or_default();
                    let title = bounded_optional_text(
                        entry.get("title").and_then(Value::as_str),
                        MAX_TITLE_LENGTH,
                    );
                    let updated_at = bounded_optional_text(
                        entry.get("updatedAt").and_then(Value::as_str),
                        MAX_UPDATED_AT_LENGTH,
                    );
                    Some(AcpRegistrySession {
                        session_id,
                        cwd,
                        additional_directories,
                        title,
                        updated_at,
                        imported_thread_id: None,
                        native_history_pending: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();

    // `#48476`: preserve `Some("")` verbatim (`is_some` check, NOT truthiness).
    let (next_cursor, long_next_cursor) = match raw_cursor {
        Some(cursor) if js_len(cursor) > LEGACY_SESSION_CURSOR_MAX_LENGTH => {
            (None, Some(cursor.to_owned()))
        }
        Some(cursor) => (Some(cursor.to_owned()), None),
        None => (None, None),
    };

    Ok(RawSessionPage {
        sessions,
        next_cursor,
        long_next_cursor,
        can_load,
        can_resume,
        can_delete,
    })
}

/// Guard against a broken agent returning the exact same `nextCursor` that was just requested
/// (including repeated empty cursors), preventing infinite pagination loops.
pub fn guard_next_cursor(
    requested_cursor: Option<&str>,
    returned_cursor: Option<&str>,
) -> Result<(), SessionPageError> {
    if let (Some(req), Some(ret)) = (requested_cursor, returned_cursor)
        && req == ret
    {
        return Err(SessionPageError::RepeatedCursor(ret.to_owned()));
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct Continuation {
    cwd: String,
    listed: RawSessionPage,
    expires_at: Instant,
    order: u64,
}

/// An agent cursor longer than the contract's [LEGACY_SESSION_CURSOR_MAX_LENGTH], kept here behind a
/// short token so the next page can still be asked for.
#[derive(Debug, Clone)]
struct LongCursor {
    cwd: String,
    cursor: String,
    expires_at: Instant,
    order: u64,
}

/// What [SessionPageStore::begin] decided for one request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageStep {
    /// The page came from a stored continuation; the agent is not asked.
    Served(AcpRegistryListSessionsResult),
    /// Ask the agent for `session/list` with this cursor, then hand the answer to
    /// [SessionPageStore::complete].
    Fetch { agent_cursor: Option<String> },
}

/// Paginates uncapped ACP `session/list` responses into <= 256-session slices backed by
/// short-lived opaque continuation cursors (`#48338`), passing agent cursors (including `""`,
/// `#48476`) through untouched once a slice finishes. Agent cursors too long for the contract
/// travel as a stored token.
///
/// A request is [Self::begin] then, when it says [PageStep::Fetch], [Self::complete] with the
/// agent's answer. Each step is one call, so a caller holding the store in a mutex fetches between
/// them without holding the lock and no other request can change what `begin` decided.
#[derive(Debug)]
pub struct SessionPageStore {
    continuations: HashMap<String, Continuation>,
    long_cursors: HashMap<String, LongCursor>,
    /// Tokens this store handed out that expired or were evicted, newest last (at most
    /// [MAX_RETIRED_TOKENS]): asking with one is [SessionPageError::ContinuationExpired], never
    /// a cursor sent to the agent.
    retired: std::collections::VecDeque<String>,
    /// Random per store, so two stores (instances, or one instance after a reset) never hand out
    /// the same token and a token cannot be guessed.
    store_id: String,
    ttl: Duration,
    next_id: u64,
}

impl Default for SessionPageStore {
    fn default() -> Self {
        Self::new(CONTINUATION_TTL)
    }
}

impl SessionPageStore {
    pub fn new(ttl: Duration) -> Self {
        Self {
            continuations: HashMap::new(),
            long_cursors: HashMap::new(),
            retired: std::collections::VecDeque::new(),
            store_id: uuid::Uuid::new_v4().simple().to_string(),
            ttl,
            next_id: 0,
        }
    }

    /// First step of one request for `cwd` with the client's `cursor`: serve a stored slice, or
    /// say which agent cursor to fetch with. Only membership marks a stored token: agent cursors
    /// are opaque and may look like ours.
    pub fn begin(
        &mut self,
        now: Instant,
        cwd: &str,
        cursor: Option<&str>,
    ) -> Result<PageStep, SessionPageError> {
        if cursor.is_some_and(|token| self.retired.iter().any(|t| t == token)) {
            return Err(SessionPageError::ContinuationExpired);
        }
        if let Some(entry) = cursor.and_then(|token| self.continuations.get(token)) {
            if entry.cwd != cwd || entry.expires_at <= now {
                return Err(SessionPageError::ContinuationExpired);
            }
            let page = entry.listed.clone();
            return Ok(PageStep::Served(self.slice(now, cwd, page)));
        }
        if let Some(entry) = cursor.and_then(|token| self.long_cursors.get(token)) {
            if entry.cwd != cwd || entry.expires_at <= now {
                return Err(SessionPageError::ContinuationExpired);
            }
            return Ok(PageStep::Fetch {
                agent_cursor: Some(entry.cursor.clone()),
            });
        }
        Ok(PageStep::Fetch {
            agent_cursor: cursor.map(str::to_owned),
        })
    }

    /// Second step: the agent answered `fetched` to `agent_cursor` (the one [Self::begin] gave).
    pub fn complete(
        &mut self,
        now: Instant,
        cwd: &str,
        agent_cursor: Option<&str>,
        fetched: RawSessionPage,
    ) -> Result<AcpRegistryListSessionsResult, SessionPageError> {
        guard_next_cursor(agent_cursor, fetched.effective_next_cursor())?;
        Ok(self.slice(now, cwd, fetched))
    }

    /// Serve one <= 256-session page for `cwd` and optional `cursor` with a synchronous `fetch`
    /// ([Self::begin] and [Self::complete] in one call).
    pub fn list_at<E, F>(
        &mut self,
        now: Instant,
        cwd: &str,
        cursor: Option<&str>,
        fetch: F,
    ) -> Result<AcpRegistryListSessionsResult, E>
    where
        E: From<SessionPageError>,
        F: FnOnce(Option<&str>) -> Result<RawSessionPage, E>,
    {
        match self.begin(now, cwd, cursor)? {
            PageStep::Served(page) => Ok(page),
            PageStep::Fetch { agent_cursor } => {
                let fetched = fetch(agent_cursor.as_deref())?;
                Ok(self.complete(now, cwd, agent_cursor.as_deref(), fetched)?)
            }
        }
    }

    fn mint(&mut self, prefix: &str) -> (String, u64) {
        self.next_id = self.next_id.wrapping_add(1);
        (
            format!("{prefix}{}-{:016x}", self.store_id, self.next_id),
            self.next_id,
        )
    }

    fn retire(&mut self, token: String) {
        if self.retired.len() >= MAX_RETIRED_TOKENS {
            self.retired.pop_front();
        }
        self.retired.push_back(token);
    }

    /// Drop expired entries, remembering what went.
    fn sweep(&mut self, now: Instant) {
        let mut gone: Vec<String> = Vec::new();
        self.continuations.retain(|token, entry| {
            let live = entry.expires_at > now;
            if !live {
                gone.push(token.clone());
            }
            live
        });
        self.long_cursors.retain(|token, entry| {
            let live = entry.expires_at > now;
            if !live {
                gone.push(token.clone());
            }
            live
        });
        for token in gone {
            self.retire(token);
        }
    }

    /// The first <= 256 sessions of `page`; the rest wait behind a continuation token.
    fn slice(
        &mut self,
        now: Instant,
        cwd: &str,
        mut page: RawSessionPage,
    ) -> AcpRegistryListSessionsResult {
        self.sweep(now);
        if page.sessions.len() <= MAX_LISTED_SESSIONS {
            if let Some(cursor) = page.long_next_cursor.take() {
                let (token, order) = self.mint(LONG_CURSOR_PREFIX);
                for evicted in evict_oldest(&mut self.long_cursors, |entry| entry.order) {
                    self.retire(evicted);
                }
                self.long_cursors.insert(
                    token.clone(),
                    LongCursor {
                        cwd: cwd.to_owned(),
                        cursor,
                        expires_at: now + self.ttl,
                        order,
                    },
                );
                page.next_cursor = Some(token);
            }
            return page.into_list_result();
        }

        let tail_sessions = page.sessions.split_off(MAX_LISTED_SESSIONS);
        let (token, order) = self.mint(CONTINUATION_PREFIX);
        let continuation = Continuation {
            cwd: cwd.to_owned(),
            listed: RawSessionPage {
                sessions: tail_sessions,
                next_cursor: page.next_cursor.clone(),
                long_next_cursor: page.long_next_cursor.clone(),
                can_load: page.can_load,
                can_resume: page.can_resume,
                can_delete: page.can_delete,
            },
            expires_at: now + self.ttl,
            order,
        };
        for evicted in evict_oldest(&mut self.continuations, |entry| entry.order) {
            self.retire(evicted);
        }
        self.continuations.insert(token.clone(), continuation);

        AcpRegistryListSessionsResult {
            sessions: page.sessions,
            truncated: None,
            next_cursor: Some(token),
            continuation: None,
            can_load: page.can_load,
            can_resume: page.can_resume,
            can_delete: page.can_delete,
        }
    }

    /// Remove a deleted session from every buffered continuation so later pages never resurrect it.
    pub fn forget_session(&mut self, session_id: &str) {
        for entry in self.continuations.values_mut() {
            entry
                .listed
                .sessions
                .retain(|session| session.session_id != session_id);
        }
    }
}

/// Make room for one more entry: at most [MAX_CONTINUATIONS] live at once, oldest out first.
/// Returns the evicted tokens.
fn evict_oldest<T>(entries: &mut HashMap<String, T>, order: impl Fn(&T) -> u64) -> Vec<String> {
    let mut evicted = Vec::new();
    while entries.len() >= MAX_CONTINUATIONS {
        let Some(oldest) = entries
            .iter()
            .min_by_key(|(_, entry)| order(entry))
            .map(|(key, _)| key.clone())
        else {
            break;
        };
        entries.remove(&oldest);
        evicted.push(oldest);
    }
    evicted
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_raw_sessions(count: usize, prefix: &str) -> Vec<Value> {
        (0..count)
            .map(|i| {
                json!({
                    "sessionId": format!("{prefix}-{i}"),
                    "cwd": "/workspace",
                    "title": format!("Session {i}")
                })
            })
            .collect()
    }

    /// T3Code #48338: agent pages with > 256 sessions are split into <= 256-session pages behind
    /// opaque continuation tokens without dropping any sessions, and the final page restores the
    /// agent's original nextCursor.
    #[test]
    fn paginates_agent_pages_past_256_sessions_without_truncation() {
        let raw = json!({
            "sessions": make_raw_sessions(600, "s"),
            "nextCursor": "agent-page-2"
        });
        let parsed = parse_list_sessions_page(&raw, true, true, false).unwrap();
        assert_eq!(parsed.sessions.len(), 600);
        assert_eq!(parsed.next_cursor.as_deref(), Some("agent-page-2"));

        let mut store = SessionPageStore::default();
        let now = Instant::now();
        let mut fetches = 0usize;

        let page1 = store
            .list_at::<SessionPageError, _>(now, "/workspace", None, |cursor| {
                assert_eq!(cursor, None);
                fetches += 1;
                Ok(parsed.clone())
            })
            .unwrap();
        assert_eq!(fetches, 1);
        assert_eq!(page1.sessions.len(), 256);
        assert_eq!(page1.sessions[0].session_id, "s-0");
        assert_eq!(page1.sessions[255].session_id, "s-255");
        let tok1 = page1
            .next_cursor
            .clone()
            .expect("continuation token for slice 2");
        assert_ne!(tok1, "agent-page-2");

        let page2 = store
            .list_at::<SessionPageError, _>(now, "/workspace", Some(&tok1), |_| {
                panic!("continuation slice must not re-fetch agent");
            })
            .unwrap();
        assert_eq!(page2.sessions.len(), 256);
        assert_eq!(page2.sessions[0].session_id, "s-256");
        assert_eq!(page2.sessions[255].session_id, "s-511");
        let tok2 = page2
            .next_cursor
            .clone()
            .expect("continuation token for slice 3");

        let page3 = store
            .list_at::<SessionPageError, _>(now, "/workspace", Some(&tok2), |_| {
                panic!("continuation slice must not re-fetch agent");
            })
            .unwrap();
        assert_eq!(page3.sessions.len(), 88);
        assert_eq!(page3.sessions[0].session_id, "s-512");
        assert_eq!(page3.sessions[87].session_id, "s-599");
        assert_eq!(page3.next_cursor.as_deref(), Some("agent-page-2"));
    }

    /// T3Code #48476: an empty string `nextCursor: ""` stays `Some("")` (never coerced to `None`)
    /// so clients keep "Load more" enabled, while repeating `""` on the next request is guarded.
    #[test]
    fn preserves_empty_next_cursor_and_guards_repeated_cursor() {
        let raw = json!({
            "sessions": make_raw_sessions(2, "e"),
            "nextCursor": ""
        });
        let parsed = parse_list_sessions_page(&raw, true, false, false).unwrap();
        assert_eq!(parsed.next_cursor.as_deref(), Some(""));

        let mut store = SessionPageStore::default();
        let now = Instant::now();
        let page1 = store
            .list_at::<SessionPageError, _>(now, "/workspace", None, |_| Ok(parsed.clone()))
            .unwrap();
        assert_eq!(page1.next_cursor.as_deref(), Some(""));

        // If the agent returns "" again when asked with cursor="", the loop guard rejects it.
        let err = store
            .list_at::<SessionPageError, _>(now, "/workspace", Some(""), |_| Ok(parsed.clone()))
            .unwrap_err();
        assert_eq!(err, SessionPageError::RepeatedCursor(String::new()));
    }

    /// T3Code #48340: literal leading/trailing whitespace in `cwd` and `additionalDirectories` is
    /// preserved, while blank-only entries are dropped.
    #[test]
    fn parse_list_sessions_preserves_literal_edge_whitespace_paths() {
        let raw = json!({
            "sessions": [
                {
                    "sessionId": "s1",
                    "cwd": " /tmp/ padded dir ",
                    "additionalDirectories": [" /tmp/extra ", "   ", "/valid"]
                },
                {
                    "sessionId": "s2",
                    "cwd": "   "
                }
            ]
        });
        let parsed = parse_list_sessions_page(&raw, true, true, true).unwrap();
        assert_eq!(parsed.sessions.len(), 1);
        assert_eq!(parsed.sessions[0].cwd, " /tmp/ padded dir ");
        assert_eq!(
            parsed.sessions[0].additional_directories,
            vec![" /tmp/extra ", "/valid"]
        );
    }

    #[test]
    fn continuation_checks_cwd_expiry_and_forget_session() {
        let raw = json!({
            "sessions": make_raw_sessions(260, "c"),
            "nextCursor": null
        });
        let parsed = parse_list_sessions_page(&raw, true, true, true).unwrap();
        let mut store = SessionPageStore::new(Duration::from_secs(60));
        let now = Instant::now();
        let page1 = store
            .list_at::<SessionPageError, _>(now, "/ws-a", None, |_| Ok(parsed.clone()))
            .unwrap();
        let tok = page1.next_cursor.unwrap();

        // Wrong cwd -> expired error.
        assert_eq!(
            store
                .list_at::<SessionPageError, _>(now, "/ws-b", Some(&tok), |_| unreachable!())
                .unwrap_err(),
            SessionPageError::ContinuationExpired
        );
        // Past TTL -> expired error.
        assert_eq!(
            store
                .list_at::<SessionPageError, _>(
                    now + Duration::from_secs(61),
                    "/ws-a",
                    Some(&tok),
                    |_| unreachable!()
                )
                .unwrap_err(),
            SessionPageError::ContinuationExpired
        );
        // forget_session removes a deleted session from buffered tail.
        store.forget_session("c-257");
        let page2 = store
            .list_at::<SessionPageError, _>(now, "/ws-a", Some(&tok), |_| unreachable!())
            .unwrap();
        let ids: Vec<&str> = page2
            .sessions
            .iter()
            .map(|s| s.session_id.as_str())
            .collect();
        assert_eq!(ids, vec!["c-256", "c-258", "c-259"]);
        assert_eq!(page2.next_cursor, None);
    }
    /// An agent cursor too long for the contract travels as a stored token, and asking with that
    /// token asks the agent with its own cursor.
    #[test]
    fn long_agent_cursor_is_paged_through_a_stored_token() {
        let long = "x".repeat(LEGACY_SESSION_CURSOR_MAX_LENGTH + 1);
        let raw = json!({"sessions": make_raw_sessions(3, "l"), "nextCursor": long});
        let parsed = parse_list_sessions_page(&raw, false, false, false).unwrap();
        let mut store = SessionPageStore::default();
        let now = Instant::now();
        let page1 = store
            .list_at::<SessionPageError, _>(now, "/ws", None, |_| Ok(parsed.clone()))
            .unwrap();
        let token = page1.next_cursor.clone().unwrap();
        assert!(token.starts_with(LONG_CURSOR_PREFIX), "{token}");
        assert!(js_len(&token) <= LEGACY_SESSION_CURSOR_MAX_LENGTH);
        assert_eq!(
            store.begin(now, "/ws", Some(&token)).unwrap(),
            PageStep::Fetch {
                agent_cursor: Some(long.clone())
            }
        );
        let last = parse_list_sessions_page(
            &json!({"sessions": make_raw_sessions(1, "m")}),
            false,
            false,
            false,
        )
        .unwrap();
        let page2 = store
            .list_at::<SessionPageError, _>(now, "/ws", Some(&token), |cursor| {
                assert_eq!(cursor, Some(long.as_str()));
                Ok(last.clone())
            })
            .unwrap();
        assert_eq!(page2.sessions[0].session_id, "m-0");
        assert_eq!(page2.next_cursor, None);
        // The token belongs to its folder.
        assert_eq!(
            store.begin(now, "/other", Some(&token)).unwrap_err(),
            SessionPageError::ContinuationExpired
        );
    }
    /// Two stores never hand out the same token, and a token a store let go (expired or evicted)
    /// answers ContinuationExpired instead of reaching the agent as a cursor.
    #[test]
    fn tokens_are_per_store_and_retired_tokens_stay_expired() {
        let raw = json!({"sessions": make_raw_sessions(300, "r")});
        let parsed = parse_list_sessions_page(&raw, false, false, false).unwrap();
        let now = Instant::now();
        let mut a = SessionPageStore::default();
        let mut b = SessionPageStore::default();
        let token_a = a
            .list_at::<SessionPageError, _>(now, "/ws", None, |_| Ok(parsed.clone()))
            .unwrap()
            .next_cursor
            .unwrap();
        let token_b = b
            .list_at::<SessionPageError, _>(now, "/ws", None, |_| Ok(parsed.clone()))
            .unwrap()
            .next_cursor
            .unwrap();
        assert_ne!(token_a, token_b);
        // A's token is not B's: B forwards it to its agent as an opaque cursor.
        assert_eq!(
            b.begin(now, "/ws", Some(&token_a)).unwrap(),
            PageStep::Fetch {
                agent_cursor: Some(token_a.clone())
            }
        );

        // Evicted: MAX_CONTINUATIONS newer pages push the first one out.
        for _ in 0..MAX_CONTINUATIONS {
            a.list_at::<SessionPageError, _>(now, "/ws", None, |_| Ok(parsed.clone()))
                .unwrap();
        }
        assert_eq!(
            a.begin(now, "/ws", Some(&token_a)).unwrap_err(),
            SessionPageError::ContinuationExpired
        );
        // Expired and swept by a later listing.
        let later = now + CONTINUATION_TTL + Duration::from_secs(1);
        a.list_at::<SessionPageError, _>(later, "/ws", None, |_| Ok(parsed.clone()))
            .unwrap();
        assert_eq!(
            a.begin(later, "/ws", Some(&token_b)).unwrap(),
            PageStep::Fetch {
                agent_cursor: Some(token_b.clone())
            }
        );
        assert!(a.continuations.len() <= MAX_CONTINUATIONS);
        assert_eq!(
            a.begin(later, "/ws", Some(&token_a)).unwrap_err(),
            SessionPageError::ContinuationExpired
        );
    }

    #[test]
    fn a_repeated_cursor_is_kept_out_of_the_message() {
        let error = SessionPageError::RepeatedCursor("secret-cursor-data".into());
        assert!(!error.to_string().contains("secret-cursor-data"));
    }
}
