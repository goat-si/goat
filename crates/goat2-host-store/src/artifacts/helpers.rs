use super::*;

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

pub(super) fn new_hex_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

pub(super) fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

pub(super) fn to_u64(v: i64) -> u64 {
    u64::try_from(v).unwrap_or(0)
}

pub(super) fn valid_scope(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_SCOPE_LEN && !value.chars().any(char::is_control)
}

pub(super) fn validate_key(key: &RequestKey) -> Result<(), ArtifactStoreError> {
    let id = &key.client_request_id;
    let id_ok = !id.is_empty()
        && id.len() <= ARTIFACT_MAX_CLIENT_REQUEST_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'));
    if !id_ok || !valid_scope(&key.host_id) || !valid_scope(&key.caller_scope) {
        return Err(err(Code::InvalidRequest, "invalid request key"));
    }
    Ok(())
}

pub(super) fn validate_title(title: &str) -> Result<String, ArtifactStoreError> {
    let trimmed = title.trim();
    if trimmed.is_empty()
        || trimmed.chars().count() > ARTIFACT_MAX_TITLE_CHARS
        || trimmed.chars().any(char::is_control)
    {
        return Err(err(Code::InvalidRequest, "invalid artifact title"));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn ledger_key(request: &Option<RequestKey>, op_kind: &'static str) -> Option<LedgerKey> {
    request.as_ref().map(|k| ledger_key_for(k, op_kind))
}

pub(super) fn ledger_key_for(k: &RequestKey, op_kind: &'static str) -> LedgerKey {
    LedgerKey {
        host_id: k.host_id.clone(),
        caller_scope: k.caller_scope.clone(),
        op_kind,
        client_request_id: k.client_request_id.clone(),
    }
}

/// Canonical payload hash: a fixed-order JSON object of every input field, texts by their hash.
pub(super) fn payload_hash(value: &serde_json::Value) -> String {
    sha256_hex(value.to_string().as_bytes())
}

pub(super) fn create_payload(req: &CreateArtifact, title: &str) -> String {
    let mut fields = serde_json::json!([
        "create",
        title,
        req.kind.as_str(),
        if req.project_from_thread {
            None
        } else {
            req.project_id.as_deref()
        },
        req.thread_id.as_ref().map(ThreadId::as_str),
        sha256_hex(req.text.as_bytes()),
    ]);
    // Schema 2 added the origin; a local create keeps the P1-A encoding, so a key recorded before
    // the upgrade still replays.
    if req.origin != ArtifactOrigin::Local
        && let Some(list) = fields.as_array_mut()
    {
        list.push(serde_json::json!(req.origin.as_str()));
    }
    // P1-C: declared capabilities join the hash only when some are on, so earlier keys still replay.
    if req.capabilities != ArtifactCapabilities::default()
        && let Some(list) = fields.as_array_mut()
    {
        list.push(serde_json::json!(["capabilities", req.capabilities]));
    }
    if let Some(purpose) = &req.labels.purpose
        && let Some(list) = fields.as_array_mut()
    {
        list.push(serde_json::json!(["purpose", purpose.as_str()]));
    }
    payload_hash(&fields)
}

/// A promote's ledger payload: the hash of its own arguments, never of the file text.
pub(super) fn promote_payload(args_sha256: &str) -> String {
    payload_hash(&serde_json::json!(["promote", args_sha256]))
}

/// A path-based `artifact.create` ledger payload under `opKind = "create"` (domain-separated from
/// inline `create_payload`, so reusing a key between `text` and `path` always conflicts).
pub(super) fn create_path_payload(args_sha256: &str) -> String {
    payload_hash(&serde_json::json!(["create_path", args_sha256]))
}

/// A path-based `artifact.update` ledger payload under `opKind = "update"` (domain-separated from
/// inline `update_payload`, so reusing a key between `text`/`patch` and `path` always conflicts).
pub(super) fn update_path_payload(args_sha256: &str) -> String {
    payload_hash(&serde_json::json!(["update_path", args_sha256]))
}

pub(super) fn update_payload(req: &UpdateArtifact) -> String {
    let edit = match &req.edit {
        ArtifactEdit::Patch { old_text, new_text } => serde_json::json!([
            "patch",
            sha256_hex(old_text.as_bytes()),
            sha256_hex(new_text.as_bytes())
        ]),
        ArtifactEdit::Replace { text } => {
            serde_json::json!(["replace", sha256_hex(text.as_bytes())])
        }
        ArtifactEdit::Restore { version } => serde_json::json!(["restore", version]),
    };
    payload_hash(&serde_json::json!([
        "update",
        req.artifact_id.as_str(),
        req.expected_version,
        edit
    ]))
}

/// Takes the exclusive store lock, polling for up to `wait` while another holder lets go.
pub(super) fn lock_store(file: &File, wait: std::time::Duration) -> Result<(), ArtifactStoreError> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(LOCK_POLL);
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(err(Code::Locked, "another process owns the artifact store"));
            }
            Err(std::fs::TryLockError::Error(_)) => {
                return Err(err(Code::IoError, "could not lock the artifact store"));
            }
        }
    }
}

pub(super) fn open_lock_file(path: &Path) -> Result<File, ArtifactStoreError> {
    if std::fs::symlink_metadata(path).is_ok_and(|m| !m.file_type().is_file()) {
        return Err(err(Code::IoError, "artifact store lock is not a file"));
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    options
        .open(path)
        .map_err(io_err("could not open the artifact store lock"))
}

pub(super) fn new_version_id() -> ArtifactVersionId {
    ArtifactVersionId::new(format!("{}{}", ArtifactVersionId::PREFIX, new_hex_id()))
}

pub(super) const CURSOR_PREFIX: &str = "c1.";

/// `c1.<createdAtMs>.<artifactId>`: the last artifact of a page.
pub(super) fn encode_cursor(record: &ArtifactRecord) -> String {
    format!(
        "{CURSOR_PREFIX}{}.{}",
        record.created_at_ms, record.artifact_id
    )
}

pub(super) fn decode_cursor(cursor: &str) -> Result<(u64, ArtifactId), ArtifactStoreError> {
    cursor
        .strip_prefix(CURSOR_PREFIX)
        .and_then(|rest| rest.split_once('.'))
        .and_then(|(ms, id)| {
            let id = ArtifactId::new(id);
            (id.is_well_formed() && !ms.starts_with('+'))
                .then(|| ms.parse::<u64>().ok().map(|ms| (ms, id)))
                .flatten()
        })
        .ok_or_else(|| err(Code::InvalidRequest, "invalid artifact list cursor"))
}

/// The SQL of one `list` page of at most `limit` artifacts (one more is read to know whether
/// another page follows) and its arguments, in order. Only the set filters are in it, and the
/// cursor is one row-value comparison, so SQLite searches one of the list indexes
/// (sqlite::LIST_INDEXES) in order and stops at the page end. A `?n IS NULL OR` per filter, as
/// before Perf-R8, kept every page from using an index: it scanned and sorted the whole table.
pub(super) fn list_sql(
    query: &ListArtifacts,
    limit: u32,
) -> Result<(String, Vec<rusqlite::types::Value>), ArtifactStoreError> {
    use rusqlite::types::Value as Arg;
    let mut filters = Vec::new();
    let mut args = Vec::new();
    if let Some(thread) = &query.thread_id {
        filters.push("thread_id = ?");
        args.push(Arg::Text(thread.as_str().to_owned()));
    }
    if let Some(project) = &query.project_id {
        filters.push("project_id = ?");
        args.push(Arg::Text(project.clone()));
    }
    if let Some(kind) = &query.kind {
        filters.push("kind = ?");
        args.push(Arg::Text(kind.as_str().to_owned()));
    }
    if let Some(cursor) = query.cursor.as_deref() {
        let (ms, id) = decode_cursor(cursor)?;
        // Both columns are NOT NULL: the same rows as `created_at_ms < ms OR (created_at_ms = ms
        // AND artifact_id < id)`, read as one index range.
        filters.push("(created_at_ms, artifact_id) < (?, ?)");
        args.push(Arg::Integer(to_i64(ms)));
        args.push(Arg::Text(id.as_str().to_owned()));
    }
    let mut text = format!("SELECT {ARTIFACT_COLUMNS} FROM artifacts");
    for (n, filter) in filters.iter().enumerate() {
        text.push_str(if n == 0 { " WHERE " } else { " AND " });
        text.push_str(filter);
    }
    text.push_str(" ORDER BY created_at_ms DESC, artifact_id DESC LIMIT ?");
    args.push(Arg::Integer(i64::from(limit) + 1));
    Ok((text, args))
}

/// Decodes and verifies a version's text: the decode guard, its recorded length, hash and UTF-8.
pub(super) fn decode_text(
    limits: &ArtifactLimits,
    version: &ArtifactVersionRecord,
    compressed: &[u8],
) -> Result<String, ArtifactStoreError> {
    let raw = blobs::decode_bounded(compressed, limits.max_decode_bytes, version.raw_bytes)
        .map_err(|e| match e {
            blobs::DecodeError::TooLarge => err(
                Code::DecodeLimitExceeded,
                "artifact blob expands past the decode limit",
            ),
            blobs::DecodeError::Corrupt => err(Code::Corrupt, "artifact blob is not valid zstd"),
        })?;
    if raw.len() as u64 != version.raw_bytes || sha256_hex(&raw) != version.content_sha256 {
        return Err(err(
            Code::Corrupt,
            "artifact blob does not match its version",
        ));
    }
    String::from_utf8(raw).map_err(|_| err(Code::Corrupt, "artifact blob is not UTF-8"))
}

pub(super) fn usage_of(
    conn: &Connection,
    soft_bytes: u64,
) -> Result<ArtifactUsage, ArtifactStoreError> {
    let (artifacts, committed, reserved): (i64, i64, i64) = conn
        .query_row(
            "SELECT artifacts, committed_bytes, reserved_bytes FROM store_totals",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .map_err(sql)?;
    let (committed, reserved) = (to_u64(committed), to_u64(reserved));
    let stored = committed.saturating_add(reserved);
    Ok(ArtifactUsage {
        artifacts: to_u64(artifacts),
        committed_bytes: committed,
        reserved_bytes: reserved,
        stored_bytes: stored,
        soft_limit_exceeded: stored > soft_bytes,
    })
}

/// Checks a write's target inside a transaction: the artifact cap for create; existence and
/// `expectedVersion` for update (returns the latest version).
pub(super) fn check_target(
    tx: &Transaction<'_>,
    target: &Target,
    limits: &ArtifactLimits,
) -> Result<u32, ArtifactStoreError> {
    match target {
        Target::Create { .. } => {
            let count: i64 = tx
                .query_row("SELECT artifacts FROM store_totals", [], |r| r.get(0))
                .map_err(sql)?;
            if to_u64(count) >= limits.max_artifacts {
                return Err(err(
                    Code::ArtifactLimitExceeded,
                    "this host has the most artifacts allowed",
                ));
            }
            Ok(0)
        }
        Target::Update {
            artifact_id,
            expected_version,
            ..
        } => {
            let latest: Option<u32> = tx
                .query_row(
                    "SELECT latest_version FROM artifacts WHERE artifact_id = ?1",
                    params![artifact_id.as_str()],
                    |r| r.get(0),
                )
                .optional()
                .map_err(sql)?;
            let latest = latest.ok_or_else(|| err(Code::NotFound, "artifact not found"))?;
            if latest != *expected_version {
                return Err(err(
                    Code::VersionConflict,
                    "expected version is not the latest",
                ));
            }
            Ok(latest)
        }
    }
}

/// `(stored_bytes, ref_count, live)` of a blob row (`live` is false while GC deletes it).
pub(super) fn blob_row(
    conn: &Connection,
    sha: &str,
) -> Result<Option<(u64, i64, bool)>, ArtifactStoreError> {
    conn.query_row(
        "SELECT stored_bytes, ref_count, state = 'live' FROM blobs WHERE blob_sha256 = ?1",
        params![sha],
        |r| Ok((to_u64(r.get(0)?), r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(sql)
}

/// Whether a blob row or an intent (other than `except`) names the hash.
pub(super) fn hash_in_use(
    conn: &Connection,
    sha: &str,
    except: Option<&str>,
) -> Result<bool, ArtifactStoreError> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM blobs WHERE blob_sha256 = ?1) OR EXISTS (SELECT 1 FROM pending_blob_writes WHERE blob_sha256 = ?1 AND intent_id IS NOT ?2)",
        params![sha, except],
        |r| r.get(0),
    )
    .map_err(sql)
}

#[allow(clippy::too_many_arguments)] // reason: one INSERT's columns, all from transaction B's locals
pub(super) fn insert_version(
    tx: &Transaction<'_>,
    artifact_id: &ArtifactId,
    version: u32,
    version_id: &ArtifactVersionId,
    sha: &str,
    prepared: &Prepared,
    stored_bytes: u64,
    change: ArtifactChange,
    now: u64,
) -> Result<(), ArtifactStoreError> {
    tx.execute(
        "INSERT INTO artifact_versions (artifact_id, version, version_id, blob_sha256, raw_bytes, stored_bytes, pinned, hold_count, change, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, 0, ?7, ?8)",
        params![
            artifact_id.as_str(),
            version,
            version_id.as_str(),
            sha,
            to_i64(prepared.raw_bytes),
            to_i64(stored_bytes),
            change.as_str(),
            to_i64(now)
        ],
    )
    .map_err(sql)?;
    Ok(())
}

/// Blob rows GC may mark `deleting` (and rows already marked), with `?1` the grace cutoff: no
/// intent names the hash, and either the row is being deleted already or no version row names
/// it (checked against the versions, not only the counter) and it lost its last version at or
/// before the cutoff. Pinned versions are never pruned and held ones block delete, so their blobs
/// always have a version row.
pub(super) const COLLECTABLE: &str = "NOT EXISTS (SELECT 1 FROM pending_blob_writes p WHERE p.blob_sha256 = blobs.blob_sha256) AND (state = 'deleting' OR (ref_count <= 0 AND unreferenced_at_ms IS NOT NULL AND unreferenced_at_ms <= ?1 AND NOT EXISTS (SELECT 1 FROM artifact_versions v WHERE v.blob_sha256 = blobs.blob_sha256)))";

/// Starts the GC grace of every blob that just lost its last version (`ref_count` reached 0 in
/// this transaction); a row already counting keeps its older stamp.
pub(super) fn stamp_unreferenced(tx: &Transaction<'_>, now: u64) -> Result<(), ArtifactStoreError> {
    tx.execute(
        "UPDATE blobs SET unreferenced_at_ms = ?1 WHERE ref_count <= 0 AND unreferenced_at_ms IS NULL",
        params![to_i64(now)],
    )
    .map_err(sql)?;
    Ok(())
}

/// Prunes the oldest rolling (neither pinned nor held) versions beyond `keep`; the latest is the
/// newest rolling version and always stays. Returns how many it pruned.
pub(super) fn prune_rolling(
    tx: &Transaction<'_>,
    artifact_id: &ArtifactId,
    keep: u32,
) -> Result<u64, ArtifactStoreError> {
    let doomed: Vec<(u32, String)> = {
        let mut stmt = tx
            .prepare(
                "SELECT version, blob_sha256 FROM artifact_versions WHERE artifact_id = ?1 AND pinned = 0 AND hold_count = 0 ORDER BY version DESC LIMIT -1 OFFSET ?2",
            )
            .map_err(sql)?;
        stmt.query_map(params![artifact_id.as_str(), keep.max(1)], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)?
    };
    for (version, sha) in &doomed {
        tx.execute(
            "DELETE FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2",
            params![artifact_id.as_str(), version],
        )
        .map_err(sql)?;
        tx.execute(
            "UPDATE blobs SET ref_count = ref_count - 1 WHERE blob_sha256 = ?1",
            params![sha],
        )
        .map_err(sql)?;
    }
    Ok(doomed.len() as u64)
}

/// A stored open enum value; a value of a newer build stays as it is.
fn open_value<T: serde::de::DeserializeOwned>(value: String) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(value)).ok()
}

pub(super) fn row_to_artifact(r: &rusqlite::Row<'_>) -> rusqlite::Result<(ArtifactRecord, String)> {
    let kind: String = r.get(2)?;
    let status: String = r.get(3)?;
    let caps: String = r.get(8)?;
    let origin: String = r.get(11)?;
    Ok((
        ArtifactRecord {
            artifact_id: ArtifactId::new(r.get::<_, String>(0)?),
            title: r.get(1)?,
            kind: serde_json::from_value(serde_json::Value::String(kind))
                .unwrap_or(ArtifactKind::Unknown(String::new())),
            status: serde_json::from_value(serde_json::Value::String(status))
                .unwrap_or(ArtifactStatus::Unknown(String::new())),
            project_id: r.get(4)?,
            thread_id: r.get::<_, Option<String>>(5)?.map(ThreadId::new),
            latest_version: r.get(6)?,
            latest_version_id: ArtifactVersionId::new(r.get::<_, String>(7)?),
            capabilities: ArtifactCapabilities::default(),
            origin: serde_json::from_value(serde_json::Value::String(origin))
                .unwrap_or(ArtifactOrigin::Unknown(String::new())),
            starred: r.get(12)?,
            version_count: Some(r.get(13)?),
            pinned_count: r.get(14)?,
            purpose: open_value(r.get(15)?),
            purpose_source: open_value(r.get(16)?),
            source_kind: r.get::<_, Option<String>>(17)?.and_then(open_value),
            source_id: r.get(18)?,
            archived_at_ms: r.get::<_, Option<i64>>(19)?.map(to_u64),
            last_opened_at_ms: r.get::<_, Option<i64>>(20)?.map(to_u64),
            created_at_ms: to_u64(r.get(9)?),
            updated_at_ms: to_u64(r.get(10)?),
        },
        caps,
    ))
}

pub(super) const ARTIFACT_COLUMNS: &str = "artifact_id, title, kind, status, project_id, thread_id, latest_version, latest_version_id, capabilities_json, created_at_ms, updated_at_ms, origin, starred, (SELECT COUNT(*) FROM artifact_versions v WHERE v.artifact_id = artifacts.artifact_id), (SELECT COUNT(*) FROM artifact_versions v WHERE v.artifact_id = artifacts.artifact_id AND v.pinned = 1), purpose, purpose_source, source_kind, source_id, archived_at_ms, last_opened_at_ms";
/// Columns in [ARTIFACT_COLUMNS].
pub(super) const ARTIFACT_COLUMN_COUNT: usize = 21;

pub(super) fn with_capabilities(
    (mut record, caps): (ArtifactRecord, String),
) -> Result<ArtifactRecord, ArtifactStoreError> {
    record.capabilities =
        serde_json::from_str(&caps).map_err(|_| err(Code::Corrupt, "bad artifact capabilities"))?;
    Ok(record)
}

pub(super) fn load_artifact(
    conn: &Connection,
    artifact_id: &ArtifactId,
) -> Result<Option<ArtifactRecord>, ArtifactStoreError> {
    let row = conn
        .prepare_cached(&LOAD_ARTIFACT)
        .and_then(|mut stmt| stmt.query_row(params![artifact_id.as_str()], row_to_artifact))
        .optional()
        .map_err(sql)?;
    row.map(with_capabilities).transpose()
}

/// The statements read most, prepared once per connection ([Connection::prepare_cached]).
static LOAD_ARTIFACT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!("SELECT {ARTIFACT_COLUMNS} FROM artifacts WHERE artifact_id = ?1")
});
static LOAD_VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "SELECT {VERSION_COLUMNS} FROM artifact_versions WHERE artifact_id = ?1 AND version = ?2"
    )
});
static LOAD_VERSIONS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
    format!(
        "SELECT {VERSION_COLUMNS} FROM artifact_versions WHERE artifact_id = ?1 ORDER BY version"
    )
});

pub(super) const VERSION_COLUMNS: &str = "artifact_id, version, version_id, blob_sha256, raw_bytes, stored_bytes, pinned, change, created_at_ms";

pub(super) fn row_to_version(r: &rusqlite::Row<'_>) -> rusqlite::Result<ArtifactVersionRecord> {
    let change: String = r.get(7)?;
    Ok(ArtifactVersionRecord {
        artifact_id: ArtifactId::new(r.get::<_, String>(0)?),
        version: r.get(1)?,
        version_id: ArtifactVersionId::new(r.get::<_, String>(2)?),
        content_sha256: r.get(3)?,
        raw_bytes: to_u64(r.get(4)?),
        stored_bytes: to_u64(r.get(5)?),
        pinned: r.get(6)?,
        change: serde_json::from_value(serde_json::Value::String(change))
            .unwrap_or(ArtifactChange::Unknown(String::new())),
        created_at_ms: to_u64(r.get(8)?),
    })
}

pub(super) fn load_version(
    conn: &Connection,
    artifact_id: &ArtifactId,
    version: u32,
) -> Result<Option<ArtifactVersionRecord>, ArtifactStoreError> {
    conn.prepare_cached(&LOAD_VERSION)
        .and_then(|mut stmt| stmt.query_row(params![artifact_id.as_str(), version], row_to_version))
        .optional()
        .map_err(sql)
}

pub(super) fn load_versions(
    conn: &Connection,
    artifact_id: &ArtifactId,
) -> Result<Vec<ArtifactVersionRecord>, ArtifactStoreError> {
    let mut stmt = conn.prepare_cached(&LOAD_VERSIONS).map_err(sql)?;
    stmt.query_map(params![artifact_id.as_str()], row_to_version)
        .map_err(sql)?
        .collect::<Result<_, _>>()
        .map_err(sql)
}

/// Looks up a live (unexpired) ledger entry: same payload -> the stored result JSON, different
/// payload -> `idempotency_conflict`.
pub(super) fn ledger_row(
    conn: &Connection,
    key: &LedgerKey,
    payload_sha256: &str,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<Option<Result<String, ArtifactStoreError>>, ArtifactStoreError> {
    let row: Option<(String, String, i64)> = conn
        .prepare_cached(
            "SELECT payload_sha256, result_json, created_at_ms FROM request_ledger WHERE host_id = ?1 AND caller_scope = ?2 AND op_kind = ?3 AND client_request_id = ?4",
        )
        .and_then(|mut stmt| {
            stmt.query_row(
                params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
        })
        .optional()
        .map_err(sql)?;
    let Some((stored_payload, result_json, created)) = row else {
        return Ok(None);
    };
    if now.saturating_sub(to_u64(created)) >= limits.request_retention_ms {
        return Ok(None);
    }
    if stored_payload != payload_sha256 {
        return Ok(Some(Err(err(
            Code::IdempotencyConflict,
            "client request id was used with a different request",
        ))));
    }
    Ok(Some(Ok(result_json)))
}

/// [ledger_row] for a create or update: the stored [WriteOutcome], marked replayed.
pub(super) fn ledger_lookup(
    conn: &Connection,
    key: &LedgerKey,
    payload_sha256: &str,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<Option<LedgerHit>, ArtifactStoreError> {
    let Some(row) = ledger_row(conn, key, payload_sha256, now, limits)? else {
        return Ok(None);
    };
    Ok(Some(row.and_then(|json| {
        let mut outcome: WriteOutcome = serde_json::from_str(&json)
            .map_err(|_| err(Code::Corrupt, "bad request ledger row"))?;
        outcome.replayed = true;
        Ok(outcome)
    })))
}

/// Records a committed write and evicts expired and least recently used entries.
pub(super) fn ledger_insert(
    tx: &Transaction<'_>,
    key: &LedgerKey,
    payload_sha256: &str,
    outcome: &WriteOutcome,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<(), ArtifactStoreError> {
    let result_json = serde_json::to_string(outcome)
        .map_err(|_| err(Code::Corrupt, "could not encode a write result"))?;
    ledger_insert_json(tx, key, payload_sha256, &result_json, now, limits)
}

pub(super) fn ledger_insert_json(
    tx: &Transaction<'_>,
    key: &LedgerKey,
    payload_sha256: &str,
    result_json: &str,
    now: u64,
    limits: &ArtifactLimits,
) -> Result<(), ArtifactStoreError> {
    let cutoff = now.saturating_sub(limits.request_retention_ms);
    tx.execute(
        "DELETE FROM request_ledger WHERE created_at_ms <= ?1",
        params![to_i64(cutoff)],
    )
    .map_err(sql)?;
    tx.execute(
        "INSERT OR REPLACE INTO request_ledger (host_id, caller_scope, op_kind, client_request_id, payload_sha256, result_json, created_at_ms, last_used_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        params![key.host_id, key.caller_scope, key.op_kind, key.client_request_id, payload_sha256, result_json, to_i64(now)],
    )
    .map_err(sql)?;
    tx.execute(
        "DELETE FROM request_ledger WHERE rowid IN (SELECT rowid FROM request_ledger ORDER BY last_used_at_ms ASC, created_at_ms ASC LIMIT max(0, (SELECT COUNT(*) FROM request_ledger) - ?1))",
        params![to_i64(limits.max_request_entries)],
    )
    .map_err(sql)?;
    Ok(())
}
