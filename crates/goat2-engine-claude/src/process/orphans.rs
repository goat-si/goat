//! Claude launches that must not outlive their host (#5694), and Claude's own credentials in the commands it starts
//! (#5684).
//!
//! Every Claude CLI the host starts gets a record, `<root>/live/<marker>/` (normally `<data dir>/claude-processes`),
//! written before the CLI starts and removed once a sweep finds none of its processes left. The record holds the id of
//! the host process that owns it and the launch's shell prefix: Claude Code runs every Bash command, hook and stdio MCP
//! server through that file (`CLAUDE_CODE_SHELL_PREFIX`, set in the launch's `--settings` by
//! [crate::launch::route_tool_commands]). The prefix removes the credentials Claude signs in with
//! ([CLAUDE_CREDENTIAL_ENV]), writes the launch's marker into the first line of the script, and runs the script with the
//! shell Claude chose. With the prefix path and the marker line in their arguments, every stage of a command's start is
//! visible to the process scan, SIP-protected macOS shells included.
//!
//! A host that is SIGKILLed cannot sweep. Two things do it instead: a reaper (`goat2-host --claude-orphan-reaper`, see
//! [enable_reaper]) that the host starts once, which waits for its stdin pipe from the host to close and then sweeps
//! that host's records; and the next host, which sweeps the records of other hosts when it starts
//! ([ProcessRegistry::sweep_others_in_background]). Both hold `<root>/sweep.lock`. Windows needs neither: the CLI's
//! Job Object ends the whole tree when the host's handle closes.

use std::ffi::{OsStr, OsString};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
#[cfg(unix)]
use std::time::Duration;

/// `goat2-host --claude-orphan-reaper <root> <owner> <host group>`: the reaper mode ([maybe_run_reaper_from_args]).
pub const REAPER_FLAG: &str = "--claude-orphan-reaper";
/// The Claude Code setting naming the prefix it runs commands through.
pub const SHELL_PREFIX_ENV: &str = "CLAUDE_CODE_SHELL_PREFIX";
/// A person's own prefix, which GOAT's prefix runs next.
pub const SHELL_PREFIX_NEXT_ENV: &str = "GOAT2_CLAUDE_SHELL_PREFIX_NEXT";
/// The prefix file in each launch record.
pub const SHELL_PREFIX_FILE: &str = "shell-prefix.sh";
const LIVE_DIR: &str = "live";
const OWNER_FILE: &str = "owner";
const SWEEP_LOCK: &str = "sweep.lock";

/// The credentials Claude Code signs in with (Claude Code environment reference), removed from every command it starts:
/// API keys and tokens for Anthropic, Bedrock, Foundry and claude.ai, the mTLS key passphrase, and the per-session
/// messaging token (Claude checks a poster on macOS and Linux by its process; the token only covers a poster that
/// already exited). General cloud identities (`AWS_ACCESS_KEY_ID`, `GOOGLE_APPLICATION_CREDENTIALS`) are also the
/// person's own tooling identity and stay.
pub const CLAUDE_CREDENTIAL_ENV: [&str; 10] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "ANTHROPIC_AWS_API_KEY",
    "ANTHROPIC_FOUNDRY_API_KEY",
    "ANTHROPIC_FOUNDRY_AUTH_TOKEN",
    "AWS_BEARER_TOKEN_BEDROCK",
    "CLAUDE_CODE_OAUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_REFRESH_TOKEN",
    "CLAUDE_CODE_CLIENT_KEY_PASSPHRASE",
    "CLAUDE_CODE_MESSAGING_TOKEN",
];

/// The id of this host process in launch records: one per process, so a restarted host never takes a dead host's
/// records for its own.
pub fn owner_id() -> &'static str {
    static OWNER: OnceLock<String> = OnceLock::new();
    OWNER.get_or_init(crate::util::uuid)
}

/// The shell prefix written into each launch record (POSIX `sh`).
pub fn shell_prefix_script() -> String {
    const SCRIPT: &str = r##"#!/bin/sh
# Written by GOAT 2 (goat2-engine-claude, process/orphans.rs) for one Claude launch; deleted with its record.
# Claude Code runs every Bash command, hook and stdio MCP server through this file (CLAUDE_CODE_SHELL_PREFIX). It
# drops the credentials Claude itself signs in with, names the launch on the first line of the script so GOAT can
# find the command after a crash (macOS hides a system shell's environment, not its arguments), and runs the script
# with the shell Claude would have used: a Bash tool command (it sources Claude's shell snapshot, or tracks the working
# folder after it) in the bash or zsh Claude chose, a hook or a stdio MCP server's command line in /bin/sh.
unset @CREDENTIALS@
launch=${0%/*}
script="# @MARKER_ENV@=${launch##*/}
$1"
next=${@NEXT_ENV@-}
unset @NEXT_ENV@
if [ -n "$next" ]; then
  exec "$next" "$script"
  exit 127
fi
want=
case $1 in
  *"/shell-snapshots/snapshot-zsh-"*) want=zsh ;;
  *"/shell-snapshots/snapshot-bash-"*) want=bash ;;
  *"pwd -P >| "*"/claude-"*"-cwd"*) want="zsh bash" ;;
esac
shell=
if [ -n "$want" ]; then
  for candidate in "${CLAUDE_CODE_SHELL-}" "${SHELL-}"; do
    case " $want " in
      *" ${candidate##*/} "*)
        if [ -x "$candidate" ]; then
          shell=$candidate
          break
        fi
        ;;
    esac
  done
  if [ -z "$shell" ]; then
    for name in $want; do
      if found=$(command -v "$name" 2>/dev/null) && [ -x "$found" ]; then
        shell=$found
        break
      fi
    done
  fi
fi
exec "${shell:-/bin/sh}" -c "$script"
exit 127
"##;
    SCRIPT
        .replace("@CREDENTIALS@", &CLAUDE_CREDENTIAL_ENV.join(" "))
        .replace("@MARKER_ENV@", super::CLAUDE_CLI_MARKER_ENV)
        .replace("@NEXT_ENV@", SHELL_PREFIX_NEXT_ENV)
}

/// A launch marker as GOAT makes them ([crate::util::uuid]): it names a record folder, so nothing else is accepted.
fn valid_marker(marker: &str) -> bool {
    marker.len() == 36 && marker.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// The records of one host's data dir (see the module docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRegistry {
    root: PathBuf,
}

impl ProcessRegistry {
    /// Opens `root`, creating it and its `live` folder private to the user.
    pub fn install(root: impl Into<PathBuf>) -> io::Result<Self> {
        let root = root.into();
        private_dir(&root.join(LIVE_DIR))?;
        private_dir(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn record_dir(&self, marker: &str) -> PathBuf {
        self.root.join(LIVE_DIR).join(marker)
    }

    /// Records a launch before its CLI starts and returns the path of its shell prefix. The first record also starts
    /// the reaper when [enable_reaper] was called.
    pub fn register(&self, marker: &str) -> io::Result<PathBuf> {
        if !valid_marker(marker) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a launch marker must be a uuid",
            ));
        }
        let dir = self.record_dir(marker);
        create_private_dir(&dir)?;
        let written = std::fs::write(dir.join(OWNER_FILE), owner_id())
            .and_then(|()| write_executable(&dir.join(SHELL_PREFIX_FILE), &shell_prefix_script()));
        if let Err(error) = written {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(error);
        }
        ensure_reaper(&self.root);
        Ok(dir.join(SHELL_PREFIX_FILE))
    }

    /// Removes a launch's record. Its shell prefix goes with it, so a command Claude starts afterwards fails to start.
    pub fn forget(&self, marker: &str) {
        if valid_marker(marker) {
            let _ = std::fs::remove_dir_all(self.record_dir(marker));
        }
    }

    /// Every record with its owner (empty when the owner file is missing).
    fn records(&self) -> Vec<(String, String)> {
        let Ok(entries) = std::fs::read_dir(self.root.join(LIVE_DIR)) else {
            return Vec::new();
        };
        entries
            .flatten()
            .filter_map(|entry| {
                let marker = entry.file_name().to_str()?.to_owned();
                valid_marker(&marker).then_some(marker)
            })
            .map(|marker| {
                let owner = std::fs::read_to_string(self.record_dir(&marker).join(OWNER_FILE))
                    .unwrap_or_default();
                (marker, owner.trim().to_owned())
            })
            .collect()
    }

    fn markers_not_owned_by(&self, owner: &str) -> Vec<String> {
        self.records()
            .into_iter()
            .filter(|(_, record_owner)| record_owner != owner)
            .map(|(marker, _)| marker)
            .collect()
    }

    /// Host start: sweeps, on a background thread, the records other host processes left (this host holds the
    /// data dir's store lock, so they are gone). Records this process makes later are never touched.
    pub fn sweep_others_in_background(&self) {
        let stale = self.markers_not_owned_by(owner_id());
        if stale.is_empty() {
            return;
        }
        let registry = self.clone();
        let started = std::thread::Builder::new()
            .name("claude-orphan-sweep".into())
            .spawn(move || registry.sweep_records(&stale, &[]));
        if let Err(error) = started {
            tracing::warn!(%error, "could not start the sweep of Claude processes a previous host left");
        }
    }

    /// [Self::sweep_others_in_background] on the calling thread. Returns how many signals went out.
    pub fn sweep_others_now(&self) -> usize {
        let stale = self.markers_not_owned_by(owner_id());
        self.sweep_records(&stale, &[])
    }

    /// The reaper: sweeps the records of `owner` after that host died. `host_group` is never signalled.
    pub fn sweep_owned(&self, owner: &str, host_group: i32) -> usize {
        let markers: Vec<String> = self
            .records()
            .into_iter()
            .filter(|(_, record_owner)| record_owner == owner)
            .map(|(marker, _)| marker)
            .collect();
        self.sweep_records(&markers, &[host_group])
    }

    fn sweep_records(&self, markers: &[String], protected: &[i32]) -> usize {
        if markers.is_empty() {
            return 0;
        }
        let _lock = self.lock_sweeps();
        let (signalled, left) = crash_sweep(self, markers, protected);
        tracing::info!(
            records = markers.len(),
            signalled,
            left,
            "swept the processes of Claude launches whose host is gone"
        );
        signalled
    }

    /// Serializes crash sweeps (a reaper and a new host). Unlocked when the file closes; a sweep that cannot take the
    /// lock still runs, since every signal it sends is checked against the process it found.
    fn lock_sweeps(&self) -> Option<std::fs::File> {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(SWEEP_LOCK))
            .ok()?;
        file.lock().ok()?;
        Some(file)
    }

    #[cfg(unix)]
    pub(crate) fn needle(&self, marker: &str) -> super::scan::Needle {
        super::scan::Needle::new(marker, Some(&self.record_dir(marker)))
    }
}

/// The marker of one CLI and its record, carried by [super::ChildProcess] for the sweeps at its end.
#[cfg(unix)]
#[derive(Debug, Clone)]
pub(crate) struct LaunchRecord {
    pub(crate) marker: String,
    pub(crate) registry: Option<ProcessRegistry>,
}

#[cfg(unix)]
impl LaunchRecord {
    fn needle(&self) -> super::scan::Needle {
        match &self.registry {
            Some(registry) => registry.needle(&self.marker),
            None => super::scan::Needle::new(&self.marker, None),
        }
    }

    fn forget(&self) {
        if let Some(registry) = &self.registry {
            registry.forget(&self.marker);
        }
    }

    /// End of a CLI (`#49350` parity): TERM the launch's processes that left the CLI's group, KILL what is still
    /// there after a short grace, and drop the record once a scan finds none. True when something was signalled.
    pub(crate) async fn sweep(self) -> bool {
        tokio::task::spawn_blocking(move || {
            let protected = [super::scan::own_group()];
            let (signalled, left) = sweep(
                &[self.needle()],
                &protected,
                Duration::from_millis(200),
                Duration::from_secs(1),
            );
            if left.is_empty() {
                self.forget();
            }
            signalled > 0
        })
        .await
        .unwrap_or(false)
    }

    /// Drop of a CLI: KILL the launch's processes now, off the caller's thread.
    pub(crate) fn kill_in_background(self) {
        let run = move || {
            let protected = [super::scan::own_group()];
            if kill_now(&[self.needle()], &protected) {
                self.forget();
            }
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn_blocking(run);
        } else {
            let _ = std::thread::Builder::new()
                .name("claude-detached-sweep".into())
                .spawn(run);
        }
    }
}

/// How long a pass that finds nothing must stay that way before a record is removed: a command whose shell was still
/// starting, or a pass that missed a process, gets a second look.
#[cfg(unix)]
const QUIET: Duration = Duration::from_millis(250);

/// TERM what the scan finds, wait up to \`term_grace\` for it to go, KILL what a fresh scan still finds, and repeat until
/// two complete passes \`QUIET\` apart find nothing, or \`budget\` is spent. Returns how many signals went out and the
/// needles whose records must stay: those with processes left, or all of them when the last passes were incomplete.
#[cfg(unix)]
pub(crate) fn sweep(
    needles: &[super::scan::Needle],
    protected: &[i32],
    term_grace: Duration,
    budget: Duration,
) -> (usize, Vec<usize>) {
    use super::scan;
    let started = std::time::Instant::now();
    let mut signalled = 0;
    let every = || (0..needles.len()).collect::<Vec<_>>();
    loop {
        let pass = scan::scan(needles);
        if pass.found.is_empty() {
            if !pass.complete {
                if started.elapsed() >= budget {
                    return (signalled, every());
                }
                std::thread::sleep(QUIET);
                continue;
            }
            std::thread::sleep(QUIET);
            let again = scan::scan(needles);
            if again.found.is_empty() && again.complete {
                return (signalled, Vec::new());
            }
            if started.elapsed() >= budget {
                return (signalled, every());
            }
            continue;
        }
        if started.elapsed() >= budget {
            let mut left: Vec<usize> = pass.found.iter().map(|f| f.needle).collect();
            left.sort_unstable();
            left.dedup();
            return (signalled, left);
        }
        for each in &pass.found {
            if scan::signal(each, libc::SIGTERM, protected) {
                signalled += 1;
            }
        }
        let grace_end = std::time::Instant::now() + term_grace;
        while std::time::Instant::now() < grace_end && pass.found.iter().any(scan::still_running) {
            std::thread::sleep(Duration::from_millis(20));
        }
        // A fresh scan: a pid that ended during the grace may name another process by now.
        for each in &scan::scan(needles).found {
            if scan::signal(each, libc::SIGKILL, protected) {
                signalled += 1;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// KILL what the scan finds, a few times over; true when two complete passes \`QUIET\` apart then find nothing.
#[cfg(unix)]
fn kill_now(needles: &[super::scan::Needle], protected: &[i32]) -> bool {
    use super::scan;
    for _ in 0..5 {
        let pass = scan::scan(needles);
        if pass.found.is_empty() && pass.complete {
            std::thread::sleep(QUIET);
            let again = scan::scan(needles);
            if again.found.is_empty() && again.complete {
                return true;
            }
            continue;
        }
        for each in &pass.found {
            scan::signal(each, libc::SIGKILL, protected);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

/// A crash sweep of `markers`: one second of TERM grace, ten seconds in all. Records whose processes are all gone are
/// removed; the others stay for the next sweep. Returns (signals sent, records left).
#[cfg(unix)]
fn crash_sweep(
    registry: &ProcessRegistry,
    markers: &[String],
    protected: &[i32],
) -> (usize, usize) {
    let needles: Vec<_> = markers.iter().map(|m| registry.needle(m)).collect();
    let mut protected = protected.to_vec();
    protected.push(super::scan::own_group());
    let (signalled, left) = sweep(
        &needles,
        &protected,
        Duration::from_secs(1),
        Duration::from_secs(10),
    );
    for (index, marker) in markers.iter().enumerate() {
        if !left.contains(&index) {
            registry.forget(marker);
        }
    }
    (signalled, left.len())
}

#[cfg(not(unix))]
fn crash_sweep(
    _registry: &ProcessRegistry,
    _markers: &[String],
    _protected: &[i32],
) -> (usize, usize) {
    (0, 0)
}

fn private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(path)
    }
}

fn create_private_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(path)
    }
}

fn write_executable(path: &Path, text: &str) -> io::Result<()> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o700);
    }
    options.open(path)?.write_all(text.as_bytes())
}

/// The reaper command ([enable_reaper]) and the reapers started, one per registry root.
struct Reapers {
    program: PathBuf,
    args: Vec<OsString>,
    started: std::collections::HashMap<PathBuf, std::process::Child>,
}

static REAPERS: Mutex<Option<Reapers>> = Mutex::new(None);

/// Lets launch records start a reaper: this executable with [REAPER_FLAG]. Only the host's `main` calls it, so tests
/// and other embedders never start one.
pub fn enable_reaper() {
    if let Ok(program) = std::env::current_exe() {
        enable_reaper_command(program, vec![REAPER_FLAG.into()]);
    }
}

/// [enable_reaper] with another program and leading arguments (tests run their own binary). Only the first call counts:
/// replacing a running reaper would drop its pipe and make it sweep this host's live launches.
#[doc(hidden)]
pub fn enable_reaper_command(program: PathBuf, args: Vec<OsString>) {
    if let Ok(mut reapers) = REAPERS.lock()
        && reapers.is_none()
    {
        *reapers = Some(Reapers {
            program,
            args,
            started: Default::default(),
        });
    }
}

/// Starts the reaper for `root` unless one runs. Its stdin is a pipe whose write end only this process holds (opened
/// close-on-exec, kept for the life of the process), so it reads EOF exactly when this host is gone.
fn ensure_reaper(root: &Path) {
    let Ok(mut guard) = REAPERS.lock() else {
        return;
    };
    let Some(reapers) = guard.as_mut() else {
        return;
    };
    if let Some(child) = reapers.started.get_mut(root)
        && matches!(child.try_wait(), Ok(None))
    {
        return;
    }
    match spawn_reaper(&reapers.program, &reapers.args, root) {
        Ok(child) => {
            reapers.started.insert(root.to_path_buf(), child);
        }
        Err(error) => tracing::warn!(
            %error,
            "could not start the Claude orphan reaper; the next host start sweeps instead"
        ),
    }
}

#[cfg(unix)]
fn spawn_reaper(program: &Path, args: &[OsString], root: &Path) -> io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    let mut command = std::process::Command::new(program);
    command
        .args(args)
        .arg(root)
        .arg(owner_id())
        .arg(super::scan::own_group().to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .current_dir("/")
        .process_group(0);
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    // A host an agent started carries that agent's marker; its reaper must outlive the agent's sweep to do its job.
    command.env_remove(super::CLAUDE_CLI_MARKER_ENV);
    goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
}

#[cfg(not(unix))]
fn spawn_reaper(
    _program: &Path,
    _args: &[OsString],
    _root: &Path,
) -> io::Result<std::process::Child> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "the Job Object ends a Claude tree with its host on Windows",
    ))
}

/// The host binary's reaper mode: `<exe> --claude-orphan-reaper <root> <owner> <host group>`. None for any other
/// command line. Runs before anything else in `main`.
pub fn maybe_run_reaper_from_args() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(REAPER_FLAG)) {
        return None;
    }
    let (Some(root), Some(owner), Some(group)) = (args.next(), args.next(), args.next()) else {
        return Some(2);
    };
    let group = group.to_str().and_then(|g| g.parse().ok()).unwrap_or(0);
    #[cfg(unix)]
    {
        // Descriptors the host inherited without close-on-exec (a desktop's pipes) must not stay open here after the
        // host is gone, and a terminal hangup must not end the reaper before it sweeps.
        close_inherited_descriptors();
        // SAFETY: setting a signal disposition before any thread starts.
        unsafe {
            libc::signal(libc::SIGHUP, libc::SIG_IGN);
        }
    }
    Some(run_reaper(
        PathBuf::from(root),
        &owner.to_string_lossy(),
        group,
    ))
}

/// Waits for EOF on stdin, then sweeps `owner`'s records under `root`.
#[doc(hidden)]
pub fn run_reaper(root: PathBuf, owner: &str, host_group: i32) -> i32 {
    let mut stdin = io::stdin().lock();
    let mut buffer = [0u8; 256];
    loop {
        match stdin.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }
    ProcessRegistry { root }.sweep_owned(owner, host_group);
    0
}

#[cfg(unix)]
fn close_inherited_descriptors() {
    // The open descriptors as the kernel lists them (no upper bound to guess); the listing's own descriptor is among
    // them and already closed when the loop below runs, which only costs an EBADF.
    let dir = if cfg!(target_os = "linux") {
        "/proc/self/fd"
    } else {
        "/dev/fd"
    };
    if let Ok(entries) = std::fs::read_dir(dir) {
        let open: Vec<libc::c_int> = entries
            .flatten()
            .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
            .filter(|fd| *fd > 2)
            .collect();
        for fd in open {
            // SAFETY: nothing in this fresh process owns a descriptor above stdio yet.
            unsafe {
                libc::close(fd);
            }
        }
        return;
    }
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit fills the struct it is given.
    let max = if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 {
        libc::c_int::try_from(limit.rlim_cur).unwrap_or(libc::c_int::MAX)
    } else {
        1024
    };
    for fd in 3..max {
        // SAFETY: nothing in this fresh process owns a descriptor above stdio yet.
        unsafe {
            libc::close(fd);
        }
    }
}

#[cfg(all(test, unix))]
#[path = "orphans_tests.rs"]
mod tests;
