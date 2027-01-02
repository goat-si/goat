//! Only --version can move on to another install. Pin before sending credentials,
//! session instructions (including initialize), or a one-shot prompt.
use std::collections::{VecDeque, hash_map::RandomState};
use std::ffi::OsString;
use std::hash::{BuildHasher, Hash};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use goat2_engine_api::cli::{candidates_with_pathext, node_startup_cause};
use goat2_engine_api::macos_asks::for_a_check;

use super::*;

const SELECT_CACHE_MAX_ENTRIES: usize = 64;
const SMALL_SCRIPT_HASH_MAX_BYTES: u64 = 64 * 1024;

#[derive(Clone, PartialEq, Eq)]
struct CandidateStamp {
    path: PathBuf,
    canonical: Option<PathBuf>,
    link_len: Option<u64>,
    link_modified: Option<SystemTime>,
    target_len: Option<u64>,
    target_modified: Option<SystemTime>,
    #[cfg(unix)]
    target_identity: Option<(u64, u64, i64, i64)>,
    script_digest: Option<u64>,
}

impl CandidateStamp {
    fn read(path: &Path) -> Self {
        let link = std::fs::symlink_metadata(path).ok();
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
            link_len: link.as_ref().map(std::fs::Metadata::len),
            link_modified: link.as_ref().and_then(|m| m.modified().ok()),
            target_len: meta.as_ref().map(std::fs::Metadata::len),
            target_modified: meta.as_ref().and_then(|m| m.modified().ok()),
            #[cfg(unix)]
            target_identity,
            script_digest,
        }
    }
}

fn small_script_digest(path: &Path, len: u64) -> Option<u64> {
    if len > SMALL_SCRIPT_HASH_MAX_BYTES {
        return None;
    }
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(len as usize);
    file.read_to_end(&mut buf).ok()?;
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
    Some(SELECT_SALT.hash_one(&buf))
}

struct SelectCacheEntry {
    key_hash: u64,
    prefix: Vec<CandidateStamp>,
    winner: PathBuf,
    version: Option<String>,
}

static SELECT_CACHE: LazyLock<Mutex<VecDeque<SelectCacheEntry>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));
static SELECT_SALT: LazyLock<RandomState> = LazyLock::new(RandomState::new);

fn select_cache_key(options: &LaunchOptions, candidates: &[PathBuf]) -> u64 {
    let mut env_pairs: Vec<(&str, &str)> = options
        .env
        .iter()
        .filter(|(k, _)| k != crate::launch::CLAUDE_TASK_LIST_ID_ENV)
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    env_pairs.sort_unstable();
    let mut hasher = SELECT_SALT.build_hasher();
    options.binary.hash(&mut hasher);
    candidates.hash(&mut hasher);
    lookup_env(options, "PATH").hash(&mut hasher);
    lookup_env(options, "PATHEXT").hash(&mut hasher);
    lookup_env(options, "USERPROFILE").hash(&mut hasher);
    env_pairs.hash(&mut hasher);
    std::hash::Hasher::finish(&hasher)
}

fn lookup_cached_selection(
    key_hash: u64,
    candidates: &[PathBuf],
) -> Option<(PathBuf, Option<String>)> {
    let snapshot = {
        let cache = SELECT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache
            .iter()
            .find(|e| e.key_hash == key_hash)
            .map(|e| (e.prefix.clone(), e.winner.clone(), e.version.clone()))
    }?;
    let (prefix, winner, version) = snapshot;
    if prefix.len() > candidates.len() {
        return None;
    }
    let valid = prefix
        .iter()
        .zip(candidates.iter())
        .all(|(saved, cand)| saved.path == *cand && CandidateStamp::read(cand) == *saved);
    if valid {
        Some((winner, version))
    } else {
        let mut cache = SELECT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        cache.retain(|e| e.key_hash != key_hash);
        None
    }
}

fn store_cached_selection(
    key_hash: u64,
    candidates: &[PathBuf],
    winner_idx: usize,
    before_prefix: Vec<CandidateStamp>,
    winner: PathBuf,
    version: Option<String>,
) {
    let unchanged = before_prefix
        .iter()
        .zip(candidates.iter().take(winner_idx + 1))
        .all(|(saved, cand)| CandidateStamp::read(cand) == *saved);
    if !unchanged {
        return;
    }
    let mut cache = SELECT_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.retain(|e| e.key_hash != key_hash);
    while cache.len() >= SELECT_CACHE_MAX_ENTRIES {
        cache.pop_front();
    }
    cache.push_back(SelectCacheEntry {
        key_hash,
        prefix: before_prefix,
        winner,
        version,
    });
}

pub(crate) fn lookup_env(options: &LaunchOptions, key: &str) -> Option<OsString> {
    options
        .env
        .iter()
        .rev()
        .find(|(k, _)| goat2_engine_api::process::env_name_matches(k, key))
        .map(|(_, v)| OsString::from(v))
        .or_else(|| std::env::var_os(key))
}

fn programs(options: &LaunchOptions) -> impl Iterator<Item = PathBuf> + use<> {
    let path = lookup_env(options, "PATH");
    let pathext = lookup_env(options, "PATHEXT");
    let found = candidates_with_pathext(&options.binary, path.as_deref(), pathext.as_deref());
    #[cfg(windows)]
    let found = crate::windows_program::with_native_install(
        found,
        &options.binary,
        lookup_env(options, "USERPROFILE"),
    );
    found
}

pub(crate) fn first_program(options: &LaunchOptions) -> Option<PathBuf> {
    programs(options).next()
}

pub(crate) fn command_parts(options: &LaunchOptions) -> std::io::Result<(PathBuf, Vec<OsString>)> {
    if cfg!(windows) {
        crate::windows_program::command_parts(
            &options.binary,
            lookup_env(options, "PATH").as_deref(),
            lookup_env(options, "PATHEXT").as_deref(),
        )
    } else {
        Ok((options.binary.clone(), Vec::new()))
    }
}

pub(super) fn single_existing_candidate(options: &LaunchOptions) -> Option<PathBuf> {
    let mut paths = programs(options);
    let first = paths.next()?;
    if paths.next().is_some() {
        return None;
    }
    if first.file_name() == Some(first.as_os_str()) {
        return None;
    }
    first.is_file().then_some(first)
}

/// What a program is selected for. Only a start tries copies that macOS would ask about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum For {
    /// The account's row, which shows the version of a single copy too.
    Row,
    Folder,
    Start,
}

pub(super) async fn select_version(
    options: &mut LaunchOptions,
    purpose: For,
) -> Result<Option<String>, ProbeRunError> {
    let candidate_list: Vec<PathBuf> = match purpose {
        For::Start => programs(options).collect(),
        For::Row | For::Folder => for_a_check(programs(options)).collect(),
    };
    let cache_key = select_cache_key(options, &candidate_list);
    if !candidate_list.is_empty()
        && let Some((winner, version)) = lookup_cached_selection(cache_key, &candidate_list)
    {
        options.binary = winner;
        return Ok(version);
    }

    let mut candidates = candidate_list.iter().enumerate().peekable();
    let started = Instant::now();
    let mut failure = None;
    let mut prefix_stamps: Vec<CandidateStamp> = Vec::new();
    while let Some((idx, program)) = candidates.next() {
        options.binary = program.clone();
        if options.binary.file_name() == Some(options.binary.as_os_str()) {
            break;
        }
        let single = failure.is_none() && candidates.peek().is_none();
        if purpose != For::Row && single {
            return Ok(None);
        }
        prefix_stamps.push(CandidateStamp::read(&options.binary));
        let remaining = PROBE_TIMEOUT.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err(ProbeRunError::TimedOut(
                "Claude version check timed out.".into(),
            ));
        }
        let error = match cached_version_probe(options, remaining, single).await {
            Ok(version) => {
                store_cached_selection(
                    cache_key,
                    &candidate_list,
                    idx,
                    prefix_stamps,
                    options.binary.clone(),
                    version.clone(),
                );
                return Ok(version);
            }
            Err(error @ ProbeRunError::TimedOut(_)) => return Err(error),
            Err(error) => error,
        };
        if failure.is_none() || matches!(error, ProbeRunError::Broken(Some(_))) {
            failure = Some((options.binary.clone(), error));
        }
    }
    if let Some((program, error)) = failure {
        options.binary = program;
        return Err(error);
    }
    let path = lookup_env(options, "PATH").unwrap_or_default();
    if goat2_engine_api::path_env::executable_folders(&path)
        .any(|dir| dir.join(&options.binary).exists())
    {
        return Err(ProbeRunError::PermissionDenied(
            "Claude Code cannot be executed.".into(),
        ));
    }
    Err(ProbeRunError::NotFound(
        "Claude Code CLI was not found.".into(),
    ))
}

async fn cached_version_probe(
    options: &LaunchOptions,
    remaining: Duration,
    single: bool,
) -> Result<Option<String>, ProbeRunError> {
    use goat2_engine_api::version_cache::VersionCache;
    static VERSIONS: VersionCache<String> = VersionCache::empty();

    let binary = options.binary.clone();
    let context: Vec<_> = options
        .env
        .iter()
        .filter(|(key, _)| key != crate::launch::CLAUDE_TASK_LIST_ID_ENV)
        .collect();
    let resolve = || binary.is_absolute().then(|| binary.clone());
    // Use VersionCache for successful semver answers on native binaries; fallback directly on
    // unparseable single-candidate output or errors without ever memoizing failures.
    let mut non_semver_single_ok = false;
    let cached = VERSIONS
        .probe(
            resolve,
            (&options.binary, &context),
            ProbeRunError::Broken(None),
            async {
                match run_output_detailed(options, &["--version"], remaining).await {
                    Ok((true, stdout, stderr)) => {
                        if let Some(version) =
                            parse_version(&stdout).or_else(|| parse_version(&stderr))
                        {
                            Ok(version)
                        } else if single {
                            non_semver_single_ok = true;
                            Err(ProbeRunError::Broken(None))
                        } else {
                            Err(ProbeRunError::Broken(node_startup_cause(&stderr)))
                        }
                    }
                    Ok((false, _, stderr)) => {
                        Err(ProbeRunError::Broken(node_startup_cause(&stderr)))
                    }
                    Err(error) => Err(error),
                }
            },
        )
        .await;
    match cached {
        Ok(version) => Ok(Some(version)),
        Err(_) if non_semver_single_ok => Ok(None),
        Err(error) => Err(error),
    }
}

pub(crate) async fn preflight(options: &mut LaunchOptions) -> Result<Option<String>, String> {
    select_version(options, For::Start)
        .await
        .map_err(ProbeRunError::startup_message)
}

/// The host asks for the interactive resume command on a blocking worker.
/// Reuse the bounded, scrubbed probe only when there is a choice of installs.
pub(crate) fn terminal_program(options: &mut LaunchOptions) -> Result<(), String> {
    let mut paths = programs(options);
    if let Some(first) = paths.next()
        && paths.next().is_none()
        && first.file_name() != Some(first.as_os_str())
    {
        options.binary = first;
        return Ok(());
    }
    std::thread::scope(|scope| {
        scope
            .spawn(|| {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|_| "Could not start Claude version check.")?;
                runtime.block_on(preflight(options)).map(|_| ())
            })
            .join()
            .map_err(|_| "Claude version check failed.")?
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn select_version_caches_resolved_candidate_and_invalidates_on_change() {
        let dir = tempfile::tempdir().unwrap();
        let bad_dir = dir.path().join("bad");
        let good_dir = dir.path().join("good");
        std::fs::create_dir_all(&bad_dir).unwrap();
        std::fs::create_dir_all(&good_dir).unwrap();
        let bad_log = dir.path().join("bad.log");
        let good_log = dir.path().join("good.log");

        let bad_bin = bad_dir.join("claude");
        let good_bin = good_dir.join("claude");
        crate::test_script::write_script(
            &bad_bin,
            &format!("#!/bin/sh\necho x >> '{}'\nexit 1\n", bad_log.display()),
        );
        crate::test_script::write_script(
            &good_bin,
            &format!(
                "#!/bin/sh\necho x >> '{}'\necho '2.1.332 (Claude Code)'\n",
                good_log.display()
            ),
        );

        let path_env = format!("{}:{}", bad_dir.display(), good_dir.display());
        let make_opts = || LaunchOptions {
            binary: PathBuf::from("claude"),
            env: vec![("PATH".into(), path_env.clone())],
            ..LaunchOptions::default()
        };

        // 1. Cold preflight: probes bad (1), then good (1).
        let mut opts1 = make_opts();
        let v1 = preflight(&mut opts1).await.unwrap();
        assert_eq!(v1.as_deref(), Some("2.1.332"));
        assert_eq!(opts1.binary, good_bin);
        assert_eq!(
            std::fs::read_to_string(&bad_log).unwrap().lines().count(),
            1
        );
        assert_eq!(
            std::fs::read_to_string(&good_log).unwrap().lines().count(),
            1
        );

        // 2. Warm preflight with identical binary & env: 0 spawns!
        let mut opts2 = make_opts();
        let v2 = preflight(&mut opts2).await.unwrap();
        assert_eq!(v2.as_deref(), Some("2.1.332"));
        assert_eq!(opts2.binary, good_bin);
        assert_eq!(
            std::fs::read_to_string(&bad_log).unwrap().lines().count(),
            1,
            "cached selection must not re-spawn bad candidate"
        );
        assert_eq!(
            std::fs::read_to_string(&good_log).unwrap().lines().count(),
            1,
            "cached selection must not re-spawn good candidate"
        );

        // 3. Updating good binary invalidates cache and picks up the new version.
        crate::test_script::write_script(
            &good_bin,
            &format!(
                "#!/bin/sh\necho x >> '{}'\necho '2.1.400 (Claude Code)'\n",
                good_log.display()
            ),
        );
        let before_good = std::fs::read_to_string(&good_log).unwrap().lines().count();
        let mut opts3 = make_opts();
        let v3 = preflight(&mut opts3).await.unwrap();
        assert_eq!(v3.as_deref(), Some("2.1.400"));
        assert_eq!(opts3.binary, good_bin);
        assert_eq!(
            std::fs::read_to_string(&good_log).unwrap().lines().count(),
            before_good + 1
        );
    }
}
