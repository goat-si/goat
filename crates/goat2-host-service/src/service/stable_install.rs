//! A stable path for the macOS launchd service's `goat2-host` across updates.
//!
//! macOS TCC keys Full Disk Access, Screen Recording and Accessibility grants for a command-line
//! binary by its resolved path plus its designated requirement. Release builds keep one designated
//! requirement across versions (Developer ID team U9ATA49N28, identifier `goat2-host`), but every
//! update used to register a new `<prefix>/versions/<version>/goat2-host`, so each update dropped
//! the grants, and a headless Mac then waited forever on a consent prompt nobody answers.
//!
//! The service therefore runs `<prefix>/current/<label>/goat2-host`: a real folder holding a copy
//! of the active version (APFS clones it, so it costs no space there). A new version is copied
//! beside it and swapped in with one atomic exchange; the old copy is kept in
//! `<prefix>/previous/<label>/` after a commit, or swapped back on revert. A symlink would not
//! do: TCC resolves it and keys the grant on the versioned target.
//!
//! Callers hold the service's unit lock for `label` while they use this module.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

/// Folder under the prefix that holds each service's active copy.
pub const CURRENT_DIR: &str = "current";
/// Folder under the prefix that keeps each service's last replaced copy.
pub const PREVIOUS_DIR: &str = "previous";
/// File in an active copy naming the version it holds.
pub const VERSION_MARKER: &str = ".goat2-version";
/// File in a copy naming the staging run that made it; the swap journal refers to it.
const INSTALL_ID: &str = ".goat2-install-id";
const HOST: &str = "goat2-host";

/// Where a service's stable copy lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
    label: String,
}

/// A managed `goat2-host` a service can be registered from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub prefix: PathBuf,
    pub dir: PathBuf,
    pub version: String,
}

/// A copy of a version staged beside the stable folder, not yet active.
#[derive(Debug)]
pub struct Staged {
    layout: Layout,
    path: PathBuf,
    id: String,
    note: Option<String>,
}

/// A swapped-in copy that is either committed or reverted.
#[derive(Debug)]
pub struct Activation {
    layout: Layout,
    aside: PathBuf,
    had_old: bool,
}

impl Layout {
    /// Whether the stable copy holds `version` with the same `goat2-host` as `source`.
    pub fn holds(&self, source: &Path, version: &str) -> bool {
        self.version().ok().flatten().as_deref() == Some(version)
            && fs::symlink_metadata(self.exe()).is_ok_and(|m| m.is_file())
            && matches!(
                (file_digest(&source.join(HOST)), file_digest(&self.exe())),
                (Ok(a), Ok(b)) if a == b
            )
    }

    /// The stable copy of the service `label` under `prefix` (which must exist).
    pub fn new(prefix: &Path, label: &str) -> Result<Self, String> {
        let valid = !label.is_empty()
            && !label.starts_with('.')
            && label
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
        if !valid {
            return Err(format!(
                "invalid service label for a stable install: {label:?}"
            ));
        }
        let root = fs::canonicalize(prefix)
            .map_err(|e| format!("canonicalize prefix {}: {e}", prefix.display()))?;
        Ok(Self {
            root,
            label: label.to_owned(),
        })
    }

    /// `<prefix>/current/<label>`: the folder the service runs from.
    pub fn dir(&self) -> PathBuf {
        self.root.join(CURRENT_DIR).join(&self.label)
    }

    /// `<prefix>/current/<label>/goat2-host`: the path launchd starts and TCC grants stick to.
    pub fn exe(&self) -> PathBuf {
        self.dir().join(HOST)
    }

    /// `<prefix>/previous/<label>`: the copy the last committed update replaced.
    pub fn previous(&self) -> PathBuf {
        self.root.join(PREVIOUS_DIR).join(&self.label)
    }

    /// The version the stable folder holds; None when there is no stable folder yet.
    pub fn version(&self) -> Result<Option<String>, String> {
        let dir = self.dir();
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", dir.display())),
            Ok(m) if m.is_dir() => read_marker(&dir).map(Some),
            Ok(_) => Err(format!("{} is not a folder", dir.display())),
        }
    }

    /// Copy the version folder `source` beside the stable folder and mark it as `version`.
    pub fn prepare(&self, source: &Path, version: &str) -> Result<Staged, String> {
        validate_version(version)?;
        let meta = fs::symlink_metadata(source)
            .map_err(|e| format!("version folder {}: {e}", source.display()))?;
        if !meta.is_dir() {
            return Err(format!(
                "version folder {} is not a folder",
                source.display()
            ));
        }
        let host = source.join(HOST);
        if !fs::symlink_metadata(&host).is_ok_and(|m| m.is_file()) {
            return Err(format!("{} is not a file", host.display()));
        }
        let (parent, relinked) = self.current_folder(source)?;
        let note = match (relinked, self.recover(&parent)?) {
            (Some(a), Some(b)) => Some(format!("{a}; {b}")),
            (a, b) => a.or(b),
        };
        self.remove_leftovers(&parent)?;
        let id = uuid::Uuid::new_v4().simple().to_string();
        let staged = Staged {
            layout: self.clone(),
            path: parent.join(format!(".{}.next.{id}", self.label)),
            id,
            note,
        };
        copy_tree(source, &staged.path, true).map_err(|e| {
            format!(
                "copy {} to {}: {e}",
                source.display(),
                staged.path.display()
            )
        })?;
        let mut marker = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(staged.path.join(VERSION_MARKER))
            .map_err(|e| format!("write version marker: {e}"))?;
        writeln!(marker, "{version}").map_err(|e| format!("write version marker: {e}"))?;
        marker
            .sync_all()
            .map_err(|e| format!("write version marker: {e}"))?;
        write_synced(&staged.path.join(INSTALL_ID), &staged.id)?;
        if file_digest(&host)? != file_digest(&staged.path.join(HOST))? {
            return Err("copied goat2-host differs from its version folder".into());
        }
        Ok(staged)
    }

    /// `<prefix>/current/.<label>.swap`: names the staged copy of a swap not yet settled.
    fn journal(&self) -> PathBuf {
        self.root
            .join(CURRENT_DIR)
            .join(format!(".{}.swap", self.label))
    }

    /// `<prefix>/current` as a real folder outside `source`, to stage the copy in. A link there that
    /// leads into `<prefix>/versions` or into `source` (made by hand: `current -> versions/<v>`, #5517)
    /// is replaced by a real folder: staging through it copied the version folder into itself until
    /// the path was too long. Stable copies and swap journals an earlier install made through the
    /// link move into the new folder, so a registered `<prefix>/current/<label>/goat2-host` keeps
    /// resolving; the rest of the folder it named stays. A link elsewhere (a `current` moved to
    /// another disk) is followed, a link that does not resolve is refused, and any `current` inside
    /// `source` is refused. Returns the folder and, when a link was replaced, a note saying so.
    fn current_folder(&self, source: &Path) -> Result<(PathBuf, Option<String>), String> {
        let parent = self.root.join(CURRENT_DIR);
        let source = fs::canonicalize(source)
            .map_err(|e| format!("version folder {}: {e}", source.display()))?;
        let mut note = None;
        if fs::symlink_metadata(&parent).is_ok_and(|m| m.file_type().is_symlink()) {
            let target = fs::canonicalize(&parent).map_err(|e| {
                format!(
                    "{} is a link GOAT cannot follow ({e}); fix or remove it, then install again",
                    parent.display()
                )
            })?;
            let versions = self.root.join("versions");
            let versions = fs::canonicalize(&versions).unwrap_or(versions);
            if target.starts_with(&versions) || target.starts_with(&source) {
                self.replace_current_link(&parent, &target)?;
                note = Some(format!(
                    "{} was a link to {}; it is a folder of its own now",
                    parent.display(),
                    target.display()
                ));
            }
        }
        fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        let resolved =
            fs::canonicalize(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        if resolved.starts_with(&source) {
            return Err(format!(
                "refusing to copy {} into itself: {} is inside it",
                source.display(),
                parent.display()
            ));
        }
        Ok((parent, note))
    }

    /// Replace the link `current` (resolving to `target`) by a real folder holding the stable copies
    /// (`<label>/` with a version marker) and swap journals found in `target`, in one atomic swap.
    fn replace_current_link(&self, current: &Path, target: &Path) -> Result<(), String> {
        let fresh = self.root.join(format!(
            ".{CURRENT_DIR}.new.{}",
            uuid::Uuid::new_v4().simple()
        ));
        fs::create_dir(&fresh).map_err(|e| format!("{}: {e}", fresh.display()))?;
        let mut moved = Vec::new();
        let mut gather = || -> Result<(), String> {
            for entry in fs::read_dir(target).map_err(|e| format!("{}: {e}", target.display()))? {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name();
                let kind = entry.file_type().map_err(|e| e.to_string())?;
                let journal = kind.is_file() && name.to_string_lossy().ends_with(".swap");
                let stable = kind.is_dir() && entry.path().join(VERSION_MARKER).is_file();
                if journal || stable {
                    fs::rename(entry.path(), fresh.join(&name)).map_err(|e| {
                        format!("move {} out of the link: {e}", entry.path().display())
                    })?;
                    moved.push(name);
                }
            }
            exchange(&fresh, current)
                .map_err(|e| format!("replace the link {}: {e}", current.display()))
        };
        if let Err(e) = gather() {
            // Put back what moved, so the link still finds it.
            for name in &moved {
                let _ = fs::rename(fresh.join(name), target.join(name));
            }
            let _ = fs::remove_dir(&fresh);
            return Err(e);
        }
        // The link now sits at the fresh path: only the link goes.
        fs::remove_file(&fresh).map_err(|e| format!("{}: {e}", fresh.display()))
    }

    /// Settle a swap an earlier run started but never committed or reverted (it was killed at the
    /// plist replacement, bootstrap or verification). When the stable folder carries the journal's
    /// install id the swap happened, so the folder set aside holds the replaced, known-good copy:
    /// keep it as `previous/<label>`. Otherwise the folder set aside is a disposable staged copy.
    fn recover(&self, parent: &Path) -> Result<Option<String>, String> {
        let journal = self.journal();
        let id = match fs::read_to_string(&journal) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("{}: {e}", journal.display())),
            Ok(text) => text.trim().to_owned(),
        };
        let mut note = None;
        if !id.is_empty() && id.chars().all(|c| c.is_ascii_hexdigit()) {
            let aside = parent.join(format!(".{}.next.{id}", self.label));
            // Only a missing id proves the swap did not happen (or was reverted); any other read
            // error leaves the state unknown, so keep the journal and the copy aside.
            let id_path = self.dir().join(INSTALL_ID);
            let swapped = match fs::read_to_string(&id_path) {
                Ok(current) => current.trim() == id,
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => {
                    return Err(format!(
                        "cannot tell whether an interrupted update swapped {}: {}: {e}",
                        self.dir().display(),
                        id_path.display()
                    ));
                }
            };
            if swapped && fs::symlink_metadata(&aside).is_ok_and(|m| m.is_dir()) {
                let version = read_marker(&aside).unwrap_or_else(|_| "unknown".into());
                self.keep_previous(&aside)?;
                note = Some(format!(
                    "an interrupted update had replaced version {version}; it is kept at {}",
                    self.previous().display()
                ));
            }
        }
        fs::remove_file(&journal).map_err(|e| format!("{}: {e}", journal.display()))?;
        Ok(note)
    }

    /// Make `aside` the kept copy `previous/<label>`, replacing the older one.
    fn keep_previous(&self, aside: &Path) -> Result<(), String> {
        let previous = self.previous();
        let parent = self.root.join(PREVIOUS_DIR);
        fs::create_dir_all(&parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        if fs::symlink_metadata(&previous).is_ok() {
            let trash = parent.join(format!(
                ".{}.trash.{}",
                self.label,
                uuid::Uuid::new_v4().simple()
            ));
            fs::rename(&previous, &trash).map_err(|e| format!("{}: {e}", previous.display()))?;
            remove_tree(&trash)?;
        }
        fs::rename(aside, &previous).map_err(|e| {
            format!(
                "keep the replaced copy at {}: {e} (it is still at {})",
                previous.display(),
                aside.display()
            )
        })
    }

    /// Staging and trash folders a crashed run left for this label (the caller holds its lock).
    /// Runs after `recover` kept any copy worth keeping; trash under previous/ is swept too.
    fn remove_leftovers(&self, parent: &Path) -> Result<(), String> {
        let next = format!(".{}.next.", self.label);
        let trash = format!(".{}.trash.", self.label);
        let previous = self.root.join(PREVIOUS_DIR);
        for folder in [parent, previous.as_path()] {
            let entries = match fs::read_dir(folder) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{}: {e}", folder.display())),
                Ok(entries) => entries,
            };
            for entry in entries {
                let entry = entry.map_err(|e| e.to_string())?;
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.starts_with(&next) || name.starts_with(&trash) {
                    remove_tree(&entry.path())?;
                }
            }
        }
        Ok(())
    }
}

impl Staged {
    /// Where the copy is staged.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What recovering an interrupted earlier update did, if anything.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Record the swap before making it, so a run killed after it can be settled (`recover`).
    fn write_journal(&self) -> Result<(), String> {
        write_synced(&self.layout.journal(), &self.id)
    }

    #[cfg(test)]
    fn journal_and_die(self) {
        self.write_journal().unwrap();
        std::mem::forget(self);
    }

    /// Swap the staged copy in at the stable path in one atomic step.
    pub fn activate(mut self) -> Result<Activation, String> {
        let dir = self.layout.dir();
        self.write_journal()?;
        let journal = self.layout.journal();
        let clear = |error: String| {
            let _ = fs::remove_file(&journal);
            error
        };
        let had_old = match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                rename_noreplace(&self.path, &dir)
                    .map_err(|e| clear(format!("activate {}: {e}", dir.display())))?;
                false
            }
            Err(e) => return Err(clear(format!("{}: {e}", dir.display()))),
            Ok(m) if m.is_dir() => {
                exchange(&self.path, &dir)
                    .map_err(|e| clear(format!("swap in {}: {e}", dir.display())))?;
                true
            }
            Ok(_) => {
                return Err(clear(format!(
                    "{} is not a folder; refusing to replace it",
                    dir.display()
                )));
            }
        };
        let aside = std::mem::take(&mut self.path);
        Ok(Activation {
            layout: self.layout.clone(),
            aside,
            had_old,
        })
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

impl Activation {
    /// Where the replaced copy waits until commit or revert.
    pub fn aside(&self) -> &Path {
        &self.aside
    }

    /// Keep the new copy; the replaced one becomes `previous/<label>` (replacing the older one).
    /// When this fails the journal stays, so the next run keeps the replaced copy (`recover`).
    pub fn commit(self) -> Result<(), String> {
        if self.had_old {
            self.layout.keep_previous(&self.aside)?;
        }
        self.settle()
    }

    /// Put the replaced copy back at the stable path and remove the new one.
    pub fn revert(self) -> Result<(), String> {
        let dir = self.layout.dir();
        if self.had_old {
            exchange(&self.aside, &dir).map_err(|e| {
                format!(
                    "swap back {}: {e} (the replaced copy is at {})",
                    dir.display(),
                    self.aside.display()
                )
            })?;
        } else {
            fs::rename(&dir, &self.aside).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        // The stable folder no longer carries this run's id: what is aside is the new copy.
        self.settle()?;
        remove_tree(&self.aside)
    }

    fn settle(&self) -> Result<(), String> {
        let journal = self.layout.journal();
        match fs::remove_file(&journal) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", journal.display()))
            }
            _ => Ok(()),
        }
    }
}

/// The managed source of `exe`, when it is `<prefix>/versions/<v>/goat2-host` or a stable copy.
pub fn managed_source(exe: &Path) -> Option<Source> {
    let exe = fs::canonicalize(exe).ok()?;
    if exe.file_name()? != HOST || !fs::metadata(&exe).ok()?.is_file() {
        return None;
    }
    let dir = exe.parent()?;
    let holder = dir.parent()?;
    let prefix = holder.parent()?;
    let version = if holder.file_name()? == "versions" {
        let version = dir.file_name()?.to_str()?.to_owned();
        validate_version(&version).ok()?;
        version
    } else if holder.file_name()? == CURRENT_DIR {
        read_marker(dir).ok()?
    } else {
        return None;
    };
    Some(Source {
        prefix: prefix.to_path_buf(),
        dir: dir.to_path_buf(),
        version,
    })
}

/// The version a stable copy under `prefix` holds when `exe` is that copy's `goat2-host`.
pub fn version_at(prefix: &Path, exe: &Path) -> Option<String> {
    let current = fs::canonicalize(prefix).ok()?.join(CURRENT_DIR);
    let exe = fs::canonicalize(exe).ok()?;
    let dir = exe.parent()?;
    (exe.file_name()? == HOST && dir.parent()? == current)
        .then(|| read_marker(dir).ok())
        .flatten()
}

fn validate_version(version: &str) -> Result<(), String> {
    let valid = !version.is_empty()
        && version != "."
        && version != ".."
        && !version.contains(['/', '\\'])
        && !version.chars().any(char::is_control);
    if valid {
        Ok(())
    } else {
        Err(format!("invalid version for a stable install: {version:?}"))
    }
}

fn read_marker(dir: &Path) -> Result<String, String> {
    let path = dir.join(VERSION_MARKER);
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let version = text.strip_suffix('\n').unwrap_or(&text);
    validate_version(version)?;
    Ok(version.to_owned())
}

/// Copy a version folder: folders, regular files (APFS clones them) with their modes, and links
/// as links. `skip_marker` leaves out a source stable copy's own version marker and install id.
fn copy_tree(source: &Path, target: &Path, skip_marker: bool) -> io::Result<()> {
    fs::create_dir(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let name = entry.file_name();
        if skip_marker && (name == VERSION_MARKER || name == INSTALL_ID) {
            continue;
        }
        let from = entry.path();
        let to = target.join(&name);
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&from, &to, false)?;
        } else if kind.is_file() {
            fs::copy(&from, &to)?;
        } else if kind.is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&from)?, &to)?;
        } else {
            return Err(io::Error::other(format!(
                "{} is not a file, folder or link",
                from.display()
            )));
        }
    }
    fs::set_permissions(target, fs::metadata(source)?.permissions())
}

fn remove_tree(path: &Path) -> Result<(), String> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            Err(format!("remove {}: {e}", path.display()))
        }
        _ => Ok(()),
    }
}

fn write_synced(path: &Path, text: &str) -> Result<(), String> {
    let mut file = fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    writeln!(file, "{text}")
        .and_then(|()| file.sync_all())
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn file_digest(path: &Path) -> Result<String, String> {
    goat2_host_kit::primitives::sha256_file(path)
        .map(|(_, hex)| hex)
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn c_path(path: &Path) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::other("NUL in path"))
}

/// Atomically exchange two existing paths on one filesystem.
fn exchange(a: &Path, b: &Path) -> io::Result<()> {
    rename_flags(a, b, Flag::Exchange)
}

/// Rename `from` to `to` only when `to` does not exist.
fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        rename_noreplace_with(from, to, |a, b| rename_flags(a, b, Flag::NoReplace))
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        rename_flags(from, to, Flag::NoReplace)
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_noreplace_unsupported(err: &io::Error) -> bool {
    match err.raw_os_error() {
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP) => true,
        #[cfg(target_os = "macos")]
        Some(libc::ENOTSUP) => true,
        _ => false,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_noreplace_with(
    from: &Path,
    to: &Path,
    raw: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match raw(from, to) {
        Ok(()) => Ok(()),
        Err(err) if is_noreplace_unsupported(&err) => rename_noreplace_nfs_fallback(from, to),
        Err(err) => Err(err),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn rename_noreplace_nfs_fallback(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.file_type().is_dir() {
        match fs::symlink_metadata(to) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        return fs::rename(from, to).map_err(|e| {
            if matches!(e.raw_os_error(), Some(libc::ENOTEMPTY | libc::ENOTDIR)) {
                io::Error::new(io::ErrorKind::AlreadyExists, e)
            } else {
                e
            }
        });
    }
    let (from_c, to_c) = (c_path(from)?, c_path(to)?);
    // SAFETY: both paths are NUL-terminated and live through the syscall; flags=0 does not follow symlinks.
    if unsafe {
        libc::linkat(
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `from_c` is NUL-terminated and lives through the syscall.
    if unsafe { libc::unlink(from_c.as_ptr()) } != 0 {
        let unlink_err = io::Error::last_os_error();
        if unlink_err.kind() != io::ErrorKind::NotFound {
            // SAFETY: `to_c` is NUL-terminated; roll back the newly created link on unlink failure.
            unsafe { libc::unlink(to_c.as_ptr()) };
            return Err(unlink_err);
        }
    }
    Ok(())
}

enum Flag {
    Exchange,
    NoReplace,
}

#[cfg(target_os = "macos")]
fn rename_flags(from: &Path, to: &Path, flag: Flag) -> io::Result<()> {
    // <stdio.h>: RENAME_SWAP 0x2, RENAME_EXCL 0x4 (renamex_np(2)).
    let flags = match flag {
        Flag::Exchange => 0x2,
        Flag::NoReplace => 0x4,
    };
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both C strings stay alive for the duration of the call.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(target_os = "linux")]
fn rename_flags(from: &Path, to: &Path, flag: Flag) -> io::Result<()> {
    // <linux/fs.h>: RENAME_NOREPLACE 1, RENAME_EXCHANGE 2 (renameat2(2)).
    let flags: libc::c_uint = match flag {
        Flag::Exchange => 2,
        Flag::NoReplace => 1,
    };
    let (from, to) = (c_path(from)?, c_path(to)?);
    // SAFETY: both C strings stay alive for the duration of the call; AT_FDCWD needs no fd.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_flags(_: &Path, _: &Path, _: Flag) -> io::Result<()> {
    Err(io::Error::other(
        "atomic folder swap is unsupported on this OS",
    ))
}

#[cfg(test)]
#[path = "stable_install_tests.rs"]
mod tests;

#[cfg(all(test, any(target_os = "macos", target_os = "linux")))]
mod nfs_fallback_tests {
    use super::*;

    #[test]
    fn nfs_fallback_publishes_and_preserves_already_exists_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let errnos: &[i32] = &[
            libc::ENOSYS,
            libc::EINVAL,
            libc::EOPNOTSUPP,
            #[cfg(target_os = "macos")]
            libc::ENOTSUP,
        ];
        for &errno in errnos {
            let src = dir.path().join(format!("staged-{errno}"));
            let dst = dir.path().join(format!("active-{errno}"));
            fs::write(&src, "bin").unwrap();
            rename_noreplace_with(&src, &dst, |_, _| Err(io::Error::from_raw_os_error(errno)))
                .unwrap();
            assert!(!src.exists());
            assert_eq!(fs::read_to_string(&dst).unwrap(), "bin");

            let clash = dir.path().join(format!("clash-{errno}"));
            fs::write(&clash, "other").unwrap();
            let err = rename_noreplace_with(&clash, &dst, |_, _| {
                Err(io::Error::from_raw_os_error(errno))
            })
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read_to_string(&dst).unwrap(), "bin");

            let src_dir = dir.path().join(format!("staged-dir-{errno}"));
            let dst_dir = dir.path().join(format!("active-dir-{errno}"));
            fs::create_dir(&src_dir).unwrap();
            fs::write(src_dir.join(HOST), "host").unwrap();
            rename_noreplace_with(&src_dir, &dst_dir, |_, _| {
                Err(io::Error::from_raw_os_error(errno))
            })
            .unwrap();
            assert!(!src_dir.exists());
            assert_eq!(fs::read_to_string(dst_dir.join(HOST)).unwrap(), "host");

            let clash_dir = dir.path().join(format!("clash-dir-{errno}"));
            fs::create_dir(&clash_dir).unwrap();
            let err = rename_noreplace_with(&clash_dir, &dst_dir, |_, _| {
                Err(io::Error::from_raw_os_error(errno))
            })
            .unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(clash_dir.exists());
        }
    }
}
