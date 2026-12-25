//! Writing one git config value while another git may hold `.git/config.lock`.
//!
//! Git takes the lock before it reads or changes the file, so a refused write left nothing behind and
//! can be repeated. Another git holds it only for a moment. Every other failure is returned at once.

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use rand::Rng as _;

use crate::worktree::git::{Git, GitCommandError, GitFailureReason, GitOptions, GitOutput};

/// Tries in all, the first included.
const ATTEMPTS: u32 = 5;
/// The wait after the first refusal. It doubles after each one, plus up to half of itself.
const FIRST_WAIT_MS: u64 = 25;

/// Whether git refused because another process holds the config lock (git's untranslated message).
fn is_locked(error: &GitCommandError) -> bool {
    error.reason == GitFailureReason::NonZeroExit
        && error.detail.contains("could not lock config file")
        && error.detail.contains("File exists")
}

fn wait_after(attempt: u32) -> Duration {
    let base = FIRST_WAIT_MS << attempt;
    Duration::from_millis(base + rand::rng().random_range(0..=base / 2))
}

/// Runs one git config write, up to [ATTEMPTS] times while the config lock is taken.
///
/// `still_wanted` runs before each repeat and checks again what the caller checked before the first
/// try: the process that held the lock may have written the same key. When it says no, the lock
/// refusal is returned.
pub(in crate::forge) async fn write<'a, F: Future<Output = bool>>(
    git: &Git,
    operation: &'static str,
    cwd: &Path,
    args: &[&str],
    options: impl Fn() -> GitOptions<'a>,
    still_wanted: impl Fn() -> F,
) -> Result<GitOutput, GitCommandError> {
    let mut attempt = 0;
    loop {
        let mut opts = options();
        // Last wins: the refusal is recognized by its English text.
        opts.env.push(("LANGUAGE".to_owned(), "C".to_owned()));
        opts.env.push(("LC_ALL".to_owned(), "C".to_owned()));
        let error = match git.run(operation, cwd, args, opts).await {
            Ok(output) => return Ok(output),
            Err(error) => error,
        };
        if !is_locked(&error) || attempt + 1 >= ATTEMPTS {
            return Err(error);
        }
        tokio::time::sleep(wait_after(attempt)).await;
        if !still_wanted().await {
            return Err(error);
        }
        attempt += 1;
        tracing::debug!(operation, attempt, "git config was locked; trying again");
    }
}

#[cfg(all(test, unix))]
pub(in crate::forge) mod testing {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    /// A repository whose config lock is held until git has refused a set number of writes.
    pub(crate) struct LockedConfig {
        /// Counts config writes and drops the lock right before the first one that may pass.
        pub git: Git,
        pub lock: PathBuf,
        log: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl LockedConfig {
        pub fn new(work: &Path, refused: u32) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let log = dir.path().join("writes");
            let lock = work.join(".git/config.lock");
            std::fs::write(&log, "").unwrap();
            let program = dir.path().join("git-counting");
            let script = format!(
                "#!/bin/sh\ncase \" $* \" in\n*' --get'*) ;;\n' config '*)\n  echo x >> '{}'\n  if [ \"$(wc -l < '{0}')\" -gt {refused} ]; then rm -f '{}'; fi ;;\nesac\nexec git \"$@\"\n",
                log.display(),
                lock.display()
            );
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            // A script just written can be "busy" while another test thread forks.
            for _ in 0..500 {
                match std::process::Command::new(&program).arg("version").output() {
                    Err(error) if error.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    _ => break,
                }
            }
            std::fs::write(&lock, "").unwrap();
            Self {
                git: Git::new(&program),
                lock,
                log,
                _dir: dir,
            }
        }

        /// Config writes git was asked for so far.
        pub fn writes(&self) -> usize {
            std::fs::read_to_string(&self.log).unwrap().lines().count()
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::testing::LockedConfig;
    use super::*;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let made = goat2_host_testkit::git()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .output()
            .unwrap();
        assert!(made.status.success());
        dir
    }

    async fn add(locked: &LockedConfig, cwd: &Path, wanted: bool) -> Result<(), GitCommandError> {
        write(
            &locked.git,
            "test.config",
            cwd,
            &["config", "--add", "goat.key", "value"],
            GitOptions::default,
            || async move { wanted },
        )
        .await
        .map(|_| ())
    }

    #[tokio::test]
    async fn a_released_lock_lets_the_write_through_once() {
        let dir = repo();
        let locked = LockedConfig::new(dir.path(), 4);
        add(&locked, dir.path(), true).await.unwrap();
        assert_eq!(locked.writes(), 5);
        let all = Git::default()
            .stdout("t", dir.path(), &["config", "--get-all", "goat.key"])
            .await
            .unwrap();
        assert_eq!(all.trim(), "value", "a refused --add left nothing behind");
    }

    #[tokio::test]
    async fn a_lock_that_stays_gives_gits_own_error_after_five_tries() {
        let dir = repo();
        let locked = LockedConfig::new(dir.path(), 100);
        let error = add(&locked, dir.path(), true).await.unwrap_err();
        assert!(is_locked(&error), "{error:?}");
        assert_eq!(locked.writes(), 5);
        assert!(locked.lock.exists(), "another git's lock is never removed");
    }

    #[tokio::test]
    async fn a_write_no_longer_wanted_is_not_repeated() {
        let dir = repo();
        let locked = LockedConfig::new(dir.path(), 1);
        let error = add(&locked, dir.path(), false).await.unwrap_err();
        assert!(is_locked(&error), "{error:?}");
        assert_eq!(locked.writes(), 1);
    }

    #[tokio::test]
    async fn another_failure_is_not_repeated() {
        let dir = repo();
        let locked = LockedConfig::new(dir.path(), 0);
        let error = write(
            &locked.git,
            "test.config",
            dir.path(),
            &["config", "--add", "nosection", "value"],
            GitOptions::default,
            || async { true },
        )
        .await
        .unwrap_err();
        assert!(!is_locked(&error), "{error:?}");
        assert_eq!(locked.writes(), 1);
    }

    #[test]
    fn waits_grow_and_stay_short() {
        for attempt in 0..ATTEMPTS - 1 {
            let base = FIRST_WAIT_MS << attempt;
            let wait = u64::try_from(wait_after(attempt).as_millis()).unwrap();
            assert!(
                (base..=base + base / 2).contains(&wait),
                "{attempt}: {wait}"
            );
        }
    }
}
