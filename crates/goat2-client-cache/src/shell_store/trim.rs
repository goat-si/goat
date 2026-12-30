//! The limit of the offline card list.

use rusqlite::{Connection, params};

use crate::error::CacheError;
use crate::kv_store;
use crate::model::ShellCardKey;

/// Keep newest list rows, then folded children, then archives. Eviction must clear cursors
/// in the same transaction or the host will assume the missing cards are still cached.
pub(crate) fn trim_shell_cards(
    conn: &Connection,
    keep: u32,
    cursor_prefix: &str,
    between_ops: &mut dyn FnMut() -> Result<(), CacheError>,
) -> Result<(), CacheError> {
    let extra: Vec<ShellCardKey> = conn
        .prepare_cached(
            "SELECT machine_id, thread_id FROM shell_cards
             ORDER BY archived ASC, is_root DESC, updated_at_ms DESC, thread_id ASC, machine_id ASC
             LIMIT -1 OFFSET ?1",
        )?
        .query_map(params![keep], |row| {
            Ok(ShellCardKey {
                machine_id: row.get(0)?,
                thread_id: row.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    if extra.is_empty() {
        return Ok(());
    }
    super::delete_shell_cards(conn, &extra, between_ops)?;
    kv_store::clear_kv_prefix(conn, cursor_prefix)
}
