use super::*;

pub(super) fn estimate_op_bytes(op: &MemorySyncOp) -> usize {
    let base = op.op_id.len() + op.origin.len() + op.path.len() + 64;
    let body = op.body.as_ref().map_or(0, String::len);
    let sha = op.content_sha256.as_ref().map_or(0, String::len);
    let forget = op
        .forget_target
        .as_ref()
        .and_then(|t| serde_json::to_string(t).ok())
        .map_or(0, |s| s.len());
    base + body + sha + forget
}

/// Defense-in-depth check ensuring unsynced private paths (`threads/*`, `projects/local-*`)
/// can never be emitted over the mesh.
pub(super) fn is_sync_safe_op(
    path: &str,
    kind: MemoryOpKind,
    forget_target: Option<&MemoryForgetTarget>,
) -> bool {
    if kind == MemoryOpKind::Forget {
        if let Some(target) = forget_target
            && let Some(tp) = target.path.as_deref()
            && crate::paths::classify_path(tp).is_ok_and(|info| !info.synced)
        {
            return false;
        }
        return path == crate::paths::FORGOTTEN_PATH
            || crate::paths::classify_path(path).is_ok_and(|info| info.synced);
    }
    crate::paths::classify_path(path).is_ok_and(|info| info.synced)
}

pub(super) fn read_vector(
    conn: &Connection,
    table: &str,
    col: &str,
) -> Result<MemoryVersionVector, MemoryError> {
    let sql = format!("SELECT origin, {col} FROM {table}");
    let mut stmt = conn.prepare(&sql)?;
    let mut entries = BTreeMap::new();
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        let origin: String = r.get(0)?;
        let seq = r.get::<_, i64>(1)?.max(0) as u64;
        entries.insert(origin, seq);
    }
    Ok(MemoryVersionVector { entries })
}

pub(super) fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>, MemoryError> {
    let val = conn
        .query_row(
            "SELECT value FROM sync_meta WHERE key = ?1",
            params![key],
            |r| r.get(0),
        )
        .optional()?;
    Ok(val)
}

pub(super) fn get_meta_u64(conn: &Connection, key: &str) -> Result<Option<u64>, MemoryError> {
    Ok(get_meta(conn, key)?.and_then(|s| s.parse::<u64>().ok()))
}

pub(super) fn set_meta(conn: &Connection, key: &str, value: &str) -> Result<(), MemoryError> {
    conn.execute(
        "INSERT INTO sync_meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub(super) fn set_meta_if_absent(
    conn: &Connection,
    key: &str,
    value: &str,
) -> Result<(), MemoryError> {
    conn.execute(
        "INSERT OR IGNORE INTO sync_meta (key, value) VALUES (?1, ?2)",
        params![key, value],
    )?;
    Ok(())
}

pub(super) fn op_kind_to_str(kind: MemoryOpKind) -> &'static str {
    match kind {
        MemoryOpKind::Put => "put",
        MemoryOpKind::AppendEpisodic => "append_episodic",
        MemoryOpKind::Delete => "delete",
        MemoryOpKind::Forget => "forget",
        MemoryOpKind::Conflict => "conflict",
    }
}

pub(super) fn str_to_op_kind(s: &str) -> MemoryOpKind {
    match s {
        "put" => MemoryOpKind::Put,
        "append_episodic" => MemoryOpKind::AppendEpisodic,
        "delete" => MemoryOpKind::Delete,
        "forget" => MemoryOpKind::Forget,
        "conflict" => MemoryOpKind::Conflict,
        _ => MemoryOpKind::Put,
    }
}

pub(super) fn peer_state_to_str(state: MemorySyncPeerState) -> &'static str {
    match state {
        MemorySyncPeerState::Idle => "idle",
        MemorySyncPeerState::Connecting => "connecting",
        MemorySyncPeerState::Syncing => "syncing",
        MemorySyncPeerState::CaughtUp => "caught_up",
        MemorySyncPeerState::SnapshotRequired => "snapshot_required",
        MemorySyncPeerState::Error => "error",
        MemorySyncPeerState::Disabled => "disabled",
    }
}

pub(super) fn str_to_peer_state(s: &str) -> MemorySyncPeerState {
    match s {
        "idle" => MemorySyncPeerState::Idle,
        "connecting" => MemorySyncPeerState::Connecting,
        "syncing" => MemorySyncPeerState::Syncing,
        "caught_up" => MemorySyncPeerState::CaughtUp,
        "snapshot_required" => MemorySyncPeerState::SnapshotRequired,
        "error" => MemorySyncPeerState::Error,
        "disabled" => MemorySyncPeerState::Disabled,
        _ => MemorySyncPeerState::Idle,
    }
}
