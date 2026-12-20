//! Pure SQLite operations for `kv_entries` (TTL, prefix scan, batch get/set, `clear_volatile`,
//! `octet_length`, and sealed account/pairing-fenced 7d TTL helpers).

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::CacheError;
use crate::kv::{
    DEFAULT_KV_PREFIX_LIMIT, KvDurability, KvEntry, KvStats, KvWrite, MAX_KV_BATCH_OPS,
    MAX_KV_BATCH_TOTAL_BYTES, MAX_KV_PREFIX_LIMIT, MAX_KV_VALUE_BYTES, PROTECTED_DURABLE_KEYS,
    PROTECTED_DURABLE_NAMESPACES, RESERVED_CUTOVER_NAMESPACE, is_protected_durable,
};

/// Default TTL for sealed offline cache entries (Artifacts, PR caches, Bot Roster summaries): 7 days.
pub const DEFAULT_SEALED_KV_TTL_MS: i64 = 7 * 24 * 60 * 60 * 1000;
/// Hard ceiling for sealed KV TTLs (30 days) so ephemeral offline caches always expire.
pub const MAX_SEALED_KV_TTL_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// Sealed KV envelope format version persisted inside `kv_entries.value`.
pub const SEALED_KV_ENVELOPE_VERSION: u32 = 1;
/// Maximum UTF-8 byte length for any account, pairing, or environment fence identifier.
pub const MAX_FENCE_FIELD_BYTES: usize = 256;

/// Account, pairing, and environment isolation fence bound into every sealed KV entry.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvSealFence {
    pub account_id: String,
    pub pairing_id: String,
    pub environment_id: String,
}

/// Verified non-expired sealed KV entry returned by [`kv_get_valid`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedKvEntry {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub updated_at_ms: i64,
    pub expires_at_ms: i64,
    pub fence: KvSealFence,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SealedKvEnvelope {
    v: u32,
    namespace: String,
    key: String,
    account_id: String,
    pairing_id: String,
    environment_id: String,
    expires_at_ms: i64,
    payload: String,
}

fn validate_namespace(namespace: &str) -> Result<(), CacheError> {
    if namespace.is_empty() {
        return Err(CacheError::InvalidInput(
            "kv namespace cannot be empty".into(),
        ));
    }
    if namespace.len() > 256 {
        return Err(CacheError::InvalidInput(
            "kv namespace exceeds 256 bytes".into(),
        ));
    }
    Ok(())
}

fn reject_reserved_namespace(namespace: &str) -> Result<(), CacheError> {
    if namespace == RESERVED_CUTOVER_NAMESPACE {
        return Err(CacheError::InvalidInput(format!(
            "kv namespace {RESERVED_CUTOVER_NAMESPACE:?} is reserved for migration state"
        )));
    }
    Ok(())
}

fn validate_key(key: &str) -> Result<(), CacheError> {
    if key.is_empty() {
        return Err(CacheError::InvalidInput("kv key cannot be empty".into()));
    }
    if key.len() > 1024 {
        return Err(CacheError::InvalidInput("kv key exceeds 1024 bytes".into()));
    }
    Ok(())
}

fn validate_write(write: &KvWrite) -> Result<(), CacheError> {
    validate_namespace(&write.namespace)?;
    validate_key(&write.key)?;
    if write.value.len() > MAX_KV_VALUE_BYTES {
        return Err(CacheError::InvalidInput(format!(
            "kv value ({} bytes) exceeds MAX_KV_VALUE_BYTES ({MAX_KV_VALUE_BYTES})",
            write.value.len()
        )));
    }
    Ok(())
}

/// Computes the tightest exclusive UTF-8 upper bound for keys starting with `prefix`.
/// Returns `None` when no strictly greater UTF-8 string exists (e.g. empty or all `\u{10FFFF}`).
pub(crate) fn utf8_prefix_upper_bound(prefix: &str) -> Option<String> {
    if prefix.is_empty() {
        return None;
    }
    let mut chars: Vec<char> = prefix.chars().collect();
    while let Some(last) = chars.pop() {
        let code = last as u32;
        let next_code = if code == 0xD7FF {
            Some(0xE000)
        } else if code < 0x10_FFFF {
            Some(code + 1)
        } else {
            None
        };
        if let Some(next_char) = next_code.and_then(char::from_u32) {
            chars.push(next_char);
            return Some(chars.into_iter().collect());
        }
    }
    None
}

/// Reads a single non-expired KV entry at `now_ms`.
pub fn get(
    conn: &Connection,
    namespace: &str,
    key: &str,
    now_ms: i64,
) -> Result<Option<KvEntry>, CacheError> {
    validate_namespace(namespace)?;
    validate_key(key)?;
    let mut stmt = conn.prepare_cached(
        "SELECT namespace, key, value, updated_at_ms
         FROM kv_entries
         WHERE namespace = ?1 AND key = ?2
           AND (expires_at_ms IS NULL OR expires_at_ms > ?3)",
    )?;
    let entry = stmt
        .query_row(params![namespace, key, now_ms], |row| {
            Ok(KvEntry {
                namespace: row.get(0)?,
                key: row.get(1)?,
                value: row.get(2)?,
                updated_at_ms: row.get(3)?,
            })
        })
        .optional()?;
    Ok(entry)
}

/// Batch reads non-expired KV entries in `namespace`, preserving deterministic key order.
pub fn get_batch(
    conn: &Connection,
    namespace: &str,
    keys: &[String],
    now_ms: i64,
) -> Result<Vec<KvEntry>, CacheError> {
    validate_namespace(namespace)?;
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    if keys.len() > MAX_KV_BATCH_OPS {
        return Err(CacheError::InvalidInput(format!(
            "kv batch get ({}) exceeds MAX_KV_BATCH_OPS ({MAX_KV_BATCH_OPS})",
            keys.len()
        )));
    }
    for key in keys {
        validate_key(key)?;
    }

    let placeholders = std::iter::repeat_n("?", keys.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT namespace, key, value, updated_at_ms
         FROM kv_entries
         WHERE namespace = ?
           AND (expires_at_ms IS NULL OR expires_at_ms > ?)
           AND key IN ({placeholders})
         ORDER BY key ASC"
    );
    let mut params_vec: Vec<rusqlite::types::Value> = Vec::with_capacity(keys.len() + 2);
    params_vec.push(rusqlite::types::Value::Text(namespace.to_owned()));
    params_vec.push(rusqlite::types::Value::Integer(now_ms));
    for key in keys {
        params_vec.push(rusqlite::types::Value::Text(key.clone()));
    }
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(rusqlite::params_from_iter(params_vec), |row| {
        Ok(KvEntry {
            namespace: row.get(0)?,
            key: row.get(1)?,
            value: row.get(2)?,
            updated_at_ms: row.get(3)?,
        })
    })?;
    let mut out = Vec::with_capacity(keys.len());
    let mut total_bytes: usize = 0;
    for row in rows {
        let entry = row?;
        total_bytes = total_bytes
            .saturating_add(entry.namespace.len())
            .saturating_add(entry.key.len())
            .saturating_add(entry.value.len());
        if total_bytes > MAX_KV_BATCH_TOTAL_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "kv get_batch result exceeds MAX_KV_BATCH_TOTAL_BYTES ({MAX_KV_BATCH_TOTAL_BYTES})"
            )));
        }
        out.push(entry);
    }
    Ok(out)
}

/// Upserts a single KV entry (upgrading protected namespaces/keys to durable automatically).
/// Rejects writes targeting the reserved `"cutover"` migration namespace.
pub fn set(conn: &Connection, write: &KvWrite) -> Result<(), CacheError> {
    reject_reserved_namespace(&write.namespace)?;
    set_internal(conn, write)
}

/// Internal upsert used by the cutover state machine to persist reserved migration markers.
pub(crate) fn set_internal(conn: &Connection, write: &KvWrite) -> Result<(), CacheError> {
    validate_write(write)?;
    let durable = i64::from(write.effective_durability() == KvDurability::Durable);
    let mut stmt = conn.prepare_cached(
        "INSERT INTO kv_entries (namespace, key, value, durable, expires_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (namespace, key) DO UPDATE SET
           value = excluded.value,
           durable = excluded.durable,
           expires_at_ms = excluded.expires_at_ms,
           updated_at_ms = excluded.updated_at_ms",
    )?;
    stmt.execute(params![
        write.namespace,
        write.key,
        write.value,
        durable,
        write.expires_at_ms,
        write.updated_at_ms,
    ])?;
    Ok(())
}

/// Upserts a batch of KV entries inside the caller's active transaction, enforcing both entry
/// count (`MAX_KV_BATCH_OPS`) and aggregate byte (`MAX_KV_BATCH_TOTAL_BYTES`) caps.
pub fn set_batch(conn: &Connection, writes: &[KvWrite]) -> Result<u64, CacheError> {
    if writes.is_empty() {
        return Ok(0);
    }
    if writes.len() > MAX_KV_BATCH_OPS {
        return Err(CacheError::InvalidInput(format!(
            "kv batch set ({}) exceeds MAX_KV_BATCH_OPS ({MAX_KV_BATCH_OPS})",
            writes.len()
        )));
    }
    let mut total_bytes: usize = 0;
    for write in writes {
        reject_reserved_namespace(&write.namespace)?;
        validate_write(write)?;
        total_bytes = total_bytes
            .saturating_add(write.namespace.len())
            .saturating_add(write.key.len())
            .saturating_add(write.value.len());
        if total_bytes > MAX_KV_BATCH_TOTAL_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "kv batch total size ({total_bytes} bytes) exceeds MAX_KV_BATCH_TOTAL_BYTES ({MAX_KV_BATCH_TOTAL_BYTES})"
            )));
        }
    }
    let mut stmt = conn.prepare_cached(
        "INSERT INTO kv_entries (namespace, key, value, durable, expires_at_ms, updated_at_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (namespace, key) DO UPDATE SET
           value = excluded.value,
           durable = excluded.durable,
           expires_at_ms = excluded.expires_at_ms,
           updated_at_ms = excluded.updated_at_ms",
    )?;
    let mut count = 0u64;
    for write in writes {
        let durable = i64::from(write.effective_durability() == KvDurability::Durable);
        stmt.execute(params![
            write.namespace,
            write.key,
            write.value,
            durable,
            write.expires_at_ms,
            write.updated_at_ms,
        ])?;
        count += 1;
    }
    Ok(count)
}

/// Deletes a single KV entry; returns `true` if a row existed.
/// Rejects mutations targeting the reserved `"cutover"` migration namespace.
pub fn delete(conn: &Connection, namespace: &str, key: &str) -> Result<bool, CacheError> {
    validate_namespace(namespace)?;
    reject_reserved_namespace(namespace)?;
    validate_key(key)?;
    let mut stmt =
        conn.prepare_cached("DELETE FROM kv_entries WHERE namespace = ?1 AND key = ?2")?;
    let changed = stmt.execute(params![namespace, key])?;
    Ok(changed > 0)
}

/// Deletes all entries in `namespace`.
/// Rejects mutations targeting the reserved `"cutover"` migration namespace.
pub fn delete_namespace(conn: &Connection, namespace: &str) -> Result<u64, CacheError> {
    validate_namespace(namespace)?;
    reject_reserved_namespace(namespace)?;
    let mut stmt = conn.prepare_cached("DELETE FROM kv_entries WHERE namespace = ?1")?;
    let changed = stmt.execute(params![namespace])?;
    Ok(u64::try_from(changed).unwrap_or(u64::MAX))
}

/// Scans non-expired keys in `namespace` matching `prefix` using exact B-tree range bounds.
pub fn prefix_scan(
    conn: &Connection,
    namespace: &str,
    prefix: &str,
    limit: Option<u32>,
    now_ms: i64,
) -> Result<Vec<KvEntry>, CacheError> {
    validate_namespace(namespace)?;
    let capped_limit = i64::from(
        limit
            .unwrap_or(DEFAULT_KV_PREFIX_LIMIT)
            .clamp(1, MAX_KV_PREFIX_LIMIT),
    );
    let mut out = Vec::new();
    let mut total_bytes: usize = 0;
    let mut push_bounded = |entry: KvEntry| -> Result<(), CacheError> {
        total_bytes = total_bytes
            .saturating_add(entry.namespace.len())
            .saturating_add(entry.key.len())
            .saturating_add(entry.value.len());
        if total_bytes > MAX_KV_BATCH_TOTAL_BYTES {
            return Err(CacheError::InvalidInput(format!(
                "kv prefix_scan result exceeds MAX_KV_BATCH_TOTAL_BYTES ({MAX_KV_BATCH_TOTAL_BYTES})"
            )));
        }
        out.push(entry);
        Ok(())
    };
    if prefix.is_empty() {
        let mut stmt = conn.prepare_cached(
            "SELECT namespace, key, value, updated_at_ms
             FROM kv_entries
             WHERE namespace = ?1
               AND (expires_at_ms IS NULL OR expires_at_ms > ?2)
             ORDER BY key ASC
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![namespace, now_ms, capped_limit], map_kv_row)?;
        for row in rows {
            push_bounded(row?)?;
        }
    } else if let Some(upper) = utf8_prefix_upper_bound(prefix) {
        let mut stmt = conn.prepare_cached(
            "SELECT namespace, key, value, updated_at_ms
             FROM kv_entries
             WHERE namespace = ?1
               AND key >= ?2
               AND key < ?3
               AND (expires_at_ms IS NULL OR expires_at_ms > ?4)
             ORDER BY key ASC
             LIMIT ?5",
        )?;
        let rows = stmt.query_map(
            params![namespace, prefix, upper, now_ms, capped_limit],
            map_kv_row,
        )?;
        for row in rows {
            push_bounded(row?)?;
        }
    } else {
        let mut stmt = conn.prepare_cached(
            "SELECT namespace, key, value, updated_at_ms
             FROM kv_entries
             WHERE namespace = ?1
               AND key >= ?2
               AND (expires_at_ms IS NULL OR expires_at_ms > ?3)
             ORDER BY key ASC
             LIMIT ?4",
        )?;
        let rows = stmt.query_map(params![namespace, prefix, now_ms, capped_limit], map_kv_row)?;
        for row in rows {
            push_bounded(row?)?;
        }
    }
    Ok(out)
}

fn map_kv_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<KvEntry> {
    Ok(KvEntry {
        namespace: row.get(0)?,
        key: row.get(1)?,
        value: row.get(2)?,
        updated_at_ms: row.get(3)?,
    })
}

/// Clears all volatile (`durable = 0`) entries while strictly preserving every durable entry,
/// catalog metadata, migration marker, and crash-latch (OPT-20-B parity).
pub fn clear_volatile(conn: &Connection) -> Result<u64, CacheError> {
    let ns_placeholders = std::iter::repeat_n("?", PROTECTED_DURABLE_NAMESPACES.len())
        .collect::<Vec<_>>()
        .join(", ");
    let key_placeholders = std::iter::repeat_n("?", PROTECTED_DURABLE_KEYS.len())
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "DELETE FROM kv_entries
         WHERE durable = 0
           AND namespace NOT IN ({ns_placeholders})
           AND key NOT IN ({key_placeholders})"
    );
    let mut params_vec: Vec<rusqlite::types::Value> =
        Vec::with_capacity(PROTECTED_DURABLE_NAMESPACES.len() + PROTECTED_DURABLE_KEYS.len());
    for ns in PROTECTED_DURABLE_NAMESPACES {
        params_vec.push(rusqlite::types::Value::Text((*ns).to_owned()));
    }
    for key in PROTECTED_DURABLE_KEYS {
        params_vec.push(rusqlite::types::Value::Text((*key).to_owned()));
    }
    let changed = conn.execute(&sql, rusqlite::params_from_iter(params_vec))?;
    Ok(u64::try_from(changed).unwrap_or(u64::MAX))
}

/// Deletes all rows whose `expires_at_ms <= now_ms`.
pub fn purge_expired(conn: &Connection, now_ms: i64) -> Result<u64, CacheError> {
    let mut stmt = conn.prepare_cached(
        "DELETE FROM kv_entries
         WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= ?1",
    )?;
    let changed = stmt.execute(params![now_ms])?;
    Ok(u64::try_from(changed).unwrap_or(u64::MAX))
}

/// Computes exact UTF-8 byte size of live entries in `namespace` via SQLite `octet_length()`.
pub fn namespace_bytes_octet_length(
    conn: &Connection,
    namespace: &str,
    now_ms: i64,
) -> Result<u64, CacheError> {
    validate_namespace(namespace)?;
    let bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(octet_length(namespace) + octet_length(key) + octet_length(value)), 0)
         FROM kv_entries
         WHERE namespace = ?1
           AND (expires_at_ms IS NULL OR expires_at_ms > ?2)",
        params![namespace, now_ms],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(bytes.max(0)).unwrap_or(0))
}

/// Computes exact UTF-8 byte size of all live KV entries via SQLite `octet_length()`.
pub fn total_bytes_octet_length(conn: &Connection, now_ms: i64) -> Result<u64, CacheError> {
    let bytes: i64 = conn.query_row(
        "SELECT COALESCE(SUM(octet_length(namespace) + octet_length(key) + octet_length(value)), 0)
         FROM kv_entries
         WHERE expires_at_ms IS NULL OR expires_at_ms > ?1",
        params![now_ms],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(bytes.max(0)).unwrap_or(0))
}

/// Computes live KV counts and `octet_length` byte totals (optionally scoped to one namespace).
pub fn stats(
    conn: &Connection,
    namespace: Option<&str>,
    now_ms: i64,
) -> Result<KvStats, CacheError> {
    if let Some(ns) = namespace {
        validate_namespace(ns)?;
    }
    let row_fn = |row: &rusqlite::Row<'_>| {
        Ok(KvStats {
            total_entries: u64::try_from(row.get::<_, i64>(0)?.max(0)).unwrap_or(0),
            durable_entries: u64::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0),
            volatile_entries: u64::try_from(row.get::<_, i64>(2)?.max(0)).unwrap_or(0),
            total_bytes: u64::try_from(row.get::<_, i64>(3)?.max(0)).unwrap_or(0),
            durable_bytes: u64::try_from(row.get::<_, i64>(4)?.max(0)).unwrap_or(0),
            volatile_bytes: u64::try_from(row.get::<_, i64>(5)?.max(0)).unwrap_or(0),
        })
    };
    let stats = match namespace {
        Some(ns) => conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN durable = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN durable = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(octet_length(namespace) + octet_length(key) + octet_length(value)), 0),
                COALESCE(SUM(CASE WHEN durable = 1 THEN octet_length(namespace) + octet_length(key) + octet_length(value) ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN durable = 0 THEN octet_length(namespace) + octet_length(key) + octet_length(value) ELSE 0 END), 0)
             FROM kv_entries
             WHERE namespace = ?1
               AND (expires_at_ms IS NULL OR expires_at_ms > ?2)",
            params![ns, now_ms],
            row_fn,
        )?,
        None => conn.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(CASE WHEN durable = 1 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN durable = 0 THEN 1 ELSE 0 END), 0),
                COALESCE(SUM(octet_length(namespace) + octet_length(key) + octet_length(value)), 0),
                COALESCE(SUM(CASE WHEN durable = 1 THEN octet_length(namespace) + octet_length(key) + octet_length(value) ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN durable = 0 THEN octet_length(namespace) + octet_length(key) + octet_length(value) ELSE 0 END), 0)
             FROM kv_entries
             WHERE expires_at_ms IS NULL OR expires_at_ms > ?1",
            params![now_ms],
            row_fn,
        )?,
    };
    Ok(stats)
}

fn validate_fence_field(label: &str, value: &str) -> Result<(), CacheError> {
    if value.is_empty()
        || value.len() > MAX_FENCE_FIELD_BYTES
        || value.chars().any(char::is_control)
    {
        return Err(CacheError::InvalidInput(format!(
            "sealed kv {label} must be 1..={MAX_FENCE_FIELD_BYTES} printable bytes"
        )));
    }
    Ok(())
}

fn validate_fence(fence: &KvSealFence) -> Result<(), CacheError> {
    validate_fence_field("account_id", &fence.account_id)?;
    validate_fence_field("pairing_id", &fence.pairing_id)?;
    validate_fence_field("environment_id", &fence.environment_id)?;
    Ok(())
}

fn validate_sealed_namespace(namespace: &str) -> Result<(), CacheError> {
    validate_namespace(namespace)?;
    reject_reserved_namespace(namespace)?;
    if PROTECTED_DURABLE_NAMESPACES.contains(&namespace) {
        return Err(CacheError::InvalidInput(format!(
            "kv namespace {namespace:?} is protected durable and cannot hold sealed volatile caches"
        )));
    }
    Ok(())
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Builds a mathematically prefix-free key prefix (`env:<len>:<environment_id>:`) so two distinct
/// environment IDs (e.g. `"mac"` vs `"mac:2"`) can never collide under range deletion.
pub fn environment_key_prefix(environment_id: &str) -> Result<String, CacheError> {
    validate_fence_field("environment_id", environment_id)?;
    Ok(format!("env:{}:{environment_id}:", environment_id.len()))
}

/// Builds the canonical environment-scoped key stored in `kv_entries` for `(environment_id, key)`.
pub fn scoped_environment_key(environment_id: &str, key: &str) -> Result<String, CacheError> {
    if key.is_empty() || key.chars().any(char::is_control) {
        return Err(CacheError::InvalidInput(
            "sealed kv key must be non-empty printable text".into(),
        ));
    }
    let prefix = environment_key_prefix(environment_id)?;
    let scoped = format!("{prefix}{key}");
    validate_key(&scoped)?;
    if PROTECTED_DURABLE_KEYS.contains(&scoped.as_str()) {
        return Err(CacheError::InvalidInput(
            "sealed kv key cannot target a protected durable key".into(),
        ));
    }
    Ok(scoped)
}

/// Stores a volatile KV cache entry sealed with an account/pairing/environment fence and TTL
/// (defaults to 7 days when `ttl_ms` is `None`). Returns the computed `expires_at_ms`.
pub fn kv_set_with_ttl(
    conn: &Connection,
    namespace: &str,
    key: &str,
    value: &str,
    fence: &KvSealFence,
    now_ms: i64,
    ttl_ms: Option<i64>,
) -> Result<i64, CacheError> {
    validate_sealed_namespace(namespace)?;
    validate_fence(fence)?;
    let scoped_key = scoped_environment_key(&fence.environment_id, key)?;
    if is_protected_durable(namespace, &scoped_key) {
        return Err(CacheError::InvalidInput(
            "sealed kv cannot target a protected durable namespace or key".into(),
        ));
    }
    let ttl = ttl_ms.unwrap_or(DEFAULT_SEALED_KV_TTL_MS);
    if ttl <= 0 || ttl > MAX_SEALED_KV_TTL_MS {
        return Err(CacheError::InvalidInput(format!(
            "sealed kv ttl_ms ({ttl}) must be in 1..={MAX_SEALED_KV_TTL_MS}"
        )));
    }
    if value.len() > MAX_KV_VALUE_BYTES {
        return Err(CacheError::InvalidInput(format!(
            "sealed kv value ({} bytes) exceeds MAX_KV_VALUE_BYTES ({MAX_KV_VALUE_BYTES})",
            value.len()
        )));
    }
    let expires_at_ms = now_ms
        .checked_add(ttl)
        .ok_or_else(|| CacheError::InvalidInput("sealed kv expires_at_ms overflow".into()))?;
    let envelope = SealedKvEnvelope {
        v: SEALED_KV_ENVELOPE_VERSION,
        namespace: namespace.to_owned(),
        key: key.to_owned(),
        account_id: fence.account_id.clone(),
        pairing_id: fence.pairing_id.clone(),
        environment_id: fence.environment_id.clone(),
        expires_at_ms,
        payload: value.to_owned(),
    };
    let encoded = serde_json::to_string(&envelope)
        .map_err(|err| CacheError::InvalidInput(format!("encode sealed kv envelope: {err}")))?;
    set(
        conn,
        &KvWrite {
            namespace: namespace.to_owned(),
            key: scoped_key,
            value: encoded,
            durability: KvDurability::Volatile,
            expires_at_ms: Some(expires_at_ms),
            updated_at_ms: now_ms,
        },
    )?;
    Ok(expires_at_ms)
}

/// Reads a sealed KV entry and verifies both TTL (`expires_at_ms > now_ms`) and exact
/// account/pairing/environment fence match. Fails closed (`Ok(None)`) on expiry, fence mismatch,
/// missing TTL, or malformed envelope.
pub fn kv_get_valid(
    conn: &Connection,
    namespace: &str,
    key: &str,
    expected_fence: &KvSealFence,
    now_ms: i64,
) -> Result<Option<SealedKvEntry>, CacheError> {
    validate_sealed_namespace(namespace)?;
    validate_fence(expected_fence)?;
    let scoped_key = scoped_environment_key(&expected_fence.environment_id, key)?;
    let mut stmt = conn.prepare_cached(
        "SELECT value, expires_at_ms, updated_at_ms
         FROM kv_entries
         WHERE namespace = ?1 AND key = ?2
           AND durable = 0
           AND expires_at_ms IS NOT NULL
           AND expires_at_ms > ?3",
    )?;
    let row: Option<(String, i64, i64)> = stmt
        .query_row(params![namespace, scoped_key, now_ms], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    let Some((raw_value, db_expires_at_ms, updated_at_ms)) = row else {
        return Ok(None);
    };
    let Ok(envelope) = serde_json::from_str::<SealedKvEnvelope>(&raw_value) else {
        return Ok(None);
    };
    if envelope.v != SEALED_KV_ENVELOPE_VERSION
        || envelope.namespace != namespace
        || envelope.key != key
        || envelope.expires_at_ms != db_expires_at_ms
        || envelope.expires_at_ms <= now_ms
        || db_expires_at_ms <= updated_at_ms
        || db_expires_at_ms.saturating_sub(updated_at_ms) > MAX_SEALED_KV_TTL_MS
        || db_expires_at_ms > now_ms.saturating_add(MAX_SEALED_KV_TTL_MS)
        || !constant_time_eq(&envelope.account_id, &expected_fence.account_id)
        || !constant_time_eq(&envelope.pairing_id, &expected_fence.pairing_id)
        || !constant_time_eq(&envelope.environment_id, &expected_fence.environment_id)
    {
        return Ok(None);
    }
    Ok(Some(SealedKvEntry {
        namespace: namespace.to_owned(),
        key: key.to_owned(),
        value: envelope.payload,
        updated_at_ms,
        expires_at_ms: envelope.expires_at_ms,
        fence: expected_fence.clone(),
    }))
}

/// Deletes all volatile (`durable = 0`) KV rows scoped to `environment_id` using exact UTF-8
/// B-tree range bounds. When `namespace` is `Some(ns)`, purges only that non-protected namespace;
/// when `None`, purges across all non-protected volatile cache namespaces while strictly
/// preserving durable rows and OPT-20-B protected namespaces/keys.
pub fn kv_purge_environment_prefix(
    conn: &Connection,
    namespace: Option<&str>,
    environment_id: &str,
) -> Result<u64, CacheError> {
    let prefix = environment_key_prefix(environment_id)?;
    let upper = utf8_prefix_upper_bound(&prefix);
    let changed = match namespace {
        Some(ns) => {
            validate_sealed_namespace(ns)?;
            match upper {
                Some(upper) => {
                    let mut stmt = conn.prepare_cached(
                        "DELETE FROM kv_entries
                         WHERE namespace = ?1
                           AND durable = 0
                           AND key >= ?2
                           AND key < ?3",
                    )?;
                    stmt.execute(params![ns, prefix, upper])?
                }
                None => {
                    let mut stmt = conn.prepare_cached(
                        "DELETE FROM kv_entries
                         WHERE namespace = ?1
                           AND durable = 0
                           AND key >= ?2",
                    )?;
                    stmt.execute(params![ns, prefix])?
                }
            }
        }
        None => {
            let ns_placeholders = std::iter::repeat_n("?", PROTECTED_DURABLE_NAMESPACES.len())
                .collect::<Vec<_>>()
                .join(", ");
            let key_placeholders = std::iter::repeat_n("?", PROTECTED_DURABLE_KEYS.len())
                .collect::<Vec<_>>()
                .join(", ");
            let mut params_vec: Vec<rusqlite::types::Value> = Vec::with_capacity(
                2 + PROTECTED_DURABLE_NAMESPACES.len() + PROTECTED_DURABLE_KEYS.len(),
            );
            params_vec.push(rusqlite::types::Value::Text(prefix));
            let range_clause = if let Some(upper) = upper {
                params_vec.push(rusqlite::types::Value::Text(upper));
                "key >= ? AND key < ?"
            } else {
                "key >= ?"
            };
            for ns in PROTECTED_DURABLE_NAMESPACES {
                params_vec.push(rusqlite::types::Value::Text((*ns).to_owned()));
            }
            for key in PROTECTED_DURABLE_KEYS {
                params_vec.push(rusqlite::types::Value::Text((*key).to_owned()));
            }
            let sql = format!(
                "DELETE FROM kv_entries
                 WHERE durable = 0
                   AND {range_clause}
                   AND namespace NOT IN ({ns_placeholders})
                   AND key NOT IN ({key_placeholders})"
            );
            conn.execute(&sql, rusqlite::params_from_iter(params_vec))?
        }
    };
    Ok(u64::try_from(changed).unwrap_or(u64::MAX))
}
