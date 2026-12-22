//! B-08 external bot HTTP API, the pure half (layer 2): per-bot `gbak_` keys and their store
//! (`<data_dir>/bot-api.json`), constant-time verification, the request caps and rate limits, the
//! call audit and the one eligibility rule every check point applies to an API thread's stamp.
//!
//! goat2-host-core (layer 5) wires the HTTP routes, the Settings frames and the thread actor to this
//! module; nothing here knows the host.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use base64::Engine as _;
use goat2_contracts::bot_api::{
    BOT_API_ATTEMPTS_PER_BOT, BOT_API_DEFAULT_WAIT_SECS, BOT_API_KEY_CHARS, BOT_API_KEY_PREFIX,
    BOT_API_KEY_RANDOM_BYTES, BOT_API_MAX_BODY_BYTES, BOT_API_MAX_REPLY_BYTES,
    BOT_API_MAX_WAIT_SECS, BOT_API_MESSAGE_MAX_CHARS, BOT_API_PREVIEW_CHARS, BOT_API_REASON_CHARS,
    BotApiAttemptView, BotApiKeyStatus, BotApiOp, BotApiOriginMode, BotApiOriginStamp,
    BotApiPostRequest, BotApiResult, bot_api_path,
};
use goat2_contracts::{BotId, ThreadCard, ThreadId};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

/// The store file inside the host's data directory.
pub const STORE_FILE: &str = "bot-api.json";
/// The store's format version.
pub const STORE_VERSION: u32 = 1;
/// Requests one address may make before any key check, per window.
pub const PRE_AUTH_PER_IP: usize = 60;
/// Addresses the pre-auth limiter tracks at once; a new one is refused while all are active.
pub const PRE_AUTH_MAX_IPS: usize = 4096;
/// Requests one bot's key may make per window.
pub const PER_BOT_PER_WINDOW: usize = 10;
/// The rate-limit window, in milliseconds.
pub const RATE_WINDOW_MS: u64 = 60_000;
/// API turns of one bot that may be unsettled at once (`409` above it).
pub const MAX_PENDING_TURNS_PER_BOT: usize = 50;
/// HTTP requests this host keeps open waiting for a reply at once; above it a request answers
/// `202 working` at once.
pub const MAX_LONG_WAITS: usize = 128;
/// Bytes the whole audit may hold (oldest rows dropped first).
pub const AUDIT_MAX_TOTAL_BYTES: usize = 1 << 20;
/// Refusals of the same kind within this window merge into one audit row.
pub const AUDIT_COALESCE_MS: u64 = 15 * 60 * 1000;

/// Milliseconds since the Unix epoch.
pub type ClockFn = Arc<dyn Fn() -> u64 + Send + Sync>;

/// A fixed digest compared against when a bot has no key, so a missing key costs the same time.
const DUMMY_DIGEST: [u8; 32] = [0x5a; 32];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredBotApiKey {
    bot_id: BotId,
    key_id: String,
    /// SHA-256 of the whole key, lower-case hex. The key itself is never stored.
    key_hash: String,
    key_hint: String,
    acts_as_owner: bool,
    owner_account_id: String,
    issued_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BotApiAttempt {
    bot_id: BotId,
    at_ms: u64,
    first_at_ms: u64,
    status: u16,
    code: String,
    as_owner: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    thread: Option<ThreadId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoreFile {
    version: u32,
    bots: Vec<StoredBotApiKey>,
    /// Never lowered or removed, also when a bot's API is disabled: a re-enabled key always
    /// starts a newer generation than any thread stamped before.
    generations: BTreeMap<BotId, u64>,
    /// Same rule as `generations`, for the owner grant.
    #[serde(default)]
    permission_versions: BTreeMap<BotId, u64>,
    #[serde(default)]
    attempts: Vec<BotApiAttempt>,
}

/// Why a store call failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BotApiStoreError {
    /// The store file exists but could not be read or parsed: every key is refused (fail closed)
    /// until the owner repairs or removes it.
    #[error("the bot API key store is unreadable")]
    Unreadable,
    /// The bot's API is not on.
    #[error("the bot API is not enabled for this bot")]
    NotEnabled,
    /// The new state could not be written; nothing changed.
    #[error("the bot API key store could not be written")]
    WriteFailed,
}

/// Why a presented key was refused. Always answered as one uniform `401`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyError {
    Unauthorized,
    /// The store is unreadable (`503`).
    Unavailable,
}

/// The key a request was verified with, and the bot's current API grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentKey {
    pub bot_id: BotId,
    pub key_id: String,
    pub key_generation: u64,
    pub acts_as_owner: bool,
    pub permission_version: u64,
    pub owner_account_id: String,
}

impl CurrentKey {
    /// The stamp a new API thread gets from this key.
    pub fn stamp(&self) -> BotApiOriginStamp {
        BotApiOriginStamp {
            key_id: self.key_id.clone(),
            key_generation: self.key_generation,
            owner_account_id: self.owner_account_id.clone(),
            permission_version: self.permission_version,
            mode: if self.acts_as_owner {
                BotApiOriginMode::Owner
            } else {
                BotApiOriginMode::Confined
            },
            last_api_run_id: None,
            last_api_input_id: None,
        }
    }
}

/// Why an API thread's stamp no longer holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StampRefusal {
    /// The key the thread was started with was disabled or replaced.
    KeyRevoked,
    /// The thread runs as the owner and the owner grant was turned off or changed since.
    NoLongerOwner,
}

impl StampRefusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::KeyRevoked => "key_revoked",
            Self::NoLongerOwner => "no_longer_owner",
        }
    }

    /// The text a run refused at its start shows in the thread.
    pub fn run_message(self) -> &'static str {
        match self {
            Self::KeyRevoked => {
                "This API turn did not run: the bot's API key was turned off or replaced."
            }
            Self::NoLongerOwner => {
                "This API turn did not run: the owner stopped letting API calls act as the owner."
            }
        }
    }
}

/// The one rule every check point applies (HTTP send, HTTP read, queued run start, sync-wait
/// delivery): the stamp's key must still be the bot's current key, and an owner-mode stamp also
/// needs the owner grant on with the same permission version it was stamped with.
pub fn check_stamp(
    stamp: &BotApiOriginStamp,
    current: Option<&CurrentKey>,
) -> Result<(), StampRefusal> {
    let Some(current) = current else {
        return Err(StampRefusal::KeyRevoked);
    };
    if current.key_generation != stamp.key_generation || current.key_id != stamp.key_id {
        return Err(StampRefusal::KeyRevoked);
    }
    if stamp.mode == BotApiOriginMode::Owner
        && (!current.acts_as_owner
            || current.permission_version != stamp.permission_version
            || current.owner_account_id != stamp.owner_account_id)
    {
        return Err(StampRefusal::NoLongerOwner);
    }
    Ok(())
}

/// One call to record in the audit.
#[derive(Debug, Clone)]
pub struct AttemptRecord<'a> {
    pub bot_id: &'a BotId,
    pub status: u16,
    pub code: &'a str,
    pub as_owner: bool,
    pub thread: Option<&'a ThreadId>,
    /// The caller's message; only a redacted preview is kept.
    pub message: Option<&'a str>,
    pub reason: Option<&'a str>,
}

enum State {
    Ready(StoreFile),
    Unreadable,
}

/// The bot API keys of this host and their audit.
pub struct BotApiKeyStore {
    path: PathBuf,
    clock: ClockFn,
    state: Mutex<State>,
    bot_limits: Mutex<HashMap<BotId, VecDeque<u64>>>,
}

fn sha256_hex(text: &str) -> String {
    hex_encode(&Sha256::digest(text.as_bytes()))
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn hex_decode_32(text: &str) -> Option<[u8; 32]> {
    let bytes = text.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let nibble = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let mut out = [0u8; 32];
    for (i, pair) in bytes.chunks(2).enumerate() {
        out[i] = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Some(out)
}

/// A new key: the prefix and 32 CSPRNG bytes, unpadded base64url (48 characters).
pub fn mint_key() -> String {
    let mut bytes = [0u8; BOT_API_KEY_RANDOM_BYTES];
    rand::rng().fill_bytes(&mut bytes);
    let key = format!(
        "{BOT_API_KEY_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
    );
    debug_assert_eq!(key.len(), BOT_API_KEY_CHARS);
    key
}

fn rfc3339(ms: u64) -> String {
    chrono_like_rfc3339(ms)
}

/// RFC 3339 UTC with second precision, without a date library.
fn chrono_like_rfc3339(ms: u64) -> String {
    let secs = ms / 1000;
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{m:02}:{s:02}Z")
}

/// Removes every `gbak_` key from `text`, then applies the shared secret redaction.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(BOT_API_KEY_PREFIX) {
        out.push_str(&rest[..at]);
        let after = &rest[at + BOT_API_KEY_PREFIX.len()..];
        let tail = after
            .char_indices()
            .find(|(_, c)| !(c.is_ascii_alphanumeric() || *c == '-' || *c == '_'))
            .map_or(after.len(), |(i, _)| i);
        if tail >= 16 {
            out.push_str(goat2_secret_redaction::replacement());
        } else {
            out.push_str(&rest[at..at + BOT_API_KEY_PREFIX.len() + tail]);
        }
        rest = &after[tail..];
    }
    out.push_str(rest);
    goat2_secret_redaction::redact_text(&out)
}

fn clamp_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((at, _)) => text[..at].to_owned(),
        None => text.to_owned(),
    }
}

/// Cuts `text` to at most `max` UTF-8 bytes on a character boundary.
pub fn clamp_bytes(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

/// The reply an API caller gets: redacted, then at most [BOT_API_MAX_REPLY_BYTES].
pub fn public_reply(text: &str) -> String {
    clamp_bytes(&redact(text), BOT_API_MAX_REPLY_BYTES).to_owned()
}

fn attempt_view(a: &BotApiAttempt) -> BotApiAttemptView {
    BotApiAttemptView {
        at: rfc3339(a.at_ms),
        first_at: rfc3339(a.first_at_ms),
        status: a.status,
        code: a.code.clone(),
        as_owner: a.as_owner,
        thread: a.thread.clone(),
        preview: a.preview.clone(),
        reason: a.reason.clone(),
        count: a.count,
    }
}

fn attempt_bytes(a: &BotApiAttempt) -> usize {
    serde_json::to_vec(a).map_or(0, |v| v.len())
}

impl BotApiKeyStore {
    /// Opens `<data_dir>/bot-api.json`. A missing file is an empty store; a file that cannot be
    /// read or parsed latches the store unreadable (every key refused) instead of starting empty,
    /// so a damaged file never silently re-enables or forgets a key.
    pub fn open(data_dir: &Path, clock: ClockFn) -> Self {
        let path = data_dir.join(STORE_FILE);
        let state = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<StoreFile>(&bytes) {
                Ok(file) if file.version == STORE_VERSION => State::Ready(file),
                _ => State::Unreadable,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => State::Ready(StoreFile {
                version: STORE_VERSION,
                ..StoreFile::default()
            }),
            Err(_) => State::Unreadable,
        };
        Self {
            path,
            clock,
            state: Mutex::new(state),
            bot_limits: Mutex::new(HashMap::new()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_unreadable(&self) -> bool {
        matches!(*self.lock(), State::Unreadable)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn write(&self, file: &StoreFile) -> Result<(), BotApiStoreError> {
        let bytes = serde_json::to_vec_pretty(file).map_err(|_| BotApiStoreError::WriteFailed)?;
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir).map_err(|_| BotApiStoreError::WriteFailed)?;
        }
        goat2_host_kit::durable_fs::write_file_atomic_with_mode(&self.path, &bytes, 0o600)
            .map_err(|_| BotApiStoreError::WriteFailed)
    }

    /// Applies `change` to a copy, writes it, and only then keeps it.
    fn mutate<T>(
        &self,
        change: impl FnOnce(&mut StoreFile) -> Result<T, BotApiStoreError>,
    ) -> Result<T, BotApiStoreError> {
        let mut state = self.lock();
        let State::Ready(file) = &*state else {
            return Err(BotApiStoreError::Unreadable);
        };
        let mut next = file.clone();
        let out = change(&mut next)?;
        self.write(&next)?;
        *state = State::Ready(next);
        Ok(out)
    }

    fn status_of(file: &StoreFile, bot: &BotId) -> BotApiKeyStatus {
        let stored = file.bots.iter().find(|b| &b.bot_id == bot);
        BotApiKeyStatus {
            bot_id: bot.clone(),
            enabled: stored.is_some(),
            key_id: stored.map(|s| s.key_id.clone()),
            key_hint: stored.map(|s| s.key_hint.clone()),
            key_generation: file.generations.get(bot).copied().unwrap_or(0),
            acts_as_owner: stored.is_some_and(|s| s.acts_as_owner),
            permission_version: file.permission_versions.get(bot).copied().unwrap_or(0),
            issued_at: stored.map(|s| s.issued_at.clone()),
            path: bot_api_path(bot),
        }
    }

    pub fn status(&self, bot: &BotId) -> Result<BotApiKeyStatus, BotApiStoreError> {
        match &*self.lock() {
            State::Ready(file) => Ok(Self::status_of(file, bot)),
            State::Unreadable => Err(BotApiStoreError::Unreadable),
        }
    }

    /// Mints a new key for `bot` (enable and rotate alike): a new key id and generation, the
    /// owner grant off, a new permission version and an empty rate bucket. Returns the plaintext
    /// key once; only its digest is stored.
    fn issue(
        &self,
        bot: &BotId,
        owner_account_id: &str,
        require_enabled: bool,
    ) -> Result<(BotApiKeyStatus, String), BotApiStoreError> {
        let key = mint_key();
        let now = self.now();
        let status = self.mutate(|file| {
            let existing = file.bots.iter().position(|b| &b.bot_id == bot);
            if require_enabled && existing.is_none() {
                return Err(BotApiStoreError::NotEnabled);
            }
            let generation = file.generations.entry(bot.clone()).or_insert(0);
            *generation += 1;
            let version = file.permission_versions.entry(bot.clone()).or_insert(0);
            *version += 1;
            let stored = StoredBotApiKey {
                bot_id: bot.clone(),
                key_id: uuid::Uuid::new_v4().to_string(),
                key_hash: sha256_hex(&key),
                key_hint: key[..BOT_API_KEY_PREFIX.len() + 4].to_owned(),
                acts_as_owner: false,
                owner_account_id: owner_account_id.to_owned(),
                issued_at: rfc3339(now),
            };
            match existing {
                Some(i) => file.bots[i] = stored,
                None => file.bots.push(stored),
            }
            Ok(Self::status_of(file, bot))
        })?;
        self.bot_limits
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(bot);
        Ok((status, key))
    }

    /// Turns the API on with a new key (also when it was on: then it is a rotation).
    pub fn enable(
        &self,
        bot: &BotId,
        owner_account_id: &str,
    ) -> Result<(BotApiKeyStatus, String), BotApiStoreError> {
        self.issue(bot, owner_account_id, false)
    }

    /// Replaces the key of an enabled bot; the old key stops at once.
    pub fn rotate_key(
        &self,
        bot: &BotId,
        owner_account_id: &str,
    ) -> Result<(BotApiKeyStatus, String), BotApiStoreError> {
        self.issue(bot, owner_account_id, true)
    }

    /// Turns the API off. The generation and permission version stay (never deleted).
    pub fn disable(&self, bot: &BotId) -> Result<BotApiKeyStatus, BotApiStoreError> {
        let status = self.mutate(|file| {
            file.bots.retain(|b| &b.bot_id != bot);
            *file.permission_versions.entry(bot.clone()).or_insert(0) += 1;
            Ok(Self::status_of(file, bot))
        })?;
        self.bot_limits
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(bot);
        Ok(status)
    }

    /// Turns the owner grant on or off; every change bumps the permission version, so a thread
    /// stamped under an earlier grant stops.
    pub fn set_acts_as_owner(
        &self,
        bot: &BotId,
        on: bool,
    ) -> Result<BotApiKeyStatus, BotApiStoreError> {
        self.mutate(|file| {
            let Some(stored) = file.bots.iter_mut().find(|b| &b.bot_id == bot) else {
                return Err(BotApiStoreError::NotEnabled);
            };
            stored.acts_as_owner = on;
            *file.permission_versions.entry(bot.clone()).or_insert(0) += 1;
            Ok(Self::status_of(file, bot))
        })
    }

    fn current_in(file: &StoreFile, bot: &BotId) -> Option<CurrentKey> {
        let stored = file.bots.iter().find(|b| &b.bot_id == bot)?;
        Some(CurrentKey {
            bot_id: bot.clone(),
            key_id: stored.key_id.clone(),
            key_generation: file.generations.get(bot).copied().unwrap_or(0),
            acts_as_owner: stored.acts_as_owner,
            permission_version: file.permission_versions.get(bot).copied().unwrap_or(0),
            owner_account_id: stored.owner_account_id.clone(),
        })
    }

    /// The bot's current key, for the check points that have no presented key (the queued run
    /// start, the sync-wait delivery). `Err` when the store is unreadable.
    pub fn current(&self, bot: &BotId) -> Result<Option<CurrentKey>, BotApiStoreError> {
        match &*self.lock() {
            State::Ready(file) => Ok(Self::current_in(file, bot)),
            State::Unreadable => Err(BotApiStoreError::Unreadable),
        }
    }

    /// Checks `presented` against the bot's stored digest in constant time. A malformed key, a
    /// bot without a key and a wrong key all take the same path and give the same answer.
    pub fn verify(&self, bot: &BotId, presented: Option<&str>) -> Result<CurrentKey, VerifyError> {
        let state = self.lock();
        let State::Ready(file) = &*state else {
            return Err(VerifyError::Unavailable);
        };
        let presented = presented.unwrap_or("");
        let well_formed = presented.len() == BOT_API_KEY_CHARS
            && presented.starts_with(BOT_API_KEY_PREFIX)
            && presented[BOT_API_KEY_PREFIX.len()..]
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_');
        let digest: [u8; 32] = Sha256::digest(presented.as_bytes()).into();
        let stored = file.bots.iter().find(|b| &b.bot_id == bot);
        let expected = stored
            .and_then(|s| hex_decode_32(&s.key_hash))
            .unwrap_or(DUMMY_DIGEST);
        let equal: bool = digest.ct_eq(&expected).into();
        if equal && well_formed && stored.is_some() {
            Self::current_in(file, bot).ok_or(VerifyError::Unauthorized)
        } else {
            Err(VerifyError::Unauthorized)
        }
    }

    /// Whether `bot` ever had an API key (only those bots get audit rows).
    fn known(file: &StoreFile, bot: &BotId) -> bool {
        file.generations.contains_key(bot)
    }

    /// A per-bot sliding window of [PER_BOT_PER_WINDOW] calls; `Err(retry_after_secs)` when full.
    pub fn take_bot_slot(&self, bot: &BotId) -> Result<(), u64> {
        let now = self.now();
        let mut limits = self.bot_limits.lock().unwrap_or_else(|p| p.into_inner());
        let bucket = limits.entry(bot.clone()).or_default();
        while bucket
            .front()
            .is_some_and(|at| now.saturating_sub(*at) >= RATE_WINDOW_MS)
        {
            bucket.pop_front();
        }
        if bucket.len() >= PER_BOT_PER_WINDOW {
            let oldest = bucket.front().copied().unwrap_or(now);
            let wait_ms = RATE_WINDOW_MS.saturating_sub(now.saturating_sub(oldest));
            return Err(wait_ms.div_ceil(1000).max(1));
        }
        bucket.push_back(now);
        Ok(())
    }

    /// Adds one call to the bot's audit. Refusals of the same code within
    /// [AUDIT_COALESCE_MS] merge into the newest such row. A new row is written to disk at once;
    /// a merged count rides along with the next write. Bots that never had a key get no rows.
    pub fn record_attempt(&self, record: AttemptRecord<'_>) {
        let now = self.now();
        let mut state = self.lock();
        let State::Ready(file) = &mut *state else {
            return;
        };
        if !Self::known(file, record.bot_id) {
            return;
        }
        let refused = record.status >= 400;
        if refused
            && let Some(row) = file.attempts.iter_mut().rev().find(|a| {
                &a.bot_id == record.bot_id
                    && a.code == record.code
                    && a.status == record.status
                    && now.saturating_sub(a.at_ms) < AUDIT_COALESCE_MS
            })
        {
            row.at_ms = now;
            row.count = row.count.saturating_add(1);
            return;
        }
        file.attempts.push(BotApiAttempt {
            bot_id: record.bot_id.clone(),
            at_ms: now,
            first_at_ms: now,
            status: record.status,
            code: record.code.to_owned(),
            as_owner: record.as_owner,
            thread: record.thread.cloned(),
            preview: record
                .message
                .map(|m| clamp_chars(&redact(m.trim()), BOT_API_PREVIEW_CHARS)),
            reason: record
                .reason
                .map(|r| clamp_chars(&redact(r), BOT_API_REASON_CHARS)),
            count: 1,
        });
        Self::trim_attempts(file, record.bot_id);
        // Best effort: the audit never fails a call. Written under the lock, so an older snapshot
        // never lands after a newer key change.
        let _ = self.write(file);
    }

    fn trim_attempts(file: &mut StoreFile, bot: &BotId) {
        let mine = file.attempts.iter().filter(|a| &a.bot_id == bot).count();
        if mine > BOT_API_ATTEMPTS_PER_BOT {
            let mut drop_n = mine - BOT_API_ATTEMPTS_PER_BOT;
            file.attempts.retain(|a| {
                if drop_n > 0 && &a.bot_id == bot {
                    drop_n -= 1;
                    false
                } else {
                    true
                }
            });
        }
        let mut total: usize = file.attempts.iter().map(attempt_bytes).sum();
        while total > AUDIT_MAX_TOTAL_BYTES && !file.attempts.is_empty() {
            total -= attempt_bytes(&file.attempts.remove(0));
        }
    }

    /// The bot's audit, newest first.
    pub fn attempts(&self, bot: &BotId) -> Result<Vec<BotApiAttemptView>, BotApiStoreError> {
        match &*self.lock() {
            State::Ready(file) => Ok(file
                .attempts
                .iter()
                .rev()
                .filter(|a| &a.bot_id == bot)
                .map(attempt_view)
                .collect()),
            State::Unreadable => Err(BotApiStoreError::Unreadable),
        }
    }
}

/// The pre-auth limiter: [PRE_AUTH_PER_IP] requests per address per window, for at most
/// [PRE_AUTH_MAX_IPS] addresses (a new address is refused while every slot is active).
pub struct IpLimiter {
    clock: ClockFn,
    slots: Mutex<HashMap<IpAddr, (u64, usize)>>,
}

impl IpLimiter {
    pub fn new(clock: ClockFn) -> Self {
        Self {
            clock,
            slots: Mutex::new(HashMap::new()),
        }
    }

    /// `Err(retry_after_secs)` when this address (or the table) is full.
    pub fn take(&self, ip: IpAddr) -> Result<(), u64> {
        let now = (self.clock)();
        let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        if !slots.contains_key(&ip) && slots.len() >= PRE_AUTH_MAX_IPS {
            slots.retain(|_, (start, _)| now.saturating_sub(*start) < RATE_WINDOW_MS);
            if slots.len() >= PRE_AUTH_MAX_IPS {
                return Err(RATE_WINDOW_MS / 1000);
            }
        }
        let slot = slots.entry(ip).or_insert((now, 0));
        if now.saturating_sub(slot.0) >= RATE_WINDOW_MS {
            *slot = (now, 0);
        }
        if slot.1 >= PRE_AUTH_PER_IP {
            let wait_ms = RATE_WINDOW_MS.saturating_sub(now.saturating_sub(slot.0));
            return Err(wait_ms.div_ceil(1000).max(1));
        }
        slot.1 += 1;
        Ok(())
    }
}

/// Counts the HTTP requests waiting for a reply; at most [MAX_LONG_WAITS] at once.
#[derive(Default)]
pub struct LongWaits {
    open: Arc<AtomicUsize>,
}

/// One open long wait; dropping it frees the slot.
pub struct LongWaitSlot {
    open: Arc<AtomicUsize>,
}

impl Drop for LongWaitSlot {
    fn drop(&mut self) {
        self.open.fetch_sub(1, Ordering::AcqRel);
    }
}

impl LongWaits {
    pub fn try_take(&self) -> Option<LongWaitSlot> {
        self.open
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                (n < MAX_LONG_WAITS).then_some(n + 1)
            })
            .ok()
            .map(|_| LongWaitSlot {
                open: Arc::clone(&self.open),
            })
    }

    pub fn open(&self) -> usize {
        self.open.load(Ordering::Acquire)
    }
}

/// A checked `POST` body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedPost {
    pub message: String,
    pub thread: Option<ThreadId>,
    pub wait_secs: u32,
}

/// Why a request was refused before it reached a bot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestRefusal {
    /// `413`
    TooLarge,
    /// `415`
    UnsupportedMediaType,
    /// `400`
    InvalidJson,
    /// `400`
    InvalidMessage,
    /// `400`
    InvalidWait,
}

impl RequestRefusal {
    pub fn status(self) -> u16 {
        match self {
            Self::TooLarge => 413,
            Self::UnsupportedMediaType => 415,
            Self::InvalidJson | Self::InvalidMessage | Self::InvalidWait => 400,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Self::TooLarge => "payload_too_large",
            Self::UnsupportedMediaType => "unsupported_media_type",
            Self::InvalidJson => "invalid_json",
            Self::InvalidMessage => "invalid_message",
            Self::InvalidWait => "invalid_wait",
        }
    }
}

/// Longest type or subtype name (RFC 6838, section 4.2).
const MEDIA_NAME_MAX_BYTES: usize = 127;

/// Whether `name` is an RFC 6838 `restricted-name`: an ASCII letter or digit, then letters, digits or `!#$&-^_.+`.
fn is_restricted_media_name(name: &[u8]) -> bool {
    name.len() <= MEDIA_NAME_MAX_BYTES
        && name.first().is_some_and(u8::is_ascii_alphanumeric)
        && name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$&-^_.+".contains(b))
}

/// Whether `content_type` is `application/json` or `application/<subtype>+json` (RFC 6839). Case is ignored and
/// parameters such as `charset` are allowed.
pub fn is_json_content_type(content_type: Option<&str>) -> bool {
    let essence = content_type.and_then(|value| value.split(';').next());
    let Some((kind, subtype)) = essence.and_then(|value| value.trim().split_once('/')) else {
        return false;
    };
    let subtype = subtype.as_bytes();
    if !kind.eq_ignore_ascii_case("application") || !is_restricted_media_name(subtype) {
        return false;
    }
    // A valid name starts with a letter or digit, so `+json` alone was already refused.
    subtype.eq_ignore_ascii_case(b"json")
        || subtype
            .last_chunk::<5>()
            .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b"+json"))
}

/// Checks a `POST` body: size, media type, JSON shape, message and wait bounds.
pub fn check_post(content_type: Option<&str>, body: &[u8]) -> Result<CheckedPost, RequestRefusal> {
    if body.len() > BOT_API_MAX_BODY_BYTES {
        return Err(RequestRefusal::TooLarge);
    }
    if !is_json_content_type(content_type) {
        return Err(RequestRefusal::UnsupportedMediaType);
    }
    let request: BotApiPostRequest =
        serde_json::from_slice(body).map_err(|_| RequestRefusal::InvalidJson)?;
    let message = request.message.trim();
    let chars = message.chars().count();
    if chars == 0 || chars > BOT_API_MESSAGE_MAX_CHARS {
        return Err(RequestRefusal::InvalidMessage);
    }
    let wait_secs = request.wait.unwrap_or(BOT_API_DEFAULT_WAIT_SECS);
    if wait_secs > BOT_API_MAX_WAIT_SECS {
        return Err(RequestRefusal::InvalidWait);
    }
    Ok(CheckedPost {
        message: message.to_owned(),
        thread: request.thread,
        wait_secs,
    })
}

/// Takes the key from `Authorization: Bearer <key>`.
pub fn bearer(authorization: Option<&str>) -> Option<&str> {
    let value = authorization?.trim();
    let (scheme, rest) = value.split_once(' ')?;
    scheme
        .eq_ignore_ascii_case("bearer")
        .then(|| rest.trim())
        .filter(|k| !k.is_empty())
}

/// One host's bot API: its keys, its pre-auth limiter and its open long waits. Every user of the
/// same data directory (HTTP routes, Settings frames, the run-start check) shares one.
pub struct BotApiService {
    pub store: BotApiKeyStore,
    pub ips: IpLimiter,
    pub waits: LongWaits,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// The bot API of the host whose data directory is `data_dir`. Users of the same directory (by its
/// canonical path) share one while any of them holds it; once the last holder (the host's HTTP
/// routes) drops it, the next use opens `bot-api.json` again.
pub fn service(data_dir: &Path) -> Arc<BotApiService> {
    static SERVICES: OnceLock<Mutex<HashMap<PathBuf, std::sync::Weak<BotApiService>>>> =
        OnceLock::new();
    let key = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
    let mut services = SERVICES
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    services.retain(|_, held| held.strong_count() > 0);
    if let Some(held) = services.get(&key).and_then(std::sync::Weak::upgrade) {
        return held;
    }
    let clock: ClockFn = Arc::new(now_ms);
    let opened = Arc::new(BotApiService {
        store: BotApiKeyStore::open(data_dir, clock.clone()),
        ips: IpLimiter::new(clock),
        waits: LongWaits::default(),
    });
    services.insert(key, Arc::downgrade(&opened));
    opened
}

/// What the stamp of an API thread says now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StampCheck {
    /// Not an API thread, or its stamp still holds.
    Holds,
    Refused(StampRefusal),
    /// The key store is unreadable: refused, fail closed.
    Unavailable,
}

/// [check_stamp] on a card, against the host's current key.
pub fn check_card(store: &BotApiKeyStore, card: &ThreadCard) -> StampCheck {
    let Some(stamp) = &card.bot_api_origin else {
        return StampCheck::Holds;
    };
    let Some(bot) = &card.bot_id else {
        return StampCheck::Refused(StampRefusal::KeyRevoked);
    };
    match store.current(bot) {
        Err(_) => StampCheck::Unavailable,
        Ok(current) => match check_stamp(stamp, current.as_ref()) {
            Ok(()) => StampCheck::Holds,
            Err(refusal) => StampCheck::Refused(refusal),
        },
    }
}

/// Check point 3 (a run's start and its send): why a run of `card` may not start. An API thread
/// whose key or owner grant was withdrawn while its input waited never runs.
pub fn run_refusal(data_dir: &Path, card: &ThreadCard) -> Option<String> {
    card.bot_api_origin.as_ref()?;
    match check_card(&service(data_dir).store, card) {
        StampCheck::Holds => None,
        StampCheck::Refused(refusal) => Some(refusal.run_message().to_owned()),
        StampCheck::Unavailable => {
            Some("This API turn did not run: the bot API key store could not be read.".to_owned())
        }
    }
}

/// Runs one Settings op (`ClientFrame::BotApi`) on `store`; `owner` names who grants new keys.
pub fn apply_op(
    store: &BotApiKeyStore,
    op: BotApiOp,
    owner: &str,
) -> Result<BotApiResult, BotApiStoreError> {
    Ok(match op {
        BotApiOp::Status { bot_id } => BotApiResult::Status {
            status: store.status(&bot_id)?,
        },
        BotApiOp::ListAttempts { bot_id } => BotApiResult::Attempts {
            attempts: store.attempts(&bot_id)?,
            bot_id,
        },
        BotApiOp::Enable { bot_id } => {
            let (status, key) = store.enable(&bot_id, owner)?;
            BotApiResult::KeyIssued { status, key }
        }
        BotApiOp::RotateKey { bot_id } => {
            let (status, key) = store.rotate_key(&bot_id, owner)?;
            BotApiResult::KeyIssued { status, key }
        }
        BotApiOp::Disable { bot_id } => BotApiResult::Status {
            status: store.disable(&bot_id)?,
        },
        BotApiOp::SetActsAsOwner {
            bot_id,
            acts_as_owner,
        } => BotApiResult::Status {
            status: store.set_acts_as_owner(&bot_id, acts_as_owner)?,
        },
    })
}

#[cfg(test)]
#[path = "bot_api_tests.rs"]
mod tests;
