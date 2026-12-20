//! Namespaced durable & volatile key-value store and `0xdead10cc`-safe sibling DB engine (`M1-C`).
//!
//! Disjoint lane ownership: `M1-C` owns `crates/goat2-client-cache/src/kv.rs` and `kv/**`.

pub mod engine;
pub(crate) mod external;
pub mod ops;
mod quiesce;
mod writer;

#[cfg(test)]
mod tests;

use serde::{Deserialize, Serialize};

pub use engine::{SiblingDbEngine, SiblingEngineStats};
pub use ops::{
    clear_volatile, delete, delete_namespace, get, get_batch, namespace_bytes_octet_length,
    prefix_scan, purge_expired, set, set_batch, stats, total_bytes_octet_length,
};

/// Maximum single KV value size in UTF-8 bytes (4 MiB).
pub const MAX_KV_VALUE_BYTES: usize = 4 * 1024 * 1024;
/// Maximum operations in a single atomic KV batch write or batch get.
pub const MAX_KV_BATCH_OPS: usize = 512;
/// Maximum aggregate UTF-8 bytes across all entries in a single `set_batch` call (8 MiB).
pub const MAX_KV_BATCH_TOTAL_BYTES: usize = 8 * 1024 * 1024;
/// Maximum valid lifecycle generation accepted by the sibling engine (`i64::MAX`).
pub const MAX_SIBLING_GENERATION: u64 = i64::MAX as u64;
/// Default limit for `prefix_scan` when caller passes `None`.
pub const DEFAULT_KV_PREFIX_LIMIT: u32 = 100;
/// Hard ceiling for `prefix_scan` rows per call.
pub const MAX_KV_PREFIX_LIMIT: u32 = 1_000;

/// Reserved namespace owned exclusively by the cutover migration state machine (blocked from generic KV mutations).
pub const RESERVED_CUTOVER_NAMESPACE: &str = "cutover";

/// Namespaces that are always durable and NEVER cleared by `clear_volatile()` (OPT-20-B parity).
pub const PROTECTED_DURABLE_NAMESPACES: &[&str] = &[
    "cutover",
    "catalog",
    "crash_latch",
    "migration",
    "durable",
    "preferences",
    "note_outbox",
    "thread_outbox",
    "composer_drafts",
    "app_group",
];

/// Exact keys that are always durable regardless of namespace (OPT-20-B parity).
pub const PROTECTED_DURABLE_KEYS: &[&str] = &[
    "goat.catalog.metadata.v2",
    "goat.migration.cutover.phase",
    "goat.crash.latch",
    "goat.mobile.pen_transport.v1",
    "goat.mobile.pen_services.v1",
    "goat2:legacy-hot-shell-migrated:v1",
];

/// Key prefixes that are always durable regardless of namespace (OPT-20-B parity).
pub const PROTECTED_DURABLE_KEY_PREFIXES: &[&str] = &["resume-retired:"];

/// Returns `true` if `(namespace, key)` must always be preserved across `clear_volatile()`.
pub fn is_protected_durable(namespace: &str, key: &str) -> bool {
    PROTECTED_DURABLE_NAMESPACES.contains(&namespace)
        || PROTECTED_DURABLE_KEYS.contains(&key)
        || PROTECTED_DURABLE_KEY_PREFIXES
            .iter()
            .any(|prefix| key.starts_with(prefix))
}

/// Promotes any pre-existing `durable = 0` rows matching [`PROTECTED_DURABLE_KEY_PREFIXES`]
/// (e.g. `resume-retired:*` written by older builds) to `durable = 1` inside the caller's active
/// write transaction so `clear_volatile()` never deletes them.
pub fn promote_protected_durable_prefixes(
    conn: &rusqlite::Connection,
) -> Result<u64, crate::error::CacheError> {
    let mut promoted = 0u64;
    for prefix in PROTECTED_DURABLE_KEY_PREFIXES {
        let changed = match ops::utf8_prefix_upper_bound(prefix) {
            Some(upper) => conn
                .prepare_cached(
                    "UPDATE kv_entries
                     SET durable = 1
                     WHERE durable = 0 AND key >= ?1 AND key < ?2",
                )?
                .execute(rusqlite::params![prefix, upper])?,
            None => conn
                .prepare_cached(
                    "UPDATE kv_entries
                     SET durable = 1
                     WHERE durable = 0 AND key >= ?1",
                )?
                .execute(rusqlite::params![prefix])?,
        };
        promoted = promoted.saturating_add(u64::try_from(changed).unwrap_or(0));
    }
    Ok(promoted)
}

/// One namespaced KV entry persisted in `kv_entries (namespace, key, value, updated_at_ms)`.
///
/// Field layout is frozen by `M1-0` (`sibling_store_seam.rs`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvEntry {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub updated_at_ms: i64,
}

/// Durability class of a KV entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KvDurability {
    /// Evictable cache/ephemeral data cleared by `clear_volatile()`.
    #[default]
    Volatile,
    /// Durable metadata (catalog, migration markers, crash-latches, outbox) preserved by `clear_volatile()`.
    Durable,
}

/// Write descriptor for setting a single KV entry with durability and optional TTL.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvWrite {
    pub namespace: String,
    pub key: String,
    pub value: String,
    pub durability: KvDurability,
    /// Optional absolute expiry timestamp in epoch milliseconds (`None` = no TTL).
    pub expires_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

impl KvWrite {
    /// Resolves effective durability, upgrading protected namespaces/keys to `Durable`.
    pub fn effective_durability(&self) -> KvDurability {
        if self.durability == KvDurability::Durable
            || is_protected_durable(&self.namespace, &self.key)
        {
            KvDurability::Durable
        } else {
            KvDurability::Volatile
        }
    }
}

/// Aggregate row counts and `octet_length` byte sizing for `kv_entries`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KvStats {
    pub total_entries: u64,
    pub durable_entries: u64,
    pub volatile_entries: u64,
    pub total_bytes: u64,
    pub durable_bytes: u64,
    pub volatile_bytes: u64,
}

/// DDL for the `kv_entries` table inside `shell-store.sqlite`.
pub fn kv_schema_sql() -> &'static str {
    "CREATE TABLE IF NOT EXISTS kv_entries (
        namespace TEXT NOT NULL,
        key TEXT NOT NULL,
        value TEXT NOT NULL,
        durable INTEGER NOT NULL DEFAULT 0 CHECK (durable IN (0, 1)),
        expires_at_ms INTEGER,
        updated_at_ms INTEGER NOT NULL,
        PRIMARY KEY (namespace, key)
    ) WITHOUT ROWID;
    CREATE INDEX IF NOT EXISTS kv_entries_durable_ns
        ON kv_entries (durable, namespace, key);
    CREATE INDEX IF NOT EXISTS kv_entries_expires
        ON kv_entries (expires_at_ms) WHERE expires_at_ms IS NOT NULL;"
}

#[cfg(test)]
mod protected_keys_tests {
    use rusqlite::Connection;

    use super::{
        KvDurability, KvWrite, clear_volatile, get, is_protected_durable, kv_schema_sql, set,
    };

    #[test]
    fn opt_20_b_latches_sentinel_and_resume_retired_prefix_survive_clear_volatile() {
        let conn = Connection::open_in_memory().expect("in-memory sqlite");
        conn.execute_batch(kv_schema_sql()).expect("kv schema");

        let protected = [
            "goat.mobile.pen_transport.v1",
            "goat.mobile.pen_services.v1",
            "goat2:legacy-hot-shell-migrated:v1",
            "resume-retired:\"env-mac\"",
            "resume-retired:env-2",
        ];
        for key in protected {
            assert!(
                is_protected_durable("legacy_kv", key),
                "{key} must be protected durable"
            );
            set(
                &conn,
                &KvWrite {
                    namespace: "legacy_kv".into(),
                    key: key.into(),
                    value: "v".into(),
                    durability: KvDurability::Volatile,
                    expires_at_ms: None,
                    updated_at_ms: 100,
                },
            )
            .expect("set protected key");
        }
        set(
            &conn,
            &KvWrite {
                namespace: "legacy_kv".into(),
                key: "ephemeral:drop-me".into(),
                value: "gone".into(),
                durability: KvDurability::Volatile,
                expires_at_ms: None,
                updated_at_ms: 100,
            },
        )
        .expect("set volatile key");

        let cleared = clear_volatile(&conn).expect("clear_volatile");
        assert_eq!(cleared, 1, "only volatile key should be cleared");
        assert!(
            get(&conn, "legacy_kv", "ephemeral:drop-me", 200)
                .expect("get")
                .is_none()
        );
        for key in protected {
            assert!(
                get(&conn, "legacy_kv", key, 200).expect("get").is_some(),
                "protected key {key} must survive clear_volatile"
            );
        }
    }
}
