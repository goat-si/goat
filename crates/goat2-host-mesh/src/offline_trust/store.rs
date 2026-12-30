//! The offline trust database: open (with the data-key check), uplink key issue, downlink enqueue
//! and uplink accept. Leases live in `queue.rs`, approvals in `arbiter.rs`, revocation and key loss
//! in `tombstone.rs`.

use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use goat2_host_kit::sqlite_journal::Journal;
use rusqlite::{Connection, OptionalExtension, params};
use zeroize::Zeroizing;

use super::envelope::{
    self, EnvelopeHeader, EnvelopeKind, EnvelopeSigner, MAX_ENVELOPE_TTL_MS, MAX_ID_LEN,
    MAX_PAYLOAD_BYTES, P256_PUB_LEN, UPLINK_KEY_LEN,
};
use super::queue::{self, Direction};
use super::tombstone;
use super::{MAX_QUEUE_ENTRIES, OfflineTrustError, Result, sql_i64, sql_u64};

const DEK_CHECK_KEY: &str = "dek_check";
const DEK_CHECK_PLAINTEXT: &[u8] = b"goat-offline-trust-dek-check-v1";
/// How far an uplink's issue time may run ahead of this host's clock.
const MAX_FUTURE_SKEW_MS: u64 = 5 * 60 * 1000;
/// An uplink envelope larger than this is refused before any parsing.
const MAX_ENVELOPE_BYTES: usize = MAX_PAYLOAD_BYTES + 1024;

const SCHEMA: &str = "
PRAGMA synchronous=FULL;
CREATE TABLE IF NOT EXISTS meta(k TEXT PRIMARY KEY, v BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS devices(
  device_id TEXT PRIMARY KEY,
  key_epoch INTEGER NOT NULL DEFAULT 0,
  next_down_seq INTEGER NOT NULL DEFAULT 1);
CREATE TABLE IF NOT EXISTS uplink_keys(
  device_id TEXT PRIMARY KEY,
  epoch INTEGER NOT NULL,
  sealed BLOB NOT NULL);
CREATE TABLE IF NOT EXISTS queue(
  id INTEGER PRIMARY KEY AUTOINCREMENT,
  device_id TEXT NOT NULL,
  direction TEXT NOT NULL CHECK(direction IN ('down','up')),
  request_id TEXT NOT NULL,
  key_epoch INTEGER NOT NULL,
  sequence INTEGER NOT NULL,
  blob BLOB NOT NULL,
  enqueued_ms INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  lease_token TEXT,
  lease_until_ms INTEGER,
  UNIQUE(device_id, direction, key_epoch, sequence));
CREATE TABLE IF NOT EXISTS seen(
  device_id TEXT NOT NULL,
  digest BLOB NOT NULL,
  key_epoch INTEGER NOT NULL,
  sequence INTEGER NOT NULL,
  expires_ms INTEGER NOT NULL,
  PRIMARY KEY(device_id, digest));
CREATE UNIQUE INDEX IF NOT EXISTS seen_sequence ON seen(device_id, key_epoch, sequence);
CREATE TABLE IF NOT EXISTS approvals(
  request_id TEXT PRIMARY KEY,
  device_id TEXT NOT NULL,
  decision TEXT NOT NULL,
  decided_ms INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS phone_list_commits(device_id TEXT PRIMARY KEY);
CREATE TABLE IF NOT EXISTS tombstones(
  device_id TEXT PRIMARY KEY,
  reason TEXT NOT NULL,
  at_ms INTEGER NOT NULL,
  epoch_floor INTEGER NOT NULL,
  active INTEGER NOT NULL);
";

/// The data key that seals uplink keys and queued uplink payloads at rest, as the caller's secret
/// store returned it.
pub enum Dek {
    Present(Zeroizing<[u8; 32]>),
    /// The secret store answered that the key is gone (not a read error: the caller retries those).
    Lost,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Entries per device and direction (at most [`MAX_QUEUE_ENTRIES`]).
    pub max_entries: usize,
    /// Plaintext bytes per entry (at most [`MAX_PAYLOAD_BYTES`]).
    pub max_payload: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_entries: MAX_QUEUE_ENTRIES,
            max_payload: MAX_PAYLOAD_BYTES,
        }
    }
}

impl Limits {
    fn clamped(self) -> Self {
        Self {
            max_entries: self.max_entries.clamp(1, MAX_QUEUE_ENTRIES),
            max_payload: self.max_payload.clamp(1, MAX_PAYLOAD_BYTES),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedEnvelope {
    pub entry_id: i64,
    pub sequence: u64,
    pub envelope: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcceptedUplink {
    pub entry_id: i64,
    pub request_id: String,
    pub sequence: u64,
    pub digest: [u8; 32],
}

/// What one downlink envelope carries besides its payload.
struct Down<'a> {
    kind: EnvelopeKind,
    request_id: &'a str,
    key_epoch: u32,
    ttl_ms: u64,
    now_ms: u64,
}

pub struct OfflineTrustStore {
    conn: Mutex<Connection>,
    pub(super) dek: Zeroizing<[u8; 32]>,
    host_node_id: String,
    signer: EnvelopeSigner,
    pub(super) limits: Limits,
}

/// Opens (creating) the database with its schema, in WAL mode except on a shared folder; the file is owner-only.
pub(super) fn open_connection(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let conn = Connection::open(path)?;
    owner_only(path);
    conn.busy_timeout(Duration::from_secs(5))?;
    let journal = Journal::prepare(&conn, "offline-trust")?;
    goat2_thread_store::sqlite_space::prefer_incremental(&conn)?;
    let mode = journal.apply(&conn, "FULL")?;
    conn.pragma_update(
        None,
        "journal_size_limit",
        goat2_thread_store::sqlite_space::JOURNAL_SIZE_LIMIT_BYTES,
    )?;
    if !mode.eq_ignore_ascii_case(journal.mode()) {
        tracing::warn!(%mode, "the offline trust store did not switch its journal");
    }
    conn.execute_batch(SCHEMA)?;
    Ok(conn)
}

fn owner_only(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(e) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
            tracing::warn!(%e, "the offline trust store could not be made owner-only");
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

pub(super) fn valid_id(id: &str) -> Result<()> {
    if id.is_empty() || id.len() > MAX_ID_LEN {
        return Err(OfflineTrustError::Malformed("id is empty or too long"));
    }
    Ok(())
}

fn uplink_key_aad(device_id: &str, epoch: u32) -> Vec<u8> {
    let mut aad = b"goat-offline-trust-uplink-key-v1\0".to_vec();
    aad.extend_from_slice(&epoch.to_be_bytes());
    aad.extend_from_slice(device_id.as_bytes());
    aad
}

pub(super) fn uplink_payload_aad(
    device_id: &str,
    request_id: &str,
    key_epoch: u32,
    sequence: u64,
) -> Vec<u8> {
    let mut aad = b"goat-offline-trust-uplink-payload-v1\0".to_vec();
    aad.extend_from_slice(&key_epoch.to_be_bytes());
    aad.extend_from_slice(&sequence.to_be_bytes());
    aad.extend_from_slice(&(device_id.len() as u64).to_be_bytes());
    aad.extend_from_slice(device_id.as_bytes());
    aad.extend_from_slice(request_id.as_bytes());
    aad
}

fn device_epoch(conn: &Connection, device_id: &str) -> Result<u32> {
    let epoch: Option<i64> = conn
        .query_row(
            "SELECT key_epoch FROM devices WHERE device_id=?1",
            [device_id],
            |r| r.get(0),
        )
        .optional()?;
    Ok(u32::try_from(epoch.unwrap_or(0)).unwrap_or(u32::MAX))
}

fn next_down_seq(conn: &Connection, device_id: &str) -> Result<u64> {
    conn.execute(
        "INSERT OR IGNORE INTO devices(device_id) VALUES(?1)",
        [device_id],
    )?;
    let seq: i64 = conn.query_row(
        "UPDATE devices SET next_down_seq=next_down_seq+1 WHERE device_id=?1 RETURNING next_down_seq-1",
        [device_id],
        |r| r.get(0),
    )?;
    Ok(sql_u64(seq))
}

impl OfflineTrustStore {
    /// Opens the store. A lost data key, or one that does not open the stored key check, fails
    /// closed: every queued entry and uplink key is wiped, each device gets a `key_lost` tombstone
    /// whose epoch floor refuses everything sealed before, and [`OfflineTrustError::SealedKeyLost`]
    /// is returned. Opening again with a fresh key starts clean.
    pub fn open(
        path: &Path,
        host_node_id: &str,
        signer: EnvelopeSigner,
        dek: Dek,
        limits: Limits,
        now_ms: u64,
    ) -> Result<Self> {
        valid_id(host_node_id)?;
        let conn = open_connection(path)?;
        // revocations journaled while the database could not take them land before anything else
        tombstone::replay_pending(&conn, path)?;
        let check: Option<Vec<u8>> = conn
            .query_row("SELECT v FROM meta WHERE k=?1", [DEK_CHECK_KEY], |r| {
                r.get(0)
            })
            .optional()?;
        let dek = match dek {
            Dek::Present(key) => {
                let usable = match &check {
                    Some(sealed) => envelope::open_with(&key, DEK_CHECK_KEY.as_bytes(), sealed)
                        .map(|p| p.as_slice() == DEK_CHECK_PLAINTEXT)
                        .unwrap_or(false),
                    // nothing may be sealed under an unknown key
                    None => {
                        let sealed: i64 =
                            conn.query_row("SELECT COUNT(*) FROM uplink_keys", [], |r| r.get(0))?;
                        let up: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM queue WHERE direction='up'",
                            [],
                            |r| r.get(0),
                        )?;
                        sealed == 0 && up == 0
                    }
                };
                usable.then_some(key)
            }
            Dek::Lost => None,
        };
        let Some(dek) = dek else {
            let report = tombstone::wipe_for_key_loss(&conn, now_ms)?;
            tracing::warn!(
                wiped = report.wiped_entries,
                devices = report.tombstoned_devices.len(),
                "the offline trust data key was lost; the offline queue was wiped"
            );
            return Err(OfflineTrustError::SealedKeyLost(report));
        };
        if check.is_none() {
            let sealed = envelope::seal_with(&dek, DEK_CHECK_KEY.as_bytes(), DEK_CHECK_PLAINTEXT)?;
            conn.execute(
                "INSERT INTO meta(k, v) VALUES(?1, ?2)",
                params![DEK_CHECK_KEY, sealed],
            )?;
        }
        Ok(Self {
            conn: Mutex::new(conn),
            dek,
            host_node_id: host_node_id.to_owned(),
            signer,
            limits: limits.clamped(),
        })
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The host's Ed25519 public key (phones pin it to verify downlink envelopes).
    pub fn host_public_key(&self) -> [u8; 32] {
        self.signer.public_key()
    }

    /// Issues a fresh uplink key (next epoch) for a device and queues its grant envelope for the
    /// phone; queued grants for older epochs are dropped. Uplink envelopes under older epochs are
    /// refused from now on.
    pub fn issue_uplink_key(
        &self,
        device_id: &str,
        recipient_p256: &[u8],
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<QueuedEnvelope> {
        valid_id(device_id)?;
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let floor = tombstone::guard(&tx, device_id)?;
        let epoch = device_epoch(&tx, device_id)?
            .max(floor)
            .checked_add(1)
            .ok_or(OfflineTrustError::Malformed("key epoch exhausted"))?;
        let key = Zeroizing::new(envelope::random::<UPLINK_KEY_LEN>()?);
        let sealed = envelope::seal_with(&self.dek, &uplink_key_aad(device_id, epoch), &key[..])?;
        tx.execute(
            "INSERT INTO devices(device_id, key_epoch) VALUES(?1, ?2)
             ON CONFLICT(device_id) DO UPDATE SET key_epoch=excluded.key_epoch",
            params![device_id, epoch],
        )?;
        tx.execute(
            "INSERT INTO uplink_keys(device_id, epoch, sealed) VALUES(?1, ?2, ?3)
             ON CONFLICT(device_id) DO UPDATE SET epoch=excluded.epoch, sealed=excluded.sealed",
            params![device_id, epoch, sealed],
        )?;
        tx.execute(
            "DELETE FROM queue WHERE device_id=?1 AND direction='down' AND request_id LIKE 'uplink-key-%'",
            [device_id],
        )?;
        let mut grant = Zeroizing::new(Vec::with_capacity(4 + UPLINK_KEY_LEN));
        grant.extend_from_slice(&epoch.to_be_bytes());
        grant.extend_from_slice(&key[..]);
        let request_id = format!("uplink-key-{epoch}");
        let down = Down {
            kind: EnvelopeKind::UplinkKeyGrant,
            request_id: &request_id,
            key_epoch: epoch,
            ttl_ms,
            now_ms,
        };
        let queued = self.enqueue_down_in(&tx, device_id, recipient_p256, down, &grant)?;
        tx.commit()?;
        Ok(queued)
    }

    /// Seals `plaintext` for the phone and queues it until the phone leases and acks it.
    pub fn enqueue_downlink(
        &self,
        device_id: &str,
        recipient_p256: &[u8],
        request_id: &str,
        plaintext: &[u8],
        ttl_ms: u64,
        now_ms: u64,
    ) -> Result<QueuedEnvelope> {
        valid_id(device_id)?;
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        tombstone::guard(&tx, device_id)?;
        let down = Down {
            kind: EnvelopeKind::Message,
            request_id,
            key_epoch: 0,
            ttl_ms,
            now_ms,
        };
        let queued = self.enqueue_down_in(&tx, device_id, recipient_p256, down, plaintext)?;
        tx.commit()?;
        Ok(queued)
    }

    fn enqueue_down_in(
        &self,
        conn: &Connection,
        device_id: &str,
        recipient_p256: &[u8],
        down: Down<'_>,
        plaintext: &[u8],
    ) -> Result<QueuedEnvelope> {
        let Down {
            kind,
            request_id,
            key_epoch,
            ttl_ms,
            now_ms,
        } = down;
        valid_id(request_id)?;
        // a key grant is 36 bytes of our own making: only caller payloads meet the configured cap
        let max = match kind {
            EnvelopeKind::UplinkKeyGrant => MAX_PAYLOAD_BYTES,
            _ => self.limits.max_payload,
        };
        if plaintext.len() > max {
            return Err(OfflineTrustError::PayloadTooLarge { max });
        }
        if ttl_ms == 0 || ttl_ms > MAX_ENVELOPE_TTL_MS {
            return Err(OfflineTrustError::Malformed(
                "ttl outside the allowed window",
            ));
        }
        if recipient_p256.len() != P256_PUB_LEN {
            return Err(OfflineTrustError::Malformed(
                "recipient key is not an uncompressed P-256 key",
            ));
        }
        queue::purge_expired_in(conn, now_ms)?;
        if queue::count_in(conn, device_id, Direction::Downlink)? >= self.limits.max_entries {
            return Err(OfflineTrustError::QueueFull {
                max: self.limits.max_entries,
            });
        }
        let sequence = next_down_seq(conn, device_id)?;
        let header = EnvelopeHeader {
            kind,
            sequence,
            issued_ms: now_ms,
            expires_ms: now_ms.saturating_add(ttl_ms),
            key_epoch,
            device_id: device_id.to_owned(),
            host_node_id: self.host_node_id.clone(),
            request_id: request_id.to_owned(),
        };
        let envelope = envelope::seal_downlink(&self.signer, recipient_p256, &header, plaintext)?;
        conn.execute(
            "INSERT INTO queue(device_id, direction, request_id, key_epoch, sequence, blob, enqueued_ms, expires_ms)
             VALUES(?1, 'down', ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                device_id,
                request_id,
                key_epoch,
                sql_i64(sequence)?,
                envelope,
                sql_i64(now_ms)?,
                sql_i64(header.expires_ms)?
            ],
        )?;
        Ok(QueuedEnvelope {
            entry_id: conn.last_insert_rowid(),
            sequence,
            envelope,
        })
    }

    /// Tests: the current uplink key of a device (what the phone gets from the grant envelope).
    #[cfg(test)]
    pub(super) fn uplink_key_for_test(
        &self,
        device_id: &str,
    ) -> Result<(u32, Zeroizing<[u8; 32]>)> {
        let conn = self.lock();
        self.uplink_key_in(&conn, device_id)
    }

    fn uplink_key_in(
        &self,
        conn: &Connection,
        device_id: &str,
    ) -> Result<(u32, Zeroizing<[u8; 32]>)> {
        let row: Option<(i64, Vec<u8>)> = conn
            .query_row(
                "SELECT epoch, sealed FROM uplink_keys WHERE device_id=?1",
                [device_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (epoch, sealed) = row.ok_or(OfflineTrustError::NoUplinkKey)?;
        let epoch = u32::try_from(epoch).map_err(|_| OfflineTrustError::Crypto)?;
        let raw = envelope::open_with(&self.dek, &uplink_key_aad(device_id, epoch), &sealed)
            .map_err(|_| OfflineTrustError::Crypto)?;
        if raw.len() != UPLINK_KEY_LEN {
            return Err(OfflineTrustError::Crypto);
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&raw);
        Ok((epoch, key))
    }

    /// Verifies, decrypts and queues one approval envelope from `device_id`, whose Ed25519 key the
    /// caller pinned at pairing. Refuses a revoked device, a misaddressed, expired, future-dated,
    /// stale-epoch, untrusted or tampered envelope, a replay (same bytes, or same epoch and sequence)
    /// and a full queue. The payload is kept sealed under the data key until it is leased.
    pub fn accept_uplink(
        &self,
        device_id: &str,
        phone_sign_pub: &[u8; 32],
        envelope_bytes: &[u8],
        now_ms: u64,
    ) -> Result<AcceptedUplink> {
        if envelope_bytes.len() > MAX_ENVELOPE_BYTES {
            return Err(OfflineTrustError::PayloadTooLarge {
                max: MAX_PAYLOAD_BYTES,
            });
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let floor = tombstone::guard(&tx, device_id)?;
        let (header, _) = EnvelopeHeader::decode(envelope_bytes)?;
        if header.device_id != device_id || header.host_node_id != self.host_node_id {
            return Err(OfflineTrustError::Misaddressed);
        }
        if header.kind != EnvelopeKind::Approval {
            return Err(OfflineTrustError::Malformed("not an uplink kind"));
        }
        if header.expires_ms <= now_ms {
            return Err(OfflineTrustError::Expired);
        }
        if header.issued_ms > now_ms.saturating_add(MAX_FUTURE_SKEW_MS) {
            return Err(OfflineTrustError::Malformed("issued in the future"));
        }
        if header.key_epoch <= floor {
            return Err(OfflineTrustError::StaleKey);
        }
        let (epoch, key) = self.uplink_key_in(&tx, device_id)?;
        if header.key_epoch != epoch {
            return Err(OfflineTrustError::StaleKey);
        }
        let opened = envelope::open_uplink(phone_sign_pub, &key, envelope_bytes)?;
        if opened.plaintext.len() > self.limits.max_payload {
            return Err(OfflineTrustError::PayloadTooLarge {
                max: self.limits.max_payload,
            });
        }
        let seq = sql_i64(header.sequence)?;
        let seen = tx
            .query_row(
                "SELECT 1 FROM seen WHERE device_id=?1 AND (digest=?2 OR (key_epoch=?3 AND sequence=?4))",
                params![device_id, &opened.digest[..], epoch, seq],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if seen {
            return Err(OfflineTrustError::Replay);
        }
        queue::purge_expired_in(&tx, now_ms)?;
        if queue::count_in(&tx, device_id, Direction::Uplink)? >= self.limits.max_entries {
            return Err(OfflineTrustError::QueueFull {
                max: self.limits.max_entries,
            });
        }
        let expires = sql_i64(header.expires_ms)?;
        tx.execute(
            "INSERT INTO seen(device_id, digest, key_epoch, sequence, expires_ms) VALUES(?1, ?2, ?3, ?4, ?5)",
            params![device_id, &opened.digest[..], epoch, seq, expires],
        )?;
        let sealed = envelope::seal_with(
            &self.dek,
            &uplink_payload_aad(device_id, &header.request_id, epoch, header.sequence),
            &opened.plaintext,
        )?;
        tx.execute(
            "INSERT INTO queue(device_id, direction, request_id, key_epoch, sequence, blob, enqueued_ms, expires_ms)
             VALUES(?1, 'up', ?2, ?3, ?4, ?5, ?6, ?7)",
            params![device_id, header.request_id, epoch, seq, sealed, sql_i64(now_ms)?, expires],
        )?;
        let entry_id = tx.last_insert_rowid();
        tx.commit()?;
        Ok(AcceptedUplink {
            entry_id,
            request_id: header.request_id,
            sequence: header.sequence,
            digest: opened.digest,
        })
    }
}
