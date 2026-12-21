//! Keyset-paged indexed queries, `EXPLAIN QUERY PLAN`, O(machines) summary, and count
//! consistency verification for `shell_cards` / `shell_machine_counts`.

use std::collections::BTreeMap;

use rusqlite::types::Value;
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};

use crate::error::CacheError;
use crate::model::{
    CardQueryCursor, CardQueryFilter, ConsistencyViolation, MAX_SHELL_CARDS_PAGE,
    MachineCardSummary, ShellCardRecord, ShellCardsPage, ShellSummary,
};

pub(super) fn decode_card_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ShellCardRecord> {
    let running: i64 = row.get(6)?;
    let needs_you: i64 = row.get(7)?;
    let archived: i64 = row.get(8)?;
    let card_seq: i64 = row.get(10)?;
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
    })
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
    let mut sql = String::from(
        "SELECT c.machine_id, c.thread_id, c.project_id, c.parent_thread_id,
                c.title, c.status, c.running, c.needs_you, c.archived,
                c.updated_at_ms, c.card_seq, c.payload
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
        clauses.push("c.parent_thread_id = ?".to_owned());
        params.push(Value::Text(parent_thread_id.to_owned()));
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

    if !clauses.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&clauses.join(" AND "));
    }
    sql.push_str(" ORDER BY c.updated_at_ms DESC, c.thread_id ASC, c.machine_id ASC LIMIT ?");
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

fn page_from_cards(cards: Vec<ShellCardRecord>, has_more: bool) -> ShellCardsPage {
    let next_cursor = if has_more {
        cards.last().map(|last| CardQueryCursor {
            updated_at_ms: last.updated_at_ms,
            thread_id: last.thread_id.clone(),
            machine_id: last.machine_id.clone(),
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
    if let Some(exact_folded) = normalized_exact_query(filter) {
        // Total order independent of `limit`:
        //   (title_folded == exact_folded DESC, updated_at_ms DESC, thread_id ASC, machine_id ASC)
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
                return Ok(page_from_cards(exact, true));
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
                return Ok(page_from_cards(exact, !probe.is_empty()));
            }
            let (non_exact, non_exact_has_more) = run_card_query(
                conn,
                filter,
                None,
                remaining as u32,
                ExactTitleMode::ExcludeExact(&exact_folded),
            )?;
            exact.extend(non_exact);
            return Ok(page_from_cards(exact, non_exact_has_more));
        }

        let (cards, has_more) = run_card_query(
            conn,
            filter,
            cursor,
            capped as u32,
            ExactTitleMode::ExcludeExact(&exact_folded),
        )?;
        return Ok(page_from_cards(cards, has_more));
    }

    let (cards, has_more) = run_card_query(conn, filter, cursor, limit, ExactTitleMode::Any)?;
    Ok(page_from_cards(cards, has_more))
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
    let mut stmt = conn.prepare_cached(
        "SELECT machine_id, total_count, archived_count, running_count, needs_you_count, latest_updated_at_ms
         FROM shell_machine_counts
         ORDER BY machine_id ASC",
    )?;
    let machines: Vec<MachineCardSummary> = stmt
        .query_map([], |row| {
            let total: i64 = row.get(1)?;
            let archived: i64 = row.get(2)?;
            let running: i64 = row.get(3)?;
            let needs_you: i64 = row.get(4)?;
            Ok(MachineCardSummary {
                machine_id: row.get(0)?,
                total_cards: u64::try_from(total).unwrap_or(0),
                archived_cards: u64::try_from(archived).unwrap_or(0),
                running_cards: u64::try_from(running).unwrap_or(0),
                needs_you_cards: u64::try_from(needs_you).unwrap_or(0),
                latest_updated_at_ms: row.get(5)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;

    let mut summary = ShellSummary {
        total_cards: 0,
        archived_cards: 0,
        total_running: 0,
        total_needs_you: 0,
        machines,
    };
    for m in &summary.machines {
        summary.total_cards += m.total_cards;
        summary.archived_cards += m.archived_cards;
        summary.total_running += m.running_cards;
        summary.total_needs_you += m.needs_you_cards;
    }
    Ok(summary)
}

pub(crate) fn verify_shell_counts(
    conn: &Connection,
    out: &mut Vec<ConsistencyViolation>,
) -> Result<(), CacheError> {
    let stored = shell_summary(conn)?;
    let mut actual_map: BTreeMap<String, (u64, u64, u64, u64, i64)> = BTreeMap::new();
    let mut stmt = conn.prepare_cached(
        "SELECT machine_id,
                SUM(CASE WHEN archived = 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived = 0 AND running != 0 THEN 1 ELSE 0 END),
                SUM(CASE WHEN archived = 0 AND needs_you != 0 THEN 1 ELSE 0 END),
                MAX(updated_at_ms)
         FROM shell_cards
         GROUP BY machine_id
         ORDER BY machine_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(3)?).unwrap_or(0),
            u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
            row.get::<_, i64>(5)?,
        ))
    })?;
    for row in rows {
        let (machine_id, active, archived, running, needs_you, latest) = row?;
        actual_map.insert(machine_id, (active, archived, running, needs_you, latest));
    }

    let mut stored_map: BTreeMap<String, (u64, u64, u64, u64, i64)> = BTreeMap::new();
    for m in stored.machines {
        stored_map.insert(
            m.machine_id,
            (
                m.total_cards,
                m.archived_cards,
                m.running_cards,
                m.needs_you_cards,
                m.latest_updated_at_ms,
            ),
        );
    }

    for (machine_id, actual) in &actual_map {
        if stored_map.get(machine_id) != Some(actual) {
            out.push(ConsistencyViolation {
                scope: format!("shell:{machine_id}"),
                detail: format!(
                    "shell_machine_counts mismatch: stored {:?} != actual {:?}",
                    stored_map.get(machine_id),
                    actual
                ),
            });
        }
    }
    for machine_id in stored_map.keys() {
        if !actual_map.contains_key(machine_id) {
            out.push(ConsistencyViolation {
                scope: format!("shell:{machine_id}"),
                detail: "shell_machine_counts row without shell_cards rows".into(),
            });
        }
    }
    Ok(())
}
