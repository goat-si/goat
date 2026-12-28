//! Markers for people the owner unlinked, kept in the Slack, Discord and Telegram state databases.
//!
//! A link code names no person, and a sign-in started before the unlink can still finish after it. So
//! deleting the link alone lets the same person link again. The marker is written with the delete
//! and refuses every link of that person until all codes and sign-ins from before it have expired.

use rusqlite::{Connection, OptionalExtension, params};

/// The longest a link code is offered for. A pending sign-in lives less than this.
pub(crate) const MAX_LINK_CODE_TTL_MS: u64 = 15 * 60 * 1000;

/// The table a platform keeps its link codes in.
#[derive(Debug, Clone, Copy)]
pub(crate) enum CodeTable {
    Slack,
    Discord,
    Telegram,
}

impl CodeTable {
    const fn name(self) -> &'static str {
        match self {
            Self::Slack => "slack_link_codes",
            Self::Discord => "discord_link_codes",
            Self::Telegram => "telegram_link_codes",
        }
    }
}

/// One person on one connection. The scope is the Slack workspace, empty on the other platforms.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LinkScope<'a> {
    pub connection_id: &'a str,
    pub scope_id: &'a str,
    pub external_user_id: &'a str,
}

fn to_i64(ms: u64) -> i64 {
    ms.min(i64::MAX as u64) as i64
}

pub(crate) fn init_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS channel_link_revocations (
            connection_id TEXT NOT NULL,
            scope_id TEXT NOT NULL,
            external_user_id TEXT NOT NULL,
            until_ms INTEGER NOT NULL,
            PRIMARY KEY (connection_id, scope_id, external_user_id)
        );",
    )
}

/// Refuses new links of this person until the last open code of the connection has expired, and for
/// at least [MAX_LINK_CODE_TTL_MS]. An earlier marker is never shortened. Call it in the
/// transaction that deletes the link.
pub(crate) fn revoke(
    conn: &Connection,
    codes: CodeTable,
    who: LinkScope<'_>,
    now_ms: u64,
) -> rusqlite::Result<()> {
    let now = to_i64(now_ms);
    conn.execute(
        "DELETE FROM channel_link_revocations WHERE until_ms <= ?1",
        params![now],
    )?;
    let last_code: Option<i64> = conn.query_row(
        &format!(
            "SELECT MAX(expires_at_ms) FROM {} WHERE connection_id = ?1 AND consumed_at_ms IS NULL",
            codes.name()
        ),
        params![who.connection_id],
        |row| row.get(0),
    )?;
    let until = to_i64(now_ms.saturating_add(MAX_LINK_CODE_TTL_MS)).max(last_code.unwrap_or(0));
    conn.execute(
        "INSERT INTO channel_link_revocations (connection_id, scope_id, external_user_id, until_ms)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (connection_id, scope_id, external_user_id)
         DO UPDATE SET until_ms = MAX(until_ms, excluded.until_ms)",
        params![who.connection_id, who.scope_id, who.external_user_id, until],
    )?;
    Ok(())
}

/// When this person may be linked again, or None when nothing refuses it now.
pub(crate) fn revoked_until(
    conn: &Connection,
    who: LinkScope<'_>,
    now_ms: u64,
) -> rusqlite::Result<Option<u64>> {
    conn.query_row(
        "SELECT until_ms FROM channel_link_revocations
         WHERE connection_id = ?1 AND scope_id = ?2 AND external_user_id = ?3 AND until_ms > ?4",
        params![
            who.connection_id,
            who.scope_id,
            who.external_user_id,
            to_i64(now_ms)
        ],
        |row| row.get::<_, i64>(0),
    )
    .optional()
    .map(|until| until.map(|ms| ms.max(0) as u64))
}

/// Whether a finished sign-in must not link this person ([revoked_until]). The sign-in itself goes on.
pub(crate) fn refuses_link(
    conn: &Connection,
    who: LinkScope<'_>,
    now_ms: u64,
) -> rusqlite::Result<bool> {
    let refused = revoked_until(conn, who, now_ms)?.is_some();
    if refused {
        tracing::info!(connection_id = %who.connection_id, "channel user not linked: unlinked a moment ago");
    }
    Ok(refused)
}

/// A removed connection takes its markers along with its codes.
pub(crate) fn forget_connection(conn: &Connection, connection_id: &str) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM channel_link_revocations WHERE connection_id = ?1",
        params![connection_id],
    )?;
    Ok(())
}

#[cfg(test)]
#[path = "link_revocation_tests.rs"]
mod tests;
