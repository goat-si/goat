//! The live backend's guards around one runtime apply or Home sync (#4769): one time budget that
//! every step shares and that ends before the caller's own limit, the machine's install locks
//! around npm updates and around a CLI's own updater, and the check that an update moved the install forward.

use std::cmp::Ordering;
use std::future::Future;
use std::path::{Path, PathBuf};

use goat2_engine_api::install_lock::{self, InstallLock, InstallLockError, NPM_GLOBAL_LOCK};
use tokio::time::Instant;

use crate::service::fleet_latest::compare_versions;

use super::*;

tokio::task_local! {
    /// When the apply or Home sync running in this task must have answered.
    static DEADLINE: Instant;
}

/// How long an apply takes besides its installer wait, when no caller gave it a limit.
pub(super) const APPLY_OVERHEAD: Duration = Duration::from_secs(45);
/// A Home sync's time when no caller gave it a limit (below the coordinator's 30 s default).
pub(super) const HOME_SYNC_DEFAULT: Duration = Duration::from_secs(27);
/// Time kept for reading the version after the installer (at most a quarter of the budget).
const VERIFY_RESERVE: Duration = Duration::from_secs(30);
/// The least installer wait worth starting an installer for (at most a tenth of the budget).
const MIN_INSTALLER_WAIT: Duration = Duration::from_secs(10);

/// Runs `fut` with a budget that ends before `outer` does (by a tenth, at most 10 s), so its
/// steps answer with what happened before the caller's own timeout cuts it off.
pub(super) async fn within<F: Future>(outer: Duration, fut: F) -> F::Output {
    let margin = (outer / 10).min(Duration::from_secs(10));
    DEADLINE
        .scope(Instant::now() + outer.saturating_sub(margin), fut)
        .await
}

/// The time an apply or sync has left, shared by its steps.
pub(super) struct Budget {
    deadline: Instant,
    total: Duration,
}

impl Budget {
    /// The budget [within] set for this task, else `default` from now.
    pub(super) fn current(default: Duration) -> Self {
        let now = Instant::now();
        let deadline = DEADLINE.try_with(|d| *d).unwrap_or(now + default);
        Self {
            deadline,
            total: deadline.saturating_duration_since(now),
        }
    }

    pub(super) fn deadline(&self) -> Instant {
        self.deadline
    }

    pub(super) fn left(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Why a step was stopped at the deadline.
    pub(super) fn spent(&self, what: &str) -> String {
        format!(
            "{what} did not finish within this update's {}s",
            self.total.as_secs()
        )
    }

    /// Runs a fallible step, stopped at the deadline.
    pub(super) async fn run<T>(
        &self,
        what: &str,
        step: impl Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::time::timeout_at(self.deadline, step)
            .await
            .unwrap_or_else(|_| Err(self.spent(what)))
    }

    fn verify_reserve(&self) -> Duration {
        VERIFY_RESERVE.min(self.total / 4)
    }

    /// How long to wait for an installer: `wait`, cut so the version can still be read after it.
    /// Err when too little is left to start one.
    pub(super) fn installer_wait(&self, wait: Duration) -> Result<Duration, String> {
        // Never more than the configured wait asks for.
        let least = MIN_INSTALLER_WAIT.min(self.total / 10).min(wait);
        let wait = wait.min(self.left().saturating_sub(self.verify_reserve()));
        if wait < least || wait.is_zero() {
            return Err(format!(
                "too little of this update's {}s was left to start its installer; check again",
                self.total.as_secs()
            ));
        }
        Ok(wait)
    }
}

/// Installs updated with npm: no other npm install may run on that machine meanwhile, two at once
/// can corrupt the prefix (#4769).
pub(super) fn uses_npm(kind: &runtime_install::InstallKind) -> bool {
    matches!(
        kind,
        runtime_install::InstallKind::NpmGlobal { .. }
            | runtime_install::InstallKind::NpmMigrate { .. }
            | runtime_install::InstallKind::WindowsNpm { .. }
    )
}

/// Installs that land on exactly the offered version (npm pins `<package>@<version>`).
pub(super) fn pinned(kind: &runtime_install::InstallKind) -> bool {
    uses_npm(kind)
}

/// Takes the machine's npm lock and runs `args`, holding the lock in the started process, so it
/// is held until that installer (and anything it starts) ends, after GOAT stops waiting too. Gives
/// up with exit 75 after the given seconds.
const PERL_LOCK: &str = r#"use Fcntl qw(:flock); $^F = 255; my ($l, $w, @c) = @ARGV; open(my $fh, ">>", $l) or die "goat2: cannot open the npm install lock: $!\n"; my $t = time + $w; until (flock($fh, LOCK_EX | LOCK_NB)) { if (time >= $t) { print STDERR "another npm install is still running on this machine; check again when it ends\n"; exit 75 } select(undef, undef, undef, 0.2) } exec { $c[0] } @c or die "goat2: $!\n";"#;

/// The program whose own installer or updater `kind` runs, for its lock
/// (goat2_engine_api::install_lock::cli_path): another GOAT's install of the same CLI on that machine takes it too.
/// None for npm, which has its own, for OpenCodex, whose updater restarts long-lived programs, and for what GOAT
/// does not update.
pub(super) fn locked_program(install: &runtime_install::RuntimeInstall) -> Option<&'static str> {
    if uses_npm(&install.kind)
        || install.runtime == runtime_install::OPENCODEX
        || install.runtime == runtime_install::OPENCODEX_DESKTOP
    {
        return None;
    }
    runtime_install::program_of(&install.runtime)
}

/// As [PERL_LOCK], but the lock is perl's alone and ends with the updater it waits for: a helper an updater leaves
/// running never keeps it.
const PERL_CLI_LOCK: &str = r#"use Fcntl qw(:flock); my ($l, $w, @c) = @ARGV; if (open(my $fh, ">>", $l)) { my $t = time + $w; until (flock($fh, LOCK_EX | LOCK_NB)) { if (time >= $t) { print STDERR "another install of this CLI is still running on this machine; check again when it ends\n"; exit 75 } select(undef, undef, undef, 0.2) } my $r = system { $c[0] } @c; exit($r == -1 ? 127 : $r & 127 ? 128 + ($r & 127) : $r >> 8) } exec { $c[0] } @c or die "goat2: $!\n";"#;

/// `script` run under `program`'s own install lock, waiting at most `wait` for it. An updater of one CLI is safe
/// against itself more often than npm is, so without perl to hold the lock it runs as it did.
pub(super) fn under_cli_lock(script: &str, program: &str, wait: Duration) -> String {
    let secs = wait.as_secs().max(1);
    let inner = runtime_install::sh_quote(script);
    let perl = runtime_install::sh_quote(PERL_CLI_LOCK);
    let (dir, file) = (
        install_lock::LOCKS_DIR,
        install_lock::cli_lock_name(program),
    );
    format!(
        "lock=\"$HOME/{dir}/{file}\"\n\
         if command -v perl >/dev/null 2>&1 && mkdir -p \"${{lock%/*}}\" 2>/dev/null; then\n  exec perl -e {perl} \"$lock\" {secs} /bin/sh -c {inner}\n\
         fi\n\
         exec /bin/sh -c {inner}\n"
    )
}

/// `script` run under the machine's npm lock (`$HOME/.cache/goat2/locks/npm-global.lock`, the file
/// every GOAT on that machine locks for npm), waiting at most `wait` for it. Refused (exit 75)
/// where neither perl nor flock(1) can hold it.
pub(super) fn under_npm_lock(script: &str, wait: Duration) -> String {
    let secs = wait.as_secs().max(1);
    let inner = runtime_install::sh_quote(script);
    let perl = runtime_install::sh_quote(PERL_LOCK);
    format!(
        "lock=\"$HOME/{NPM_GLOBAL_LOCK}\"\n\
         mkdir -p \"${{lock%/*}}\" || exit 75\n\
         if command -v perl >/dev/null 2>&1; then\n  exec perl -e {perl} \"$lock\" {secs} /bin/sh -c {inner}\n\
         elif command -v flock >/dev/null 2>&1; then\n  exec flock -w {secs} \"$lock\" /bin/sh -c {inner}\n\
         fi\n\
         echo 'GOAT needs perl or flock on this machine to keep two npm installs from running at once' >&2\n\
         exit 75\n"
    )
}

impl LiveFleetBackend {
    /// This machine's npm lock for a native (Windows) npm update, taken here and held until the
    /// installer ends.
    pub(super) async fn local_npm_lock(&self, wait: Duration) -> Result<InstallLock, String> {
        self.local_lock("npm install", install_lock::npm_global_path, wait)
            .await
    }

    /// This machine's lock of `program`'s own updater, for a native (Windows) update.
    pub(super) async fn local_cli_lock(
        &self,
        program: &str,
        wait: Duration,
    ) -> Result<InstallLock, String> {
        let path = |home: &Path| install_lock::cli_path(home, program);
        self.local_lock(&format!("install of {program}"), path, wait)
            .await
    }

    async fn local_lock(
        &self,
        what: &str,
        path: impl Fn(&Path) -> PathBuf,
        wait: Duration,
    ) -> Result<InstallLock, String> {
        let home = self
            .runtime_home
            .clone()
            .or_else(install_lock::user_home)
            .ok_or_else(|| "this machine has no home folder for its install locks".to_owned())?;
        install_lock::acquire(&path(&home), wait)
            .await
            .map_err(|e| match e {
                InstallLockError::TimedOut(_) => format!(
                    "another {what} is still running on this machine; check again when it ends"
                ),
                InstallLockError::Io { .. } => format!("could not take the install lock: {e}"),
            })
    }
}

/// Whether `after` (read after the update) moved the install forward from `from` to the offered
/// version: never older than before, exactly the offer when `pinned`, else at least the offer (a
/// self-updater may land on a newer release). Versions GOAT cannot order count only when they are
/// the offer itself.
pub(super) fn moved_forward(
    from: &str,
    after: &str,
    offered: &str,
    pinned: bool,
) -> Result<(), String> {
    if !from.is_empty() && compare_versions(after, from) == Some(Ordering::Less) {
        return Err(format!("went back from {from} to {after}"));
    }
    if pinned {
        return if same_version(after, offered)
            || compare_versions(after, offered) == Some(Ordering::Equal)
        {
            Ok(())
        } else {
            Err(format!("came up on {after} instead of {offered}"))
        };
    }
    match compare_versions(after, offered) {
        Some(Ordering::Greater | Ordering::Equal) => Ok(()),
        Some(Ordering::Less) => Err(format!("is on {after}, older than the offered {offered}")),
        None if same_version(after, offered) => Ok(()),
        None => Err(format!(
            "reports {after}, which GOAT cannot order against the offered {offered}"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_update_must_move_forward_to_the_offer() {
        assert!(moved_forward("1.5.22", "1.5.24", "1.5.24", true).is_ok());
        assert!(moved_forward("1.5.22", "1.5.30", "1.5.24", false).is_ok());
        assert!(moved_forward("", "1.5.24", "1.5.24", false).is_ok());
        assert!(
            moved_forward("1.5.22", "1.5.20", "1.5.24", false)
                .unwrap_err()
                .contains("went back")
        );
        assert!(
            moved_forward("1.5.22", "1.5.23", "1.5.24", false)
                .unwrap_err()
                .contains("older than the offered")
        );
        assert!(
            moved_forward("0.170.0", "0.175.0", "0.174.0", true)
                .unwrap_err()
                .contains("instead of 0.174.0")
        );
        assert!(moved_forward("", "nightly", "1.0.0", false).is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn steps_share_one_budget_inside_the_callers_limit() {
        within(Duration::from_secs(300), async {
            let budget = Budget::current(Duration::from_secs(999));
            assert_eq!(budget.left(), Duration::from_secs(290));
            // The installer wait keeps 30 s for the version read.
            assert_eq!(
                budget.installer_wait(Duration::from_secs(240)).unwrap(),
                Duration::from_secs(240)
            );
            tokio::time::sleep(Duration::from_secs(100)).await;
            assert_eq!(
                budget.installer_wait(Duration::from_secs(240)).unwrap(),
                Duration::from_secs(160)
            );
            let slow = budget
                .run("the probe", async {
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                    Ok::<(), String>(())
                })
                .await;
            assert!(slow.unwrap_err().contains("within this update's 290s"));
            assert!(budget.installer_wait(Duration::from_secs(240)).is_err());
        })
        .await;
        // A short limit gives proportionally short reserves.
        within(Duration::from_secs(10), async {
            let budget = Budget::current(Duration::from_secs(999));
            assert_eq!(budget.left(), Duration::from_secs(9));
            let wait = budget.installer_wait(Duration::from_secs(240)).unwrap();
            assert_eq!(wait, Duration::from_millis(6750));
        })
        .await;
    }

    /// #4769: the worst case of every step fits inside the coordinator's own limits.
    #[test]
    fn default_budgets_fit_the_coordinators_limits() {
        let config = FleetUpdaterConfig::default();
        let live = LiveFleetBackend::new("m", "0.0.0", None, Arc::new(Vec::new));
        assert!(live.update_wait + APPLY_OVERHEAD < config.apply_timeout);
        assert!(HOME_SYNC_DEFAULT < config.sync_timeout);
    }

    #[test]
    fn the_npm_lock_script_names_the_shared_lock_and_refuses_without_a_locker() {
        let script = under_npm_lock("exec npm install -g x@1\n", Duration::from_secs(90));
        assert!(script.contains("lock=\"$HOME/.cache/goat2/locks/npm-global.lock\""));
        assert!(
            script.contains(" 90 /bin/sh -c 'exec npm install -g x@1\n'"),
            "{script}"
        );
        assert!(script.ends_with("exit 75\n"));
    }

    /// The updater of one CLI waits for another install of it, keeps its exit code, and never leaves the lock with
    /// something it started.
    #[cfg(unix)]
    #[test]
    fn a_clis_own_updater_runs_under_that_clis_lock() {
        let home = tempfile::tempdir().unwrap();
        let run = |script: &str, wait: u64| {
            let mut cmd = std::process::Command::new("/bin/sh");
            cmd.arg("-c")
                .arg(under_cli_lock(script, "claude", Duration::from_secs(wait)))
                .env("HOME", home.path())
                .stdin(std::process::Stdio::null());
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.output()).unwrap()
        };
        let path = install_lock::cli_path(home.path(), "claude");
        let out = run(
            "(sleep 30 >/dev/null 2>&1 &); echo 'it'\\''s done'; exit 7",
            5,
        );
        assert_eq!(out.status.code(), Some(7));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "it's done\n");
        let held = std::fs::File::create(&path).unwrap();
        held.try_lock().expect("the updater's lock ended with it");
        let out = run("echo ran", 1);
        assert_eq!(out.status.code(), Some(75));
        assert!(out.stdout.is_empty(), "{out:?}");
        held.unlock().unwrap();
        assert_eq!(run("echo ran", 5).status.code(), Some(0));
    }
}
