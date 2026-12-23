//! Which phone gets sealed pushes, with which key and which sequence number.
//!
//! A paired phone asks for a key on its own encrypted socket ([SealStore::provision]), stores it and names it back;
//! only then does the host seal with it. One record belongs to one pairing and one relay device id. Every send checks
//! the pairing's current grant again, as the phone alert feed does.
//!
//! A (key, sequence) pair is never used twice, or AES-GCM breaks: numbers are reserved in blocks that are on disk
//! before the first of them is used, a restart goes on after the last block, and a loaded record never starts below the
//! clock in milliseconds, so an older copy of the file (a restored backup) cannot hand out a number again.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use goat2_contracts::PushSealKeyMaterial;
use goat2_contracts::sealed_push::{
    MAX_SEALED_PUSH_ENVELOPES, MAX_SEALED_PUSH_PLAINTEXT_BYTES, MAX_SEALED_PUSH_WITHHELD,
    SealedPushEnvelope, SealedPushPayload, key_id, valid_push_device_id,
};
use goat2_host_kit::{durable_fs, push::seal};
use goat2_host_mesh::phones::Phones;
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crate::sync::lock;

const FILE_NAME: &str = "push-seal.json";
const FILE_VERSION: u32 = 1;
/// Empty file made with the first key. With it there, a missing [FILE_NAME] was lost.
const MARKER_NAME: &str = "push-seal.used";
/// How long after losing the file no device is rung with ids. A phone that held a key gets a new one when it connects.
const LOST_FOR_MS: i64 = KEY_MAX_AGE_MS;
/// Sequence numbers one disk write reserves.
const SEQ_BLOCK: u64 = 64;
/// A key older than this is replaced the next time its phone connects.
const KEY_MAX_AGE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
/// How long a relay that refused a sealed notify is not asked again.
const UNSUPPORTED_FOR: Duration = Duration::from_secs(600);
const MAX_PINNED_RELAYS: usize = 8;
/// The scope a phone needs to get alerts (as on its socket).
const ALERT_SCOPE: &str = "orchestration:read";

type Clock = Box<dyn Fn() -> i64 + Send + Sync>;

/// One root key of a phone.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Key {
    epoch: u32,
    /// 32 bytes, base64url.
    root: PushSealKeyMaterial,
    created_at_ms: i64,
    /// Every number below this may have been used.
    reserved_seq: u64,
    /// The next number to use; numbers from here to reserved_seq are free.
    #[serde(skip)]
    next_seq: u64,
}

impl Key {
    fn root(&self) -> Option<zeroize::Zeroizing<[u8; 32]>> {
        let bytes = zeroize::Zeroizing::new(URL_SAFE_NO_PAD.decode(self.root.expose()).ok()?);
        Some(zeroize::Zeroizing::new(bytes.as_slice().try_into().ok()?))
    }
    fn kid(&self) -> Option<String> {
        self.root().map(|root| key_id(&root))
    }
    fn is(&self, kid: &str) -> bool {
        self.kid().is_some_and(|own| own == kid)
    }
}

/// One phone's sealing state in one account.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    account_id: String,
    device_id: String,
    environment_id: String,
    phone_id: String,
    noise_pub: String,
    /// The highest epoch handed out.
    epoch: u32,
    /// The key the phone confirmed; the only one that seals.
    current: Option<Key>,
    /// A key the phone has not named back yet.
    pending: Option<Key>,
    /// Whether the phone ever confirmed a key: from then on its device id never travels with routing ids.
    sealed_once: bool,
}

/// A device id that had sealed pushes and lost its record.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Retired {
    account_id: String,
    device_id: String,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct File {
    version: u32,
    records: Vec<Record>,
    retired: Vec<Retired>,
    /// Relays that took a sealed notify before: a later refusal is not a reason to send routing ids.
    sealed_relays: Vec<String>,
    /// When an earlier file was found damaged or missing: which phones held keys is not known since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    lost_at_ms: Option<i64>,
}

impl File {
    fn retire(&mut self, account_id: &str, device_id: &str) {
        let gone = Retired {
            account_id: account_id.to_owned(),
            device_id: device_id.to_owned(),
        };
        self.retired.retain(|r| *r != gone);
        self.retired.push(gone);
        let extra = self.retired.len().saturating_sub(MAX_SEALED_PUSH_WITHHELD);
        self.retired.drain(..extra);
    }
    fn unretire(&mut self, account_id: &str, device_id: &str) {
        self.retired
            .retain(|r| !(r.account_id == account_id && r.device_id == device_id));
    }
}

struct State {
    file: File,
    unsupported: Option<(String, Instant)>,
}

/// The paired phone asking, as its connection proved it.
#[derive(Clone, Copy, Debug)]
pub struct SealPhone<'a> {
    pub id: &'a str,
    pub noise_pub: &'a str,
}

/// What it asks for.
#[derive(Clone, Copy, Debug)]
pub struct SealRequest<'a> {
    pub environment_id: &'a str,
    pub account_id: &'a str,
    pub device_id: &'a str,
    pub known_kid: Option<&'a str>,
    pub disable: bool,
}

/// The answer: the confirmed key's name, or a key to store and name back.
#[derive(Debug, PartialEq, Eq)]
pub struct SealAnswer {
    pub key_epoch: u32,
    pub kid: String,
    pub push_seal_key: Option<PushSealKeyMaterial>,
    pub confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SealStoreError {
    #[error("the push device id is not valid")]
    BadDevice,
    #[error("another paired phone uses this push device id")]
    Taken,
    #[error("too many phones hold push keys")]
    Full,
    #[error("push keys cannot be stored")]
    Store,
    #[error("the push could not be sealed")]
    Seal,
}

/// One event sealed for every phone of an account that may get it.
#[derive(Debug, Default)]
pub struct SealedBatch {
    pub envelopes: Vec<SealedPushEnvelope>,
    /// Device ids that must not travel with routing ids.
    pub withheld: Vec<String>,
    /// The withheld ones whose phone may get alerts but has no usable key now.
    pub keyless: Vec<String>,
    /// Which phones held keys was lost: a device the relay names may be one of them.
    pub history_lost: bool,
}

pub struct SealStore {
    path: PathBuf,
    marker: PathBuf,
    phones: Arc<Phones>,
    clock: Clock,
    /// The file is there but cannot be read: nothing is sealed or overwritten, and no routing ids go out.
    unreadable: bool,
    state: Mutex<State>,
}

fn system_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl SealStore {
    pub fn open(data_dir: &Path, phones: Arc<Phones>) -> Self {
        Self::open_with_clock(data_dir, phones, Box::new(system_ms))
    }

    pub fn open_with_clock(data_dir: &Path, phones: Arc<Phones>, clock: Clock) -> Self {
        let path = data_dir.join(FILE_NAME);
        let marker = data_dir.join(MARKER_NAME);
        let mut lost = false;
        let (mut file, unreadable) = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<File>(&bytes) {
                Ok(file) if file.version == FILE_VERSION => (file, false),
                _ => {
                    // Phones ask again when they connect and get new keys; the old file stays for a look.
                    lost = true;
                    tracing::error!("push seal keys are damaged; starting without them");
                    let aside = path.with_extension("json.damaged");
                    let kept = std::fs::rename(&path, aside).is_ok();
                    (File::default(), !kept)
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                // A marker that cannot be looked for counts as there.
                lost = marker.try_exists().unwrap_or(true);
                if lost {
                    tracing::error!("push seal keys are gone; starting without them");
                }
                (File::default(), false)
            }
            Err(_) => {
                tracing::error!("push seal keys cannot be read; phones get generic alerts only");
                (File::default(), true)
            }
        };
        file.version = FILE_VERSION;
        if lost {
            file.lost_at_ms = Some(clock());
        }
        let floor = u64::try_from(clock()).unwrap_or(0).max(1);
        for record in &mut file.records {
            for key in [&mut record.current, &mut record.pending]
                .into_iter()
                .flatten()
            {
                key.next_seq = key.reserved_seq.max(floor);
            }
        }
        let store = Self {
            path,
            marker,
            phones,
            clock,
            unreadable,
            state: Mutex::new(State {
                file,
                unsupported: None,
            }),
        };
        if lost {
            // If this fails the marker still tells the next start.
            let _ = store.save(&lock(&store.state).file);
        }
        store
    }

    fn lost(&self, file: &File) -> bool {
        file.lost_at_ms
            .is_some_and(|at| (self.clock)().saturating_sub(at) < LOST_FOR_MS)
    }

    /// Whether it is unknown which phones held keys.
    pub fn history_lost(&self) -> bool {
        self.lost(&lock(&self.state).file)
    }

    fn save(&self, file: &File) -> Result<(), SealStoreError> {
        if self.unreadable {
            return Err(SealStoreError::Store);
        }
        let failed = |e: io::Error| {
            tracing::warn!(kind = ?e.kind(), "push seal keys could not be stored");
            SealStoreError::Store
        };
        if !self.marker.exists() {
            durable_fs::write_file_atomic_with_mode(&self.marker, b"", 0o600).map_err(failed)?;
        }
        let bytes =
            zeroize::Zeroizing::new(serde_json::to_vec(file).map_err(|_| SealStoreError::Store)?);
        durable_fs::write_file_atomic_with_mode(&self.path, &bytes, 0o600).map_err(failed)
    }

    fn mint(&self, epoch: u32) -> Result<Key, SealStoreError> {
        let mut root = zeroize::Zeroizing::new([0u8; 32]);
        SystemRandom::new()
            .fill(&mut root[..])
            .map_err(|_| SealStoreError::Seal)?;
        Ok(Key {
            epoch,
            root: PushSealKeyMaterial::new(URL_SAFE_NO_PAD.encode(&root[..])),
            created_at_ms: (self.clock)(),
            reserved_seq: 1,
            next_seq: 1,
        })
    }

    fn listed(&self, record: &Record) -> bool {
        self.phones
            .session_grant(&record.phone_id, &record.noise_pub)
            .is_some()
    }

    fn may_alert(&self, record: &Record) -> bool {
        self.phones
            .session_grant(&record.phone_id, &record.noise_pub)
            .is_some_and(|(_, scopes)| scopes.iter().any(|s| s == ALERT_SCOPE))
    }

    /// Answers a paired phone's push_seal_key. The caller has checked the pairing's scope and that the account is the
    /// one this host pushes for. The change is on disk before the answer goes out.
    pub fn provision(
        &self,
        phone: SealPhone<'_>,
        ask: SealRequest<'_>,
    ) -> Result<SealAnswer, SealStoreError> {
        if !valid_push_device_id(ask.device_id) || ask.account_id.is_empty() {
            return Err(SealStoreError::BadDevice);
        }
        let mut state = lock(&self.state);
        let mut file = state.file.clone();
        // A phone that was unpaired leaves its device id behind, for itself paired anew or for nobody.
        let (kept, gone): (Vec<_>, Vec<_>) = file.records.drain(..).partition(|r| self.listed(r));
        file.records = kept;
        for r in gone.iter().filter(|r| r.sealed_once) {
            file.retire(&r.account_id, &r.device_id);
        }
        let own = |r: &Record| {
            r.account_id == ask.account_id
                && r.phone_id == phone.id
                && r.noise_pub == phone.noise_pub
        };
        if ask.disable {
            file.records.retain(|r| !own(r));
            file.unretire(ask.account_id, ask.device_id);
            self.save(&file)?;
            state.file = file;
            return Ok(SealAnswer {
                key_epoch: 0,
                kid: String::new(),
                push_seal_key: None,
                confirmed: false,
            });
        }
        if file
            .records
            .iter()
            .any(|r| r.account_id == ask.account_id && r.device_id == ask.device_id && !own(r))
        {
            return Err(SealStoreError::Taken);
        }
        let at = match file.records.iter().position(own) {
            Some(at) => at,
            None if file.records.len() >= MAX_SEALED_PUSH_ENVELOPES => {
                return Err(SealStoreError::Full);
            }
            None => {
                file.records.push(Record {
                    account_id: ask.account_id.to_owned(),
                    device_id: ask.device_id.to_owned(),
                    environment_id: ask.environment_id.to_owned(),
                    phone_id: phone.id.to_owned(),
                    noise_pub: phone.noise_pub.to_owned(),
                    epoch: 0,
                    current: None,
                    pending: None,
                    sealed_once: false,
                });
                file.records.len() - 1
            }
        };
        if file.records[at].device_id != ask.device_id {
            let old = std::mem::replace(&mut file.records[at].device_id, ask.device_id.to_owned());
            if file.records[at].sealed_once {
                file.retire(ask.account_id, &old);
            }
            file.records[at].current = None;
            file.records[at].pending = None;
            file.records[at].sealed_once = false;
        }
        let record = &mut file.records[at];
        if record.environment_id != ask.environment_id {
            record.environment_id = ask.environment_id.to_owned();
            record.current = None;
            record.pending = None;
        }
        let holds = |key: &Option<Key>| {
            ask.known_kid
                .is_some_and(|kid| key.as_ref().is_some_and(|k| k.is(kid)))
        };
        if holds(&record.pending) {
            record.current = record.pending.take();
            record.sealed_once = true;
        } else if !holds(&record.current) {
            // The phone has no key or one this host does not know: whatever it had is gone, with its replay ledger.
            record.current = None;
        }
        let aged = record
            .current
            .as_ref()
            .is_some_and(|k| (self.clock)().saturating_sub(k.created_at_ms) > KEY_MAX_AGE_MS);
        if record.pending.is_none() && (record.current.is_none() || aged) {
            record.epoch = record.epoch.checked_add(1).ok_or(SealStoreError::Seal)?;
            record.pending = Some(self.mint(record.epoch)?);
        }
        let (key, confirmed) = match (&record.pending, &record.current) {
            (Some(key), _) => (key, false),
            (None, Some(key)) => (key, true),
            (None, None) => return Err(SealStoreError::Seal),
        };
        let answer = SealAnswer {
            key_epoch: key.epoch,
            kid: key.kid().ok_or(SealStoreError::Seal)?,
            push_seal_key: (!confirmed).then(|| key.root.clone()),
            confirmed,
        };
        if record.sealed_once {
            file.unretire(ask.account_id, ask.device_id);
        }
        self.save(&file)?;
        state.file = file;
        Ok(answer)
    }

    /// Whether some phone of the account has, or had, sealed pushes: then every push starts with a sealed notify.
    pub fn active(&self, account_id: &str) -> bool {
        let state = lock(&self.state);
        self.unreadable
            || self.lost(&state.file)
            || state
                .file
                .records
                .iter()
                .any(|r| r.account_id == account_id && r.sealed_once)
            || state
                .file
                .retired
                .iter()
                .any(|r| r.account_id == account_id)
    }

    /// Seals one event for every phone of the account that may get it, each under a fresh sequence number. The payload
    /// is built per phone because each knows this host by the environment id it was given. Blocks on the disk.
    pub fn seal(
        &self,
        account_id: &str,
        payload: impl Fn(&str) -> SealedPushPayload,
    ) -> Result<SealedBatch, SealStoreError> {
        if self.unreadable {
            return Err(SealStoreError::Store);
        }
        let mut state = lock(&self.state);
        let mut batch = SealedBatch {
            history_lost: self.lost(&state.file),
            ..SealedBatch::default()
        };
        let mut chosen = Vec::new();
        for (i, r) in state.file.records.iter().enumerate() {
            if r.account_id != account_id || !r.sealed_once {
                continue;
            }
            let may = self.may_alert(r);
            if may && r.current.is_some() {
                chosen.push(i);
                continue;
            }
            batch.withheld.push(r.device_id.clone());
            if may {
                batch.keyless.push(r.device_id.clone());
            }
        }
        let retired = state.file.retired.iter().rev();
        batch.withheld.extend(
            retired
                .filter(|r| r.account_id == account_id)
                .map(|r| r.device_id.clone()),
        );
        batch.withheld.truncate(MAX_SEALED_PUSH_WITHHELD);

        // Reserve first, for all of them with one write.
        let mut file = state.file.clone();
        let mut grew = false;
        for &i in &chosen {
            if let Some(key) = &mut file.records[i].current
                && key.next_seq >= key.reserved_seq
            {
                key.reserved_seq = key.next_seq + SEQ_BLOCK;
                grew = true;
            }
        }
        if grew {
            self.save(&file)?;
            state.file = file;
        }
        for i in chosen {
            let record = &mut state.file.records[i];
            let Some(key) = &mut record.current else {
                continue;
            };
            let seq = key.next_seq;
            key.next_seq += 1;
            let epoch = key.epoch;
            let root = key.root().ok_or(SealStoreError::Seal)?;
            let payload = payload(&record.environment_id);
            let plaintext = encode(payload).ok_or(SealStoreError::Seal)?;
            let at = seal::SealAddress {
                account_id: &record.account_id,
                device_id: &record.device_id,
                epoch,
                seq,
            };
            let envelope = seal::seal(
                &root,
                at,
                plaintext.op,
                &plaintext.structural_key,
                &plaintext.json,
            )
            .map_err(|_| SealStoreError::Seal)?;
            batch.envelopes.push(envelope);
        }
        Ok(batch)
    }

    /// The relay has no registration for these ids any more: their phones confirm a key again after they register.
    pub fn note_gone(&self, account_id: &str, device_ids: &[String]) {
        let mut state = lock(&self.state);
        let mut file = state.file.clone();
        let before = file.records.len();
        file.records
            .retain(|r| r.account_id != account_id || !device_ids.contains(&r.device_id));
        if file.records.len() == before {
            return;
        }
        for id in device_ids {
            file.retire(account_id, id);
        }
        // Without the write the next send learns it again.
        if self.save(&file).is_ok() {
            state.file = file;
        }
    }

    /// Whether this relay ever took a sealed notify.
    pub fn relay_seals(&self, base_url: &str) -> bool {
        lock(&self.state)
            .file
            .sealed_relays
            .iter()
            .any(|r| r == base_url)
    }

    pub fn note_relay_seals(&self, base_url: &str) {
        let mut state = lock(&self.state);
        state.unsupported = None;
        if state.file.sealed_relays.iter().any(|r| r == base_url) {
            return;
        }
        let mut file = state.file.clone();
        file.sealed_relays.push(base_url.to_owned());
        let extra = file.sealed_relays.len().saturating_sub(MAX_PINNED_RELAYS);
        file.sealed_relays.drain(..extra);
        if self.save(&file).is_ok() {
            state.file = file;
        }
    }

    /// A relay that never took one refused a sealed notify: it is an older relay.
    pub fn note_relay_refused(&self, base_url: &str) {
        lock(&self.state).unsupported = Some((base_url.to_owned(), Instant::now()));
    }

    pub fn relay_is_older(&self, base_url: &str) -> bool {
        lock(&self.state)
            .unsupported
            .as_ref()
            .is_some_and(|(url, at)| url == base_url && at.elapsed() < UNSUPPORTED_FOR)
    }
}

struct Plaintext {
    op: goat2_contracts::sealed_push::SealedPushOp,
    structural_key: String,
    json: zeroize::Zeroizing<Vec<u8>>,
}

/// The payload as JSON within the size cap; text goes first when it does not fit.
fn encode(mut payload: SealedPushPayload) -> Option<Plaintext> {
    if !payload.is_valid() {
        return None;
    }
    let mut json = zeroize::Zeroizing::new(serde_json::to_vec(&payload).ok()?);
    if json.len() > MAX_SEALED_PUSH_PLAINTEXT_BYTES {
        payload.title = None;
        payload.subtitle = None;
        payload.body = None;
        json = zeroize::Zeroizing::new(serde_json::to_vec(&payload).ok()?);
    }
    (json.len() <= MAX_SEALED_PUSH_PLAINTEXT_BYTES).then_some(Plaintext {
        op: payload.op,
        structural_key: payload.structural_key,
        json,
    })
}

#[cfg(test)]
#[path = "seal_store_tests.rs"]
mod tests;
