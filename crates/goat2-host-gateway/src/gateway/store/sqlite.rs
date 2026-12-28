//! SQLite open, hardening, schema and migration helpers for [`super::GatewayStore`].

use super::*;
use goat2_host_kit::sqlite_journal::Journal;

pub(in crate::gateway) fn open_hardened_sqlite(
    path: &Path,
) -> Result<Connection, GatewayStoreError> {
    if path.as_os_str().is_empty() {
        return Err(GatewayStoreError::InvalidPath("database path is empty"));
    }

    ensure_not_symlink_or_special(path)?;
    for suffix in ["-wal", "-shm"] {
        ensure_not_symlink_or_special(&sidecar_path(path, suffix))?;
    }

    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            builder.mode(0o700);
        }
        builder.create(parent).map_err(|_| GatewayStoreError::Io)?;
    }

    // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, and macOS system paths such as
    // /var -> /private/var are symlinks: resolve the parent directory once, keep the file itself
    // under the no-symlink checks above and below.
    let resolved;
    let path: &Path = match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) if !parent.as_os_str().is_empty() => {
            resolved = std::fs::canonicalize(parent)
                .map_err(|_| GatewayStoreError::Io)?
                .join(name);
            ensure_not_symlink_or_special(&resolved)?;
            &resolved
        }
        _ => path,
    };

    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        if !path.exists() {
            match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(path)
            {
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    ensure_not_symlink_or_special(path)?;
                }
                Err(_) => return Err(GatewayStoreError::Io),
            }
        }
        restrict_file_0600(path)?;
    }

    let open_flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_CREATE
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let conn =
        Connection::open_with_flags(path, open_flags).map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "busy_timeout", SQLITE_BUSY_TIMEOUT_MS)
        .map_err(|_| GatewayStoreError::Sqlite)?;
    let journal = Journal::prepare(&conn, "gateway").map_err(|_| GatewayStoreError::Sqlite)?;
    // Must be configured before journal_mode=WAL or table creation on a brand-new DB.
    configure_auto_vacuum(&conn).map_err(|_| GatewayStoreError::Sqlite)?;
    journal
        .apply(&conn, "FULL")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "journal_size_limit", GATEWAY_JOURNAL_SIZE_LIMIT_BYTES)
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "secure_delete", "ON")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(|_| GatewayStoreError::Sqlite)?;
    conn.pragma_update(None, "busy_timeout", SQLITE_BUSY_TIMEOUT_MS)
        .map_err(|_| GatewayStoreError::Sqlite)?;
    Ok(conn)
}

fn configure_auto_vacuum(conn: &Connection) -> rusqlite::Result<()> {
    let page_count: i64 = conn.pragma_query_value(None, "page_count", |r| r.get(0))?;
    let current: i64 = conn.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
    if current == 2 {
        return Ok(());
    }
    if page_count == 0 {
        conn.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        return Ok(());
    }
    let page_size: i64 = conn.pragma_query_value(None, "page_size", |r| r.get(0))?;
    let db_bytes = page_count.saturating_mul(page_size);
    if db_bytes <= AUTO_VACUUM_MIGRATION_MAX_BYTES {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.pragma_update(None, "auto_vacuum", "INCREMENTAL");
        let _ = conn.execute_batch("VACUUM;");
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS as u64));
    }
    Ok(())
}

pub(in crate::gateway) fn maintain_sqlite_locked(
    conn: &Connection,
    vacuum_pages: u32,
    truncate: bool,
) {
    // PRAGMA incremental_vacuum(N) treats N <= 0 as a full freelist vacuum, so guard N > 0.
    // It yields one row per freed page; step through all rows so up to N pages are reclaimed.
    if vacuum_pages > 0
        && let Ok(mut stmt) = conn.prepare(&format!("PRAGMA incremental_vacuum({vacuum_pages});"))
        && let Ok(mut rows) = stmt.query([])
    {
        while let Ok(Some(_)) = rows.next() {}
    }
    let passive: rusqlite::Result<(i64, i64, i64)> =
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE);", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        });
    let can_truncate = match passive {
        Ok((busy, log, checkpointed)) => truncate || (busy == 0 && log > 0 && checkpointed == log),
        Err(_) => false,
    };
    if can_truncate {
        let _ = conn.busy_timeout(Duration::ZERO);
        let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE);", [], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        });
        let _ = conn.busy_timeout(Duration::from_millis(SQLITE_BUSY_TIMEOUT_MS as u64));
    }
}

pub(super) fn init_schema(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS guest_shares (
            share_id TEXT PRIMARY KEY NOT NULL,
            thread_id TEXT NOT NULL,
            scope TEXT NOT NULL,
            snapshot_seq INTEGER,
            status TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            revoked_at_ms INTEGER,
            redacted INTEGER NOT NULL,
            label TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_guest_shares_thread_id
            ON guest_shares(thread_id);
        CREATE INDEX IF NOT EXISTS idx_guest_shares_expires_at
            ON guest_shares(expires_at_ms);

        CREATE TABLE IF NOT EXISTS webhook_endpoints (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            scheme TEXT NOT NULL,
            signature_header TEXT NOT NULL,
            timestamp_header TEXT NOT NULL,
            signature_prefix TEXT,
            encoding TEXT NOT NULL,
            replay_window_secs INTEGER NOT NULL,
            max_payload_bytes INTEGER NOT NULL,
            rate_limit_per_minute INTEGER NOT NULL,
            held INTEGER NOT NULL,
            timestamp_in_signed_payload INTEGER NOT NULL,
            secret BLOB NOT NULL
        );

        CREATE TABLE IF NOT EXISTS webhook_replay_nonces (
            webhook_id TEXT NOT NULL,
            replay_key TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (webhook_id, replay_key),
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_webhook_replay_expires
            ON webhook_replay_nonces(webhook_id, expires_at_ms);
        -- What a relay may bring again (relay_seen.rs).
        CREATE TABLE IF NOT EXISTS webhook_relay_seen (
            webhook_id TEXT NOT NULL,
            seen_key TEXT NOT NULL,
            at_ms INTEGER NOT NULL,
            same_until_ms INTEGER NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (webhook_id, seen_key),
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS idx_webhook_relay_seen_expires
            ON webhook_relay_seen(webhook_id, expires_at_ms);
        CREATE TABLE IF NOT EXISTS webhook_relay_forgotten (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            content_at_ms INTEGER,
            sender_ids_at_ms INTEGER,
            relay_ids_at_ms INTEGER,
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS webhook_outbox (
            delivery_id TEXT PRIMARY KEY NOT NULL, webhook_id TEXT NOT NULL,
            body BLOB NOT NULL, received_at_ms INTEGER NOT NULL
        );

        -- Auto-Hub quarantined webhook import (B-02): rows a transfer staged but has not activated.
        -- The runner's outbox consumer reads only webhook_outbox, never these tables.
        CREATE TABLE IF NOT EXISTS webhook_transfer_staging (
            transfer_id TEXT NOT NULL,
            webhook_id TEXT NOT NULL,
            endpoint_json TEXT NOT NULL,
            sealed_secret_json TEXT NOT NULL,
            staged_at_ms INTEGER NOT NULL,
            PRIMARY KEY (transfer_id, webhook_id)
        );
        CREATE TABLE IF NOT EXISTS webhook_replay_nonces_staging (
            transfer_id TEXT NOT NULL,
            webhook_id TEXT NOT NULL,
            replay_key TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            PRIMARY KEY (transfer_id, webhook_id, replay_key)
        );
        CREATE TABLE IF NOT EXISTS webhook_outbox_staging (
            transfer_id TEXT NOT NULL,
            delivery_id TEXT NOT NULL,
            webhook_id TEXT NOT NULL,
            body BLOB NOT NULL,
            received_at_ms INTEGER NOT NULL,
            headers_json TEXT NOT NULL,
            request_path TEXT NOT NULL,
            request_query TEXT NOT NULL,
            PRIMARY KEY (transfer_id, delivery_id)
        );
        -- A webhook in the middle of an Auto-Hub transfer: on the source from the export fence until retirement
        -- or abort, on the target from activation until outbox promotion. While a row exists, enqueue refuses
        -- (a retryable 503) and the outbox consumer skips the webhook's rows.
        CREATE TABLE IF NOT EXISTS webhook_transfer_fences (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            transfer_id TEXT NOT NULL,
            role TEXT NOT NULL,
            created_at_ms INTEGER NOT NULL
        );
        -- A declared URL secret (#6402), by reference into the file secret store. A table of its own, so a routine
        -- save, which rewrites the endpoint row, leaves it alone. It goes with its endpoint.
        CREATE TABLE IF NOT EXISTS webhook_url_secrets (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            secret_ref TEXT NOT NULL,
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        );
        -- A webhook's public address on a relay (#6402); the token by reference. It outlives its endpoint, marked
        -- removed, until the relay confirmed that it dropped the route.
        CREATE TABLE IF NOT EXISTS webhook_public_routes (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            token_ref TEXT NOT NULL,
            host TEXT NOT NULL,
            hub_epoch INTEGER NOT NULL,
            max_body_bytes INTEGER NOT NULL,
            portable INTEGER NOT NULL,
            forward_bearer INTEGER NOT NULL,
            removed INTEGER NOT NULL DEFAULT 0
        );
        -- Addresses that were replaced by one on another relay, until their own relay confirmed that it dropped them.
        CREATE TABLE IF NOT EXISTS webhook_public_routes_left (
            webhook_id TEXT NOT NULL,
            host TEXT NOT NULL,
            hub_epoch INTEGER NOT NULL,
            PRIMARY KEY (webhook_id, host)
        );
        CREATE TRIGGER IF NOT EXISTS webhook_public_route_removed AFTER DELETE ON webhook_endpoints BEGIN
            UPDATE webhook_public_routes SET removed = 1 WHERE webhook_id = OLD.webhook_id;
        END;
        CREATE TABLE IF NOT EXISTS webhook_signature_proofs (
            delivery_id TEXT PRIMARY KEY NOT NULL, verified INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS webhook_get_challenges (
            webhook_id TEXT PRIMARY KEY NOT NULL,
            token_ref TEXT NOT NULL,
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        );
        CREATE TABLE IF NOT EXISTS webhook_ingress_rejections (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            webhook_id TEXT NOT NULL,
            received_at_ms INTEGER NOT NULL,
            http_status INTEGER NOT NULL,
            verdict TEXT NOT NULL,
            method TEXT NOT NULL,
            content_type TEXT,
            body_bytes INTEGER NOT NULL,
            redacted_headers TEXT NOT NULL,
            reason TEXT NOT NULL,
            FOREIGN KEY (webhook_id) REFERENCES webhook_endpoints(webhook_id) ON DELETE CASCADE
        );
        CREATE INDEX IF NOT EXISTS idx_webhook_ingress_rejections
            ON webhook_ingress_rejections(webhook_id, id);",
    )
}

pub(super) fn migrate_webhook_secrets(
    conn: &Connection,
    secrets: &FileSecretStore,
) -> Result<(), GatewayStoreError> {
    let has_ref = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(webhook_endpoints)")
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let cols = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut found = false;
        for col in cols {
            found |= col.map_err(|_| GatewayStoreError::Sqlite)? == "secret_ref";
        }
        found
    };
    if !has_ref {
        conn.execute_batch("CREATE TABLE IF NOT EXISTS gateway_migration_state (name TEXT PRIMARY KEY); INSERT OR IGNORE INTO gateway_migration_state VALUES ('scrub_webhook_secrets');").map_err(|_| GatewayStoreError::Sqlite)?;
        conn.execute(
            "ALTER TABLE webhook_endpoints ADD COLUMN secret_ref TEXT",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS gateway_migration_state (name TEXT PRIMARY KEY)",
    )
    .map_err(|_| GatewayStoreError::Sqlite)?;
    let rows = {
        let mut stmt = conn
            .prepare("SELECT webhook_id, secret FROM webhook_endpoints WHERE secret_ref IS NULL")
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|_| GatewayStoreError::Sqlite)?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|_| GatewayStoreError::Sqlite)?
    };
    if !rows.is_empty() {
        conn.execute(
            "INSERT OR IGNORE INTO gateway_migration_state VALUES ('scrub_webhook_secrets')",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    for (id, bytes) in rows {
        let secret = WebhookSecret::new(bytes)
            .map_err(|_| GatewayStoreError::CorruptData("empty webhook secret"))?;
        let name = format!("webhook-{}", uuid::Uuid::new_v4());
        secrets
            .create(&name, secret.as_bytes())
            .map_err(|_| GatewayStoreError::Io)?;
        conn.execute("UPDATE webhook_endpoints SET secret = X'', secret_ref = ?2 WHERE webhook_id = ?1 AND secret_ref IS NULL", params![id, name]).map_err(|_| GatewayStoreError::Sqlite)?;
    }
    let scrub: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM gateway_migration_state WHERE name = 'scrub_webhook_secrets')", [], |row| row.get(0)).map_err(|_| GatewayStoreError::Sqlite)?;
    if scrub {
        conn.execute_batch(
            "PRAGMA wal_checkpoint(TRUNCATE); VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
        conn.execute(
            "DELETE FROM gateway_migration_state WHERE name = 'scrub_webhook_secrets'",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    Ok(())
}

pub(super) fn migrate_webhook_auth_mode(conn: &Connection) -> Result<(), GatewayStoreError> {
    let has_auth_mode = {
        let mut stmt = conn
            .prepare("PRAGMA table_info(webhook_endpoints)")
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(1))
            .map_err(|_| GatewayStoreError::Sqlite)?;
        let mut found = false;
        for column in columns {
            found |= column.map_err(|_| GatewayStoreError::Sqlite)? == "auth_mode";
        }
        found
    };
    if !has_auth_mode {
        conn.execute(
            "ALTER TABLE webhook_endpoints ADD COLUMN auth_mode TEXT",
            [],
        )
        .map_err(|_| GatewayStoreError::Sqlite)?;
    }
    Ok(())
}

/// The previous secret of an endpoint and the last millisecond it is valid (see rotation.rs).
pub(super) fn migrate_secret_rotation(conn: &Connection) -> Result<(), GatewayStoreError> {
    for (name, kind) in [
        ("previous_secret_ref", "TEXT"),
        ("grace_until_ms", "INTEGER"),
    ] {
        let known: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('webhook_endpoints') WHERE name = ?1)",
                params![name],
                |r| r.get(0),
            )
            .map_err(|_| GatewayStoreError::Sqlite)?;
        if !known {
            conn.execute_batch(&format!(
                "ALTER TABLE webhook_endpoints ADD COLUMN {name} {kind}"
            ))
            .map_err(|_| GatewayStoreError::Sqlite)?;
        }
    }
    Ok(())
}

fn ensure_not_symlink_or_special(path: &Path) -> Result<(), GatewayStoreError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Ok(()),
        Ok(_) => Err(GatewayStoreError::InvalidPath(
            "database path must be a regular file (symlinks are refused)",
        )),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(GatewayStoreError::Io),
    }
}

pub(super) fn sidecar_path(db_path: &Path, suffix: &str) -> PathBuf {
    let mut os = db_path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

#[cfg(unix)]
fn restrict_file_0600(path: &Path) -> Result<(), GatewayStoreError> {
    use std::os::unix::fs::PermissionsExt as _;
    ensure_not_symlink_or_special(path)?;
    match std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(GatewayStoreError::Io),
    }
}

pub(in crate::gateway) fn harden_sqlite_files(db_path: &Path) -> Result<(), GatewayStoreError> {
    #[cfg(unix)]
    {
        restrict_file_0600(db_path)?;
        restrict_file_0600(&sidecar_path(db_path, "-wal"))?;
        restrict_file_0600(&sidecar_path(db_path, "-shm"))?;
    }
    #[cfg(not(unix))]
    {
        let _ = db_path;
    }
    Ok(())
}

/// Best-effort sidecar permission tightening run after a write has already committed so we never
/// falsely report a committed SQLite transaction as failed (which would desync memory from disk).
pub(in crate::gateway) fn tighten_sqlite_files_best_effort(db_path: &Path) {
    let _ = harden_sqlite_files(db_path);
}
