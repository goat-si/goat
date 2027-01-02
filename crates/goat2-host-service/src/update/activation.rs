//! Launcher activation journal, rollback and version GC (#4768).
//!
//! Switching launchers changes up to three files (`goat2-host`, `goat2`, `goat2-pen`) one after the
//! other. Before the first change an activation journal (`<prefix>/versions/.activation.json`, flushed
//! to disk) records what the launchers pointed at; a switch that fails part way restores them, an
//! unmanaged restart that fails restores them, and an update that died part way is settled by the next
//! `update` ([recover]): back to the previous launchers when no server was restarted yet, forward to
//! the new version once its server was. Old versions and stale staging folders are then collected
//! ([collect_garbage]), never one a launcher, a GOAT service definition, this process or the
//! activation still names.

use super::*;
use serde::{Deserialize, Serialize};
use std::ops::ControlFlow;

/// The launcher names an update may switch.
pub const LAUNCHERS: [&str; 4] = ["goat2-host", "goat2", "goat2-pen", "goat2-pen-rust"];
/// The journal's file name in `<prefix>/versions`.
pub const JOURNAL: &str = ".activation.json";
/// The prefix of the folder in `<prefix>/versions` where `update --stage-only` keeps a verified
/// release's archive and signed checksums for its offline activation ([keep_release]).
pub const KEPT_PREFIX: &str = ".kept-";
/// A journal whose updater may still be running is never settled by another before this age.
pub const JOURNAL_STALE: std::time::Duration = std::time::Duration::from_secs(2 * 3600);
/// Staging (`.update.*`) and kept (`.kept-*`) folders older than this belong to no running update.
pub const STAGING_STALE: std::time::Duration = std::time::Duration::from_secs(6 * 3600);
/// Published versions kept besides every protected one ([collect_garbage]).
pub const KEEP_NEWEST: usize = 3;

/// Holds the launcher and prefix locks until dropped, in that order.
#[derive(Debug)]
pub struct UpdateLock {
    _launcher: fs::File,
    _prefix: fs::File,
}

/// Why [lock_update] fails while another update holds a lock.
const UPDATE_RUNNING: &str = "another update is running; try again when it ends";

fn lock_file(path: &Path) -> Result<fs::File, String> {
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file() || m.file_type().is_symlink()) {
        return Err("the update lock is not a regular file".into());
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).truncate(false).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options
        .open(path)
        .map_err(|e| format!("cannot open update lock: {e}"))?;
    if !file
        .metadata()
        .map_err(|e| format!("cannot inspect update lock: {e}"))?
        .is_file()
    {
        return Err("the update lock is not a regular file".into());
    }
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(fs::TryLockError::WouldBlock) => Err(UPDATE_RUNNING.into()),
        Err(fs::TryLockError::Error(e)) => Err(format!("cannot lock update: {e}")),
    }
}

/// Locks the shared launcher identity first, then the installation prefix.
pub fn lock_update(prefix: &Path) -> Result<UpdateLock, String> {
    #[cfg(unix)]
    let bin = crate::config::home_dir()
        .ok_or("no HOME for launchers")?
        .join(".local/bin");
    #[cfg(not(unix))]
    let bin = prefix.join("bin");
    fs::create_dir_all(&bin).map_err(|e| format!("cannot create launcher directory: {e}"))?;
    let bin =
        fs::canonicalize(&bin).map_err(|e| format!("cannot resolve launcher directory: {e}"))?;
    let home = crate::config::home_dir().ok_or("no HOME for update locks")?;
    let locks = home.join(".goat2/update-locks");
    fs::create_dir_all(&locks).map_err(|e| format!("cannot create update lock directory: {e}"))?;
    use sha2::{Digest, Sha256};
    #[cfg(unix)]
    let key = {
        use std::os::unix::ffi::OsStrExt;
        Sha256::digest(bin.as_os_str().as_bytes())
    };
    #[cfg(not(unix))]
    let key = Sha256::digest(bin.to_string_lossy().as_bytes());
    let name: String = key.iter().map(|byte| format!("{byte:02x}")).collect();
    let launcher = lock_file(&locks.join(name))?;
    fs::create_dir_all(prefix)
        .map_err(|e| format!("cannot create update prefix {}: {e}", prefix.display()))?;
    let prefix = lock_file(&prefix.join("update.lock"))?;
    Ok(UpdateLock {
        _launcher: launcher,
        _prefix: prefix,
    })
}

/// Locks only the prefix, waiting up to `wait` for an update that holds it: for a service command, which changes no launcher.
/// Taken before the lock of the data folder, in the order an update takes them.
pub(crate) fn lock_prefix_within(
    prefix: &Path,
    wait: std::time::Duration,
) -> Result<fs::File, String> {
    lock_within(wait, || lock_file(&prefix.join("update.lock")))
}

/// [lock_update], waiting up to `wait` for an update that holds it.
pub fn lock_update_within(prefix: &Path, wait: std::time::Duration) -> Result<UpdateLock, String> {
    lock_within(wait, || lock_update(prefix))
}

fn lock_within<T>(
    wait: std::time::Duration,
    lock: impl Fn() -> Result<T, String>,
) -> Result<T, String> {
    let deadline = std::time::Instant::now() + wait;
    loop {
        match lock() {
            Err(e) if e == UPDATE_RUNNING && std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            result => return result,
        }
    }
}

/// One launcher file before a switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum LauncherState {
    Absent,
    /// A symlink (Unix launchers) to `target`.
    Link {
        target: PathBuf,
    },
    /// A file (Windows `.cmd` shims) with these contents.
    File {
        contents: String,
    },
}

/// The launchers in `bin` before a switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherSnapshot {
    pub bin: PathBuf,
    pub entries: Vec<(String, LauncherState)>,
}

/// The file of launcher `name` in `bin`.
#[must_use]
pub fn launcher_file(bin: &Path, name: &str) -> PathBuf {
    if cfg!(windows) {
        bin.join(format!("{name}.cmd"))
    } else {
        bin.join(name)
    }
}

fn read_state(path: &Path) -> Result<LauncherState, String> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(LauncherState::Absent),
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        Ok(meta) if meta.file_type().is_symlink() => Ok(LauncherState::Link {
            target: fs::read_link(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?,
        }),
        Ok(meta) if meta.is_file() && meta.len() <= 64 * 1024 => Ok(LauncherState::File {
            contents: fs::read_to_string(path)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?,
        }),
        Ok(_) => Err(format!("{} is not a launcher", path.display())),
    }
}

/// Reads the launchers in `bin`.
pub fn snapshot_launchers(bin: &Path) -> Result<LauncherSnapshot, String> {
    let entries = LAUNCHERS
        .iter()
        .map(|name| Ok(((*name).to_owned(), read_state(&launcher_file(bin, name))?)))
        .collect::<Result<_, String>>()?;
    Ok(LauncherSnapshot {
        bin: bin.to_path_buf(),
        entries,
    })
}

/// Puts every launcher back as `snapshot` recorded it (each one replaced atomically).
pub fn restore_launchers(snapshot: &LauncherSnapshot) -> Result<(), String> {
    let mut failures = Vec::new();
    for (name, want) in &snapshot.entries {
        let path = launcher_file(&snapshot.bin, name);
        if read_state(&path).as_ref() == Ok(want) {
            continue;
        }
        let tmp = snapshot
            .bin
            .join(format!(".goat2-restore.{}", uuid::Uuid::new_v4().simple()));
        let result = match want {
            LauncherState::Absent => match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e.to_string()),
                _ => Ok(()),
            },
            LauncherState::Link { target } => {
                #[cfg(unix)]
                let made = std::os::unix::fs::symlink(target, &tmp);
                #[cfg(not(unix))]
                let made: io::Result<()> = Err(io::Error::other(format!(
                    "cannot link to {}",
                    target.display()
                )));
                made.and_then(|()| fs::rename(&tmp, &path))
                    .map_err(|e| e.to_string())
            }
            LauncherState::File { contents } => fs::File::create(&tmp)
                .and_then(|mut f| f.write_all(contents.as_bytes()).and_then(|()| f.sync_all()))
                .and_then(|()| fs::rename(&tmp, &path))
                .map_err(|e| e.to_string()),
        };
        let _ = fs::remove_file(&tmp);
        if let Err(e) = result {
            failures.push(format!("{}: {e}", path.display()));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "could not restore launchers ({})",
            failures.join("; ")
        ))
    }
}

/// What the next `update` does with a journal its updater left behind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnCrash {
    /// No server was restarted onto the new version yet: the previous launchers come back.
    Restore,
    /// The server already runs the new version: the switch is finished.
    Complete,
}

/// `<prefix>/versions/.activation.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Journal {
    pub pid: u32,
    pub started_ms: u64,
    pub target: PathBuf,
    pub previous: LauncherSnapshot,
    pub on_crash: OnCrash,
}

fn journal_path(prefix: &Path) -> PathBuf {
    prefix.join("versions").join(JOURNAL)
}

/// Writes `path` atomically: a durably flushed temporary file renamed over it, then its folder
/// flushed (Unix), so a crash leaves the old or the new contents, never a torn file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    goat2_host_kit::durable_fs::write_file_atomic(path, bytes)
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// A launcher switch in progress: the journal is on disk until [Activation::commit] or
/// [Activation::roll_back]. Dropped without either (a panic), it stays for [recover].
#[derive(Debug)]
pub struct Activation {
    prefix: PathBuf,
    home: Option<PathBuf>,
    journal: Journal,
}

impl Activation {
    fn owns_journal(&self) -> bool {
        fs::read(journal_path(&self.prefix))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Journal>(&bytes).ok())
            .is_some_and(|journal| {
                journal.pid == self.journal.pid && journal.started_ms == self.journal.started_ms
            })
    }

    /// Records the launchers, writes the journal, then runs `switch`. A switch that fails part way
    /// restores every launcher it already changed. The hosts in `home` end their fenced sessions first.
    pub fn switch(
        prefix: &Path,
        bin: &Path,
        home: Option<&Path>,
        target: &Path,
        on_crash: OnCrash,
        switch: impl FnOnce() -> Result<(), String>,
    ) -> Result<Self, String> {
        let journal = Journal {
            pid: std::process::id(),
            started_ms: now_ms(),
            target: target.to_path_buf(),
            previous: snapshot_launchers(bin)?,
            on_crash,
        };
        let _ended = super::end_sessions::end_fenced_sessions(home)?;
        let bytes = serde_json::to_vec_pretty(&journal).map_err(|e| e.to_string())?;
        write_atomic(&journal_path(prefix), &bytes)?;
        let activation = Self {
            prefix: prefix.to_path_buf(),
            home: home.map(Path::to_path_buf),
            journal,
        };
        if let Err(e) = switch() {
            return Err(match activation.roll_back() {
                Ok(()) => format!("{e}; the previous launchers were restored"),
                Err(r) => format!("{e}; {r}"),
            });
        }
        Ok(activation)
    }

    /// From now on a crash leaves the launchers on the new version ([OnCrash::Complete]): called right
    /// before the old server is stopped, since a server may then already run the new version.
    pub fn now_complete_on_crash(&mut self) -> Result<(), String> {
        if !self.owns_journal() {
            return Err("activation journal belongs to another update".into());
        }
        self.journal.on_crash = OnCrash::Complete;
        let bytes = serde_json::to_vec_pretty(&self.journal).map_err(|e| e.to_string())?;
        write_atomic(&journal_path(&self.prefix), &bytes)
    }

    /// The previous launchers, as recorded before the switch.
    #[must_use]
    pub fn previous(&self) -> &LauncherSnapshot {
        &self.journal.previous
    }

    /// The activation is final: the journal goes.
    pub fn commit(self) {
        if self.owns_journal() {
            let _ = fs::remove_file(journal_path(&self.prefix));
        }
    }

    /// Restores the previous launchers, then the journal goes (it stays when they cannot be restored,
    /// so the next update tries again).
    pub fn roll_back(self) -> Result<(), String> {
        if !self.owns_journal() {
            return Err("activation journal belongs to another update".into());
        }
        let _ended = end_or_warn(self.home.as_deref());
        restore_launchers(&self.journal.previous)?;
        let _ = fs::remove_file(journal_path(&self.prefix));
        Ok(())
    }
}

/// For a way back. A broken version must not stay linked, so it does not wait for sessions that do not end.
pub(crate) fn end_or_warn(home: Option<&Path>) -> Option<super::end_sessions::FencedSessionsEnded> {
    super::end_sessions::end_fenced_sessions(home)
        .inspect_err(
            |error| tracing::warn!(%error, "the links change with fenced sessions running"),
        )
        .ok()
}

use goat2_host_kit::primitives::now_ms;

/// Settles an activation journal an earlier update left: unless its updater may still run (`alive`
/// says its pid runs and it is younger than [JOURNAL_STALE]), the launchers go back to the previous
/// version ([OnCrash::Restore]) or on to the new one when it is still there ([OnCrash::Complete],
/// through `complete(target)`). Answers what it did; None when there was nothing to settle.
pub fn recover(
    prefix: &Path,
    home: Option<&Path>,
    now_ms: u64,
    alive: impl Fn(u32) -> bool,
    complete: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Option<String>, String> {
    recover_inner(prefix, None, home, now_ms, alive, complete)
}

/// Settle only a journal for the launcher directory whose lock the caller holds.
pub fn recover_for_bin(
    prefix: &Path,
    bin: &Path,
    home: Option<&Path>,
    now_ms: u64,
    alive: impl Fn(u32) -> bool,
    complete: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Option<String>, String> {
    recover_inner(prefix, Some(bin), home, now_ms, alive, complete)
}

fn recover_inner(
    prefix: &Path,
    bin: Option<&Path>,
    home: Option<&Path>,
    now_ms: u64,
    alive: impl Fn(u32) -> bool,
    complete: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Option<String>, String> {
    let path = journal_path(prefix);
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    let Ok(journal) = serde_json::from_slice::<Journal>(&bytes) else {
        // A torn or foreign file names nothing to restore.
        let _ = fs::remove_file(&path);
        return Ok(Some("removed an unreadable activation journal".to_owned()));
    };
    let young = now_ms.saturating_sub(journal.started_ms)
        < u64::try_from(JOURNAL_STALE.as_millis()).unwrap_or(u64::MAX);
    let updater_alive = journal.pid != std::process::id() && young && alive(journal.pid);
    if let Some(bin) = bin {
        let expected =
            fs::canonicalize(bin).map_err(|e| format!("cannot resolve launcher directory: {e}"))?;
        let recorded = match fs::canonicalize(&journal.previous.bin) {
            Ok(dir) => dir,
            Err(e) if e.kind() == io::ErrorKind::NotFound && !updater_alive => {
                let _ = fs::remove_file(&path);
                return Ok(Some(
                    "removed an activation journal whose launcher directory no longer exists"
                        .to_owned(),
                ));
            }
            Err(e) => return Err(format!("cannot resolve journal launcher directory: {e}")),
        };
        if expected != recorded {
            return Err(
                "activation journal names a different launcher directory; refusing recovery".into(),
            );
        }
    }
    if updater_alive {
        return Err("another update is switching launchers now; try again when it ends".into());
    }
    let _ended = end_or_warn(home);
    let done = match journal.on_crash {
        OnCrash::Complete if journal.target.is_dir() => complete(&journal.target).map(|()| {
            format!(
                "finished switching launchers to {}",
                journal.target.display()
            )
        }),
        _ => restore_launchers(&journal.previous)
            .map(|()| "restored the launchers an interrupted update had changed".to_owned()),
    }?;
    let _ = fs::remove_file(&path);
    Ok(Some(done))
}

/// The version folders a launcher state points into (`versions/<v>/...`).
fn versions_named_by(state: &LauncherState, versions: &Path) -> Vec<String> {
    let text = match state {
        LauncherState::Absent => return Vec::new(),
        LauncherState::Link { target } => target.to_string_lossy().into_owned(),
        LauncherState::File { contents } => contents.clone(),
    };
    versions_named_in(&text, versions)
}

/// Every `versions/<v>` (either separator) `text` names, `<v>` being a folder in `versions`. On Windows, where a path has
/// many spellings, the name alone counts ([old_versions::names]).
fn versions_named_in(text: &str, versions: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(versions) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|name| !name.starts_with('.') || is_win_installer_staging_name(name))
        .filter(|name| {
            #[cfg(windows)]
            if old_versions::names(&[text.to_owned()], name) {
                return true;
            }
            ["/", "\\"].iter().any(|sep| {
                ["/", "\\"].iter().any(|end| {
                    text.contains(&format!("versions{sep}{name}{end}"))
                        || text.ends_with(&format!("versions{sep}{name}"))
                })
            })
        })
        .collect()
}

fn is_win_installer_staging_name(name: &str) -> bool {
    cfg!(windows)
        && name
            .strip_prefix(".i-")
            .is_some_and(|hex| hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[cfg(windows)]
fn is_win_installer_staging_dir(path: &Path, name: &str) -> bool {
    if !is_win_installer_staging_name(name) {
        return false;
    }
    // Fail closed on any published layout (root `goat2-host.exe`) or unreadable metadata.
    if !matches!(
        fs::symlink_metadata(path.join("goat2-host.exe")),
        Err(e) if e.kind() == io::ErrorKind::NotFound
    ) {
        return false;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return false;
    };
    let (mut empty, mut has_artifact) = (true, false);
    for entry in entries {
        let Ok(entry) = entry else { return false };
        empty = false;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            "SHA256SUMS" | "SHA256SUMS.sig" | "u" | "version"
        ) || name.ends_with(".zip")
        {
            has_artifact = true;
        }
    }
    empty || has_artifact
}

#[cfg(not(windows))]
fn is_win_installer_staging_dir(_path: &Path, _name: &str) -> bool {
    false
}

/// The texts of this user's GOAT service definitions that may name a version folder: systemd user
/// units (in every folder the running user manager reads, and the configured ones) with their
/// `*.d` drop-ins, and launchd agents, whose name holds `goat2`. `None` when they cannot all be
/// read, or the manager answers but cannot say where its units are: garbage collection then
/// removes nothing, since a version a service still names must never go.
#[must_use]
pub fn service_definition_texts() -> Option<Vec<String>> {
    let all = service_definitions(crate::config::home_dir().as_deref())?;
    Some(all.into_iter().map(|(_, text)| text).collect())
}

/// [service_definition_texts] of the account whose home folder is `home`, each with its file.
#[must_use]
pub fn service_definitions(home: Option<&Path>) -> Option<Vec<(PathBuf, String)>> {
    let managed = crate::service::systemd::manager_unit_dirs().ok()?;
    let mut dirs = managed.unwrap_or_default();
    dirs.extend(usual_dirs(home));
    definitions_in(&dirs)
}

/// [service_definitions] without asking a manager for its folders.
#[must_use]
pub fn usual_definitions(home: Option<&Path>) -> Option<Vec<(PathBuf, String)>> {
    definitions_in(&usual_dirs(home))
}

fn usual_dirs(home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = home {
        dirs.push(home.join(".config/systemd/user"));
        dirs.push(crate::service::launchd::agents_dir(home));
    }
    if let Some(config) = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        && config.is_absolute()
    {
        dirs.push(config.join("systemd/user"));
    }
    dirs
}

/// Every `goat2` definition in `dirs` (a missing folder holds none), drop-in folders included;
/// `None` as soon as one cannot be read.
fn definitions_in(dirs: &[PathBuf]) -> Option<Vec<(PathBuf, String)>> {
    let mut texts = Vec::new();
    for dir in dirs {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for entry in entries {
            let entry = entry.ok()?;
            if !entry.file_name().to_string_lossy().contains("goat2") {
                continue;
            }
            let path = entry.path();
            if path.is_dir() {
                for drop_in in fs::read_dir(&path).ok()? {
                    let drop_in = drop_in.ok()?.path();
                    let text = fs::read_to_string(&drop_in).ok()?;
                    texts.push((drop_in, text));
                }
            } else {
                let text = fs::read_to_string(&path).ok()?;
                texts.push((path, text));
            }
        }
    }
    Some(texts)
}

/// What [collect_garbage] must never remove.
#[derive(Debug, Default)]
pub struct Protected {
    /// Version folder names.
    pub versions: std::collections::BTreeSet<String>,
    /// The service definitions they come from.
    pub definitions: Vec<String>,
}

impl Protected {
    /// Protects the versions named by the launchers in `bin` now, by `previous` (the launchers before
    /// this update), by `paths` (this process, the new target, the service's registered binary) and by
    /// every text in `definitions`.
    #[must_use]
    pub fn gather(
        versions: &Path,
        bin: &Path,
        previous: Option<&LauncherSnapshot>,
        paths: &[&Path],
        definitions: &[String],
    ) -> Self {
        let mut protect = Self {
            definitions: definitions.to_vec(),
            ..Self::default()
        };
        let current = snapshot_launchers(bin).ok();
        for snapshot in current.iter().chain(previous) {
            for (_, state) in &snapshot.entries {
                protect.versions.extend(versions_named_by(state, versions));
            }
        }
        for path in paths {
            protect
                .versions
                .extend(versions_named_in(&path.to_string_lossy(), versions));
            if let Ok(real) = fs::canonicalize(path) {
                protect
                    .versions
                    .extend(versions_named_in(&real.to_string_lossy(), versions));
            }
        }
        for text in definitions {
            protect.versions.extend(versions_named_in(text, versions));
        }
        protect
    }
}

/// What [collect_garbage] did.
#[derive(Debug, Default)]
pub struct Collected {
    pub removed: Vec<PathBuf>,
    /// Why folders stayed that nothing names, the one that ended the cleanup first.
    pub kept: Vec<String>,
}

/// Removes stale staging (`.update.*`) and kept (`.kept-*`) folders older than [STAGING_STALE], and
/// every published version beyond the `keep_newest` most recent that `protected` does not name.
/// On Windows a folder in use is left ([old_versions]).
pub fn collect_garbage(
    versions: &Path,
    protected: &Protected,
    keep_newest: usize,
    now: std::time::SystemTime,
) -> Collected {
    let mut done = Collected::default();
    let Ok(entries) = fs::read_dir(versions) else {
        return done;
    };
    let age = |meta: &fs::Metadata| {
        meta.modified()
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .unwrap_or_default()
    };
    #[cfg(windows)]
    let (remove, is_left_over, most) = (
        |path: &Path| old_versions::remove_unused(path, &protected.definitions),
        old_versions::is_left_over,
        // A folder takes about half a second, and the update waits for it. The next ones remove the rest.
        10,
    );
    #[cfg(not(windows))]
    let (remove, is_left_over, most) = (
        |path: &Path| {
            let gone = fs::remove_dir_all(path);
            let why = |e| format!("{}: {e}", path.display());
            ControlFlow::<String, _>::Continue(gone.map_err(why))
        },
        |_: &str| false,
        usize::MAX,
    );
    // Answers whether the cleanup goes on.
    let mut take = |path: PathBuf| {
        if done.removed.len() >= most {
            return false;
        }
        match remove(&path) {
            ControlFlow::Continue(Ok(())) => done.removed.push(path),
            ControlFlow::Continue(Err(why)) => done.kept.push(why),
            ControlFlow::Break(why) => {
                done.kept.insert(0, why);
                return false;
            }
        }
        true
    };
    let mut published: Vec<(std::time::SystemTime, String, PathBuf)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if !meta.is_dir() || meta.file_type().is_symlink() {
            continue;
        }
        let is_win_installer_staging =
            !protected.versions.contains(&name) && is_win_installer_staging_dir(&path, &name);
        let is_staging = name.starts_with(".update.")
            || name.starts_with(KEPT_PREFIX)
            || is_win_installer_staging;
        if is_left_over(&name) || (is_staging && age(&meta) > STAGING_STALE) {
            if !take(path) {
                return done;
            }
            continue;
        }
        if name.starts_with('.') || !valid_version(&name) {
            continue;
        }
        published.push((meta.modified().unwrap_or(now), name, path));
    }
    published.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (_, name, path) in published.into_iter().skip(keep_newest).rev() {
        if !protected.versions.contains(&name) && !take(path) {
            break;
        }
    }
    done
}

/// The folder where `update --stage-only` keeps release `version`'s archive and signed checksums.
#[must_use]
pub fn kept_dir(prefix: &Path, version: &str) -> PathBuf {
    prefix
        .join("versions")
        .join(format!("{KEPT_PREFIX}{version}"))
}

/// Moves a downloaded, verified release's files into [kept_dir] under the names `update --archive`
/// verifies offline (`SHA256SUMS`, `SHA256SUMS.sig` and the ML-DSA-65 signature beside the archive).
pub fn keep_release(
    prefix: &Path,
    version: &str,
    archive: &Path,
    sums: &Path,
    sig: &Path,
    mldsa_sig: Option<&Path>,
) -> Result<PathBuf, String> {
    let dir = kept_dir(prefix, version);
    match fs::remove_dir_all(&dir) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            return Err(format!("cannot clear {}: {e}", dir.display()));
        }
        _ => {}
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let name = archive.file_name().ok_or("archive has no name")?;
    let kept = dir.join(name);
    let mut moves = vec![
        (archive, kept.clone()),
        (sums, dir.join("SHA256SUMS")),
        (sig, dir.join("SHA256SUMS.sig")),
    ];
    if let Some(mldsa) = mldsa_sig {
        moves.push((mldsa, dir.join(pq::SIGNATURE_FILE)));
    }
    for (from, to) in moves {
        if let Err(e) = fs::rename(from, &to) {
            let _ = fs::remove_dir_all(&dir);
            return Err(format!("cannot keep {}: {e}", from.display()));
        }
    }
    Ok(kept)
}

/// The archive [keep_release] kept for `version`, when it is there.
#[must_use]
pub fn kept_release(prefix: &Path, version: &str) -> Option<PathBuf> {
    let dir = kept_dir(prefix, version);
    fs::read_dir(&dir)
        .ok()?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .find(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("goat2-host-"))
        })
        .filter(|_| dir.join("SHA256SUMS").is_file() && dir.join("SHA256SUMS.sig").is_file())
}

#[cfg(test)]
#[path = "activation_tests.rs"]
mod tests;
