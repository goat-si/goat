use std::cmp::Reverse;

use rusqlite::{Connection, TransactionBehavior, params_from_iter, types::Value};

use super::{RemoteCardCache, Result, ThreadCard, ThreadId};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RemoteCardStatus {
    #[default]
    All,
    /// Running and needs-you cards.
    Active,
    /// Idle and failed cards.
    Completed,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct RemoteCardFilter<'a> {
    pub node_id: Option<&'a str>,
    pub status: RemoteCardStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeysetCursor {
    pub updated_at_ms: i64,
    pub node_id: String,
    pub thread_id: ThreadId,
}

impl KeysetCursor {
    fn order(&self) -> (Reverse<i64>, &str, &str) {
        (
            Reverse(self.updated_at_ms),
            &self.node_id,
            self.thread_id.as_str(),
        )
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct RemoteCardRow {
    pub node_id: String,
    pub card: ThreadCard,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RemoteCardPage {
    pub rows: Vec<RemoteCardRow>,
    pub next_cursor: Option<KeysetCursor>,
}

impl RemoteCardCache {
    /// Returns at most `limit` rows, sorted by updated time descending and both IDs ascending.
    /// Reuse the same filter when passing a returned cursor. A write can move a card between pages.
    pub fn query_page(
        &self,
        filter: RemoteCardFilter<'_>,
        after: Option<KeysetCursor>,
        limit: usize,
    ) -> Result<RemoteCardPage> {
        if limit == 0 {
            return Ok(RemoteCardPage::default());
        }
        let read_limit = i64::try_from(limit)?.saturating_add(1);
        let statuses: &[Option<&str>] = match filter.status {
            RemoteCardStatus::All => &[None],
            RemoteCardStatus::Active => &[Some("running"), Some("needs_you")],
            RemoteCardStatus::Completed => &[Some("idle"), Some("failed")],
        };
        // A WAL read transaction keeps the seeks on one snapshot, even during a replacement.
        let tx = rusqlite::Transaction::new_unchecked(&self.conn, TransactionBehavior::Deferred)?;
        let mut candidates = Vec::new();
        for &status in statuses {
            let mut rows = Vec::new();
            if let Some(cursor) = after.as_ref() {
                seek(
                    &tx,
                    filter.node_id,
                    status,
                    Seek::Tie(cursor),
                    read_limit,
                    &mut rows,
                )?;
            }
            let remaining = read_limit - i64::try_from(rows.len())?;
            if remaining > 0 {
                let seek_from = after
                    .as_ref()
                    .map_or(Seek::Start, |cursor| Seek::Older(cursor.updated_at_ms));
                seek(&tx, filter.node_id, status, seek_from, remaining, &mut rows)?;
            }
            candidates.push(rows);
        }
        tx.commit()?;

        let mut streams = candidates.into_iter().map(Vec::into_iter);
        let mut first = streams.next().into_iter().flatten().peekable();
        let mut second = streams.next().into_iter().flatten().peekable();
        let mut page = RemoteCardPage::default();
        let mut last = None;
        while let Some((key, json)) = match (first.peek(), second.peek()) {
            (Some(a), Some(b)) if b.0.order() < a.0.order() => second.next(),
            (Some(_), _) => first.next(),
            (None, _) => second.next(),
        } {
            if page.rows.len() == limit {
                page.next_cursor = last;
                break;
            }
            page.rows.push(RemoteCardRow {
                node_id: key.node_id.clone(),
                card: serde_json::from_str(&json)?,
            });
            last = Some(key);
        }
        Ok(page)
    }
}

enum Seek<'a> {
    Start,
    Tie(&'a KeysetCursor),
    Older(i64),
}

// Split the mixed-direction keyset into the remainder of the timestamp tie, then older rows.
// Each status gets its own bounded index seek so rare statuses never scan unrelated cards.
fn seek(
    conn: &Connection,
    node: Option<&str>,
    status: Option<&str>,
    from: Seek<'_>,
    limit: i64,
    rows: &mut Vec<(KeysetCursor, String)>,
) -> Result<()> {
    let Some((sql, values)) = seek_statement(node, status, from, limit) else {
        return Ok(());
    };
    let mut stmt = conn.prepare_cached(&sql)?;
    let found = stmt.query_map(params_from_iter(values), |row| {
        Ok((
            KeysetCursor {
                updated_at_ms: row.get(0)?,
                node_id: row.get(1)?,
                thread_id: ThreadId(row.get(2)?),
            },
            row.get::<_, String>(3)?,
        ))
    })?;
    for row in found {
        rows.push(row?);
    }
    Ok(())
}

fn seek_statement(
    node: Option<&str>,
    status: Option<&str>,
    from: Seek<'_>,
    limit: i64,
) -> Option<(String, Vec<Value>)> {
    // In a timestamp tie the planner can otherwise prefer the primary key's thread-ID
    // range on a scoped read, stepping over unrelated statuses and timestamps.
    let index = match (node, status) {
        (None, None) => "idx_remote_cards_all",
        (None, Some(_)) => "idx_remote_cards_page",
        (Some(_), None) => "idx_remote_cards_machine",
        (Some(_), Some(_)) => "idx_remote_cards_machine_status",
    };
    let mut values = Vec::new();
    let mut sql = format!(
        "SELECT updated_at_ms, node_id, thread_id, card_json FROM remote_cards INDEXED BY {index} WHERE 1",
    );
    if let Some(node) = node {
        sql.push_str(" AND node_id = ?");
        values.push(Value::Text(node.into()));
    }
    if let Some(status) = status {
        sql.push_str(" AND status = ?");
        values.push(Value::Text(status.into()));
    }
    match from {
        Seek::Start => {}
        Seek::Tie(cursor) => {
            sql.push_str(" AND updated_at_ms = ?");
            values.push(Value::Integer(cursor.updated_at_ms));
            match node {
                None => {
                    sql.push_str(" AND (node_id, thread_id) > (?, ?)");
                    values.push(Value::Text(cursor.node_id.clone()));
                    values.push(Value::Text(cursor.thread_id.0.clone()));
                }
                Some(node) if node < cursor.node_id.as_str() => return None,
                Some(node) if node == cursor.node_id => {
                    sql.push_str(" AND thread_id > ?");
                    values.push(Value::Text(cursor.thread_id.0.clone()));
                }
                Some(_) => {}
            }
        }
        Seek::Older(timestamp) => {
            sql.push_str(" AND updated_at_ms < ?");
            values.push(Value::Integer(timestamp));
        }
    }
    sql.push_str(" ORDER BY updated_at_ms DESC, node_id, thread_id LIMIT ?");
    values.push(Value::Integer(limit));
    Some((sql, values))
}

#[cfg(test)]
#[test]
fn cursor_seeks_use_the_paging_indexes_without_a_sort() {
    let dir = tempfile::tempdir().unwrap();
    let cache = RemoteCardCache::open(dir.path().join("plan.sqlite")).unwrap();
    let cursor = KeysetCursor {
        updated_at_ms: 1,
        node_id: "machine".into(),
        thread_id: "thread".into(),
    };
    for (node, status, index) in [
        (None, None, "idx_remote_cards_all"),
        (None, Some("running"), "idx_remote_cards_page"),
        (Some("machine"), None, "idx_remote_cards_machine"),
        (
            Some("machine"),
            Some("running"),
            "idx_remote_cards_machine_status",
        ),
    ] {
        for from in [Seek::Tie(&cursor), Seek::Older(cursor.updated_at_ms)] {
            let (sql, values) = seek_statement(node, status, from, 5).unwrap();
            let mut stmt = cache
                .conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap();
            let plan = stmt
                .query_map(params_from_iter(values), |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert_eq!(plan.len(), 1, "{plan:?}");
            assert!(
                plan[0].contains("SEARCH") && plan[0].contains(&format!("USING INDEX {index} (")),
                "{plan:?}"
            );
        }
    }
}
