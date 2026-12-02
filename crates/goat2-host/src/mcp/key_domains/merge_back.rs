//! Durable merge-back receipts. All methods are blocking; callers must use `spawn_blocking`.
//! Recovery evidence must be established by the thread store and host ownership protocol.
//! A clientRequestId is honoured for 7 days; after that it is a new request.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};

use super::super::keys::{KeyDomain, KeyStore};

pub(crate) struct MergeBackDomain;
pub(crate) static DOMAIN: MergeBackDomain = MergeBackDomain;
const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1000;
const MAX_ID_CHARS: usize = 256;

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.chars().count() <= MAX_ID_CHARS
}

impl KeyDomain for MergeBackDomain {
    fn name(&self) -> &'static str {
        "merge_back"
    }

    fn schema(&self) -> &'static str {
        "CREATE TABLE IF NOT EXISTS merge_back_receipts (
            key TEXT PRIMARY KEY, digest TEXT NOT NULL, state TEXT NOT NULL,
            expires_at INTEGER, row TEXT NOT NULL
        );"
    }

    fn prune(&self, db: &Connection, now: i64) -> rusqlite::Result<usize> {
        // The predicate includes the complete observed row. A concurrent transition cannot be
        // deleted on the strength of an earlier observation.
        let tx = db.unchecked_transaction()?;
        let rows = {
            let mut stmt = tx.prepare("SELECT key, digest, state, expires_at, row FROM merge_back_receipts WHERE state IN ('accepted', 'rejected') AND expires_at <= ?1")?;
            let rows = stmt.query_map([now], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                    r.get::<_, String>(4)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut count = 0;
        for (key, digest, state, expiry, row) in rows {
            validate_row(&key, &digest, &state, expiry, &row)?;
            count += tx.execute("DELETE FROM merge_back_receipts WHERE key = ?1 AND digest = ?2 AND state = ?3 AND expires_at IS ?4 AND row = ?5", params![key, digest, state, expiry, row])?;
        }
        tx.commit()?;
        Ok(count)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Boundary {
    pub epoch: String,
    pub lower_seq: u64,
    /// The canonical epoch of the checked thread-store incarnation.
    pub incarnation: String,
}

impl<'de> Deserialize<'de> for Boundary {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Fields {
            epoch: String,
            lower_seq: u64,
            incarnation: String,
        }
        let fields = Fields::deserialize(deserializer)?;
        let boundary = Self {
            epoch: fields.epoch,
            lower_seq: fields.lower_seq,
            incarnation: fields.incarnation,
        };
        if !boundary.valid() {
            return Err(serde::de::Error::custom("invalid merge-back boundary"));
        }
        Ok(boundary)
    }
}

impl Boundary {
    fn valid(&self) -> bool {
        self.lower_seq != 0
            && self.incarnation == self.epoch
            && uuid::Uuid::parse_str(&self.epoch).is_ok_and(|epoch| epoch.to_string() == self.epoch)
    }
}

/// Fixed, reviewable rejection codes; never store free-text errors.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Rejection {
    InvalidSource,
    InvalidTarget,
    InvalidLineage,
    InvalidRun,
    RunNotFound,
    ArchivedTarget,
    AdmissionRefused,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum State {
    Reserved,
    Admitting {
        boundary: Boundary,
    },
    Unresolved {
        boundary: Boundary,
    },
    Accepted {
        target_id: String,
        input_id: String,
        expires_at: i64,
    },
    Rejected {
        code: Rejection,
        expires_at: i64,
    },
}

impl State {
    fn valid(&self) -> bool {
        match self {
            Self::Admitting { boundary } | Self::Unresolved { boundary } => boundary.valid(),
            Self::Accepted {
                target_id,
                input_id,
                ..
            } => valid_id(target_id) && valid_id(input_id),
            _ => true,
        }
    }
    fn name(&self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::Admitting { .. } => "admitting",
            Self::Unresolved { .. } => "unresolved",
            Self::Accepted { .. } => "accepted",
            Self::Rejected { .. } => "rejected",
        }
    }
    fn expiry(&self) -> Option<i64> {
        match self {
            Self::Accepted { expires_at, .. } | Self::Rejected { expires_at, .. } => {
                Some(*expires_at)
            }
            _ => None,
        }
    }
}

/// Complete observed identity, including every field that can authorize a transition.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Receipt {
    pub key: String,
    pub digest: String,
    pub boot: String,
    pub attempt: String,
    pub state: State,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reservation {
    Fresh(Receipt),
    Existing(Receipt),
    Conflict,
}

fn invalid_data() -> rusqlite::Error {
    rusqlite::Error::InvalidQuery
}
fn encode(row: &Receipt) -> rusqlite::Result<String> {
    serde_json::to_string(row).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}
fn validate_row(
    key: &str,
    digest: &str,
    state: &str,
    expiry: Option<i64>,
    encoded: &str,
) -> rusqlite::Result<Receipt> {
    let row: Receipt = serde_json::from_str(encoded).map_err(|_| invalid_data())?;
    if row.key != key
        || row.digest != digest
        || row.state.name() != state
        || row.state.expiry() != expiry
        || !row.state.valid()
    {
        return Err(invalid_data());
    }
    Ok(row)
}
fn read(db: &Connection, key: &str) -> rusqlite::Result<Option<Receipt>> {
    let raw: Option<(String, String, String, Option<i64>, String)> = db
        .query_row(
            "SELECT key, digest, state, expires_at, row FROM merge_back_receipts WHERE key = ?1",
            [key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    raw.map(|(key, digest, state, expiry, encoded)| {
        validate_row(&key, &digest, &state, expiry, &encoded)
    })
    .transpose()
}

/// Key space is host-wide and separate from other key domains; the raw key is not stored.
pub(crate) fn key(client_request_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"goat2:merge-back:key:v1\0");
    hash.update(client_request_id.as_bytes());
    format!("{:x}", hash.finalize())
}

/// Cover precisely the canonical arguments, with a domain tag under the file's salt.
pub(crate) fn digest(store: &KeyStore, source: &str, target: &str, run: Option<&str>) -> String {
    store.digest(&json!({"domain": "goat2:merge-back:args:v1", "source": source, "target": target, "run": run}))
}

pub(crate) fn lookup(store: &KeyStore, key: &str) -> rusqlite::Result<Option<Receipt>> {
    store.with_db(|db| read(db, key))
}

pub(crate) fn active(store: &KeyStore) -> rusqlite::Result<Vec<Receipt>> {
    store.with_db(|db| {
        let mut stmt = db.prepare("SELECT key, digest, state, expires_at, row FROM merge_back_receipts WHERE state IN ('reserved', 'admitting', 'unresolved')")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<i64>>(3)?, r.get::<_, String>(4)?)))?;
        rows.map(|r| { let (key, digest, state, expiry, row) = r?; validate_row(&key, &digest, &state, expiry, &row) }).collect()
    })
}

/// Atomically expire this key, reserve it, or compare the retained digest.
pub(crate) fn reserve_digest(
    store: &KeyStore,
    key: String,
    digest: String,
    now: i64,
) -> rusqlite::Result<Reservation> {
    store.with_db(|db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(row) = read(&tx, &key)? {
            if row.state.expiry().is_some_and(|expiry| expiry <= now) {
                delete_row(&tx, &row)?;
            } else {
                tx.commit()?;
                return Ok(if row.digest == digest { Reservation::Existing(row) } else { Reservation::Conflict });
            }
        }
        let row = Receipt { key, digest, boot: store.boot().to_owned(), attempt: uuid::Uuid::new_v4().to_string(), state: State::Reserved };
        tx.execute("INSERT INTO merge_back_receipts (key, digest, state, expires_at, row) VALUES (?1, ?2, ?3, ?4, ?5)", params![row.key, row.digest, row.state.name(), row.state.expiry(), encode(&row)?])?;
        tx.commit()?;
        Ok(Reservation::Fresh(row))
    })
}

fn delete_row(db: &Connection, row: &Receipt) -> rusqlite::Result<usize> {
    db.execute("DELETE FROM merge_back_receipts WHERE key = ?1 AND digest = ?2 AND state = ?3 AND expires_at IS ?4 AND row = ?5", params![row.key, row.digest, row.state.name(), row.state.expiry(), encode(row)?])
}

/// A false result is a stale observation; the caller must reread and reevaluate.
fn cas(store: &KeyStore, old: &Receipt, new: Option<&Receipt>) -> rusqlite::Result<bool> {
    if !old.state.valid() || new.is_some_and(|row| !row.state.valid()) {
        return Err(invalid_data());
    }
    store.with_db(|db| {
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = if let Some(new) = new {
            tx.execute("UPDATE merge_back_receipts SET digest = ?6, state = ?7, expires_at = ?8, row = ?9 WHERE key = ?1 AND digest = ?2 AND state = ?3 AND expires_at IS ?4 AND row = ?5", params![old.key, old.digest, old.state.name(), old.state.expiry(), encode(old)?, new.digest, new.state.name(), new.state.expiry(), encode(new)?])?
        } else { delete_row(&tx, old)? };
        tx.commit()?;
        Ok(changed == 1)
    })
}

/// Admission may begin only after this CAS succeeds.
pub(crate) fn admit(store: &KeyStore, old: &Receipt, boundary: Boundary) -> rusqlite::Result<bool> {
    if old.boot != store.boot() || !matches!(old.state, State::Reserved) || !boundary.valid() {
        return Err(invalid_data());
    }
    let mut new = old.clone();
    new.state = State::Admitting { boundary };
    cas(store, old, Some(&new))
}

/// Recovery is authorized only by externally established prior-owner fencing and, for an
/// admitting/unresolved receipt, a complete negative scan of the checked incarnation.
pub(crate) fn claim(
    store: &KeyStore,
    old: &Receipt,
    prior_fenced: bool,
    negative_scan: bool,
) -> rusqlite::Result<bool> {
    if !prior_fenced
        || old.boot == store.boot()
        || !(matches!(old.state, State::Reserved)
            || negative_scan
                && matches!(
                    old.state,
                    State::Admitting { .. } | State::Unresolved { .. }
                ))
    {
        return Err(invalid_data());
    }
    let mut new = old.clone();
    new.boot = store.boot().into();
    new.attempt = uuid::Uuid::new_v4().to_string();
    new.state = State::Reserved;
    cas(store, old, Some(&new))
}

/// Remove the exact fenced prior attempt after a complete negative scan (or before admission).
/// A single CAS prevents a concurrent retry's new reservation from being removed.
pub(crate) fn release_prior(
    store: &KeyStore,
    old: &Receipt,
    negative_scan: bool,
) -> rusqlite::Result<bool> {
    if old.boot == store.boot()
        || !(matches!(old.state, State::Reserved)
            || negative_scan
                && matches!(
                    old.state,
                    State::Admitting { .. } | State::Unresolved { .. }
                ))
    {
        return Err(invalid_data());
    }
    cas(store, old, None)
}

/// Mark an uncertain current attempt; failure leaves the admitting row intact.
pub(crate) fn unresolved(store: &KeyStore, old: &Receipt) -> rusqlite::Result<bool> {
    if old.boot != store.boot() {
        return Err(invalid_data());
    }
    let State::Admitting { boundary } = &old.state else {
        return Err(invalid_data());
    };
    let mut new = old.clone();
    new.state = State::Unresolved {
        boundary: boundary.clone(),
    };
    cas(store, old, Some(&new))
}

/// A verified append or verified recovery match may settle an admitting/unresolved receipt.
/// There is no boot check: a verified recovery match may settle an earlier-boot receipt.
pub(crate) fn accept(
    store: &KeyStore,
    old: &Receipt,
    target_id: String,
    input_id: String,
    now: i64,
) -> rusqlite::Result<bool> {
    if !matches!(
        old.state,
        State::Admitting { .. } | State::Unresolved { .. }
    ) || !valid_id(&target_id)
        || !valid_id(&input_id)
    {
        return Err(invalid_data());
    }
    let mut new = old.clone();
    new.state = State::Accepted {
        target_id,
        input_id,
        expires_at: now.checked_add(RETENTION_MS).ok_or_else(invalid_data)?,
    };
    cas(store, old, Some(&new))
}

/// Caller must have proved no append; free-text failure details are never persisted.
pub(crate) fn reject(
    store: &KeyStore,
    old: &Receipt,
    code: Rejection,
    now: i64,
) -> rusqlite::Result<bool> {
    if old.boot != store.boot() || !matches!(old.state, State::Reserved | State::Admitting { .. }) {
        return Err(invalid_data());
    }
    let mut new = old.clone();
    new.state = State::Rejected {
        code,
        expires_at: now.checked_add(RETENTION_MS).ok_or_else(invalid_data)?,
    };
    cas(store, old, Some(&new))
}

/// Release a reservation before admission.
pub(crate) fn release(store: &KeyStore, old: &Receipt) -> rusqlite::Result<bool> {
    if old.boot != store.boot() || !matches!(old.state, State::Reserved) {
        return Err(invalid_data());
    }
    cas(store, old, None)
}

/// Release an admission only after the actor proves it applied nothing.
pub(crate) fn release_admitting(store: &KeyStore, old: &Receipt) -> rusqlite::Result<bool> {
    if old.boot != store.boot() || !matches!(old.state, State::Admitting { .. }) {
        return Err(invalid_data());
    }
    cas(store, old, None)
}

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;
    use std::sync::{Arc, Barrier};

    #[test]
    fn merge_back_prior_release_cannot_remove_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let previous = KeyStore::open(dir.path(), 0).unwrap();
        let old = fresh(&previous, "release-prior", 0);
        assert!(release_prior(&previous, &old, false).is_err());
        drop(previous);
        let current = KeyStore::open(dir.path(), 0).unwrap();
        assert!(release_prior(&current, &old, false).unwrap());
        let replacement = fresh(&current, "release-prior", 1);
        assert!(!release_prior(&current, &old, false).unwrap());
        assert_eq!(lookup(&current, &old.key).unwrap(), Some(replacement));
    }

    fn fresh(store: &KeyStore, id: &str, now: i64) -> Receipt {
        match reserve_digest(
            store,
            key(id),
            digest(store, "private-source-xyz", "target", Some("run")),
            now,
        )
        .unwrap()
        {
            Reservation::Fresh(row) => row,
            other => panic!("expected fresh: {other:?}"),
        }
    }
    fn boundary() -> Boundary {
        Boundary {
            epoch: "123e4567-e89b-42d3-a456-426614174000".into(),
            lower_seq: 12,
            incarnation: "123e4567-e89b-42d3-a456-426614174000".into(),
        }
    }

    #[test]
    fn merge_back_boundary_deserialization_enforces_invariants_without_echoing_input() {
        let valid = boundary();
        let encoded = serde_json::to_string(&valid).unwrap();
        assert_eq!(serde_json::from_str::<Boundary>(&encoded).unwrap(), valid);
        let secret = "private-boundary-secret";
        let mut invalid = Vec::new();
        let mut b = boundary();
        b.epoch = secret.into();
        b.incarnation = b.epoch.clone();
        invalid.push(b);
        let mut b = boundary();
        b.epoch = b.epoch.to_uppercase();
        b.incarnation = b.epoch.clone();
        invalid.push(b);
        let mut b = boundary();
        b.incarnation = secret.into();
        invalid.push(b);
        let mut b = boundary();
        b.lower_seq = 0;
        invalid.push(b);
        for b in invalid {
            let encoded = serde_json::to_string(&b).unwrap();
            let err = serde_json::from_str::<Boundary>(&encoded).unwrap_err();
            assert!(!err.to_string().contains(secret));
            for state in [
                State::Admitting {
                    boundary: b.clone(),
                },
                State::Unresolved {
                    boundary: b.clone(),
                },
            ] {
                let encoded = serde_json::to_string(&state).unwrap();
                let err = serde_json::from_str::<State>(&encoded).unwrap_err();
                assert!(!err.to_string().contains(secret));
            }
        }
    }

    #[test]
    fn merge_back_rejects_invalid_boundaries_on_admission_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let reserved = fresh(&store, "bad-boundary", 0);
        let mut invalid = Vec::new();
        let mut b = boundary();
        b.epoch = "bad".into();
        b.incarnation = b.epoch.clone();
        invalid.push(b);
        let mut b = boundary();
        b.epoch = b.epoch.to_uppercase();
        b.incarnation = b.epoch.clone();
        invalid.push(b);
        let mut b = boundary();
        b.incarnation.push('x');
        invalid.push(b);
        let mut b = boundary();
        b.lower_seq = 0;
        invalid.push(b);
        for b in invalid {
            assert!(admit(&store, &reserved, b.clone()).is_err());
            for is_unresolved in [false, true] {
                let mut corrupted = reserved.clone();
                corrupted.state = if is_unresolved {
                    State::Unresolved {
                        boundary: b.clone(),
                    }
                } else {
                    State::Admitting {
                        boundary: b.clone(),
                    }
                };
                store
                    .with_db(|db| {
                        db.execute(
                            "UPDATE merge_back_receipts SET state = ?2, row = ?3 WHERE key = ?1",
                            params![reserved.key, corrupted.state.name(), encode(&corrupted)?],
                        )?;
                        Ok(())
                    })
                    .unwrap();
                assert!(lookup(&store, &reserved.key).is_err());
                assert!(accept(&store, &corrupted, "target".into(), "input".into(), 0).is_err());
                assert!(unresolved(&store, &corrupted).is_err());
                assert!(reject(&store, &corrupted, Rejection::InvalidRun, 0).is_err());
                let other = KeyStore::open(dir.path(), 0).unwrap();
                assert!(claim(&other, &corrupted, true, true).is_err());
            }
            store.with_db(|db| {
                db.execute("UPDATE merge_back_receipts SET state = 'reserved', row = ?2 WHERE key = ?1", params![reserved.key, encode(&reserved)?])?;
                Ok(())
            }).unwrap();
        }
    }
    fn current(store: &KeyStore, row: &Receipt) -> Receipt {
        lookup(store, &row.key).unwrap().unwrap()
    }

    #[test]
    fn merge_back_accepted_ids_are_bounded_on_write_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let reserved = fresh(&store, "bounded-ids", 0);
        assert!(admit(&store, &reserved, boundary()).unwrap());
        let admitting = current(&store, &reserved);
        let max = "é".repeat(256);
        let too_long = "é".repeat(257);
        for (target, input) in [
            (too_long.as_str(), max.as_str()),
            (max.as_str(), too_long.as_str()),
            ("", "input"),
            ("target", ""),
        ] {
            assert!(accept(&store, &admitting, target.into(), input.into(), 0).is_err());
            let mut corrupt = admitting.clone();
            corrupt.state = State::Accepted {
                target_id: target.into(),
                input_id: input.into(),
                expires_at: 1,
            };
            assert!(
                validate_row(
                    &corrupt.key,
                    &corrupt.digest,
                    "accepted",
                    Some(1),
                    &encode(&corrupt).unwrap()
                )
                .is_err()
            );
        }
        assert!(accept(&store, &admitting, max.clone(), max, 0).unwrap());
        assert!(matches!(
            current(&store, &reserved).state,
            State::Accepted { .. }
        ));
    }

    #[test]
    fn merge_back_independent_connections_compete_for_reservation_and_claim() {
        let dir = tempfile::tempdir().unwrap();
        let first = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let second = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let gate = Arc::new(Barrier::new(3));
        let threads: Vec<_> = [first.clone(), second.clone()]
            .into_iter()
            .map(|store| {
                let gate = gate.clone();
                std::thread::spawn(move || {
                    gate.wait();
                    reserve_digest(&store, key("independent"), "digest".into(), 0).unwrap()
                })
            })
            .collect();
        gate.wait();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Reservation::Fresh(_)))
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|r| matches!(r, Reservation::Existing(_)))
                .count(),
            1
        );
        let old = lookup(&first, &key("independent")).unwrap().unwrap();
        let owner = if old.boot == first.boot() {
            &first
        } else {
            &second
        };
        assert!(admit(owner, &old, boundary()).unwrap());
        let observed = current(owner, &old);
        let third = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let fourth = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let gate = Arc::new(Barrier::new(3));
        let threads: Vec<_> = [third, fourth]
            .into_iter()
            .map(|store| {
                let (gate, observed) = (gate.clone(), observed.clone());
                std::thread::spawn(move || {
                    gate.wait();
                    claim(&store, &observed, true, true).unwrap()
                })
            })
            .collect();
        gate.wait();
        let results: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|&&won| won).count(), 1);
        assert!(matches!(current(&first, &old).state, State::Reserved));
        assert!(!accept(owner, &observed, "target".into(), "input".into(), 0).unwrap());
    }

    #[test]
    fn merge_back_prune_snapshot_cannot_delete_a_transitioned_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let row = fresh(&store, "prune-race", 0);
        assert!(reject(&store, &row, Rejection::InvalidSource, 0).unwrap());
        let expired = current(&store, &row);
        let mut other = Connection::open(dir.path().join("mcp-keys/mcp-keys.sqlite")).unwrap();
        let tx = other.transaction().unwrap();
        assert_eq!(read(&tx, &row.key).unwrap(), Some(expired.clone()));
        // A reservation atomically replaces the expired receipt while the reader holds its
        // earlier WAL snapshot. The stale reader must not delete the new reservation.
        let replacement = match reserve_digest(
            &store,
            row.key.clone(),
            row.digest.clone(),
            RETENTION_MS,
        )
        .unwrap()
        {
            Reservation::Fresh(row) => row,
            other => panic!("expected replacement: {other:?}"),
        };
        let err = delete_row(&tx, &expired).unwrap_err();
        assert!(
            matches!(err, rusqlite::Error::SqliteFailure(ref code, _) if code.extended_code == rusqlite::ffi::SQLITE_BUSY_SNAPSHOT)
        );
        tx.rollback().unwrap();
        assert_eq!(DOMAIN.prune(&other, RETENTION_MS).unwrap(), 0);
        assert_eq!(current(&store, &row), replacement);
    }

    #[test]
    fn merge_back_prune_competes_with_expired_receipt_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let first = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let second = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        let old = fresh(&first, "prune-competes", 0);
        assert!(reject(&first, &old, Rejection::InvalidSource, 0).unwrap());
        let gate = Arc::new(Barrier::new(3));
        let pruning = {
            let (store, gate) = (first.clone(), gate.clone());
            std::thread::spawn(move || {
                gate.wait();
                store.prune(RETENTION_MS)
            })
        };
        let reserving = {
            let (store, gate, old) = (second.clone(), gate.clone(), old.clone());
            std::thread::spawn(move || {
                gate.wait();
                reserve_digest(&store, old.key, old.digest, RETENTION_MS)
            })
        };
        gate.wait();
        let pruned = pruning.join().unwrap();
        let reserved = reserving.join().unwrap().unwrap();
        let replacement = match reserved {
            Reservation::Fresh(row) => row,
            other => panic!("expected replacement: {other:?}"),
        };
        // A concurrent WAL snapshot can fail to upgrade with SQLITE_BUSY_SNAPSHOT;
        // either outcome must leave the replacement intact.
        if let Err(err) = pruned {
            assert!(
                matches!(err, rusqlite::Error::SqliteFailure(ref code, _) if code.extended_code == rusqlite::ffi::SQLITE_BUSY_SNAPSHOT)
            );
        }
        assert_eq!(current(&first, &old), replacement);
    }

    #[test]
    fn merge_back_transition_graph_and_forbidden_edges() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let reserved = fresh(&store, "graph", 0);
        assert!(accept(&store, &reserved, "t".into(), "i".into(), 0).is_err());
        assert!(unresolved(&store, &reserved).is_err());
        assert!(
            admit(
                &store,
                &reserved,
                Boundary {
                    epoch: "".into(),
                    ..boundary()
                }
            )
            .is_err()
        );
        assert!(admit(&store, &reserved, boundary()).unwrap());
        let admitting = current(&store, &reserved);
        assert!(admit(&store, &admitting, boundary()).is_err());
        assert!(release(&store, &admitting).is_err());
        assert!(accept(&store, &admitting, "".into(), "i".into(), 0).is_err());
        assert!(unresolved(&store, &admitting).unwrap());
        let uncertain = current(&store, &reserved);
        assert!(reject(&store, &uncertain, Rejection::InvalidRun, 0).is_err());
        assert!(release(&store, &uncertain).is_err());
        assert!(unresolved(&store, &uncertain).is_err());
        assert!(accept(&store, &uncertain, "t".into(), "i".into(), 0).unwrap());
        let accepted = current(&store, &reserved);
        assert!(claim(&store, &accepted, true, true).is_err());
        assert!(reject(&store, &accepted, Rejection::InvalidRun, 0).is_err());
        let released = fresh(&store, "release", 0);
        assert!(release(&store, &released).unwrap());
        assert!(lookup(&store, &released.key).unwrap().is_none());
        let rejected = fresh(&store, "reject-admitting", 0);
        assert!(admit(&store, &rejected, boundary()).unwrap());
        let admitting = current(&store, &rejected);
        assert!(reject(&store, &admitting, Rejection::InvalidRun, 0).unwrap());
        let rejected = current(&store, &rejected);
        assert!(claim(&store, &rejected, true, true).is_err());
        assert!(accept(&store, &rejected, "t".into(), "i".into(), 0).is_err());
    }

    #[test]
    fn merge_back_prune_rejects_corrupt_candidates_and_rolls_back() {
        for corruption in ["state", "expiry", "key", "digest", "json"] {
            let dir = tempfile::tempdir().unwrap();
            let store = KeyStore::open(dir.path(), 0).unwrap();
            let good = fresh(&store, "good", 0);
            assert!(reject(&store, &good, Rejection::InvalidSource, 0).unwrap());
            let bad = fresh(&store, "bad", 0);
            assert!(admit(&store, &bad, boundary()).unwrap());
            let active = current(&store, &bad);
            assert!(unresolved(&store, &active).unwrap());
            store.with_db(|db| {
                let mut serialized = current_row_for_test(db, &bad.key)?;
                match corruption {
                    "key" => serialized.key.push('x'),
                    "digest" => serialized.digest.push('x'),
                    "expiry" => serialized.state = State::Rejected { code: Rejection::InvalidSource, expires_at: 1 },
                    _ => {}
                }
                let encoded = if corruption == "json" { "{".to_owned() } else { encode(&serialized)? };
                db.execute("UPDATE merge_back_receipts SET state = 'rejected', expires_at = 0, row = ?2 WHERE key = ?1", params![bad.key, encoded])?;
                Ok(())
            }).unwrap();
            assert!(store.prune(RETENTION_MS).is_ok(), "{corruption}");
            assert!(
                lookup(&store, &good.key).unwrap().is_some(),
                "rollback: {corruption}"
            );
            assert!(
                reserve_digest(&store, bad.key.clone(), bad.digest.clone(), RETENTION_MS).is_err()
            );
            drop(store);
            assert!(
                KeyStore::open(dir.path(), RETENTION_MS).is_ok(),
                "reopen: {corruption}"
            );
            let db = Connection::open(dir.path().join("mcp-keys/mcp-keys.sqlite")).unwrap();
            let count: i64 = db
                .query_row(
                    "SELECT count(*) FROM merge_back_receipts WHERE key = ?1",
                    [&bad.key],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(count, 1, "retained: {corruption}");
        }
    }

    fn current_row_for_test(db: &Connection, key: &str) -> rusqlite::Result<Receipt> {
        Ok(read(db, key)?.unwrap())
    }

    #[test]
    fn merge_back_stale_identity_and_boundary_cannot_settle() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let row = fresh(&store, "stale", 0);
        assert!(admit(&store, &row, boundary()).unwrap());
        let observed = current(&store, &row);
        for field in 0..7 {
            let mut stale = observed.clone();
            match field {
                0 => stale.key.push('x'),
                1 => stale.digest.push('x'),
                2 => stale.boot.push('x'),
                3 => stale.attempt.push('x'),
                _ => {
                    if let State::Admitting { boundary } = &mut stale.state {
                        match field {
                            4 => boundary.epoch.push('x'),
                            5 => boundary.lower_seq += 1,
                            _ => boundary.incarnation.push('x'),
                        }
                    }
                }
            }
            let result = accept(&store, &stale, "target".into(), "input".into(), 0);
            assert!(matches!(result, Ok(false) | Err(_)), "field {field}");
        }
        assert_eq!(current(&store, &row), observed);
        assert!(accept(&store, &observed, "target".into(), "input".into(), 0).unwrap());
        let done = current(&store, &row);
        assert!(admit(&store, &done, boundary()).is_err());
        assert!(reject(&store, &done, Rejection::InvalidSource, 0).is_err());
        assert!(release(&store, &done).is_err());
        assert!(unresolved(&store, &done).is_err());
        assert!(accept(&store, &done, "target".into(), "input".into(), 0).is_err());
    }

    #[test]
    fn merge_back_reservation_conflict_reopen_retention_and_privacy() {
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let accepted = fresh(&store, "private-key-xyz", 0);
        assert!(admit(&store, &accepted, boundary()).unwrap());
        let admitting = current(&store, &accepted);
        assert!(accept(&store, &admitting, "target".into(), "input".into(), 10).unwrap());
        let rejected = fresh(&store, "rejected", 0);
        assert!(reject(&store, &rejected, Rejection::InvalidSource, 20).unwrap());
        let active = fresh(&store, "active", 0);
        assert!(admit(&store, &active, boundary()).unwrap());
        let digest_before = digest(&store, "private-source-xyz", "target", Some("run"));
        assert!(matches!(
            reserve_digest(&store, accepted.key.clone(), "different".into(), 1).unwrap(),
            Reservation::Conflict
        ));
        drop(store);
        let store = KeyStore::open(dir.path(), 21).unwrap();
        assert_eq!(
            digest_before,
            digest(&store, "private-source-xyz", "target", Some("run"))
        );
        assert!(matches!(
            reserve_digest(&store, accepted.key.clone(), digest_before.clone(), 21).unwrap(),
            Reservation::Existing(Receipt {
                state: State::Accepted { .. },
                ..
            })
        ));
        assert!(matches!(
            current(&store, &rejected).state,
            State::Rejected {
                code: Rejection::InvalidSource,
                ..
            }
        ));
        store.prune(RETENTION_MS + 10).unwrap();
        assert!(lookup(&store, &accepted.key).unwrap().is_none());
        assert!(lookup(&store, &rejected.key).unwrap().is_some());
        assert!(matches!(
            current(&store, &active).state,
            State::Admitting { .. }
        ));
        store.prune(RETENTION_MS + 20).unwrap();
        assert!(lookup(&store, &rejected.key).unwrap().is_none());
        assert!(matches!(
            reserve_digest(
                &store,
                accepted.key.clone(),
                digest_before,
                RETENTION_MS + 20
            )
            .unwrap(),
            Reservation::Fresh(_)
        ));
        drop(store);
        let bytes = std::fs::read(dir.path().join("mcp-keys/mcp-keys.sqlite")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private-key-xyz"));
        assert!(!String::from_utf8_lossy(&bytes).contains("private-source-xyz"));
    }

    #[test]
    fn merge_back_fenced_transitions_and_recovery_claim_race() {
        let dir = tempfile::tempdir().unwrap();
        let old_store = KeyStore::open(dir.path(), 0).unwrap();
        let row = fresh(&old_store, "race", 0);
        assert!(admit(&old_store, &row, boundary()).unwrap());
        assert!(!admit(&old_store, &row, boundary()).unwrap());
        let admitting = current(&old_store, &row);
        assert!(release(&old_store, &admitting).is_err());
        assert!(unresolved(&old_store, &admitting).unwrap());
        let unresolved_row = current(&old_store, &row);
        assert!(claim(&old_store, &unresolved_row, true, true).is_err());
        drop(old_store);
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        assert!(claim(&store, &unresolved_row, false, true).is_err());
        assert!(claim(&store, &unresolved_row, true, false).is_err());
        let barrier = Arc::new(Barrier::new(3));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let (store, barrier, row) =
                    (store.clone(), barrier.clone(), unresolved_row.clone());
                std::thread::spawn(move || {
                    barrier.wait();
                    claim(&store, &row, true, true).unwrap()
                })
            })
            .collect();
        barrier.wait();
        assert_eq!(
            threads
                .into_iter()
                .map(|t| t.join().unwrap())
                .filter(|won| *won)
                .count(),
            1
        );
        let claimed = current(&store, &row);
        assert_ne!(claimed.attempt, row.attempt);
        assert!(matches!(claimed.state, State::Reserved));
        assert!(!accept(&store, &unresolved_row, "target".into(), "input".into(), 1).unwrap());
        assert!(release(&store, &claimed).unwrap());
    }

    #[test]
    fn merge_back_durable_handle_and_canonical_digest() {
        let memory = super::super::super::keys::open_handle(None);
        assert!(memory.durable().is_none());
        let dir = tempfile::tempdir().unwrap();
        let store = KeyStore::open(dir.path(), 0).unwrap();
        let first = digest(&store, "source", "target", Some("run"));
        assert!(matches!(
            reserve_digest(&store, key("key"), first.clone(), 0).unwrap(),
            Reservation::Fresh(_)
        ));
        assert!(matches!(
            reserve_digest(&store, key("key"), first, 0).unwrap(),
            Reservation::Existing(_)
        ));
        assert!(matches!(
            reserve_digest(
                &store,
                key("key"),
                digest(&store, "source", "other", Some("run")),
                0
            )
            .unwrap(),
            Reservation::Conflict
        ));
    }
}
