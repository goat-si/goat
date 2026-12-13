//! Idle geometric repack. GOAT's own git calls disable auto gc, so a quiet repository
//! that has grown past 16 packs or 2000 loose objects gets one `git repack --geometric=2 -d -q`.
//! Never `git gc`, and never an aggressive repack.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::git::Git;
use super::git::GitOptions;
use super::space::{self, SpaceLevel};

pub const REPACK_MAX_PACKS: u64 = 16;
pub const REPACK_MAX_LOOSE: u64 = 2_000;
pub const GEOMETRIC_MIN: (u32, u32) = (2, 32);
pub const REPACK_SETTLE: Duration = Duration::from_secs(10 * 60);
pub const REPACK_GIT_QUIET: Duration = Duration::from_secs(2 * 60);
pub const REPACK_COOLDOWN: Duration = Duration::from_secs(24 * 60 * 60);
pub const REPACK_TIMEOUT: Duration = Duration::from_secs(15 * 60);
pub const REPACK_ARGV: [&str; 4] = ["repack", "--geometric=2", "-d", "-q"];

static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static LAST_EXIT_MS: AtomicU64 = AtomicU64::new(0);
static PROBE: AtomicU64 = AtomicU64::new(0);
static PENDING: AtomicBool = AtomicBool::new(false);
static COOLDOWN_UNTIL_MS: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static ARMED: AtomicBool = AtomicBool::new(false);

fn scheduling_enabled() -> bool {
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
        let counted = scheduling_enabled() && PROBE.load(Ordering::Relaxed) == 0;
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

struct Probe;

impl Probe {
    fn enter() -> Self {
        PROBE.fetch_add(1, Ordering::Relaxed);
        Self
    }
}

impl Drop for Probe {
    fn drop(&mut self) {
        PROBE.fetch_sub(1, Ordering::Relaxed);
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

pub fn note(program: &Path, cwd: &Path, args: &[String]) {
    if !scheduling_enabled() || PROBE.load(Ordering::Relaxed) > 0 || !writes_objects(args) {
        return;
    }
    if PENDING.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some(handle) = tokio::runtime::Handle::try_current().ok() else {
        PENDING.store(false, Ordering::Relaxed);
        return;
    };
    let program = program.to_path_buf();
    let cwd = cwd.to_path_buf();
    handle.spawn(async move {
        tokio::time::sleep(REPACK_SETTLE).await;
        PENDING.store(false, Ordering::Relaxed);
        let git = Git::new(program);
        let _ = repack_once(&git, &cwd).await;
    });
}

fn index_locked(cwd: &Path) -> bool {
    if cwd.join(".git").join("index.lock").exists() || cwd.join("index.lock").exists() {
        return true;
    }
    let worktrees = cwd.join(".git").join("worktrees");
    let Ok(entries) = std::fs::read_dir(worktrees) else {
        return false;
    };
    entries
        .flatten()
        .any(|entry| entry.path().join("index.lock").exists())
}

pub async fn repack_once(git: &Git, cwd: &Path) -> Result<(), RepackSkip> {
    let _probe = Probe::enter();
    if COOLDOWN_UNTIL_MS.load(Ordering::Relaxed) > now_ms() {
        return Err(RepackSkip::CoolingDown);
    }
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
    let quiet_for =
        Duration::from_millis(now_ms().saturating_sub(LAST_EXIT_MS.load(Ordering::Relaxed)));
    let disk_critical = space::disk_space(cwd)
        .is_some_and(|space| matches!(space::level(space), SpaceLevel::Critical(_)));
    let gates = RepackGates {
        in_flight: IN_FLIGHT.load(Ordering::Relaxed),
        quiet_for,
        on_battery: goat2_host_kit::power::on_battery() == Some(true),
        index_locked: index_locked(cwd),
        disk_critical,
        git_major: major,
        git_minor: minor,
        packs,
        loose,
        cooling_down: false,
        already_running: false,
    };
    decide(&gates)?;
    if index_locked(cwd) {
        return Err(RepackSkip::IndexLocked);
    }
    // Cooldown starts with the command. A killed or failed repack must not be retried on the
    // next object write; the 15 minute limit is long enough for a large repository.
    COOLDOWN_UNTIL_MS.store(
        now_ms().saturating_add(REPACK_COOLDOWN.as_millis() as u64),
        Ordering::Relaxed,
    );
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
}
