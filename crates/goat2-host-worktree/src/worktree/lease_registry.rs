//! Workspace leases every GOAT 2 server of this user on this machine sees (GOAT 1 #3703).
//!
//! One server runs per data dir (docs/DECISIONS.md 2026-11-29), so a Dev, a Nightly and a release
//! server can run side by side and use the same checkout. [super::lease] keeps holders of one
//! process apart; this registry keeps servers apart. Ported from v1
//! `apps/server/src/workspace/workspaceLeaseRegistry.ts` @ `905c3e48af9`: each server holds an OS
//! lock on its holder file for life (v1: an SQLite lock), which the OS drops when it dies. A claim
//! is a record naming its holder, published before the others are read, so of two conflicting
//! claims at least one sees the other (both may back off). Records whose holder's lock can be
//! taken are a dead server's and are removed. Conflicts follow [super::lease::conflicts], the same
//! rule as in one process; v1 only knew exact leases and subtree holds, so its restores were not
//! seen by other servers (#3703).
//!
//! Anything unreadable refuses the claim ([Refusal::Unavailable]): a doubt never lets two servers
//! into the same folder.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::lease::{Kind, conflicts};

/// The registry folder for this user: `~/.goat2/workspace-leases`, shared by every data dir.
pub fn default_dir(home: &Path) -> PathBuf {
    home.join(".goat2").join("workspace-leases")
}

/// One server's membership: its holder lock, held until drop.
#[derive(Debug)]
pub struct Registry {
    dir: PathBuf,
    holder: String,
    /// Held for life; `None` only after [Registry::crash] in tests.
    _lock: Option<File>,
    sequence: AtomicU64,
}

/// A published claim; its record is removed on drop.
#[derive(Debug)]
pub struct Record {
    file: PathBuf,
}

impl Drop for Record {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.file);
    }
}

/// Why a claim was not admitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A live server's claim conflicts; its kind.
    Busy(Kind),
    /// The registry could not be read or written; the detail is for the log.
    Unavailable(String),
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Exclusive => "exclusive",
        Kind::Shared => "shared",
        Kind::Restore => "restore",
    }
}

fn kind_of(name: &str) -> Option<Kind> {
    match name {
        "exclusive" => Some(Kind::Exclusive),
        "shared" => Some(Kind::Shared),
        "restore" => Some(Kind::Restore),
        _ => None,
    }
}

fn holder_file(dir: &Path, holder: &str) -> PathBuf {
    dir.join(format!("{holder}.holder"))
}

/// Whether the holder's server runs: true while its lock is held by someone else.
fn holder_alive(dir: &Path, holder: &str) -> Result<bool, String> {
    let file = holder_file(dir, holder);
    let probe = match File::open(&file) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(format!("{} could not be opened: {e}", file.display())),
    };
    probe_holder(probe, &file)
}

/// Tries the holder's lock through `probe`: free means its server is gone.
fn probe_holder(probe: File, file: &Path) -> Result<bool, String> {
    match probe.try_lock() {
        Ok(()) => {
            // Released explicitly: flock belongs to the open file, so a sibling spawn forked while
            // the probe was open would otherwise keep the lock and make the dead holder look alive.
            let _ = probe.unlock();
            Ok(false)
        }
        Err(std::fs::TryLockError::WouldBlock) => Ok(true),
        Err(std::fs::TryLockError::Error(e)) => {
            Err(format!("{} could not be checked: {e}", file.display()))
        }
    }
}

impl Registry {
    /// Joins the registry in `dir` until drop. Fails when the folder or the holder lock cannot be
    /// made.
    pub fn join(dir: &Path) -> std::io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let holder = uuid::Uuid::new_v4().simple().to_string();
        let file = holder_file(dir, &holder);
        let lock = OpenOptions::new()
            .create_new(true)
            .read(true)
            .write(true)
            .open(&file)?;
        if let Err(e) = lock.try_lock() {
            let _ = std::fs::remove_file(&file);
            return Err(std::io::Error::other(format!(
                "the holder lock could not be taken: {e}"
            )));
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            holder,
            _lock: Some(lock),
            sequence: AtomicU64::new(0),
        })
    }

    /// Tests: what a killed server leaves (its records and holder file, without its lock).
    #[cfg(test)]
    fn crash(mut self) {
        drop(self._lock.take());
        std::mem::forget(self);
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Publishes a claim on the canonical `key` and keeps it unless a live server's claim
    /// conflicts.
    pub fn claim(&self, kind: Kind, key: &Path) -> Result<Record, Refusal> {
        let Some(key_text) = key.to_str() else {
            return Err(Refusal::Unavailable(format!(
                "{} is not valid UTF-8",
                key.display()
            )));
        };
        let name = format!(
            "{}.{}",
            self.holder,
            self.sequence.fetch_add(1, Ordering::Relaxed) + 1
        );
        let draft = self.dir.join(format!("{name}.tmp"));
        let file = self.dir.join(format!("{name}.json"));
        let body =
            serde_json::json!({"holder": self.holder, "kind": kind_name(kind), "key": key_text});
        let written = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&self.dir)?;
            let mut out = File::create(&draft)?;
            out.write_all(body.to_string().as_bytes())?;
            out.sync_all()?;
            // Readers list .json files only, so a record is seen whole or not at all.
            std::fs::rename(&draft, &file)
        })();
        if let Err(e) = written {
            let _ = std::fs::remove_file(&draft);
            return Err(Refusal::Unavailable(format!(
                "a lease could not be recorded in {}: {e}",
                self.dir.display()
            )));
        }
        let record = Record { file };
        match self.scan(kind, key) {
            Ok(()) => Ok(record),
            Err(refusal) => Err(refusal),
        }
    }

    /// v1 `scan`: busy when another live server's record conflicts.
    fn scan(&self, kind: Kind, key: &Path) -> Result<(), Refusal> {
        let unavailable = |detail: String| Refusal::Unavailable(detail);
        let unreadable = |e: std::io::Error| {
            unavailable(format!("{} could not be read: {e}", self.dir.display()))
        };
        // Any entry that cannot be listed refuses the claim: it could be a conflicting record.
        let names: Vec<String> = std::fs::read_dir(&self.dir)
            .map_err(unreadable)?
            .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
            .collect::<Result<_, _>>()
            .map_err(unreadable)?;
        let mut alive: std::collections::HashMap<String, bool> = Default::default();
        for name in &names {
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            let holder = stem.split('.').next().unwrap_or_default();
            if holder == self.holder {
                continue;
            }
            let live = match alive.get(holder) {
                Some(live) => *live,
                None => {
                    let live = holder_alive(&self.dir, holder).map_err(unavailable)?;
                    alive.insert(holder.to_owned(), live);
                    if !live {
                        // Its lock was free: that server is gone and nothing it claimed is in use.
                        let prefix = format!("{holder}.");
                        for leftover in names.iter().filter(|n| n.starts_with(&prefix)) {
                            let _ = std::fs::remove_file(self.dir.join(leftover));
                        }
                    }
                    live
                }
            };
            if !live {
                continue;
            }
            let path = self.dir.join(name);
            let text = match std::fs::read_to_string(&path) {
                Ok(text) => text,
                // Released between the listing and this read.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => {
                    return Err(unavailable(format!(
                        "{} could not be read: {e}",
                        path.display()
                    )));
                }
            };
            let record: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
            let (Some(held_kind), Some(held_key)) = (
                record
                    .get("kind")
                    .and_then(|k| k.as_str())
                    .and_then(kind_of),
                record.get("key").and_then(|k| k.as_str()),
            ) else {
                return Err(unavailable(format!(
                    "{} is not a lease record",
                    path.display()
                )));
            };
            if conflicts(kind, key, held_kind, Path::new(held_key)) {
                return Err(Refusal::Busy(held_kind));
            }
        }
        Ok(())
    }
}

impl Drop for Registry {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(holder_file(&self.dir, &self.holder));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let reg = dir.path().join("leases");
        let wt = dir.path().join("wt");
        let inside = wt.join("sub");
        (dir, reg, wt, inside)
    }

    /// Waits (bounded, 10 s) until a crashed server's lock reads as free; false at the deadline.
    /// A sibling spawn forked while the lock was open keeps a copy of it until exec, and flock
    /// belongs to the open file, so for that window the dead server still looks alive (the safe
    /// direction: claims refuse). Returns instead of panicking so callers clean up first.
    fn wait_until_dead(reg: &Path, holder: &str) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while holder_alive(reg, holder) != Ok(false) {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[test]
    fn claims_of_two_servers_follow_the_lease_rules() {
        let (dir, reg, wt, inside) = folders();
        let a = Registry::join(&reg).unwrap();
        let b = Registry::join(&reg).unwrap();

        let restore = a.claim(Kind::Restore, &wt).unwrap();
        assert_eq!(
            b.claim(Kind::Shared, &inside).unwrap_err(),
            Refusal::Busy(Kind::Restore)
        );
        assert_eq!(
            b.claim(Kind::Shared, &wt).unwrap_err(),
            Refusal::Busy(Kind::Restore)
        );
        assert!(b.claim(Kind::Exclusive, dir.path()).is_err());
        assert!(b.claim(Kind::Restore, &inside).is_err());
        // A run does not start around it either; one already going there does not stop a restore.
        assert_eq!(
            b.claim(Kind::Shared, dir.path()).unwrap_err(),
            Refusal::Busy(Kind::Restore)
        );
        drop(restore);
        let around = b.claim(Kind::Shared, dir.path()).unwrap();
        let restore = a.claim(Kind::Restore, &wt).unwrap();
        drop((around, restore));

        let run = b.claim(Kind::Shared, &inside).unwrap();
        assert_eq!(
            a.claim(Kind::Restore, &wt).unwrap_err(),
            Refusal::Busy(Kind::Shared)
        );
        assert_eq!(
            a.claim(Kind::Exclusive, &wt).unwrap_err(),
            Refusal::Busy(Kind::Shared)
        );
        assert!(
            a.claim(Kind::Shared, &wt).is_ok(),
            "runs never exclude runs"
        );
        drop(run);
        assert!(a.claim(Kind::Restore, &wt).is_ok());
        // A refused claim leaves no record behind.
        let left: Vec<_> = std::fs::read_dir(&reg)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".json"))
            .collect();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_dead_servers_claims_are_dropped_and_a_bad_record_refuses() {
        let (_dir, reg, wt, inside) = folders();
        let live = Registry::join(&reg).unwrap();
        let dead = Registry::join(&reg).unwrap();
        let dead_holder = dead.holder.clone();
        std::mem::forget(dead.claim(Kind::Restore, &wt).unwrap());
        assert!(
            live.claim(Kind::Shared, &inside).is_err(),
            "alive, it holds"
        );
        dead.crash();
        assert!(
            wait_until_dead(&reg, &dead_holder),
            "the dead server's lock was not released within 10 s"
        );
        assert!(live.claim(Kind::Shared, &inside).is_ok());
        let names: Vec<String> = std::fs::read_dir(&reg)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with(&live.holder))
            .collect();
        assert!(names.is_empty(), "a dead server's files stay: {names:?}");

        let other = Registry::join(&reg).unwrap();
        std::fs::write(reg.join(format!("{}.9.json", other.holder)), "{").unwrap();
        assert!(matches!(
            live.claim(Kind::Shared, &wt),
            Err(Refusal::Unavailable(_))
        ));
    }

    /// A forked child that holds a copy of every descriptor, as a sibling spawn does between fork
    /// and exec; killed and reaped on drop, on every path.
    #[cfg(unix)]
    struct ForkedHolder(libc::pid_t);

    #[cfg(unix)]
    impl ForkedHolder {
        fn start() -> Self {
            // SAFETY: the child calls only pause (async-signal-safe) until it is killed.
            let pid = unsafe { libc::fork() };
            assert!(pid >= 0, "fork failed: {}", std::io::Error::last_os_error());
            if pid == 0 {
                loop {
                    unsafe { libc::pause() };
                }
            }
            Self(pid)
        }

        /// Kills the child (a zombie until reaped, so the pid cannot be reused meanwhile).
        fn kill(pid: libc::pid_t) {
            // SAFETY: the pid is our unreaped child.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }

    #[cfg(unix)]
    impl Drop for ForkedHolder {
        fn drop(&mut self) {
            Self::kill(self.0);
            // SAFETY: reaps our own child; retried when a signal interrupts the wait.
            while unsafe { libc::waitpid(self.0, std::ptr::null_mut(), 0) } < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() != std::io::ErrorKind::Interrupted {
                    // Not ours to wait for any more (ECHILD): nothing left to reap.
                    break;
                }
            }
        }
    }

    /// CI flake on goat2 8112ebb6711c (lease_registry.rs:327): a sibling spawn forked while the
    /// dead server's lock was open keeps a copy of it until exec, and flock belongs to the open
    /// file, so the lock outlives crash() for that window. Forced here with a child that keeps it.
    #[cfg(unix)]
    #[test]
    fn a_dead_servers_lock_kept_by_a_forked_sibling_frees_when_that_child_is_gone() {
        let (_dir, reg, wt, inside) = folders();
        let live = Registry::join(&reg).unwrap();
        let dead = Registry::join(&reg).unwrap();
        let holder = dead.holder.clone();
        std::mem::forget(dead.claim(Kind::Restore, &wt).unwrap());
        let sibling = ForkedHolder::start();
        dead.crash();
        assert_eq!(
            holder_alive(&reg, &holder),
            Ok(true),
            "the child's copy keeps the lock"
        );
        // The child goes away 200 ms later, as a sibling spawn reaches exec.
        let pid = sibling.0;
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            ForkedHolder::kill(pid);
        });
        let freed = wait_until_dead(&reg, &holder);
        let claimed = freed && live.claim(Kind::Shared, &inside).is_ok();
        // Joined and reaped before any assertion: the release thread's kill always precedes the
        // reap, so it can never reach a reused pid, and no path leaves the child running.
        release.join().unwrap();
        drop(sibling);
        assert!(freed, "the dead server's lock was not released within 10 s");
        assert!(claimed, "the dead server's claim was not dropped");
    }

    /// CI flake on goat2 (ci:full 48848671933, lease_registry.rs:348): the liveness probe itself takes the
    /// dead holder's lock; a sibling spawn forked while the probe was open kept a copy of it, so the
    /// lock outlived the probe and the dead server read as alive again. A dup of the probe stands in
    /// for the forked copy: once the probe returns, the holder must still read as dead.
    ///
    /// The dead holder is a holder file whose lock nobody holds, made without ever locking it. Made by
    /// join + crash, its lock outlived crash() whenever another test forked (a ForkedHolder, any spawn
    /// before exec) while it was open, and the first probe read it as alive (ci:full 48920363618,
    /// lease_registry.rs:462). A forked sibling runs throughout to show no fork can hold it.
    #[test]
    fn a_probe_copied_into_a_forked_sibling_does_not_revive_a_dead_holder() {
        let (_dir, reg, _wt, _inside) = folders();
        std::fs::create_dir_all(&reg).unwrap();
        let holder = "dead-server";
        drop(File::create(holder_file(&reg, holder)).unwrap());
        #[cfg(unix)]
        let _sibling = ForkedHolder::start();
        let probe = File::open(holder_file(&reg, holder)).unwrap();
        let forked_copy = probe.try_clone().unwrap();
        assert_eq!(probe_holder(probe, &holder_file(&reg, holder)), Ok(false));
        assert_eq!(
            holder_alive(&reg, holder),
            Ok(false),
            "the probe's lock outlived the probe in its copy"
        );
        drop(forked_copy);
    }
}
