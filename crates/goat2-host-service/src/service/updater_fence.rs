//! Bounds on a detached server updater (#4768): the host never keeps new runs out, or another update
//! from starting, because an updater's end could not be confirmed.
//!
//! Two pieces make that safe without ever ending an updater by force:
//! - The **fence** (`<dataDir>/server-update-<generation>.fence`): before it stops or restarts any server,
//!   the updater creates the file with `commit` (`update --fence-file`, [commit]); the host creates it with
//!   `revoke` once it stops waiting ([revoke]). Creation is exclusive (`O_EXCL`), so exactly one side wins:
//!   after a revoke no stop or restart can begin, and the host may reopen admission at once.
//! - The **lease** on [SERVER_UPDATER] ([claim]): one server updater per machine, held while it may run and
//!   released on its confirmed end, at the latest [UPDATER_GRACE] past its deadline. Each lease has a
//!   generation, so an old watcher never releases a newer claim.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// How long past its `--not-after-ms` deadline an updater that committed to a restart may still be
/// finishing it before the host stops waiting for it.
pub const UPDATER_GRACE: Duration = Duration::from_secs(15 * 60);

const COMMIT: &str = "commit";
const REVOKE: &str = "revoke";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Lease {
    generation: u64,
    until_ms: u64,
    /// The updater may still stop or restart this server (not revoked, not ended).
    may_stop: bool,
}

/// One server updater on this machine at a time, whoever starts it (automatic updates or the Update
/// dialog's apply). See the module docs.
static SERVER_UPDATER: Mutex<Option<Lease>> = Mutex::new(None);
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

fn lease() -> std::sync::MutexGuard<'static, Option<Lease>> {
    SERVER_UPDATER.lock().unwrap_or_else(|e| e.into_inner())
}

/// Milliseconds since the Unix epoch now.
#[must_use]
pub fn unix_ms_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// [UPDATER_GRACE] in milliseconds.
#[must_use]
pub fn grace_ms() -> u64 {
    u64::try_from(UPDATER_GRACE.as_millis()).unwrap_or(u64::MAX)
}

/// Takes the lease until `until_ms`, or says another server update runs here. Answers its generation.
pub(crate) fn claim(now_ms: u64, until_ms: u64) -> Result<u64, String> {
    let mut slot = lease();
    if slot.is_some_and(|held| held.until_ms > now_ms) {
        return Err(
            "another GOAT 2 server update is still running on this machine; check again when it ends"
                .to_owned(),
        );
    }
    let generation = NEXT_GENERATION.fetch_add(1, Ordering::SeqCst);
    *slot = Some(Lease {
        generation,
        until_ms,
        may_stop: true,
    });
    Ok(generation)
}

/// Releases the lease of `generation` (a newer one is left alone).
pub(crate) fn release(generation: u64) {
    let mut slot = lease();
    if slot.is_some_and(|held| held.generation == generation) {
        *slot = None;
    }
}

/// The updater of `generation` can no longer stop or restart this server (its fence was revoked); it
/// still holds the lease until it ends.
pub(crate) fn stop_settled(generation: u64) {
    if let Some(held) = lease()
        .as_mut()
        .filter(|held| held.generation == generation)
    {
        held.may_stop = false;
    }
}

/// Whether a server updater this host started may still be running (the lease is held, not expired).
#[must_use]
pub fn running(now_ms: u64) -> bool {
    lease().is_some_and(|held| held.until_ms > now_ms)
}

/// Whether a server updater this host started may still stop or restart this server.
#[must_use]
pub fn may_stop(now_ms: u64) -> bool {
    lease().is_some_and(|held| held.may_stop && held.until_ms > now_ms)
}

/// The fence file of the updater with `generation` under `data_dir`: named by this process and the
/// time too, so no later update (of this process or the next one, whose generations start at 1 again)
/// ever reuses, or clears, the fence of an earlier one.
#[must_use]
pub fn fence_path(data_dir: &Path, generation: u64) -> PathBuf {
    fence_path_at(data_dir, std::process::id(), unix_ms_now(), generation)
}

/// [fence_path] for process `pid` at `unix_ms`.
#[must_use]
pub fn fence_path_at(data_dir: &Path, pid: u32, unix_ms: u64, generation: u64) -> PathBuf {
    data_dir.join(format!("server-update-{pid}-{unix_ms}-{generation}.fence"))
}

/// How long a fence stays on disk at most: 2 hours, twice the maximum possible updater lifetime
/// (`UPDATER_DEADLINE` 45 m + `UPDATER_GRACE` 15 m = 60 m), with generous clock-skew headroom.
pub const FENCE_KEEP: Duration = Duration::from_secs(2 * 3600);

/// How long a `"commit"` fence stays on disk before sweeping: past `UPDATER_DEADLINE` (45 m) +
/// `UPDATER_GRACE` (15 m) so a committed updater whose spawning host restarted (killing its
/// watcher thread) never leaks fences across updates while an active watcher's grace is preserved.
pub const COMMIT_FENCE_KEEP: Duration = Duration::from_secs(60 * 60);

const MAX_FENCE_BYTES: u64 = 64;

fn is_commit_fence(path: &Path) -> bool {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(file) = opts.open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_FENCE_BYTES {
        return false;
    }
    let mut text = String::new();
    if file
        .take(MAX_FENCE_BYTES)
        .read_to_string(&mut text)
        .is_err()
    {
        return false;
    }
    text.trim() == COMMIT
}

/// Removes stale regular fence files under `data_dir`: any fence older than [FENCE_KEEP], plus
/// `"commit"` fences older than [COMMIT_FENCE_KEEP]. Never follows symlinks. A recent revoked
/// fence is otherwise left in place ([watch]).
pub fn sweep_fences(data_dir: &Path, now: std::time::SystemTime) {
    let Ok(entries) = std::fs::read_dir(data_dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !(name.starts_with("server-update-") && name.ends_with(".fence")) {
            continue;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.file_type().is_symlink() {
            continue;
        }
        let Some(age) = meta
            .modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
        else {
            continue;
        };
        if age > FENCE_KEEP || (age > COMMIT_FENCE_KEEP && is_commit_fence(&path)) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// What the fence says once the host tried to revoke it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FenceState {
    /// The host's revoke won (now or earlier): the updater can no longer stop or restart a server.
    Revoked,
    /// The updater committed first: it may be stopping or restarting this server now.
    Committed,
    /// The fence could not be read or written; treated like [FenceState::Committed].
    Unknown(String),
}

/// Creates `path` holding `word` when nothing is there yet (exclusive), flushed to disk; else answers
/// what is already there.
fn create_or_read(path: &Path, word: &str) -> Result<Option<String>, String> {
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(mut file) => {
            file.write_all(word.as_bytes())
                .and_then(|()| file.sync_all())
                .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
            Ok(None)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut text = String::new();
            // A file the other side just created may still be empty for a moment.
            for _ in 0..20 {
                text.clear();
                std::fs::File::open(path)
                    .and_then(|mut f| f.read_to_string(&mut text))
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                if !text.trim().is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(Some(text.trim().to_owned()))
        }
        Err(e) => Err(format!("cannot create {}: {e}", path.display())),
    }
}

/// The host stops waiting for the updater behind `path`: after a [FenceState::Revoked] answer that
/// updater can never begin stopping or restarting a server.
#[must_use]
pub fn revoke(path: &Path) -> FenceState {
    match create_or_read(path, REVOKE) {
        Ok(None) => FenceState::Revoked,
        Ok(Some(word)) if word == REVOKE => FenceState::Revoked,
        Ok(Some(word)) if word == COMMIT => FenceState::Committed,
        Ok(Some(word)) => FenceState::Unknown(format!("unexpected fence content {word:?}")),
        Err(e) => FenceState::Unknown(e),
    }
}

/// The updater's side: called right before it may stop or restart a server. Ok when it committed (now
/// or earlier in this run); Err when the host revoked it or the fence cannot be written.
pub fn commit(path: &Path) -> Result<(), String> {
    match create_or_read(path, COMMIT)? {
        None => Ok(()),
        Some(word) if word == COMMIT => Ok(()),
        Some(word) if word == REVOKE => Err(
            "the host stopped waiting for this update (its turn to restart the server is over); the server was not restarted"
                .to_owned(),
        ),
        Some(word) => Err(format!(
            "the update fence holds {word:?}; the server was not restarted"
        )),
    }
}

/// How a watcher thread follows one detached updater ([watch]).
pub(crate) struct WatchPlan {
    pub generation: u64,
    /// None: the updater was started without a fence (it can never be revoked).
    pub fence: Option<PathBuf>,
    /// The start was confirmed (the process, unit or task is known to run).
    pub confirmed: bool,
    /// The updater's own `--not-after-ms`.
    pub not_after_ms: u64,
}

impl WatchPlan {
    /// The last moment the host waits for this updater at all.
    #[must_use]
    pub fn release_after_ms(&self) -> u64 {
        self.not_after_ms.saturating_add(grace_ms())
    }
}

/// Follows one updater until new runs may be admitted again, then calls `settled` (once), and keeps
/// the lease until the updater ended or [WatchPlan::release_after_ms] passed. `ended_by(until_ms)`
/// answers true once the updater has ended, false when `until_ms` passed first.
///
/// - Unconfirmed start: the fence is revoked at once, so an updater that comes up late can never stop
///   this server, and admission reopens without waiting for its deadline.
/// - Confirmed start: admission reopens on its confirmed end, else at its deadline once the fence is
///   revoked; an updater that committed first gets [UPDATER_GRACE] more, then admission reopens anyway.
pub(crate) fn watch(
    plan: &WatchPlan,
    mut ended_by: impl FnMut(u64) -> bool,
    settled: impl FnOnce(),
) -> bool {
    let mut settled = Some(settled);
    let mut settle = || {
        if let Some(settled) = settled.take() {
            settled();
        }
    };
    let try_revoke = |when: &str| match plan.fence.as_deref().map(revoke) {
        Some(FenceState::Revoked) => {
            stop_settled(plan.generation);
            true
        }
        Some(state) => {
            tracing::warn!(?state, when, "server updater: its fence was not revoked");
            false
        }
        None => false,
    };
    let mut revoked = !plan.confirmed && try_revoke("start unconfirmed");
    if revoked {
        settle();
    }
    let mut ended = ended_by(plan.not_after_ms);
    if !ended && !revoked {
        revoked = try_revoke("deadline passed");
        if revoked {
            settle();
        }
    }
    if !ended {
        ended = ended_by(plan.release_after_ms());
    }
    if !ended {
        tracing::warn!(
            "server updater: its end could not be confirmed within its deadline and grace; new runs are admitted again"
        );
    }
    release(plan.generation);
    settle();
    // Only an updater seen to end leaves its fence to go: a revoked fence of one whose end was never
    // seen stays, so a late start still finds it and restarts nothing ([sweep_fences] removes it
    // long after).
    if ended && let Some(fence) = &plan.fence {
        let _ = std::fs::remove_file(fence);
    }
    ended
}

/// Polls `probe` every `step` until it answers true (true) or the wall clock passes `until_ms` (false).
pub(crate) fn poll_until(
    until_ms: u64,
    step: Duration,
    now_ms: impl Fn() -> u64,
    mut probe: impl FnMut() -> bool,
) -> bool {
    loop {
        if probe() {
            return true;
        }
        let now = now_ms();
        if now > until_ms {
            return false;
        }
        let left = Duration::from_millis(until_ms - now + 1);
        std::thread::sleep(step.min(left));
    }
}

/// Whether a process this host starts in its own process group survives a restart the updater causes
/// (see [containment]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Containment {
    /// In no systemd service (a login session scope, a container without systemd).
    Free,
    /// In a systemd service whose main process is not this host (`sshd.service` holding an SSH session
    /// started without pam_systemd, a keepalive wrapper): restarting this host does not stop the unit.
    Foreign,
    /// In this host's own service, or that cannot be established: refused.
    Bound,
}

/// The innermost systemd service unit (not the `user@<uid>.service` manager) on each `/proc/self/cgroup`
/// line, and whether it sits under a user manager. None when no line names a service.
pub(crate) fn innermost_service(cgroup: &str) -> Result<Option<(String, bool)>, ()> {
    let mut found: Option<(String, bool)> = None;
    for path in cgroup.lines().filter_map(|line| line.splitn(3, ':').nth(2)) {
        let parts: Vec<&str> = path.split('/').collect();
        let user = parts
            .iter()
            .any(|p| p.starts_with("user@") && p.ends_with(".service"));
        let Some(unit) = parts
            .iter()
            .rev()
            .find(|p| p.ends_with(".service") && !p.starts_with("user@"))
        else {
            continue;
        };
        match &found {
            Some((seen, _)) if seen != unit => return Err(()),
            _ => found = Some(((*unit).to_owned(), user)),
        }
    }
    Ok(found)
}

/// [Containment] of this process from its cgroup text: refused unless it is in no service, or the main
/// process of its innermost service is known and is neither this process nor its direct parent
/// (`bound_pids`: a wrapper shell that ends when this host ends would stop the unit and kill the
/// updater with it). `main_pid(unit, user)` reads that unit's `MainPID`; None when it cannot be read.
/// A unit named `goat2*` is always this product's own service.
pub(crate) fn containment(
    cgroup: Option<&str>,
    bound_pids: &[u32],
    main_pid: impl FnOnce(&str, bool) -> Option<u32>,
) -> Containment {
    let Some(text) = cgroup else {
        return Containment::Bound;
    };
    match innermost_service(text) {
        Ok(None) => Containment::Free,
        Ok(Some((unit, _))) if unit.starts_with("goat2") => Containment::Bound,
        Ok(Some((unit, user))) => match main_pid(&unit, user) {
            Some(pid) if pid != 0 && !bound_pids.contains(&pid) => Containment::Foreign,
            _ => Containment::Bound,
        },
        Err(()) => Containment::Bound,
    }
}

/// Variables the detached updater needs from this host's environment to reach the release source
/// (proxies, CA bundles, the release source and key). `systemd-run` is given their names only
/// (`--setenv=NAME` copies the value from its own environment), so no value lands on a command line.
pub(crate) const FORWARDED_ENV: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "GOAT2_RELEASE_BASE_URL",
    "GOAT2_RELEASE_PUBLIC_KEY_PATH",
    "GOAT2_RELEASE_MLDSA65_PUBLIC_KEY_PATH",
];

/// The `systemd-run --user` arguments that start `argv` in transient unit `unit`: the unit's own output
/// appended to `log` (when it is an absolute path systemd can take as is), and every [FORWARDED_ENV]
/// name `present` says this process has.
pub(crate) fn systemd_run_args(
    unit: &str,
    log: &Path,
    present: impl Fn(&str) -> bool,
    argv: &[String],
) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["--user", "--collect", "--quiet", "--unit", unit]
        .into_iter()
        .map(Into::into)
        .collect();
    let log_text = log.to_string_lossy();
    if log.is_absolute() && !log_text.contains('%') && !log_text.contains('\n') {
        for stream in ["StandardOutput", "StandardError"] {
            args.push("-p".into());
            args.push(format!("{stream}=append:{log_text}").into());
        }
    }
    for name in FORWARDED_ENV {
        if present(name) {
            args.push(format!("--setenv={name}").into());
        }
    }
    args.push("--".into());
    args.extend(argv.iter().map(Into::into));
    args
}

#[cfg(test)]
#[path = "updater_fence_tests.rs"]
mod tests;
