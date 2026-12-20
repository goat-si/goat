//! Keyset-paged indexed queries, batched PK lookup, `EXPLAIN QUERY PLAN`, O(machines + launchers + projects)
//! summary, and count consistency verification for `shell_cards` / `shell_machine_counts` /
//! `shell_launcher_counts` / `shell_project_counts`.

use std::collections::{BTreeMap, HashSet};

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use crate::error::CacheError;
use crate::model::{
    CardQueryCursor, CardQueryFilter, ConsistencyViolation, LauncherCardSummary, MAX_KV_LIST_LIMIT,
    MAX_SHELL_CARDS_PAGE, MachineCardSummary, PRIORITY_FLAG_NEEDS_YOU, PRIORITY_FLAG_PROVIDER_WAIT,
    PRIORITY_FLAG_REMOTE_DELEGATED, PRIORITY_FLAG_RUNNING, PRIORITY_FLAG_UNREAD,
    PRIORITY_FLAG_WOKE, ProjectRootSummary, ShellCardKey, ShellCardRecord, ShellCardsPage,
    ShellSummary, card_child_sort_rank, effective_priority_flags,
};

pub(super) fn decode_card_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ShellCardRecord> {
    let running: i64 = row.get(6)?;
    let needs_you: i64 = row.get(7)?;
    let archived: i64 = row.get(8)?;
    let card_seq: i64 = row.get(10)?;
    let is_root: i64 = row.get(13)?;
    let priority_flags: i64 = row.get(14)?;
    Ok(ShellCardRecord {
        machine_id: row.get(0)?,
        thread_id: row.get(1)?,
        project_id: row.get(2)?,
        parent_thread_id: row.get(3)?,
        title: row.get(4)?,
        status: row.get(5)?,
        running: running != 0,
        needs_you: needs_you != 0,
        archived: archived != 0,
        updated_at_ms: row.get(9)?,
        card_seq: u64::try_from(card_seq).unwrap_or(0),
        payload: row.get(11)?,
        launcher_key: row.get(12)?,
        is_root: is_root != 0,
        priority_flags: u32::try_from(priority_flags).unwrap_or(0),
    })
}

pub(crate) fn get_shell_cards(
    conn: &Connection,
    keys: &[ShellCardKey],
) -> Result<Vec<ShellCardRecord>, CacheError> {
    if keys.len() > MAX_KV_LIST_LIMIT as usize {
        return Err(CacheError::InvalidInput(format!(
            "{} keys in get_shell_cards (max {MAX_KV_LIST_LIMIT})",
            keys.len()
        )));
    }
    let mut out = Vec::with_capacity(keys.len());
    let mut seen: HashSet<(&str, &str)> = HashSet::with_capacity(keys.len());
    let mut stmt = conn.prepare_cached(
        "SELECT machine_id, thread_id, project_id, parent_thread_id,
                title, status, running, needs_you, archived,
                updated_at_ms, card_seq, payload,
                launcher_key, is_root, priority_flags
         FROM shell_cards
         WHERE machine_id = ?1 AND thread_id = ?2",
    )?;
    for key in keys {
        if !seen.insert((key.machine_id.as_str(), key.thread_id.as_str())) {
            continue;
        }
        if let Some(card) = stmt
            .query_row(params![key.machine_id, key.thread_id], decode_card_row)
            .optional()?
        {
            out.push(card);
        }
    }
    Ok(out)
}

enum ExactTitleMode<'a> {
    Any,
    OnlyExact(&'a str),
    ExcludeExact(&'a str),
}

fn normalized_exact_query(filter: &CardQueryFilter) -> Option<String> {
    let raw = filter.search_query.as_deref()?;
    let sanitized: String = raw.chars().filter(|&c| c != '\0').take(512).collect();
    let trimmed = sanitized.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(super::compose_hangul_nfc(trimmed).to_lowercase())
    }
}

fn build_query_sql(
    filter: &CardQueryFilter,
    cursor: Option<&CardQueryCursor>,
    limit: u32,
) -> (String, Vec<Value>, usize) {
    build_query_sql_with_exact(filter, cursor, limit, ExactTitleMode::Any)
}

fn build_query_sql_with_exact(
    filter: &CardQueryFilter,
    cursor: Option<&CardQueryCursor>,
    limit: u32,
    exact_mode: ExactTitleMode<'_>,
) -> (String, Vec<Value>, usize) {
    let capped = limit.clamp(1, MAX_SHELL_CARDS_PAGE) as usize;
    let is_launcher_query = filter.launcher_key.is_some();
    let mut sql = String::from(
        "SELECT c.machine_id, c.thread_id, c.project_id, c.parent_thread_id,
                c.title, c.status, c.running, c.needs_you, c.archived,
                c.updated_at_ms, c.card_seq, c.payload,
                c.launcher_key, c.is_root, c.priority_flags
         FROM shell_cards c",
    );
    let mut clauses: Vec<String> = Vec::new();
    let mut params: Vec<Value> = Vec::new();

    let mut fts_match: Option<String> = None;
    let mut bigram_match: Option<String> = None;
    let mut short_terms: Vec<String> = Vec::new();
    if let Some(search) = filter.search_query.as_deref() {
        // Strip NUL bytes (which truncate C strings inside SQLite's FTS5 parser) and bound query size.
        let sanitized: String = search.chars().filter(|&c| c != '\0').take(512).collect();
        let normalized = super::compose_hangul_nfc(&sanitized);
        let mut fts_terms: Vec<String> = Vec::new();
        let mut bigram_terms: Vec<String> = Vec::new();
        for term in normalized
            .split_whitespace()
            .filter(|t| !t.is_empty())
            .take(16)
            .map(str::to_lowercase)
        {
            if term.chars().count() >= 3 {
                fts_terms.push(quote_fts5_term(&term));
            } else if let Some(bigram) = super::cjk_bigram_query_token(&term) {
                bigram_terms.push(bigram);
                short_terms.push(term);
            } else {
                short_terms.push(term);
            }
        }
        if !fts_terms.is_empty() {
            fts_match = Some(fts_terms.join(" "));
        }
        if !bigram_terms.is_empty() {
            bigram_match = Some(bigram_terms.join(" AND "));
        }
    }

    if let Some(match_expr) = fts_match {
        // Drive from FTS5 trigram index -> INTEGER PRIMARY KEY lookup on shell_cards so search
        // touches only matching titles rather than scanning all non-archived cards.
        sql.push_str(" INNER JOIN shell_cards_fts ON shell_cards_fts.rowid = c.rowid");
        clauses.push("shell_cards_fts MATCH ?".to_owned());
        params.push(Value::Text(match_expr));
    }
    if let Some(match_expr) = bigram_match {
        // Drive 2-char CJK queries from the conditional CJK FTS5 bigram side index.
        sql.push_str(
            " INNER JOIN shell_cards_cjk_bigram_fts ON shell_cards_cjk_bigram_fts.rowid = c.rowid",
        );
        clauses.push("shell_cards_cjk_bigram_fts MATCH ?".to_owned());
        params.push(Value::Text(match_expr));
    }
    for short in short_terms {
        clauses.push("INSTR(c.title_folded, ?) > 0".to_owned());
        params.push(Value::Text(short));
    }
    match exact_mode {
        ExactTitleMode::Any => {}
        ExactTitleMode::OnlyExact(folded) => {
            clauses.push("c.title_folded = ?".to_owned());
            params.push(Value::Text(folded.to_owned()));
        }
        ExactTitleMode::ExcludeExact(folded) => {
            clauses.push("c.title_folded != ?".to_owned());
            params.push(Value::Text(folded.to_owned()));
        }
    }

    if let Some(machine_id) = filter.machine_id.as_deref() {
        clauses.push("c.machine_id = ?".to_owned());
        params.push(Value::Text(machine_id.to_owned()));
    }
    if let Some(project_id) = filter.project_id.as_deref() {
        clauses.push("c.project_id = ?".to_owned());
        params.push(Value::Text(project_id.to_owned()));
    }
    if let Some(parent_thread_id) = filter.parent_thread_id.as_deref() {
        clauses.push("c.parent_thread_id IS NOT NULL AND c.parent_thread_id = ?".to_owned());
        params.push(Value::Text(parent_thread_id.to_owned()));
    }
    if let Some(launcher_key) = filter.launcher_key.as_deref() {
        // Explicit `IS NOT NULL` lets SQLite statically match the `WHERE launcher_key IS NOT NULL`
        // partial index (`idx_shell_cards_launcher_children`) at prepare time.
        clauses.push("c.launcher_key IS NOT NULL AND c.launcher_key = ?".to_owned());
        params.push(Value::Text(launcher_key.to_owned()));
    }
    if let Some(root_only) = filter.root_only {
        if root_only {
            clauses.push("c.is_root = 1".to_owned());
        } else {
            clauses.push("c.is_root = 0".to_owned());
        }
    }
    if let Some(priority_only) = filter.priority_only {
        if priority_only {
            clauses.push("c.is_priority = 1".to_owned());
        } else {
            clauses.push("c.is_priority = 0".to_owned());
        }
    }
    if let Some(needs_you) = filter.needs_you {
        if needs_you {
            clauses.push("c.needs_you = 1".to_owned());
        } else {
            clauses.push("c.needs_you = 0".to_owned());
        }
    }
    if let Some(running) = filter.running {
        if running {
            clauses.push("c.running = 1".to_owned());
        } else {
            clauses.push("c.running = 0".to_owned());
        }
    }
    if let Some(archived) = filter.archived {
        clauses.push("c.archived = ?".to_owned());
        params.push(Value::Integer(i64::from(archived)));
    }
    if let Some(cur) = cursor {
        if is_launcher_query {
            let rank = i64::from(cur.sort_rank.unwrap_or(0));
            // The redundant `c.child_sort_rank >= ?` gives SQLite an index seek lower bound on the ASC rank key.
            clauses.push(
                "c.child_sort_rank >= ? AND (c.child_sort_rank > ? OR (c.child_sort_rank = ? AND (c.updated_at_ms < ? OR (c.updated_at_ms = ? AND (c.thread_id > ? OR (c.thread_id = ? AND c.machine_id > ?))))))"
                    .to_owned(),
            );
            params.push(Value::Integer(rank));
            params.push(Value::Integer(rank));
            params.push(Value::Integer(rank));
            params.push(Value::Integer(cur.updated_at_ms));
            params.push(Value::Integer(cur.updated_at_ms));
            params.push(Value::Text(cur.thread_id.clone()));
            params.push(Value::Text(cur.thread_id.clone()));
            params.push(Value::Text(cur.machine_id.clone()));
        } else {
            // The redundant `c.updated_at_ms <= ?` gives SQLite an index seek upper bound on the DESC key.
            clauses.push(
                "c.updated_at_ms <= ? AND (c.updated_at_ms < ? OR (c.updated_at_ms = ? AND (c.thread_id > ? OR (c.thread_id = ? AND c.machine_id > ?))))"
                    .to_owned(),
            );
            params.push(Value::Integer(cur.updated_at_ms));
            params.push(Value::Integer(cur.updated_at_ms));
            params.push(Value::Integer(cur.updated_at_ms));
            params.push(Value::Text(cur.thread_id.clone()));
            params.push(Value::Text(cur.thread_id.clone()));
            params.push(Value::Text(cur.machine_id.clone()));
        }
    }

    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }
    if is_launcher_query {
        sql.push_str(
            " ORDER BY c.child_sort_rank ASC, c.updated_at_ms DESC, c.thread_id ASC, c.machine_id ASC LIMIT ?",
        );
    } else {
        sql.push_str(" ORDER BY c.updated_at_ms DESC, c.thread_id ASC, c.machine_id ASC LIMIT ?");
    }
    params.push(Value::Integer((capped + 1) as i64));

    (sql, params, capped)
}

fn quote_fts5_term(term: &str) -> String {
    let mut out = String::with_capacity(term.len() + 2);
    out.push('"');
    for ch in term.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn run_card_query(
    conn: &Connection,
    filter: &CardQueryFilter,
    cursor: Option<&CardQueryCursor>,
    limit: u32,
    exact_mode: ExactTitleMode<'_>,
) -> Result<(Vec<ShellCardRecord>, bool), CacheError> {
    let (sql, params, capped) = build_query_sql_with_exact(filter, cursor, limit, exact_mode);
    let mut stmt = conn.prepare(&sql)?;
    let mut cards: Vec<ShellCardRecord> = stmt
        .query_map(params_from_iter(params.iter()), decode_card_row)?
        .collect::<Result<Vec<_>, _>>()?;
    let has_more = cards.len() > capped;
    if has_more {
        cards.truncate(capped);
    }
    Ok((cards, has_more))
}

fn page_from_cards(
    cards: Vec<ShellCardRecord>,
    has_more: bool,
    include_sort_rank: bool,
) -> ShellCardsPage {
    let next_cursor = if has_more {
        cards.last().map(|last| CardQueryCursor {
            updated_at_ms: last.updated_at_ms,
            thread_id: last.thread_id.clone(),
            machine_id: last.machine_id.clone(),
            sort_rank: include_sort_rank.then(|| {
                card_child_sort_rank(effective_priority_flags(
                    last.priority_flags,
                    last.needs_you,
                    last.running,
                ))
            }),
        })
    } else {
        None
    };
    ShellCardsPage {
        cards,
        next_cursor,
        has_more,
    }
}

fn cursor_is_exact_match(
    conn: &Connection,
    cursor: &CardQueryCursor,
    exact_folded: &str,
) -> Result<bool, CacheError> {
    let found: Option<String> = conn
        .prepare_cached(
            "SELECT title_folded FROM shell_cards WHERE machine_id = ?1 AND thread_id = ?2",
        )?
        .query_row(params![cursor.machine_id, cursor.thread_id], |row| {
            row.get(0)
        })
        .optional()?;
    Ok(found.as_deref() == Some(exact_folded))
}

pub(crate) fn query_cards(
    conn: &Connection,
    filter: &CardQueryFilter,
    cursor: Option<&CardQueryCursor>,
    limit: u32,
) -> Result<ShellCardsPage, CacheError> {
    let capped = limit.clamp(1, MAX_SHELL_CARDS_PAGE) as usize;
    let include_sort_rank = filter.launcher_key.is_some();
    if let Some(exact_folded) = normalized_exact_query(filter) {
        // Total order independent of `limit`:
        //   (title_folded == exact_folded DESC, [child_sort_rank ASC,] updated_at_ms DESC, thread_id ASC, machine_id ASC)
        // A single O(log N) PK lookup on `cursor` tells us which tier we are resuming from, so
        // `limit = 1`, `limit = 256 + 1`, and multi-project merges all stay 100% duplicate-free
        // and lossless while promoting exact matches ahead of newer substring hits.
        let in_exact_tier = match cursor {
            None => true,
            Some(cur) => cursor_is_exact_match(conn, cur, &exact_folded)?,
        };
        if in_exact_tier {
            let (mut exact, exact_has_more) = run_card_query(
                conn,
                filter,
                cursor,
                capped as u32,
                ExactTitleMode::OnlyExact(&exact_folded),
            )?;
            if exact_has_more {
                return Ok(page_from_cards(exact, true, include_sort_rank));
            }
            let remaining = capped - exact.len();
            if remaining == 0 {
                let (probe, _) = run_card_query(
                    conn,
                    filter,
                    None,
                    1,
                    ExactTitleMode::ExcludeExact(&exact_folded),
                )?;
                return Ok(page_from_cards(exact, !probe.is_empty(), include_sort_rank));
            }
            let (non_exact, non_exact_has_more) = run_card_query(
                conn,
                filter,
                None,
                remaining as u32,
                ExactTitleMode::ExcludeExact(&exact_folded),
            )?;
            exact.extend(non_exact);
            return Ok(page_from_cards(
                exact,
                non_exact_has_more,
                include_sort_rank,
            ));
        }

        let (cards, has_more) = run_card_query(
            conn,
            filter,
            cursor,
            capped as u32,
            ExactTitleMode::ExcludeExact(&exact_folded),
        )?;
        return Ok(page_from_cards(cards, has_more, include_sort_rank));
    }

    let (cards, has_more) = run_card_query(conn, filter, cursor, limit, ExactTitleMode::Any)?;
    Ok(page_from_cards(cards, has_more, include_sort_rank))
}

pub(crate) fn explain_query_plan(
    conn: &Connection,
    filter: &CardQueryFilter,
    cursor: Option<&CardQueryCursor>,
    limit: u32,
) -> Result<Vec<String>, CacheError> {
    let (sql, params, _) = build_query_sql(filter, cursor, limit);
    let explain = format!("EXPLAIN QUERY PLAN {sql}");
    let mut stmt = conn.prepare(&explain)?;
    let lines = stmt
        .query_map(params_from_iter(params.iter()), |row| {
            row.get::<_, String>(3)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(lines)
}

pub(crate) fn shell_summary(conn: &Connection) -> Result<ShellSummary, CacheError> {
    let mut machine_stmt = conn.prepare_cached(
        "SELECT machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms, root_count
         FROM shell_machine_counts
         ORDER BY machine_id ASC",
    )?;
    let machines: Vec<MachineCardSummary> = machine_stmt
        .query_map([], |row| {
            let total: i64 = row.get(1)?;
            let archived: i64 = row.get(2)?;
            let running: i64 = row.get(3)?;
            let needs_you: i64 = row.get(4)?;
            let root: i64 = row.get(6)?;
            Ok(MachineCardSummary {
                machine_id: row.get(0)?,
                total_cards: u64::try_from(total).unwrap_or(0),
                archived_cards: u64::try_from(archived).unwrap_or(0),
                running_cards: u64::try_from(running).unwrap_or(0),
                needs_you_cards: u64::try_from(needs_you).unwrap_or(0),
                latest_updated_at_ms: row.get(5)?,
                root_cards: u64::try_from(root).unwrap_or(0),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut launcher_stmt = conn.prepare_cached(
        "SELECT launcher_key, total_count, running_count, needs_you_count, unread_count, lift_running_count, latest_updated_at_ms
         FROM shell_launcher_counts
         ORDER BY launcher_key ASC",
    )?;
    let launchers: Vec<LauncherCardSummary> = launcher_stmt
        .query_map([], |row| {
            Ok(LauncherCardSummary {
                launcher_key: row.get(0)?,
                total_cards: u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                running_cards: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                needs_you_cards: u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                unread_cards: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                lift_running_cards: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                latest_updated_at_ms: row.get(6)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut project_stmt = conn.prepare_cached(
        "SELECT machine_id, project_id, root_count
         FROM shell_project_counts
         ORDER BY machine_id ASC, project_id ASC",
    )?;
    let projects: Vec<ProjectRootSummary> = project_stmt
        .query_map([], |row| {
            Ok(ProjectRootSummary {
                machine_id: row.get(0)?,
                project_id: row.get(1)?,
                root_cards: u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut summary = ShellSummary {
        total_cards: 0,
        archived_cards: 0,
        total_running: 0,
        total_needs_you: 0,
        machines,
        total_roots: 0,
        launchers,
        projects,
    };
    for m in &summary.machines {
        summary.total_cards += m.total_cards;
        summary.archived_cards += m.archived_cards;
        summary.total_running += m.running_cards;
        summary.total_needs_you += m.needs_you_cards;
        summary.total_roots += m.root_cards;
    }
    Ok(summary)
}

pub(crate) fn verify_shell_counts(
    conn: &Connection,
    out: &mut Vec<ConsistencyViolation>,
) -> Result<(), CacheError> {
    let stored = shell_summary(conn)?;

    // 1. Verify `shell_machine_counts` (including `root_count`).
    let mut actual_machines: BTreeMap<String, (u64, u64, u64, u64, u64, i64)> = BTreeMap::new();
    let mut machine_stmt = conn.prepare_cached(
        "SELECT machine_id,
                SUM(CASE WHEN archived = 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived = 0 AND running != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived = 0 AND needs_you != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived = 0 AND is_root != 0 THEN 1 ELSE 0 END),
                MAX(updated_at_ms)
         FROM shell_cards
         GROUP BY machine_id
         ORDER BY machine_id ASC",
    )?;
    let machine_rows = machine_stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
            row.get::<_, i64>(6)?,
        ))
    })?;
    for row in machine_rows {
        let (machine_id, active, archived, running, needs_you, roots, latest) = row?;
        actual_machines.insert(
            machine_id,
            (active, archived, running, needs_you, roots, latest),
        );
    }

    let mut stored_machines: BTreeMap<String, (u64, u64, u64, u64, u64, i64)> = BTreeMap::new();
    for m in stored.machines {
        stored_machines.insert(
            m.machine_id,
            (
                m.total_cards,
                m.archived_cards,
                m.running_cards,
                m.needs_you_cards,
                m.root_cards,
                m.latest_updated_at_ms,
            ),
        );
    }

    for (machine_id, actual) in &actual_machines {
        if stored_machines.get(machine_id) != Some(actual) {
            out.push(ConsistencyViolation {
                scope: format!("shell:{machine_id}"),
                detail: format!(
                    "shell_machine_counts mismatch: stored {:?} != actual {:?}",
                    stored_machines.get(machine_id),
                    actual
                ),
            });
        }
    }
    for machine_id in stored_machines.keys() {
        if !actual_machines.contains_key(machine_id) {
            out.push(ConsistencyViolation {
                scope: format!("shell:{machine_id}"),
                detail: "shell_machine_counts row without shell_cards rows".into(),
            });
        }
    }

    // 2. Verify `shell_launcher_counts`.
    const RUNNING_MASK: i64 = (PRIORITY_FLAG_RUNNING | PRIORITY_FLAG_PROVIDER_WAIT) as i64;
    const NEEDS_YOU_MASK: i64 = PRIORITY_FLAG_NEEDS_YOU as i64;
    const UNREAD_MASK: i64 = (PRIORITY_FLAG_UNREAD | PRIORITY_FLAG_WOKE) as i64;
    const REMOTE_DELEGATED_MASK: i64 = PRIORITY_FLAG_REMOTE_DELEGATED as i64;

    let mut actual_launchers: BTreeMap<String, (u64, u64, u64, u64, u64, i64)> = BTreeMap::new();
    let mut launcher_stmt = conn.prepare_cached(
        "SELECT launcher_key,
                COUNT(*),
                SUM(CASE WHEN ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?2) = 0
                          AND ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?1) != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?2) != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?3) != 0
                          AND ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?4) = 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?2) = 0
                          AND ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?1) != 0
                          AND ((priority_flags | (CASE WHEN needs_you != 0 THEN 1 ELSE 0 END) | (CASE WHEN running != 0 THEN 2 ELSE 0 END)) & ?4) = 0 THEN 1 ELSE 0 END),
                MAX(updated_at_ms)
         FROM shell_cards
         WHERE archived = 0 AND launcher_key IS NOT NULL
         GROUP BY launcher_key
         ORDER BY launcher_key ASC",
    )?;
    let launcher_rows = launcher_stmt.query_map(
        params![
            RUNNING_MASK,
            NEEDS_YOU_MASK,
            UNREAD_MASK,
            REMOTE_DELEGATED_MASK
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
                u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
                u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
                u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
                u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
                row.get::<_, i64>(6)?,
            ))
        },
    )?;
    for row in launcher_rows {
        let (lk, total, running, needs_you, unread, lift_running, latest) = row?;
        actual_launchers.insert(
            lk,
            (total, running, needs_you, unread, lift_running, latest),
        );
    }

    let mut stored_launchers: BTreeMap<String, (u64, u64, u64, u64, u64, i64)> = BTreeMap::new();
    for l in stored.launchers {
        stored_launchers.insert(
            l.launcher_key,
            (
                l.total_cards,
                l.running_cards,
                l.needs_you_cards,
                l.unread_cards,
                l.lift_running_cards,
                l.latest_updated_at_ms,
            ),
        );
    }

    for (lk, actual) in &actual_launchers {
        if stored_launchers.get(lk) != Some(actual) {
            out.push(ConsistencyViolation {
                scope: format!("shell:launcher:{lk}"),
                detail: format!(
                    "shell_launcher_counts mismatch: stored {:?} != actual {:?}",
                    stored_launchers.get(lk),
                    actual
                ),
            });
        }
    }
    for lk in stored_launchers.keys() {
        if !actual_launchers.contains_key(lk) {
            out.push(ConsistencyViolation {
                scope: format!("shell:launcher:{lk}"),
                detail: "shell_launcher_counts row without active launcher children".into(),
            });
        }
    }

    // 3. Verify `shell_project_counts`.
    let mut actual_projects: BTreeMap<(String, String), u64> = BTreeMap::new();
    let mut project_stmt = conn.prepare_cached(
        "SELECT machine_id, project_id, COUNT(*)
         FROM shell_cards
         WHERE archived = 0 AND is_root != 0
         GROUP BY machine_id, project_id
         ORDER BY machine_id ASC, project_id ASC",
    )?;
    let project_rows = project_stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
        ))
    })?;
    for row in project_rows {
        let (machine_id, project_id, count) = row?;
        actual_projects.insert((machine_id, project_id), count);
    }

    let mut stored_projects: BTreeMap<(String, String), u64> = BTreeMap::new();
    for p in stored.projects {
        stored_projects.insert((p.machine_id, p.project_id), p.root_cards);
    }

    for ((machine_id, project_id), actual) in &actual_projects {
        if stored_projects.get(&(machine_id.clone(), project_id.clone())) != Some(actual) {
            out.push(ConsistencyViolation {
                scope: format!("shell:project:{machine_id}:{project_id}"),
                detail: format!(
                    "shell_project_counts mismatch: stored {:?} != actual {:?}",
                    stored_projects.get(&(machine_id.clone(), project_id.clone())),
                    actual
                ),
            });
        }
    }
    for (machine_id, project_id) in stored_projects.keys() {
        if !actual_projects.contains_key(&(machine_id.clone(), project_id.clone())) {
            out.push(ConsistencyViolation {
                scope: format!("shell:project:{machine_id}:{project_id}"),
                detail: "shell_project_counts row without active root cards".into(),
            });
        }
    }

    Ok(())
}
