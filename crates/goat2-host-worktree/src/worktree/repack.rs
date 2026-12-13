//! Idle geometric repack. GOAT's own git calls disable auto gc, so a quiet repository
//! that has grown past 16 packs or 2000 loose objects gets one `git repack --geometric=2 -d -q`.
//! Never `git gc`, and never an aggressive repack.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::AtomicBool;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::git::{Git, GitOptions};
use super::space::{self, SpaceLevel};

pub const REPACK_ENV: &str = "GOAT2_GIT_REPACK";
pub const REPACK_MAX_PACKS: u64 = 16;
pub const REPACK_MAX_LOOSE: u64 = 2_000;
pub const GEOMETRIC_MIN: (u32, u32) = (2, 32);
pub const REPACK_SETTLE: Duration = Duration::from_secs(10 * 60);
pub const REPACK_GIT_QUIET: Duration = Duration::from_secs(2 * 60);
pub const REPACK_COOLDOWN: Duration = Duration::from_secs(24 * 60 * 60);
pub const REPACK_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub const REPACK_ARGV: [&str; 4] = ["repack", "--geometric=2", "-d", "-q"];
const MAX_TRACKED_REPOS: usize = 256;

static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static LAST_EXIT_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static ARMED: AtomicBool = AtomicBool::new(false);

tokio::task_local! {
    static IN_REPACK_PROBE: bool;
}

#[derive(Debug, Default, Clone)]
struct RepoRepackState {
    running: bool,
    pending: bool,
    cooldown_until_ms: u64,
    last_touched_ms: u64,
}

fn repo_table() -> &'static Mutex<HashMap<PathBuf, RepoRepackState>> {
    static TABLE: OnceLock<Mutex<HashMap<PathBuf, RepoRepackState>>> = OnceLock::new();
    TABLE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn prune_repo_table(map: &mut HashMap<PathBuf, RepoRepackState>, now: u64) {
    if map.len() < MAX_TRACKED_REPOS {
        return;
    }
    map.retain(|_, st| st.running || st.pending || st.cooldown_until_ms > now);
    while map.len() >= MAX_TRACKED_REPOS {
        let Some(oldest) = map
            .iter()
            .filter(|(_, st)| !st.running && !st.pending)
            .min_by_key(|(_, st)| st.last_touched_ms)
            .map(|(k, _)| k.clone())
        else {
            break;
        };
        map.remove(&oldest);
    }
}

struct RunningGuard {
    key: PathBuf,
}

impl RunningGuard {
    fn try_acquire(key: PathBuf, now: u64) -> Result<Self, RepackSkip> {
        let mut map = repo_table().lock().unwrap_or_else(|e| e.into_inner());
        prune_repo_table(&mut map, now);
        let entry = map.entry(key.clone()).or_default();
        entry.last_touched_ms = now;
        if entry.running {
            return Err(RepackSkip::AlreadyRunning);
        }
        if entry.cooldown_until_ms > now {
            return Err(RepackSkip::CoolingDown);
        }
        entry.running = true;
        Ok(Self { key })
    }

    fn arm_cooldown(&self, until_ms: u64) {
        let mut map = repo_table().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&self.key) {
            entry.cooldown_until_ms = until_ms;
            entry.last_touched_ms = now_ms();
        }
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let mut map = repo_table().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&self.key) {
            entry.running = false;
            entry.last_touched_ms = now_ms();
        }
    }
}

fn in_probe() -> bool {
    IN_REPACK_PROBE.try_with(|v| *v).unwrap_or(false)
}

/// Pure env switch check for `GOAT2_GIT_REPACK` (default enabled; `0`, `false`, or `off` disables).
pub fn enabled(value: Option<&OsStr>) -> bool {
    let Some(text) = value.and_then(|v| v.to_str()) else {
        return true;
    };
    !matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "0" | "false" | "off" | "no"
    )
}

fn scheduling_enabled() -> bool {
    if !enabled(std::env::var_os(REPACK_ENV).as_deref()) {
        return false;
    }
    #[cfg(test)]
    {
        ARMED.load(Ordering::Relaxed)
    }
    #[cfg(not(test))]
    {
        true
    }
}

#[cfg(test)]
pub fn arm_for_test(on: bool) {
    ARMED.store(on, Ordering::Relaxed);
}

pub struct Flight {
    counted: bool,
}

impl Flight {
    pub fn enter() -> Self {
        let counted = scheduling_enabled() && !in_probe();
        if counted {
            IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
        }
        Self { counted }
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if self.counted {
            IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
            LAST_EXIT_MS.store(now_ms(), Ordering::Relaxed);
        }
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepackSkip {
    AlreadyRunning,
    CoolingDown,
    LowPower,
    NotIdle,
    IndexLocked,
    DiskCritical,
    GeometricUnsupported,
    BelowThreshold,
    CommandFailed,
}

#[derive(Debug, Clone, Copy)]
pub struct RepackGates {
    pub in_flight: u64,
    pub quiet_for: Duration,
    pub on_battery: bool,
    pub index_locked: bool,
    pub disk_critical: bool,
    pub git_major: u32,
    pub git_minor: u32,
    pub packs: u64,
    pub loose: u64,
    pub cooling_down: bool,
    pub already_running: bool,
}

pub fn decide(gates: &RepackGates) -> Result<(), RepackSkip> {
    if gates.already_running {
        return Err(RepackSkip::AlreadyRunning);
    }
    if gates.cooling_down {
        return Err(RepackSkip::CoolingDown);
    }
    if gates.on_battery {
        return Err(RepackSkip::LowPower);
    }
    if gates.in_flight > 0 || gates.quiet_for < REPACK_GIT_QUIET {
        return Err(RepackSkip::NotIdle);
    }
    if gates.index_locked {
        return Err(RepackSkip::IndexLocked);
    }
    if gates.disk_critical {
        return Err(RepackSkip::DiskCritical);
    }
    if (gates.git_major, gates.git_minor) < GEOMETRIC_MIN {
        return Err(RepackSkip::GeometricUnsupported);
    }
    if gates.packs <= REPACK_MAX_PACKS && gates.loose <= REPACK_MAX_LOOSE {
        return Err(RepackSkip::BelowThreshold);
    }
    Ok(())
}

pub fn writes_objects(args: &[String]) -> bool {
    let Some(cmd) = args.iter().find(|arg| !arg.starts_with('-')) else {
        return false;
    };
    matches!(
        cmd.as_str(),
        "fetch"
            | "pull"
            | "index-pack"
            | "unpack-objects"
            | "add"
            | "commit"
            | "commit-tree"
            | "repack"
    )
}

pub fn parse_git_version(text: &str) -> Option<(u32, u32)> {
    let rest = text.trim().strip_prefix("git version ")?;
    let mut parts = rest.split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

pub fn parse_count_objects(text: &str) -> Option<(u64, u64)> {
    let mut loose = None;
    let mut packs = None;
    for line in text.lines() {
        if let Some(value) = line.strip_prefix("count: ") {
            loose = value.trim().parse().ok();
        } else if let Some(value) = line.strip_prefix("packs: ") {
            packs = value.trim().parse().ok();
        }
    }
    Some((loose?, packs.unwrap_or(0)))
}

/// Parses `git rev-parse --git-dir --git-common-dir` output into `(git_dir, common_dir)`.
pub fn parse_git_dirs(cwd: &Path, text: &str) -> Option<(PathBuf, PathBuf)> {
    let mut lines = text
        .lines()
        .map(|l| l.trim_end_matches('\r').trim())
        .filter(|l| !l.is_empty());
    let raw_git_dir = PathBuf::from(lines.next()?);
    let raw_common_dir = lines
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| raw_git_dir.clone());
    let resolve = |p: PathBuf| if p.is_absolute() { p } else { cwd.join(p) };
    Some((resolve(raw_git_dir), resolve(raw_common_dir)))
}

/// Canonical key for per-repo repack state (falls back to `common_dir` when canonicalize fails).
fn canonical_repo_key(common_dir: &Path) -> PathBuf {
    std::fs::canonicalize(common_dir).unwrap_or_else(|_| common_dir.to_path_buf())
}

/// Checks whether a gitdir/common-dir pair has any active index lock, pack lock, gc lock, or
/// in-progress merge/rebase/cherry-pick/revert/bisect operation across the main repo or any linked
/// worktree. Runs synchronously and should be called from `spawn_blocking`.
pub fn repo_locks_or_ops_active(git_dir: &Path, common_dir: &Path) -> bool {
    const WORKTREE_MARKERS: [&str; 7] = [
        "index.lock",
        "rebase-merge",
        "rebase-apply",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "BISECT_LOG",
    ];
    let has_markers = |dir: &Path| WORKTREE_MARKERS.iter().any(|m| dir.join(m).exists());

    if has_markers(git_dir) || has_markers(common_dir) {
        return true;
    }
    if common_dir.join("gc.pid").exists() || common_dir.join("packed-refs.lock").exists() {
        return true;
    }
    if let Ok(pack_entries) = std::fs::read_dir(common_dir.join("objects").join("pack"))
        && pack_entries
            .flatten()
            .any(|entry| entry.path().extension().and_then(|e| e.to_str()) == Some("lock"))
    {
        return true;
    }
    if let Ok(wt_entries) = std::fs::read_dir(common_dir.join("worktrees"))
        && wt_entries.flatten().any(|entry| has_markers(&entry.path()))
    {
        return true;
    }
    false
}

/// Best-effort synchronous resolve of a repo key for `note()` deduplication without spawning git.
/// Walks ancestors so subdirectories resolve the same canonical `commondir` key as `rev-parse`.
fn quick_repo_key(cwd: &Path) -> PathBuf {
    for ancestor in cwd.ancestors() {
        let dot_git = ancestor.join(".git");
        if dot_git.is_dir() {
            return canonical_repo_key(&dot_git);
        }
        if dot_git.is_file()
            && let Ok(text) = std::fs::read_to_string(&dot_git)
            && let Some(rest) = text.trim().strip_prefix("gitdir:")
        {
            let raw = PathBuf::from(rest.trim());
            let git_dir = if raw.is_absolute() {
                raw
            } else {
                ancestor.join(raw)
            };
            if let Ok(common_rel) = std::fs::read_to_string(git_dir.join("commondir")) {
                let common = git_dir.join(common_rel.trim());
                return canonical_repo_key(&common);
            }
            return canonical_repo_key(&git_dir);
        }
    }
    canonical_repo_key(cwd)
}

struct PendingGuard {
    key: PathBuf,
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        let mut map = repo_table().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&self.key) {
            entry.pending = false;
            entry.last_touched_ms = now_ms();
        }
    }
}

pub fn note(program: &Path, cwd: &Path, args: &[String]) {
    if !scheduling_enabled() || in_probe() || !writes_objects(args) {
        return;
    }
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let program = program.to_path_buf();
    let cwd = cwd.to_path_buf();
    handle.spawn(async move {
        let key_cwd = cwd.clone();
        let key = tokio::task::spawn_blocking(move || quick_repo_key(&key_cwd))
            .await
            .unwrap_or_else(|_| cwd.clone());
        let now = now_ms();
        {
            let mut map = repo_table().lock().unwrap_or_else(|e| e.into_inner());
            prune_repo_table(&mut map, now);
            let entry = map.entry(key.clone()).or_default();
            entry.last_touched_ms = now;
            if entry.pending || entry.running || entry.cooldown_until_ms > now {
                return;
            }
            entry.pending = true;
        }
        let pending_guard = PendingGuard { key };
        tokio::time::sleep(REPACK_SETTLE).await;
        drop(pending_guard);
        let git = Git::new(program);
        let _ = repack_once(&git, &cwd).await;
    });
}

pub async fn repack_once(git: &Git, cwd: &Path) -> Result<(), RepackSkip> {
    IN_REPACK_PROBE
        .scope(true, repack_once_inner(git, cwd))
        .await
}

async fn repack_once_inner(git: &Git, cwd: &Path) -> Result<(), RepackSkip> {
    let rev_parse = git
        .stdout(
            "repack dirs",
            cwd,
            &["rev-parse", "--git-dir", "--git-common-dir"],
        )
        .await
        .ok();
    let (git_dir, common_dir) = rev_parse
        .as_deref()
        .and_then(|out| parse_git_dirs(cwd, out))
        .unwrap_or_else(|| (cwd.join(".git"), cwd.join(".git")));
    let key_dir = common_dir.clone();
    let repo_key = tokio::task::spawn_blocking(move || canonical_repo_key(&key_dir))
        .await
        .unwrap_or_else(|_| common_dir.clone());

    let running_guard = RunningGuard::try_acquire(repo_key, now_ms())?;

    let version = git.stdout("repack version", cwd, &["version"]).await.ok();
    let (major, minor) = version
        .as_deref()
        .and_then(parse_git_version)
        .unwrap_or((0, 0));
    let counts = git
        .stdout("repack count", cwd, &["count-objects", "-v"])
        .await
        .ok();
    let (loose, packs) = counts
        .as_deref()
        .and_then(parse_count_objects)
        .unwrap_or((0, 0));

    let probe_cwd = cwd.to_path_buf();
    let probe_git_dir = git_dir.clone();
    let probe_common_dir = common_dir.clone();
    let (on_battery, index_locked, disk_critical) = tokio::task::spawn_blocking(move || {
        let on_battery = goat2_host_kit::power::on_battery() == Some(true);
        let locked = repo_locks_or_ops_active(&probe_git_dir, &probe_common_dir);
        let critical = space::disk_space(&probe_cwd)
            .is_some_and(|s| matches!(space::level(s), SpaceLevel::Critical(_)));
        (on_battery, locked, critical)
    })
    .await
    .unwrap_or((false, true, false));

    let quiet_for =
        Duration::from_millis(now_ms().saturating_sub(LAST_EXIT_MS.load(Ordering::Relaxed)));
    let gates = RepackGates {
        in_flight: IN_FLIGHT.load(Ordering::Relaxed),
        quiet_for,
        on_battery,
        index_locked,
        disk_critical,
        git_major: major,
        git_minor: minor,
        packs,
        loose,
        cooling_down: false,
        already_running: false,
    };
    decide(&gates)?;

    // Final non-blocking re-check immediately before spawning repack.
    let recheck_git = git_dir;
    let recheck_common = common_dir;
    let locked_now = tokio::task::spawn_blocking(move || {
        repo_locks_or_ops_active(&recheck_git, &recheck_common)
    })
    .await
    .unwrap_or(true);
    if locked_now {
        return Err(RepackSkip::IndexLocked);
    }

    // Cooldown starts with the command. A killed or failed repack must not be retried on the
    // next object write; the 15 minute limit is long enough for a large repository.
    running_guard.arm_cooldown(now_ms().saturating_add(REPACK_COOLDOWN.as_millis() as u64));
    git.run(
        "repack",
        cwd,
        &REPACK_ARGV,
        GitOptions {
            timeout: Some(REPACK_TIMEOUT),
            ..GitOptions::default()
        },
    )
    .await
    .map_err(|_| RepackSkip::CommandFailed)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open_gates() -> RepackGates {
        RepackGates {
            in_flight: 0,
            quiet_for: REPACK_GIT_QUIET,
            on_battery: false,
            index_locked: false,
            disk_critical: false,
            git_major: 2,
            git_minor: 43,
            packs: 17,
            loose: 0,
            cooling_down: false,
            already_running: false,
        }
    }

    #[test]
    fn skip_order_matches_the_gates() {
        assert_eq!(decide(&open_gates()), Ok(()));
        let mut gates = open_gates();
        gates.on_battery = true;
        assert_eq!(decide(&gates), Err(RepackSkip::LowPower));
        gates = open_gates();
        gates.quiet_for = Duration::from_secs(1);
        assert_eq!(decide(&gates), Err(RepackSkip::NotIdle));
        gates = open_gates();
        gates.index_locked = true;
        assert_eq!(decide(&gates), Err(RepackSkip::IndexLocked));
        gates = open_gates();
        gates.git_minor = 31;
        assert_eq!(decide(&gates), Err(RepackSkip::GeometricUnsupported));
        gates = open_gates();
        gates.packs = 1;
        gates.loose = 10;
        assert_eq!(decide(&gates), Err(RepackSkip::BelowThreshold));
        gates = open_gates();
        gates.already_running = true;
        assert_eq!(decide(&gates), Err(RepackSkip::AlreadyRunning));
        gates = open_gates();
        gates.cooling_down = true;
        assert_eq!(decide(&gates), Err(RepackSkip::CoolingDown));
        assert!(!REPACK_ARGV.join(" ").contains("gc"));
        assert!(!REPACK_ARGV.join(" ").contains("aggressive"));
    }

    #[test]
    fn version_and_counts_parse() {
        assert_eq!(parse_git_version("git version 2.43.0"), Some((2, 43)));
        assert_eq!(
            parse_git_version("git version 2.31.0 (Apple Git-145)"),
            Some((2, 31))
        );
        assert_eq!(parse_count_objects("count: 10\npacks: 1\n"), Some((10, 1)));
        assert!(writes_objects(&["fetch".into(), "--prune".into()]));
        assert!(!writes_objects(&["status".into()]));
        assert!(!writes_objects(&["version".into()]));
        assert!(!writes_objects(&["count-objects".into(), "-v".into()]));
    }

    #[test]
    fn env_switch_is_opt_out_and_pure() {
        assert!(enabled(None));
        assert!(enabled(Some(OsStr::new("1"))));
        assert!(enabled(Some(OsStr::new("true"))));
        assert!(!enabled(Some(OsStr::new("0"))));
        assert!(!enabled(Some(OsStr::new("false"))));
        assert!(!enabled(Some(OsStr::new("OFF"))));
        assert!(!enabled(Some(OsStr::new("no"))));
    }

    #[test]
    fn parse_git_dirs_resolves_linked_worktree_and_crlf() {
        let cwd = Path::new("/repo/wt-a");
        let parsed = parse_git_dirs(cwd, "/repo/.git/worktrees/wt-a\r\n/repo/.git\r\n").unwrap();
        assert_eq!(parsed.0, PathBuf::from("/repo/.git/worktrees/wt-a"));
        assert_eq!(parsed.1, PathBuf::from("/repo/.git"));

        let rel = parse_git_dirs(cwd, ".git\n.git\n").unwrap();
        assert_eq!(rel.0, PathBuf::from("/repo/wt-a/.git"));
        assert_eq!(rel.1, PathBuf::from("/repo/wt-a/.git"));
    }

    #[test]
    fn repo_locks_detects_linked_worktree_locks_rebase_and_pack_locks() {
        let tmp = tempfile::tempdir().unwrap();
        let common = tmp.path().join("common.git");
        let wt = common.join("worktrees").join("wt1");
        let pack_dir = common.join("objects").join("pack");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&pack_dir).unwrap();

        assert!(!repo_locks_or_ops_active(&wt, &common));

        // Linked worktree index.lock blocks repack.
        let wt_lock = wt.join("index.lock");
        std::fs::write(&wt_lock, b"").unwrap();
        assert!(repo_locks_or_ops_active(&wt, &common));
        std::fs::remove_file(&wt_lock).unwrap();

        // Active rebase in another worktree blocks repack.
        let other_wt = common.join("worktrees").join("wt2");
        std::fs::create_dir_all(other_wt.join("rebase-merge")).unwrap();
        assert!(repo_locks_or_ops_active(&wt, &common));
        std::fs::remove_dir_all(other_wt.join("rebase-merge")).unwrap();

        // Pack lock in common dir blocks repack.
        let pack_lock = pack_dir.join("pack-abc.lock");
        std::fs::write(&pack_lock, b"").unwrap();
        assert!(repo_locks_or_ops_active(&wt, &common));
        std::fs::remove_file(&pack_lock).unwrap();

        // gc.pid blocks repack.
        let gc_pid = common.join("gc.pid");
        std::fs::write(&gc_pid, b"12345").unwrap();
        assert!(repo_locks_or_ops_active(&wt, &common));
        std::fs::remove_file(&gc_pid).unwrap();

        assert!(!repo_locks_or_ops_active(&wt, &common));
    }

    #[test]
    fn per_repo_running_guard_prevents_same_repo_race_but_allows_other_repos() {
        let tmp = tempfile::tempdir().unwrap();
        let repo_a = tmp.path().join("repo_a");
        let repo_b = tmp.path().join("repo_b");
        let now = now_ms();

        let guard_a = RunningGuard::try_acquire(repo_a.clone(), now).unwrap();
        // Same repo cannot run concurrently.
        assert_eq!(
            RunningGuard::try_acquire(repo_a.clone(), now).err(),
            Some(RepackSkip::AlreadyRunning)
        );
        // Different repo is unaffected!
        let guard_b = RunningGuard::try_acquire(repo_b.clone(), now).unwrap();
        guard_a.arm_cooldown(now + 60_000);
        drop(guard_a);

        // Repo A is now cooling down; Repo B is not blocked by A's cooldown.
        assert_eq!(
            RunningGuard::try_acquire(repo_a.clone(), now + 1).err(),
            Some(RepackSkip::CoolingDown)
        );
        drop(guard_b);
        assert!(RunningGuard::try_acquire(repo_b, now + 1).is_ok());
    }
}
