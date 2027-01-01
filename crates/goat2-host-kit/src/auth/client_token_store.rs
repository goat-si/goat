//! Disk-backed persistence, locking, atomic `0600` writes, and constant-time verification
//! for [`ClientTokenStore`].

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Utc};
use rand::RngCore;
use ring::hmac;
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{
    ASIDE_CONNECTION_KIND, CLIENT_TOKEN_ENTROPY_BYTES, CLIENT_TOKEN_HMAC_DOMAIN,
    CLIENT_TOKEN_PREFIX, CLIENT_TOKEN_SALT_BYTES, CLIENT_TOKENS_FILE, CLIENT_TOKENS_LOCK_FILE,
    CLIENT_TOKENS_STORE_VERSION, ClientTokenError, ClientTokenGrant, ClientTokenMode,
    ClientTokenSummary, CreateClientTokenRequest, CreatedClientToken,
    DEFAULT_CLIENT_TOKEN_TTL_SECS, MARK_USED_INTERVAL_MS, MAX_CLIENT_TOKEN_TTL_SECS,
    MAX_CLIENT_TOKENS, MAX_RAW_TOKEN_LEN, resolve_mode_and_scopes, validate_label,
};

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ClientTokensFile {
    pub(super) version: u32,
    pub(super) tokens: Vec<StoredClientToken>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct StoredClientToken {
    pub(super) id: String,
    pub(super) label: String,
    pub(super) mode: ClientTokenMode,
    /// What the token is for when its mode does not say it. An unknown one is kept as it is, also when it is no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) kind: Option<serde_json::Value>,
    pub(super) scopes: Vec<String>,
    pub(super) salt: String,
    pub(super) token_hash: String,
    pub(super) created_at: String,
    #[serde(default)]
    pub(super) expires_at: Option<String>,
    #[serde(default)]
    pub(super) last_used_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) revoked_at: Option<String>,
    /// The key that ends when this one is used first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) replaces: Option<serde_json::Value>,
    /// The Aside account a key of Aside was made for. Like the kind, it is kept as it is when it is no text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) account: Option<serde_json::Value>,
}

impl StoredClientToken {
    fn is_aside(&self) -> bool {
        self.kind
            .as_ref()
            .is_some_and(|kind| kind == ASIDE_CONNECTION_KIND)
    }

    fn is_unused_aside(&self) -> bool {
        self.is_aside() && self.last_used_at.is_none()
    }

    fn account(&self) -> Option<&str> {
        self.account.as_ref()?.as_str()
    }

    fn is_of(&self, account: Option<&str>) -> bool {
        self.is_aside() && self.account() == account
    }

    fn is_for(&self, raw_token: &str) -> bool {
        URL_SAFE_NO_PAD
            .decode(&self.salt)
            .is_ok_and(|salt| verify_token_hash(&salt, raw_token, &self.token_hash))
    }

    fn mode(&self) -> ClientTokenMode {
        match &self.kind {
            None => self.mode,
            Some(kind) if kind == ASIDE_CONNECTION_KIND => ClientTokenMode::AsideConnection,
            Some(_) => ClientTokenMode::Unknown,
        }
    }

    /// The scopes count only for a token without a kind.
    fn scopes(&self) -> Vec<String> {
        let own = self.kind.is_none().then(|| self.scopes.clone());
        own.unwrap_or_default()
    }

    fn to_summary(&self) -> ClientTokenSummary {
        ClientTokenSummary {
            id: self.id.clone(),
            label: self.label.clone(),
            mode: self.mode(),
            scopes: self.scopes(),
            created_at: self.created_at.clone(),
            expires_at: self.expires_at.clone(),
            last_used_at: self.last_used_at.clone(),
            revoked_at: self.revoked_at.clone(),
            account: self.account().map(str::to_owned),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct FileStamp {
    pub(super) modified: Option<SystemTime>,
    pub(super) len: u64,
    #[cfg(unix)]
    pub(super) ino: u64,
    #[cfg(unix)]
    pub(super) dev: u64,
    #[cfg(unix)]
    pub(super) ctime: i64,
    #[cfg(unix)]
    pub(super) ctime_nsec: i64,
    #[cfg(unix)]
    pub(super) mtime_nsec: i64,
}

#[derive(Default)]
struct CachedTokens {
    stamp: Option<FileStamp>,
    tokens: Vec<StoredClientToken>,
}

struct ClientTokenStoreInner {
    data_dir: PathBuf,
    tokens_path: PathBuf,
    lock_path: PathBuf,
    write_mutex: Mutex<()>,
    cache: Mutex<CachedTokens>,
    last_used_writes: Mutex<HashMap<String, Instant>>,
    /// The Aside accounts whose key was refused, and when, each until one of the same account works.
    refused_aside: Mutex<BTreeMap<Option<String>, Instant>>,
    /// When a full token last acted for a turn of an Aside provider.
    full_token_turns: Mutex<HashMap<String, Instant>>,
}

/// Thread-safe, disk-backed store for external MCP client bearer tokens.
#[derive(Clone)]
pub struct ClientTokenStore {
    inner: Arc<ClientTokenStoreInner>,
}

impl fmt::Debug for ClientTokenStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientTokenStore")
            .field("tokens_path", &self.inner.tokens_path)
            .finish()
    }
}

impl ClientTokenStore {
    /// Open a client token store rooted at `data_dir` (`<data_dir>/client-tokens.json`).
    pub fn new(data_dir: impl Into<PathBuf>) -> Self {
        let data_dir = data_dir.into();
        let tokens_path = data_dir.join(CLIENT_TOKENS_FILE);
        let lock_path = data_dir.join(CLIENT_TOKENS_LOCK_FILE);
        Self {
            inner: Arc::new(ClientTokenStoreInner {
                data_dir,
                tokens_path,
                lock_path,
                write_mutex: Mutex::new(()),
                cache: Mutex::new(CachedTokens::default()),
                last_used_writes: Mutex::new(HashMap::new()),
                refused_aside: Mutex::default(),
                full_token_turns: Mutex::default(),
            }),
        }
    }

    /// Data directory containing the store file and lock file.
    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    /// Full path to `<data_dir>/client-tokens.json`.
    pub fn tokens_path(&self) -> &Path {
        &self.inner.tokens_path
    }

    /// Create and persist a new client token, returning the raw bearer token once.
    pub fn create(
        &self,
        req: CreateClientTokenRequest,
    ) -> Result<CreatedClientToken, ClientTokenError> {
        self.create_for(req, None)
    }

    /// A key for the entry of one Aside account. Aside keeps its MCP servers for each account, so a key touches only
    /// others of the same one.
    pub fn create_aside_key(
        &self,
        account: Option<&str>,
    ) -> Result<CreatedClientToken, ClientTokenError> {
        let request = CreateClientTokenRequest {
            label: "Aside".to_owned(),
            mode: Some(ClientTokenMode::AsideConnection),
            scopes: None,
            ttl_secs: None,
        };
        self.create_for(request, account)
    }

    fn create_for(
        &self,
        req: CreateClientTokenRequest,
        account: Option<&str>,
    ) -> Result<CreatedClientToken, ClientTokenError> {
        let label = validate_label(&req.label)?;
        let (mode, scopes) = resolve_mode_and_scopes(req.mode, req.scopes.as_deref())?;
        let ttl_secs = req.ttl_secs.unwrap_or(DEFAULT_CLIENT_TOKEN_TTL_SECS);
        if ttl_secs == 0 || ttl_secs > MAX_CLIENT_TOKEN_TTL_SECS {
            return Err(ClientTokenError::InvalidTtl(format!(
                "ttl_secs must be between 1 and {MAX_CLIENT_TOKEN_TTL_SECS}"
            )));
        }
        let ttl_secs_i64 = i64::try_from(ttl_secs).map_err(|_| {
            ClientTokenError::InvalidTtl("ttl_secs exceeds supported range".to_owned())
        })?;

        let _write_guard = self
            .inner
            .write_mutex
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let _file_lock = self.acquire_file_lock()?;

        let mut store_file = match read_tokens_file_from_disk(&self.inner.tokens_path)? {
            Some((file, _)) => file,
            None => ClientTokensFile {
                version: CLIENT_TOKENS_STORE_VERSION,
                tokens: Vec::new(),
            },
        };

        let now = Utc::now();
        let is_aside = mode == ClientTokenMode::AsideConnection;
        if is_aside {
            // At most one of an account waits for its first use.
            for record in &mut store_file.tokens {
                if record.is_of(account) && record.is_unused_aside() && record.revoked_at.is_none()
                {
                    record.revoked_at = Some(format_rfc3339(now));
                }
            }
        }
        let active_count = store_file
            .tokens
            .iter()
            .filter(|record| is_record_active(record, now))
            .count();
        if active_count >= MAX_CLIENT_TOKENS {
            return Err(ClientTokenError::LimitExceeded(MAX_CLIENT_TOKENS));
        }

        let mut entropy = [0u8; CLIENT_TOKEN_ENTROPY_BYTES];
        rand::rng().fill_bytes(&mut entropy);
        let raw_token = format!("{CLIENT_TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(entropy));

        let mut salt_bytes = [0u8; CLIENT_TOKEN_SALT_BYTES];
        rand::rng().fill_bytes(&mut salt_bytes);
        let salt = URL_SAFE_NO_PAD.encode(salt_bytes);
        let token_hash = hash_token(&salt_bytes, &raw_token);

        let created_at = format_rfc3339(now);
        let expires_at = Some(format_rfc3339(
            now + chrono::Duration::seconds(ttl_secs_i64),
        ));

        let replaces = is_aside
            .then(|| ending_aside_key(&store_file.tokens, account, now))
            .flatten();
        let record = StoredClientToken {
            id: uuid::Uuid::new_v4().to_string(),
            label,
            mode: if is_aside {
                ClientTokenMode::ReadOnly
            } else {
                mode
            },
            kind: is_aside.then(|| ASIDE_CONNECTION_KIND.into()),
            scopes,
            salt,
            token_hash,
            created_at,
            expires_at,
            last_used_at: None,
            revoked_at: None,
            replaces: replaces.map(Into::into),
            account: account.map(Into::into),
        };
        let summary = record.to_summary();
        store_file.tokens.push(record);

        let stamp = write_tokens_file_atomic(&self.inner.tokens_path, &store_file)?;
        self.update_cache(stamp, store_file.tokens);

        Ok(CreatedClientToken {
            summary,
            token: raw_token,
        })
    }

    /// Verify a presented bearer token in constant time against every stored record.
    ///
    /// Returns `None` on malformed tokens, missing/unreadable/insecure store files, unknown
    /// tokens, revoked tokens, or expired tokens.
    pub fn verify(&self, raw_token: &str) -> Option<ClientTokenGrant> {
        if !raw_token.starts_with(CLIENT_TOKEN_PREFIX) || raw_token.len() > MAX_RAW_TOKEN_LEN {
            return None;
        }

        let tokens = match self.load_cached_tokens() {
            Ok(Some(tokens)) => tokens,
            Ok(None) | Err(_) => return None,
        };

        let now = Utc::now();
        let mut matched: Option<ClientTokenGrant> = None;

        // Scan every record without short-circuiting so record index, revocation, and expiry
        // do not leak through timing side channels.
        for record in &tokens {
            let (salt_ok, salt_bytes) = match URL_SAFE_NO_PAD.decode(&record.salt) {
                Ok(bytes) => (true, bytes),
                Err(_) => (false, vec![0u8; CLIENT_TOKEN_SALT_BYTES]),
            };
            let hash_matches = verify_token_hash(&salt_bytes, raw_token, &record.token_hash);
            let active = is_record_active(record, now);

            let is_known = record.mode() != ClientTokenMode::Unknown;
            if salt_ok && hash_matches && active && is_known && matched.is_none() {
                matched = Some(ClientTokenGrant {
                    token_id: record.id.clone(),
                    label: record.label.clone(),
                    mode: record.mode(),
                    scopes: record.scopes(),
                });
            }
        }

        matched
    }

    /// The keys Aside may sign in with, newest first.
    pub fn aside_keys(&self) -> Vec<ClientTokenSummary> {
        let mut keys = self.list().unwrap_or_default();
        keys.retain(|key| key.mode == ClientTokenMode::AsideConnection);
        keys
    }

    /// Whether Aside signed in lately with a key of this account that still counts.
    pub fn is_aside_key_in_use(&self, account: Option<&str>) -> bool {
        let now = Utc::now();
        let keys = self.aside_keys();
        let mut keys = keys.iter().filter(|key| key.account.as_deref() == account);
        keys.any(|key| {
            let used = key
                .last_used_at
                .as_deref()
                .map(DateTime::parse_from_rfc3339);
            let Some(Ok(used)) = used else { return false };
            let age = now - used.with_timezone(&Utc);
            (chrono::Duration::minutes(-1)..ASIDE_KEY_IN_USE).contains(&age)
        })
    }

    /// Whether the key Aside uses for this account ends soon.
    pub fn is_aside_key_ending(&self, account: Option<&str>) -> bool {
        let tokens = self.load_cached_tokens().ok().flatten();
        tokens.is_some_and(|tokens| ending_aside_key(&tokens, account, Utc::now()).is_some())
    }

    /// Verifies a token of a program that signs in and saves the use.
    pub fn sign_in(&self, raw_token: &str) -> Option<ClientTokenGrant> {
        let mut grant = self.verify(raw_token);
        if let Some(found) = &grant {
            self.mark_used(&found.token_id);
            // The person may have cancelled a new key just before its first use.
            if found.is_aside_connection() && !self.is_active(&found.token_id) {
                grant = None;
            }
        }
        self.note_aside_sign_in(raw_token, grant.as_ref());
        grant
    }

    /// Notes that raw_token was let in or refused. Only a key that was made for Aside counts.
    fn note_aside_sign_in(&self, raw_token: &str, grant: Option<&ClientTokenGrant>) {
        if grant.is_some_and(|grant| !grant.is_aside_connection()) {
            return;
        }
        let Ok(Some(tokens)) = self.load_cached_tokens() else {
            return;
        };
        let mut aside = tokens.iter().filter(|record| record.is_aside());
        let Some(known) = aside.find(|record| record.is_for(raw_token)) else {
            return;
        };
        if grant.is_none() {
            return self.note_refused(&tokens, known);
        }
        let refused = self.inner.refused_aside.lock();
        let account = known.account().map(str::to_owned);
        refused.unwrap_or_else(|p| p.into_inner()).remove(&account);
    }

    /// Notes that the key in Aside's entry no longer counts.
    fn note_refused(&self, tokens: &[StoredClientToken], known: &StoredClientToken) {
        // An older entry, or a task that still runs in Aside, may bring the key from before again and again.
        let now = Utc::now();
        // A new key is always saved last. The clock does not tell which one is newer.
        let mut newer = tokens.iter().skip_while(|key| key.id != known.id).skip(1);
        if newer.any(|key| {
            key.is_of(known.account()) && key.last_used_at.is_some() && is_record_active(key, now)
        }) {
            return;
        }
        tracing::info!(token_id = %known.id, "the key in Aside's entry no longer counts");
        let refused = self.inner.refused_aside.lock();
        let account = known.account().map(str::to_owned);
        let mut refused = refused.unwrap_or_else(|p| p.into_inner());
        refused.insert(account, Instant::now());
    }

    /// Notes that Aside's entry works with a full token, which names no account. The provider of the turn is known.
    pub fn note_full_token_turn(&self, provider: &str) {
        let turns = self.inner.full_token_turns.lock();
        let mut turns = turns.unwrap_or_else(|p| p.into_inner());
        turns.insert(provider.to_owned(), Instant::now());
    }

    /// Forgets that a key of this account was refused when a full token worked for its provider since.
    pub fn forget_refused(&self, account: Option<&str>, provider: &str) {
        let turns = self.inner.full_token_turns.lock();
        let worked = (turns.unwrap_or_else(|p| p.into_inner()).get(provider)).copied();
        let account = account.map(str::to_owned);
        let refused = self.inner.refused_aside.lock();
        let mut refused = refused.unwrap_or_else(|p| p.into_inner());
        if worked > refused.get(&account).copied() {
            refused.remove(&account);
        }
    }

    /// Whether the key in the entry of this account ended or was revoked, as far as this host saw it.
    pub fn is_aside_key_refused(&self, account: Option<&str>) -> bool {
        let refused = self.inner.refused_aside.lock();
        let refused = refused.unwrap_or_else(|p| p.into_inner());
        refused.contains_key(&account.map(str::to_owned))
    }

    /// Returns `true` if `token_id` exists in the store and is neither revoked nor expired.
    pub fn is_active(&self, token_id: &str) -> bool {
        let tokens = match self.load_cached_tokens() {
            Ok(Some(tokens)) => tokens,
            Ok(None) | Err(_) => return false,
        };
        let now = Utc::now();
        tokens
            .iter()
            .any(|record| record.id == token_id && is_record_active(record, now))
    }

    /// Record `lastUsedAt` for `token_id`, throttled to at most once every [`MARK_USED_INTERVAL_MS`].
    ///
    /// Errors are non-fatal so request handling is never disrupted by a metadata update failure.
    pub fn mark_used(&self, token_id: &str) {
        self.mark_used_at(token_id, Instant::now());
    }

    pub(super) fn mark_used_at(&self, token_id: &str, now_instant: Instant) {
        let throttle = Duration::from_millis(MARK_USED_INTERVAL_MS);
        {
            let writes = self
                .inner
                .last_used_writes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(&last_write) = writes.get(token_id)
                && now_instant.saturating_duration_since(last_write) < throttle
            {
                return;
            }
        }

        let _write_guard = self
            .inner
            .write_mutex
            .lock()
            .unwrap_or_else(|p| p.into_inner());

        // Re-check after acquiring the write lock to avoid redundant writes under concurrency.
        {
            let writes = self
                .inner
                .last_used_writes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            if let Some(&last_write) = writes.get(token_id)
                && now_instant.saturating_duration_since(last_write) < throttle
            {
                return;
            }
        }

        if !matches!(inspect_tokens_file(&self.inner.tokens_path), Ok(Some(_))) {
            return;
        }

        let Ok(_file_lock) = self.acquire_file_lock() else {
            return;
        };

        let Ok(Some((mut store_file, _))) = read_tokens_file_from_disk(&self.inner.tokens_path)
        else {
            return;
        };

        let now = Utc::now();
        let Some(record) = store_file
            .tokens
            .iter_mut()
            .find(|r| r.id == token_id && is_record_active(r, now))
        else {
            return;
        };

        record.last_used_at = Some(format_rfc3339(now));
        if let Some(replaced) = record.replaces.take()
            && let Some(old) = (store_file.tokens.iter_mut())
                .find(|old| old.is_aside() && replaced == old.id.as_str())
        {
            old.revoked_at.get_or_insert_with(|| format_rfc3339(now));
        }

        if let Ok(stamp) = write_tokens_file_atomic(&self.inner.tokens_path, &store_file) {
            self.update_cache(stamp, store_file.tokens);
            let mut writes = self
                .inner
                .last_used_writes
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            writes.insert(token_id.to_owned(), now_instant);
        }
    }

    /// List all currently active (non-revoked, non-expired) client tokens, newest first.
    pub fn list(&self) -> Result<Vec<ClientTokenSummary>, ClientTokenError> {
        let Some(tokens) = self.load_cached_tokens()? else {
            return Ok(Vec::new());
        };
        let now = Utc::now();
        let mut summaries: Vec<ClientTokenSummary> = tokens
            .iter()
            .rev() // The last one saved is the newest, also of two made in one millisecond.
            .filter(|record| is_record_active(record, now))
            .map(StoredClientToken::to_summary)
            .collect();
        summaries.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(summaries)
    }

    /// Revoke an active client token by `id`. Returns `Ok(true)` if an active token was revoked,
    /// or `Ok(false)` if the store file is absent or no active token matches `id`.
    pub fn revoke(&self, id: &str) -> Result<bool, ClientTokenError> {
        self.revoke_when(id, |_| true)
    }

    /// Revokes a key made for Aside only when nobody signed in with it yet. [Self::sign_in] saves that first use under the same
    /// locks, so one of the two comes first.
    pub fn cancel_aside_key(&self, id: &str) -> Result<bool, ClientTokenError> {
        self.revoke_when(id, StoredClientToken::is_unused_aside)
    }

    fn revoke_when(
        &self,
        id: &str,
        may: impl Fn(&StoredClientToken) -> bool,
    ) -> Result<bool, ClientTokenError> {
        let _write_guard = self
            .inner
            .write_mutex
            .lock()
            .unwrap_or_else(|p| p.into_inner());

        match fs::symlink_metadata(&self.inner.tokens_path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(ClientTokenError::Io(e)),
            Ok(meta) => validate_file_metadata(&meta, &self.inner.tokens_path)?,
        }

        let _file_lock = self.acquire_file_lock()?;
        let Some((mut store_file, _)) = read_tokens_file_from_disk(&self.inner.tokens_path)? else {
            return Ok(false);
        };

        let now = Utc::now();
        let Some(record) = store_file
            .tokens
            .iter_mut()
            .find(|r| r.id == id && is_record_active(r, now) && may(r))
        else {
            return Ok(false);
        };

        record.revoked_at = Some(format_rfc3339(now));
        let revoked = record.clone();
        let stamp = write_tokens_file_atomic(&self.inner.tokens_path, &store_file)?;
        if revoked.is_aside() && revoked.last_used_at.is_some() {
            // Aside's entry still has it, and the person should not have to wait until Aside tries it.
            self.note_refused(&store_file.tokens, &revoked);
        }
        self.update_cache(stamp, store_file.tokens);

        let mut writes = self
            .inner
            .last_used_writes
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        writes.remove(id);

        Ok(true)
    }

    fn load_cached_tokens(&self) -> Result<Option<Vec<StoredClientToken>>, ClientTokenError> {
        let stamp = match inspect_tokens_file(&self.inner.tokens_path) {
            Ok(Some(stamp)) => stamp,
            Ok(None) => {
                self.clear_cache();
                return Ok(None);
            }
            Err(err) => {
                self.clear_cache();
                return Err(err);
            }
        };

        {
            let cache = self.inner.cache.lock().unwrap_or_else(|p| p.into_inner());
            if cache.stamp.as_ref() == Some(&stamp) {
                return Ok(Some(cache.tokens.clone()));
            }
        }

        match read_tokens_file_from_disk(&self.inner.tokens_path) {
            Ok(Some((file, loaded_stamp))) => {
                self.update_cache(loaded_stamp, file.tokens.clone());
                Ok(Some(file.tokens))
            }
            Ok(None) => {
                self.clear_cache();
                Ok(None)
            }
            Err(err) => {
                self.clear_cache();
                Err(err)
            }
        }
    }

    fn update_cache(&self, stamp: FileStamp, tokens: Vec<StoredClientToken>) {
        let mut cache = self.inner.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.stamp = Some(stamp);
        cache.tokens = tokens;
    }

    fn clear_cache(&self) {
        let mut cache = self.inner.cache.lock().unwrap_or_else(|p| p.into_inner());
        cache.stamp = None;
        cache.tokens.clear();
    }

    fn acquire_file_lock(&self) -> Result<File, ClientTokenError> {
        fs::create_dir_all(&self.inner.data_dir)?;

        if let Ok(meta) = fs::symlink_metadata(&self.inner.lock_path)
            && meta.file_type().is_symlink()
        {
            return Err(ClientTokenError::Security(format!(
                "{} must not be a symlink",
                self.inner.lock_path.display()
            )));
        }

        let mut opts = OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
            opts.custom_flags(libc::O_NOFOLLOW);
        }
        let file = opts.open(&self.inner.lock_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = file.set_permissions(fs::Permissions::from_mode(0o600));
        }
        let fd_meta = file.metadata()?;
        validate_file_metadata(&fd_meta, &self.inner.lock_path)?;
        file.lock()?;
        Ok(file)
    }
}

fn format_rfc3339(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// A key made for Aside ends when Aside does not use it in this time.
const UNUSED_ASIDE_KEY_TTL: chrono::Duration = chrono::Duration::minutes(10);

/// How long a sign-in shows that Aside has an entry. After that a person who removed the entry can connect again.
const ASIDE_KEY_IN_USE: chrono::Duration = chrono::Duration::minutes(10);

/// How long before its end a key of Aside gets a new one.
const ASIDE_KEY_RENEWAL: chrono::Duration = chrono::Duration::days(14);

/// The key Aside used last for this account, when it ends soon.
fn ending_aside_key(
    tokens: &[StoredClientToken],
    account: Option<&str>,
    now: DateTime<Utc>,
) -> Option<String> {
    let used = tokens.iter().filter(|key| {
        key.is_of(account) && key.last_used_at.is_some() && is_record_active(key, now)
    });
    let last = used.max_by(|a, b| a.last_used_at.cmp(&b.last_used_at))?;
    let ends = DateTime::parse_from_rfc3339(last.expires_at.as_deref()?).ok()?;
    (ends.with_timezone(&Utc) - ASIDE_KEY_RENEWAL <= now).then(|| last.id.clone())
}

fn is_record_active(record: &StoredClientToken, now: DateTime<Utc>) -> bool {
    if record.revoked_at.is_some() {
        return false;
    }
    // The person never added it to Aside.
    if record.is_unused_aside() {
        let made = DateTime::parse_from_rfc3339(&record.created_at);
        let age = made.map(|made| now - made.with_timezone(&Utc));
        // A clock that was set back must not keep it longer. A small step back is normal.
        let counts = chrono::Duration::minutes(-1)..UNUSED_ASIDE_KEY_TTL;
        if !age.is_ok_and(|age| counts.contains(&age)) {
            return false;
        }
    }
    if let Some(expires_at) = &record.expires_at {
        let Ok(parsed) = DateTime::parse_from_rfc3339(expires_at) else {
            return false;
        };
        if parsed.with_timezone(&Utc) <= now {
            return false;
        }
    }
    true
}

fn hash_token(salt_bytes: &[u8], raw_token: &str) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, salt_bytes);
    let mut ctx = hmac::Context::with_key(&key);
    ctx.update(CLIENT_TOKEN_HMAC_DOMAIN);
    ctx.update(raw_token.as_bytes());
    let digest = ctx.sign();
    encode_hex(digest.as_ref())
}

fn verify_token_hash(salt_bytes: &[u8], raw_token: &str, stored_hex: &str) -> bool {
    let (hex_ok, stored_digest) = match decode_hex_32(stored_hex) {
        Some(bytes) => (true, bytes),
        None => (false, [0u8; 32]),
    };
    let key = hmac::Key::new(hmac::HMAC_SHA256, salt_bytes);
    let mut msg = Zeroizing::new(Vec::with_capacity(
        CLIENT_TOKEN_HMAC_DOMAIN.len() + raw_token.len(),
    ));
    msg.extend_from_slice(CLIENT_TOKEN_HMAC_DOMAIN);
    msg.extend_from_slice(raw_token.as_bytes());
    let mac_ok = hmac::verify(&key, &msg, &stored_digest).is_ok();
    hex_ok && mac_ok
}

fn decode_hex_32(hex: &str) -> Option<[u8; 32]> {
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (idx, chunk) in bytes.chunks_exact(2).enumerate() {
        let hi = decode_hex_nibble(chunk[0])?;
        let lo = decode_hex_nibble(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Some(out)
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn file_stamp(meta: &fs::Metadata) -> FileStamp {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        FileStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
            ino: meta.ino(),
            dev: meta.dev(),
            ctime: meta.ctime(),
            ctime_nsec: meta.ctime_nsec(),
            mtime_nsec: meta.mtime_nsec(),
        }
    }
    #[cfg(not(unix))]
    {
        FileStamp {
            modified: meta.modified().ok(),
            len: meta.len(),
        }
    }
}

fn validate_file_metadata(meta: &fs::Metadata, path: &Path) -> Result<(), ClientTokenError> {
    if meta.file_type().is_symlink() {
        return Err(ClientTokenError::Security(format!(
            "{} must not be a symlink",
            path.display()
        )));
    }
    if !meta.is_file() {
        return Err(ClientTokenError::Security(format!(
            "{} must be a regular file",
            path.display()
        )));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.uid() != me {
            return Err(ClientTokenError::Security(format!(
                "{} must be owned by the current user",
                path.display()
            )));
        }
        let mode = meta.permissions().mode() & 0o777;
        if mode & 0o077 != 0 {
            return Err(ClientTokenError::Security(format!(
                "{} has unsafe permissions {:04o}; expected 0600 or stricter",
                path.display(),
                mode
            )));
        }
    }
    Ok(())
}

pub(super) fn inspect_tokens_file(path: &Path) -> Result<Option<FileStamp>, ClientTokenError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ClientTokenError::Io(e)),
    };
    validate_file_metadata(&meta, path)?;
    Ok(Some(file_stamp(&meta)))
}

fn read_tokens_file_from_disk(
    path: &Path,
) -> Result<Option<(ClientTokensFile, FileStamp)>, ClientTokenError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ClientTokenError::Io(e)),
    };
    validate_file_metadata(&meta, path)?;

    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW);
    }

    let mut file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ClientTokenError::Io(e)),
    };
    let fd_meta = file.metadata()?;
    validate_file_metadata(&fd_meta, path)?;

    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let parsed: ClientTokensFile = serde_json::from_slice(&buf)?;
    if parsed.version != CLIENT_TOKENS_STORE_VERSION {
        return Err(ClientTokenError::Security(format!(
            "unsupported client tokens store version {}",
            parsed.version
        )));
    }
    Ok(Some((parsed, file_stamp(&fd_meta))))
}

fn create_private_staging_dir(target_path: &Path) -> Result<PathBuf, ClientTokenError> {
    let parent = target_path.parent().ok_or_else(|| {
        ClientTokenError::Io(io::Error::other("client-tokens.json has no parent folder"))
    })?;
    let real_parent = fs::canonicalize(parent)?;
    let staging = real_parent.join(format!(".client-tokens-{}", uuid::Uuid::new_v4().simple()));

    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        fs::DirBuilder::new().mode(0o700).create(&staging)?;
        fs::set_permissions(&staging, fs::Permissions::from_mode(0o700))?;
    }
    #[cfg(not(unix))]
    fs::create_dir(&staging)?;

    if let Err(err) = crate::staging::make_staging_private(&staging) {
        let _ = fs::remove_dir(&staging);
        return Err(ClientTokenError::Io(err));
    }

    Ok(staging)
}

pub(super) fn write_tokens_file_atomic(
    path: &Path,
    store_file: &ClientTokensFile,
) -> Result<FileStamp, ClientTokenError> {
    let body = serde_json::to_vec_pretty(store_file)?;
    let staging = create_private_staging_dir(path)?;
    let tmp = staging.join(CLIENT_TOKENS_FILE);

    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write_res = opts.open(&tmp).and_then(|mut f| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(&body)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    });

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    let _ = fs::remove_dir(&staging);
    write_res?;

    let meta = fs::symlink_metadata(path)?;
    validate_file_metadata(&meta, path)?;
    Ok(file_stamp(&meta))
}

#[cfg(test)]
mod hmac_vector_tests {
    use super::{hash_token, verify_token_hash};

    #[test]
    fn hash_and_verify_match_rfc2104_hmac_sha256_vector() {
        let salt = b"0123456789abcdef";
        let token = "goat_mcp_known_answer_token_0123456789abcdef";
        let expected = "0e9fee70932ea702e072af370b39b2a2aa9ec9db663ab1c1c177a5e2910bc514";
        assert_eq!(hash_token(salt, token), expected);
        assert!(verify_token_hash(salt, token, expected));
        assert!(!verify_token_hash(salt, token, &expected.replace('0', "1")));
        assert!(!verify_token_hash(salt, "wrong", expected));
    }
}
