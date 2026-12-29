//! Process-local cache for credential-free ACP preflight binary selection.
//!
//! Avoids double-spawning the winning ACP candidate on every session start while failing closed
//! whenever the candidate list, `cwd`, scrubbed launch environment, symlink/metadata/inode, or
//! small-script contents change (including mid-probe edits).

use std::collections::{VecDeque, hash_map::RandomState};
use std::hash::{BuildHasher, Hash};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use crate::process::Launch;

const PREFLIGHT_CACHE_MAX_ENTRIES: usize = 64;
const SMALL_SCRIPT_HASH_MAX_BYTES: u64 = 64 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub(super) struct CandidateFingerprint {
    path: PathBuf,
    canonical: Option<PathBuf>,
    link: Option<(u64, Option<SystemTime>)>,
    target: Option<(u64, Option<SystemTime>)>,
    #[cfg(unix)]
    target_identity: Option<(u64, u64, i64, i64)>,
    script_digest: Option<[u8; 32]>,
}

impl CandidateFingerprint {
    pub(super) fn capture(path: &Path) -> Self {
        let link = std::fs::symlink_metadata(path)
            .ok()
            .map(|m| (m.len(), m.modified().ok()));
        let canonical = std::fs::canonicalize(path).ok();
        let meta = canonical
            .as_deref()
            .and_then(|real| std::fs::metadata(real).ok())
            .filter(|m| m.is_file());
        let script_digest = canonical
            .as_deref()
            .zip(meta.as_ref())
            .and_then(|(real, m)| small_script_digest(real, m.len()));
        #[cfg(unix)]
        let target_identity = meta.as_ref().map(|m| {
            use std::os::unix::fs::MetadataExt;
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec())
        });
        Self {
            path: path.to_path_buf(),
            canonical,
            link,
            target: meta.as_ref().map(|m| (m.len(), m.modified().ok())),
            #[cfg(unix)]
            target_identity,
            script_digest,
        }
    }
}

fn small_script_digest(path: &Path, len: u64) -> Option<[u8; 32]> {
    if len > SMALL_SCRIPT_HASH_MAX_BYTES {
        return None;
    }
    let mut buf = Vec::with_capacity(len as usize);
    std::fs::File::open(path).ok()?.read_to_end(&mut buf).ok()?;
    let is_native = buf.len() >= 4
        && (buf.starts_with(b"\x7fELF")
            || buf.starts_with(b"MZ")
            || matches!(
                u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]),
                0xfeed_face
                    | 0xcefa_edfe
                    | 0xfeed_facf
                    | 0xcffa_edfe
                    | 0xcafe_babe
                    | 0xbeba_feca
                    | 0xcafe_babf
                    | 0xbfba_feca
            ));
    if is_native {
        return None;
    }
    use sha2::{Digest, Sha256};
    Some(Sha256::digest(&buf).into())
}

struct PreflightCacheEntry {
    key_hash: u64,
    prefix: Vec<CandidateFingerprint>,
    winner: PathBuf,
}

static PREFLIGHT_CACHE: LazyLock<Mutex<VecDeque<PreflightCacheEntry>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
static PREFLIGHT_SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);

fn locked_cache() -> MutexGuard<'static, VecDeque<PreflightCacheEntry>> {
    PREFLIGHT_CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn preflight_cache_key(
    driver: &str,
    launch: &Launch,
    check: &Launch,
    candidates: &[PathBuf],
) -> u64 {
    let mut env_pairs: Vec<_> = check
        .env_set
        .iter()
        .map(|(k, v)| (k.as_os_str(), v.as_os_str()))
        .collect();
    env_pairs.sort_unstable();
    let mut h = PREFLIGHT_SALT.build_hasher();
    (
        driver,
        &launch.program,
        &launch.args,
        &launch.cwd,
        &check.args,
        &check.cwd,
        candidates,
        &env_pairs,
    )
        .hash(&mut h);
    std::hash::Hasher::finish(&h)
}

pub(super) fn capture_candidates(candidates: &[PathBuf]) -> Vec<CandidateFingerprint> {
    candidates
        .iter()
        .map(|c| CandidateFingerprint::capture(c))
        .collect()
}

pub(super) fn lookup_preflight_winner(key_hash: u64, candidates: &[PathBuf]) -> Option<PathBuf> {
    let (prefix, winner) = locked_cache()
        .iter()
        .find(|e| e.key_hash == key_hash)
        .map(|e| (e.prefix.clone(), e.winner.clone()))?;
    let valid = prefix.len() <= candidates.len()
        && prefix
            .iter()
            .zip(candidates.iter())
            .all(|(s, c)| s.path == *c && CandidateFingerprint::capture(c) == *s);
    if valid {
        Some(winner)
    } else {
        evict_preflight_winner(key_hash);
        None
    }
}

pub(super) fn store_preflight_winner(
    key_hash: u64,
    candidates: &[PathBuf],
    before_stamps: &[CandidateFingerprint],
    winner: &Path,
) {
    let Some(idx) = candidates.iter().position(|c| c == winner) else {
        return;
    };
    if before_stamps.len() <= idx {
        return;
    }
    let after_prefix: Vec<CandidateFingerprint> = candidates[..=idx]
        .iter()
        .map(|c| CandidateFingerprint::capture(c))
        .collect();
    // Fail closed if any candidate in the winning prefix changed while preflight was running.
    if after_prefix != before_stamps[..=idx] {
        return;
    }
    let mut cache = locked_cache();
    cache.retain(|e| e.key_hash != key_hash);
    while cache.len() >= PREFLIGHT_CACHE_MAX_ENTRIES {
        cache.pop_front();
    }
    cache.push_back(PreflightCacheEntry {
        key_hash,
        prefix: after_prefix,
        winner: winner.to_path_buf(),
    });
}

pub(super) fn evict_preflight_winner(key_hash: u64) {
    locked_cache().retain(|e| e.key_hash != key_hash);
}
