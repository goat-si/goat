//! Trusted entitlement keys: `parseEntitlementKeys` (`relaycmd.go:847-932`), which both the start-up flags and
//! the reload use, and the entitlement key store (`relaycmd_security.go:22-185`): lookups that never touch the
//! file system on the hot path, a reload when the file's content digest changes (catching same-second, same-size
//! atomic rotations) or on SIGHUP, prior keys kept when the new file is bad, and unknown-kid misses rate-limited to
//! one reload check a second so a flood of made-up kids cannot hammer the file system.

use std::collections::BTreeMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::identity::decode_key_32;
use sha2::{Digest, Sha256};

use super::LogSink;
use super::files::go_path_error;
use crate::Error;

/// `defaultKeyReloadInterval`.
pub const DEFAULT_KEY_RELOAD_INTERVAL: Duration = Duration::from_secs(2);
/// `minKeyStatInterval`: a known kid re-checks the file at most this often.
pub const MIN_KEY_STAT_INTERVAL: Duration = Duration::from_millis(250);
/// `unknownKeyReloadCooldown`: an unknown kid re-checks the file at most this often.
pub const UNKNOWN_KEY_RELOAD_COOLDOWN: Duration = Duration::from_secs(1);

/// Trusted Ed25519 entitlement public keys by kid.
pub type EntitlementKeys = BTreeMap<String, [u8; 32]>;

/// `bufio.Scanner`'s default token limit: a longer line fails the file.
const MAX_LINE: usize = 64 * 1024;

fn config(msg: String) -> Error {
    Error::Config(msg)
}

struct Collector {
    keys: EntitlementKeys,
}

impl Collector {
    /// `addKey`.
    fn add(&mut self, source: &str, kid: &str, pub_b64: &str) -> Result<(), Error> {
        let kid = kid.trim();
        let pub_b64 = pub_b64.trim();
        if kid.is_empty() || kid.len() > 128 {
            return Err(config(format!(
                "{source}: invalid kid {}",
                go_quote(kid.as_bytes())
            )));
        }
        // Go checks only the length of the decoded key (ed25519.PublicKey is 32 bytes); the point is checked
        // when a signature is verified.
        let Ok(key) = decode_key_32(pub_b64) else {
            return Err(config(format!(
                "{source}: kid {}: invalid Ed25519 public key",
                go_quote(kid.as_bytes())
            )));
        };
        if let Some(prev) = self.keys.get(kid)
            && *prev != key
        {
            return Err(config(format!(
                "{source}: duplicate kid {} with conflicting key",
                go_quote(kid.as_bytes())
            )));
        }
        self.keys.insert(kid.to_owned(), key);
        Ok(())
    }

    /// `parseLine`.
    fn line(&mut self, source: &str, line: &str) -> Result<(), Error> {
        let Some((kid, pub_b64)) = line.split_once('=') else {
            return Err(config(format!(
                "{source}: want kid=base64url, got {}",
                go_quote(line.as_bytes())
            )));
        };
        self.add(source, kid, pub_b64)
    }
}

/// A JSON object's member by name, as Go's `encoding/json` matches struct fields: the exact name, else any name
/// equal under Unicode case folding (the last such member wins, as Go decodes members in order).
fn member<'a>(
    obj: &'a serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Option<&'a serde_json::Value> {
    if let Some(v) = obj.get(name) {
        return Some(v);
    }
    obj.iter()
        .filter(|(k, _)| k.to_lowercase() == name.to_lowercase())
        .map(|(_, v)| v)
        .next_back()
}

/// A string member of a key entry; JSON null and a missing member read as empty, any other type fails the list
/// form (Go's unmarshal error), so the map form is tried.
fn string_member(
    obj: &serde_json::Map<String, serde_json::Value>,
    name: &str,
) -> Result<String, ()> {
    match member(obj, name) {
        None | Some(serde_json::Value::Null) => Ok(String::new()),
        Some(serde_json::Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(()),
    }
}

/// The `{"keys":[{"kid","pub"|"x"}]}` form, when the document is one with at least one key.
fn list_form(doc: &serde_json::Value) -> Option<Vec<(String, String)>> {
    let obj = doc.as_object()?;
    let keys = match member(obj, "keys") {
        None | Some(serde_json::Value::Null) => return None,
        Some(serde_json::Value::Array(a)) => a,
        Some(_) => return None,
    };
    let mut out = Vec::with_capacity(keys.len());
    for k in keys {
        let entry = match k {
            serde_json::Value::Object(o) => o,
            serde_json::Value::Null => {
                out.push((String::new(), String::new()));
                continue;
            }
            _ => return None,
        };
        // Go decodes all three into strings before it picks one, so a malformed `x` fails the list form even
        // beside a good `pub`.
        let kid = string_member(entry, "kid").ok()?;
        let public = string_member(entry, "pub").ok()?;
        let x = string_member(entry, "x").ok()?;
        out.push((kid, if public.is_empty() { x } else { public }));
    }
    if out.is_empty() { None } else { Some(out) }
}

/// `parseEntitlementKeys`: the keys of `--entitlement-keys-file` (a JSON key list or JWKS, a JSON object of kid
/// to key, or `kid=base64url` lines with `#` comments), then each `--entitlement-key kid=base64url`. A kid may
/// repeat only with the same key. A key file without keys is an error. Errors carry Go's text.
pub fn parse_entitlement_keys(
    flags: &[String],
    keys_file: Option<&Path>,
) -> Result<EntitlementKeys, Error> {
    read_entitlement_keys(flags, keys_file).map(|(keys, _)| keys)
}

/// [`parse_entitlement_keys`], with the SHA-256 digest of the very bytes the key file's keys came from (`None`
/// without a key file), so the key store's change check never pairs keys with another version of the file.
pub fn read_entitlement_keys(
    flags: &[String],
    keys_file: Option<&Path>,
) -> Result<(EntitlementKeys, Option<[u8; 32]>), Error> {
    match keys_file {
        None => Ok((parse_keys(flags, None)?, None)),
        Some(path) => {
            let raw = std::fs::read(path).map_err(|e| {
                config(format!(
                    "--entitlement-keys-file: {}",
                    go_path_error("open", path, &e)
                ))
            })?;
            let keys = parse_keys(flags, Some(&raw))?;
            Ok((keys, Some(Sha256::digest(&raw).into())))
        }
    }
}

/// `parseEntitlementKeys` over the key file's bytes, already read.
fn parse_keys(flags: &[String], keys_file: Option<&[u8]>) -> Result<EntitlementKeys, Error> {
    let mut c = Collector {
        keys: EntitlementKeys::new(),
    };
    if let Some(raw) = keys_file {
        const SOURCE: &str = "--entitlement-keys-file";
        let trimmed = raw.trim_ascii();
        if trimmed.first() == Some(&b'{') {
            let doc: Result<serde_json::Value, _> = serde_json::from_slice(trimmed);
            match doc.as_ref().ok().and_then(list_form) {
                Some(list) => {
                    for (kid, public) in list {
                        c.add(SOURCE, &kid, &public)?;
                    }
                }
                None => {
                    let map: BTreeMap<String, String> = serde_json::from_slice(trimmed)
                        .map_err(|e| config(format!("{SOURCE}: invalid JSON: {e}")))?;
                    for (kid, public) in &map {
                        c.add(SOURCE, kid, public)?;
                    }
                }
            }
        } else {
            for line in raw.split(|b| *b == b'\n') {
                if line.len() > MAX_LINE {
                    return Err(config(format!("{SOURCE}: bufio.Scanner: token too long")));
                }
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                let line = String::from_utf8_lossy(line);
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                c.line(SOURCE, line)?;
            }
        }
        if c.keys.is_empty() {
            return Err(config(
                "--entitlement-keys-file contains no keys".to_owned(),
            ));
        }
    }
    for entry in flags {
        c.line("--entitlement-key", entry)?;
    }
    Ok(c.keys)
}

/// `entitlementKeyStore`.
pub struct EntitlementKeyStore {
    static_flags: Vec<String>,
    keys_file: Option<PathBuf>,
    log: Option<LogSink>,
    unknown_cooldown: Duration,
    keys: RwLock<Arc<EntitlementKeys>>,
    /// Nanoseconds since [`EntitlementKeyStore::epoch`] of the last file check, and of the last check an
    /// unknown kid started.
    epoch: Instant,
    last_stat: AtomicI64,
    last_unknown_reload: AtomicI64,
    /// How many times the file was checked (`statCalls`, observability for the rate-limit test).
    stat_calls: AtomicU64,
    /// The digest of the file the keys came from, when known.
    digest: Mutex<Option<[u8; 32]>>,
}

impl std::fmt::Debug for EntitlementKeyStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EntitlementKeyStore")
            .field("keys_file", &self.keys_file)
            .field("kids", &self.snapshot().keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl EntitlementKeyStore {
    /// `newEntitlementKeyStore`: `initial` and `initial_digest` are what [`read_entitlement_keys`] read at start
    /// (Go hashes the file again here, which can pair the keys with a newer file; this takes the digest of the bytes
    /// the keys came from), so an unchanged file is not parsed again and a changed one always is.
    pub fn new(
        flags: &[String],
        keys_file: Option<PathBuf>,
        initial: EntitlementKeys,
        initial_digest: Option<[u8; 32]>,
        log: Option<LogSink>,
    ) -> Arc<Self> {
        let digest = initial_digest;
        let s = EntitlementKeyStore {
            static_flags: flags.to_vec(),
            keys_file,
            log,
            unknown_cooldown: UNKNOWN_KEY_RELOAD_COOLDOWN,
            keys: RwLock::new(Arc::new(initial)),
            epoch: Instant::now(),
            last_stat: AtomicI64::new(0),
            last_unknown_reload: AtomicI64::new(0),
            stat_calls: AtomicU64::new(0),
            digest: Mutex::new(digest),
        };
        s.last_stat.store(s.now_nanos(), Ordering::Relaxed);
        Arc::new(s)
    }

    fn now_nanos(&self) -> i64 {
        i64::try_from(self.epoch.elapsed().as_nanos()).unwrap_or(i64::MAX)
    }

    fn snapshot(&self) -> Arc<EntitlementKeys> {
        match self.keys.read() {
            Ok(k) => Arc::clone(&k),
            Err(poisoned) => Arc::clone(&poisoned.into_inner()),
        }
    }

    fn store(&self, keys: EntitlementKeys) {
        let keys = Arc::new(keys);
        match self.keys.write() {
            Ok(mut k) => *k = keys,
            Err(poisoned) => *poisoned.into_inner() = keys,
        }
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.log {
            log(line);
        }
    }

    /// How many times the file was checked so far.
    pub fn stat_calls(&self) -> u64 {
        self.stat_calls.load(Ordering::Relaxed)
    }

    /// The kids trusted now.
    pub fn kids(&self) -> Vec<String> {
        self.snapshot().keys().cloned().collect()
    }

    /// `Lookup`: the key of `kid`. A known kid checks the file at most every [`MIN_KEY_STAT_INTERVAL`] and an
    /// unknown one at most every [`UNKNOWN_KEY_RELOAD_COOLDOWN`]; between checks nothing but memory is read.
    pub fn lookup(&self, kid: &str) -> Option<[u8; 32]> {
        let keys = self.snapshot();
        if let Some(key) = keys.get(kid) {
            if self.keys_file.is_some() {
                let now = self.now_nanos();
                let prev = self.last_stat.load(Ordering::Relaxed);
                if now - prev >= MIN_KEY_STAT_INTERVAL.as_nanos() as i64
                    && self
                        .last_stat
                        .compare_exchange(prev, now, Ordering::AcqRel, Ordering::Relaxed)
                        .is_ok()
                {
                    self.check_and_reload();
                    return self.snapshot().get(kid).copied();
                }
            }
            return Some(*key);
        }
        if self.keys_file.is_some() {
            let now = self.now_nanos();
            let prev = self.last_unknown_reload.load(Ordering::Relaxed);
            let cooldown = if self.unknown_cooldown.is_zero() {
                UNKNOWN_KEY_RELOAD_COOLDOWN
            } else {
                self.unknown_cooldown
            };
            // The first unknown kid may check at once: Go's zero lastUnknownReloadNano is long ago.
            let due = prev == 0 || now - prev >= cooldown.as_nanos() as i64;
            if due
                && self
                    .last_unknown_reload
                    .compare_exchange(prev, now.max(1), Ordering::AcqRel, Ordering::Relaxed)
                    .is_ok()
            {
                self.last_stat.store(now, Ordering::Relaxed);
                self.check_and_reload();
                return self.snapshot().get(kid).copied();
            }
        }
        None
    }

    /// `checkAndReload`: reads the file and, when its digest changed, parses it and swaps the keys in; a file
    /// that cannot be read is ignored, one that fails to parse is logged and the previous keys stay.
    pub fn check_and_reload(&self) {
        let Some(path) = &self.keys_file else {
            return;
        };
        self.stat_calls.fetch_add(1, Ordering::Relaxed);
        let mut digest = match self.digest.lock() {
            Ok(d) => d,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Ok(raw) = std::fs::read(path) else {
            return;
        };
        let sum: [u8; 32] = Sha256::digest(&raw).into();
        if *digest == Some(sum) {
            return;
        }
        // The keys and the digest come from the same read, so a rotation between two reads cannot leave the old
        // keys under the new file's digest.
        match parse_keys(&self.static_flags, Some(&raw)) {
            Ok(parsed) => {
                self.store(parsed);
                *digest = Some(sum);
            }
            Err(e) => self.log(&format!(
                "goat2-pen relay: entitlement keys hot-reload failed (keeping previous keys): {e}"
            )),
        }
    }

    /// `Reload` (SIGHUP): reads and parses the file whether or not it changed; on error the previous keys stay
    /// and the error is returned.
    pub fn reload(&self) -> Result<(), Error> {
        let Some(path) = &self.keys_file else {
            return Ok(());
        };
        self.stat_calls.fetch_add(1, Ordering::Relaxed);
        let mut digest = match self.digest.lock() {
            Ok(d) => d,
            Err(poisoned) => poisoned.into_inner(),
        };
        let raw = std::fs::read(path).map_err(|e| config(go_path_error("open", path, &e)))?;
        let parsed = parse_keys(&self.static_flags, Some(&raw))?;
        self.store(parsed);
        *digest = Some(Sha256::digest(&raw).into());
        self.last_stat.store(self.now_nanos(), Ordering::Relaxed);
        Ok(())
    }

    /// `Watch`: until `stop` completes, reloads on SIGHUP and checks the file every `interval` (0 means
    /// [`DEFAULT_KEY_RELOAD_INTERVAL`]). Without a key file it returns at once. Spawns its tasks on the current
    /// tokio runtime.
    pub fn watch<F>(self: &Arc<Self>, interval: Duration, stop: F)
    where
        F: Future<Output = ()> + Clone + Send + 'static,
    {
        if self.keys_file.is_none() {
            return;
        }
        let interval = if interval.is_zero() {
            DEFAULT_KEY_RELOAD_INTERVAL
        } else {
            interval
        };
        let me = Arc::clone(self);
        tokio::spawn(super::sighup::watch_reload_signal(
            stop.clone(),
            move || {
                if let Err(e) = me.reload() {
                    me.log(&format!(
                    "goat2-pen relay: SIGHUP entitlement keys reload failed (keeping previous keys): {e}"
                ));
                }
            },
        ));
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let mut tick =
                tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            // After a stall (a hung disk, a suspended process) one check is enough.
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tokio::pin!(stop);
            loop {
                tokio::select! {
                    () = &mut stop => return,
                    _ = tick.tick() => {
                        me.last_stat.store(me.now_nanos(), Ordering::Relaxed);
                        // Reading and hashing the file blocks; keep it off the runtime's workers.
                        let me2 = Arc::clone(&me);
                        let _ = tokio::task::spawn_blocking(move || me2.check_and_reload()).await;
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests;
