//! Which paths in a writable root a sandboxed program must not change.
//!
//! Code that git, GOAT or another agent later runs outside the sandbox can hide in repository
//! control files (`.git/hooks`, `.git/config`, ...) and agent settings folders. This module only decides
//! which paths those are; the macOS, Linux and Windows planners enforce the answer.
//!
//! The answer has two parts. `read_only` paths must not be written, replaced or created. `pinned_dirs`
//! are the folders between a writable root and a read-only path: they stay writable, but renaming or
//! removing one would let a program build a new, unprotected copy at the old path.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use crate::error::SandboxError;
use crate::policy::{SandboxPolicy, is_windows_drive_absolute};

/// Most `.git/worktrees` entries inspected; a repository with more is refused.
pub const MAX_PROTECTED_WORKTREE_ENTRIES: usize = 512;

/// What a placeholder `commondir` holds. An empty one makes every git command in the repository fail.
pub const SELF_COMMON_DIR: &[u8] = b".\n";

const SETTINGS_DIRS: [&str; 3] = [".goat2", ".claude", ".cursor"];
const MAX_LINK_HOPS: usize = 40;
const MAX_POINTER_BYTES: u64 = 8 * 1024;

/// How a planner must match the path: a single entry, or a folder with everything in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProtectedKind {
    File,
    Directory,
}

/// What Linux puts at a missing path so there is something to mount on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Placeholder {
    EmptyFile,
    EmptyDir,
    /// A `commondir` file naming its own folder ([SELF_COMMON_DIR]), which git treats as absent.
    SelfCommonDir,
}

/// What is at a protected path now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ProtectedState {
    Present,
    /// A symbolic link. Its target is listed separately when a program could write it.
    Link,
    /// Nothing. Without a placeholder, git does not read this path and only planners that can deny a
    /// name act on it.
    Missing(Option<Placeholder>),
    /// Nothing, and a link points here. Linux cannot protect it and refuses.
    DanglingTarget,
}

/// One path that must stay as it is.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ProtectedPath {
    pub path: PathBuf,
    pub kind: ProtectedKind,
    pub state: ProtectedState,
}

/// The resolved protection of every writable root in a policy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceProtection {
    /// Sorted, without entries that lie in another read-only folder.
    pub read_only: Vec<ProtectedPath>,
    /// Parents before children. None lies in a read-only folder.
    pub pinned_dirs: Vec<PathBuf>,
}

impl WorkspaceProtection {
    pub fn is_empty(&self) -> bool {
        self.read_only.is_empty() && self.pinned_dirs.is_empty()
    }
}

/// Refuse a policy that grants write access to a protected path by name, or a scratch folder that is
/// not writable.
pub(crate) fn validate_write_paths(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    let invalid = |field, path: &Path, reason| {
        Err(SandboxError::InvalidPath {
            field,
            path: path.to_string_lossy().into_owned(),
            reason,
        })
    };
    if let Some(path) = policy.write_paths.iter().find(|p| names_protected_path(p)) {
        return invalid(
            "write_paths",
            path,
            "repository control files and agent settings folders cannot be writable",
        );
    }
    if let Some(path) = policy
        .scratch_paths
        .iter()
        .find(|p| !policy.write_paths.contains(p))
    {
        return invalid(
            "scratch_paths",
            path,
            "a scratch folder must also be a write path",
        );
    }
    Ok(())
}

/// Whether `path` is, or lies in, a repository control path, or is an agent settings folder. Compared
/// without case, since macOS and Windows file systems usually ignore it.
pub(crate) fn names_protected_path(path: &Path) -> bool {
    let parts: Vec<Vec<u8>> = path
        .as_os_str()
        .as_encoded_bytes()
        .split(|&b| b == b'/' || b == b'\\')
        .filter(|part| !part.is_empty() && *part != b".")
        .map(<[u8]>::to_ascii_lowercase)
        .collect();
    let part = |i: usize| parts.get(i).map(Vec::as_slice).unwrap_or_default();
    let in_git = (0..parts.len()).filter(|&i| part(i) == b".git").any(|i| {
        matches!(
            part(i + 1),
            b"hooks" | b"config" | b"config.worktree" | b"commondir"
        ) || (part(i + 1) == b"info" && part(i + 2) == b"attributes")
            || (part(i + 1) == b"worktrees"
                && matches!(
                    part(i + 3),
                    b"commondir" | b"gitdir" | b"config.worktree" | b"config" | b"hooks"
                ))
    });
    let settings = parts
        .last()
        .is_some_and(|last| SETTINGS_DIRS.iter().any(|dir| dir.as_bytes() == last));
    in_git || settings
}

/// Whether `path` is, or lies in, a git folder or an agent settings folder. Stricter than
/// [names_protected_path], for paths an agent asks for: no approval opens any of these. A managed
/// worktree under `.goat2/worktrees` is an ordinary folder.
pub(crate) fn lies_in_protected_folder(path: &Path) -> bool {
    let parts: Vec<Vec<u8>> = path
        .as_os_str()
        .as_encoded_bytes()
        .split(|&b| b == b'/' || b == b'\\')
        .map(<[u8]>::to_ascii_lowercase)
        .collect();
    parts.iter().enumerate().any(|(i, part)| {
        let managed = part == b".goat2" && parts.get(i + 1).is_some_and(|p| p == b"worktrees");
        part == b".git" || (!managed && SETTINGS_DIRS.iter().any(|dir| dir.as_bytes() == part))
    })
}

/// Resolve what must be protected in `policy`'s writable roots, reading the disk as it is now.
pub fn resolve_workspace_protection(
    policy: &SandboxPolicy,
) -> Result<WorkspaceProtection, SandboxError> {
    if !policy.protect_workspace_control_paths {
        return Ok(WorkspaceProtection::default());
    }
    let mut resolver = Resolver::default();
    let mut workspaces = Vec::new();
    for path in &policy.write_paths {
        let root = real_root(path)?;
        // Before a look inside: a forbidden root is refused by name, and may be unreadable.
        #[cfg(unix)]
        if path.is_absolute() {
            crate::unix_paths::validate_unix_write_os_path("write_paths", path, &root, &[])?;
        }
        if policy.scratch_paths.contains(path) {
            check_scratch(&root)?;
        } else {
            workspaces.push(root.clone());
        }
        resolver.roots.push(root);
    }
    for root in &workspaces {
        resolver.add_root(root)?;
    }
    resolver.finish()
}

/// The path a writable root really has. Windows keeps the given form, because the planner does not
/// accept its canonical (verbatim) form.
pub(crate) fn real_root(path: &Path) -> Result<PathBuf, SandboxError> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if path.as_os_str().as_bytes().first() == Some(&b'/') {
            return crate::unix_paths::canonicalize_unix_os_path("write_paths", path);
        }
    }
    Ok(path.to_path_buf())
}

fn check_scratch(root: &Path) -> Result<(), SandboxError> {
    for name in SETTINGS_DIRS.iter().chain(&[".git", "HEAD"]) {
        if std::fs::symlink_metadata(join(root, name)).is_ok() {
            return Err(SandboxError::InvalidPath {
                field: "scratch_paths",
                path: root.to_string_lossy().into_owned(),
                reason: "a scratch folder must not hold a repository or agent settings",
            });
        }
    }
    Ok(())
}

/// A Windows drive path handled on another system, where `Path` does not split on a backslash.
fn foreign_windows_path(path: &Path) -> Option<&str> {
    path.to_str()
        .filter(|raw| !cfg!(windows) && is_windows_drive_absolute(raw))
}

/// `base` joined with a relative path written with `/`.
fn join(base: &Path, rel: &str) -> PathBuf {
    if let Some(raw) = foreign_windows_path(base) {
        let trimmed = raw.trim_end_matches(['\\', '/']);
        return PathBuf::from(format!("{trimmed}\\{}", rel.replace('/', "\\")));
    }
    let mut out = base.to_path_buf();
    out.extend(rel.split('/'));
    out
}

pub(crate) fn contains(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
        || foreign_windows_path(root)
            .zip(path.to_str())
            .and_then(|(root, path)| path.strip_prefix(root.trim_end_matches(['\\', '/'])))
            .is_some_and(|rest| rest.starts_with(['\\', '/']))
}

fn failed(detail: String) -> SandboxError {
    SandboxError::EnforcementFailed {
        stage: "workspace_protect",
        detail,
    }
}

fn io_failed(path: &Path, source: &io::Error) -> SandboxError {
    failed(format!("cannot inspect {path:?}: {source}"))
}

fn is_file(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
}

fn is_git_dir(path: &Path) -> bool {
    // `objects` may be a link to a shared store.
    let objects = std::fs::metadata(join(path, "objects")).is_ok_and(|meta| meta.is_dir());
    std::fs::symlink_metadata(join(path, "HEAD")).is_ok()
        && (objects || is_file(&join(path, "commondir")))
}

/// The path a small pointer file (`commondir`, or `.git` with its `gitdir:` prefix) names in its first
/// line. `None` when it is anything else.
fn pointer(path: &Path, prefix: &[u8]) -> Option<PathBuf> {
    if !is_file(path) {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .ok()?
        .take(MAX_POINTER_BYTES)
        .read_to_end(&mut bytes)
        .ok()?;
    let line = bytes.split(|&b| b == b'\n').next()?;
    let target = line.strip_prefix(prefix)?.trim_ascii();
    if target.is_empty() || target.contains(&0) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Some(PathBuf::from(std::ffi::OsStr::from_bytes(target)))
    }
    #[cfg(not(unix))]
    {
        std::str::from_utf8(target).ok().map(PathBuf::from)
    }
}

enum Resolved {
    Present(PathBuf, ProtectedKind),
    /// The path, and whether a link led to it.
    Missing(PathBuf, bool),
}

#[derive(Default)]
struct Resolver {
    roots: Vec<PathBuf>,
    read_only: BTreeSet<ProtectedPath>,
    pins: BTreeSet<PathBuf>,
    git_dirs: BTreeSet<PathBuf>,
}

impl Resolver {
    fn writable(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| contains(root, path))
    }

    fn add_root(&mut self, root: &Path) -> Result<(), SandboxError> {
        if std::fs::symlink_metadata(root).is_ok_and(|meta| !meta.is_dir()) {
            // One file: nothing can be created next to it.
            return Ok(());
        }
        if is_git_dir(root) {
            self.add_git_dir(root)?;
        }
        // Looking like a git folder proves nothing: a program can put HEAD and objects in its
        // workspace. Only a root inside a `.git` is one for certain, because the host named it.
        if root.components().any(|part| part.as_os_str() == ".git") {
            return Ok(());
        }
        self.add_git_entry(&join(root, ".git"))?;
        for dir in SETTINGS_DIRS {
            self.protect_dir(&join(root, dir), Some(Placeholder::EmptyDir))?;
        }
        Ok(())
    }

    fn add_git_entry(&mut self, entry: &Path) -> Result<(), SandboxError> {
        match self.resolve_links(entry)? {
            Resolved::Missing(path, dangling) => {
                let placeholder = Some(Placeholder::EmptyDir);
                self.push_missing(path, ProtectedKind::Directory, placeholder, dangling);
            }
            Resolved::Present(path, ProtectedKind::Directory) if is_git_dir(&path) => {
                self.add_git_dir(&path)?;
            }
            // Git ignores the folder, so nothing in it needs to stay writable.
            Resolved::Present(path, ProtectedKind::Directory) => {
                self.push(path, ProtectedKind::Directory, ProtectedState::Present);
            }
            Resolved::Present(path, ProtectedKind::File) => {
                let target = pointer(&path, b"gitdir:");
                let parent = path.parent().map(Path::to_path_buf).unwrap_or_default();
                self.push(path, ProtectedKind::File, ProtectedState::Present);
                if let Some(target) = target
                    && let Resolved::Present(dir, ProtectedKind::Directory) =
                        self.resolve_links(&parent.join(target))?
                {
                    self.add_git_dir(&dir)?;
                }
            }
        }
        Ok(())
    }

    fn add_git_dir(&mut self, dir: &Path) -> Result<(), SandboxError> {
        if !self.git_dirs.insert(dir.to_path_buf()) {
            return Ok(());
        }
        let common = pointer(&join(dir, "commondir"), b"").filter(|to| to != Path::new("."));
        if let Some(common) = common {
            // A linked worktree's folder: git reads hooks and config from the common folder.
            for name in ["commondir", "gitdir", "config"] {
                self.protect_file(&join(dir, name), None)?;
            }
            self.protect_dir(&join(dir, "hooks"), None)?;
            self.protect_file(&join(dir, "config.worktree"), Some(Placeholder::EmptyFile))?;
            if let Resolved::Present(common, ProtectedKind::Directory) =
                self.resolve_links(&dir.join(common))?
            {
                self.add_git_dir(&common)?;
            }
            return Ok(());
        }
        self.protect_dir(&join(dir, "hooks"), Some(Placeholder::EmptyDir))?;
        for name in ["config", "config.worktree", "info/attributes"] {
            self.protect_file(&join(dir, name), Some(Placeholder::EmptyFile))?;
        }
        self.protect_file(&join(dir, "commondir"), Some(Placeholder::SelfCommonDir))?;
        for name in ["objects", "refs"] {
            // Without either, git no longer sees a repository here and looks elsewhere.
            if let Resolved::Present(path, ProtectedKind::Directory) =
                self.resolve_links(&join(dir, name))?
                && self.writable(&path)
            {
                self.pins.insert(path);
            }
        }
        self.add_worktree_entries(&join(dir, "worktrees"))
    }

    fn add_worktree_entries(&mut self, folder: &Path) -> Result<(), SandboxError> {
        let Resolved::Present(folder, ProtectedKind::Directory) = self.resolve_links(folder)?
        else {
            return Ok(());
        };
        if !self.writable(&folder) {
            return Ok(());
        }
        let entries = std::fs::read_dir(&folder).map_err(|err| io_failed(&folder, &err))?;
        for (seen, entry) in entries.enumerate() {
            if seen >= MAX_PROTECTED_WORKTREE_ENTRIES {
                return Err(failed(format!(
                    "{folder:?} has more than {MAX_PROTECTED_WORKTREE_ENTRIES} entries"
                )));
            }
            let path = entry.map_err(|err| io_failed(&folder, &err))?.path();
            let Resolved::Present(path, ProtectedKind::Directory) = self.resolve_links(&path)?
            else {
                continue;
            };
            if is_file(&join(&path, "commondir")) && is_file(&join(&path, "gitdir")) {
                self.protect_file(&join(&path, "commondir"), None)?;
                self.protect_file(&join(&path, "gitdir"), None)?;
                self.protect_file(
                    &join(&path, "config.worktree"),
                    Some(Placeholder::EmptyFile),
                )?;
            } else {
                // Git cannot use an entry without both files, so a program must not complete it.
                self.push(path, ProtectedKind::Directory, ProtectedState::Present);
            }
        }
        Ok(())
    }

    fn protect_file(
        &mut self,
        path: &Path,
        placeholder: Option<Placeholder>,
    ) -> Result<(), SandboxError> {
        self.protect(path, ProtectedKind::File, placeholder)
    }

    fn protect_dir(
        &mut self,
        path: &Path,
        placeholder: Option<Placeholder>,
    ) -> Result<(), SandboxError> {
        self.protect(path, ProtectedKind::Directory, placeholder)
    }

    fn protect(
        &mut self,
        path: &Path,
        expected: ProtectedKind,
        placeholder: Option<Placeholder>,
    ) -> Result<(), SandboxError> {
        match self.resolve_links(path)? {
            Resolved::Present(path, kind) => self.push(path, kind, ProtectedState::Present),
            Resolved::Missing(path, dangling) => {
                self.push_missing(path, expected, placeholder, dangling);
            }
        }
        Ok(())
    }

    fn push_missing(
        &mut self,
        path: PathBuf,
        kind: ProtectedKind,
        placeholder: Option<Placeholder>,
        dangling: bool,
    ) {
        let state = if dangling {
            ProtectedState::DanglingTarget
        } else {
            ProtectedState::Missing(placeholder)
        };
        self.push(path, kind, state);
    }

    fn push(&mut self, path: PathBuf, kind: ProtectedKind, state: ProtectedState) {
        if self.writable(&path) {
            self.read_only.insert(ProtectedPath { path, kind, state });
        }
    }

    /// Follow `path` one component at a time, recording every link a program could replace.
    fn resolve_links(&mut self, path: &Path) -> Result<Resolved, SandboxError> {
        fn enqueue(rest: &mut VecDeque<OsString>, path: &Path) {
            for part in path.components().rev() {
                rest.push_front(part.as_os_str().to_os_string());
            }
        }
        let mut current = PathBuf::new();
        let mut rest = VecDeque::new();
        enqueue(&mut rest, path);
        let mut kind = ProtectedKind::Directory;
        let mut hops = 0;
        while let Some(part) = rest.pop_front() {
            match Path::new(&part).components().next() {
                Some(Component::Normal(_)) => {}
                Some(Component::ParentDir) => {
                    current.pop();
                    continue;
                }
                Some(Component::Prefix(_) | Component::RootDir) => {
                    current.push(&part);
                    continue;
                }
                Some(Component::CurDir) | None => continue,
            }
            let next = current.join(&part);
            match std::fs::symlink_metadata(&next) {
                Ok(meta) if meta.file_type().is_symlink() => {
                    hops += 1;
                    if hops > MAX_LINK_HOPS {
                        return Err(failed(format!("too many links at {path:?}")));
                    }
                    let target = std::fs::read_link(&next).map_err(|err| io_failed(&next, &err))?;
                    self.push(next, ProtectedKind::File, ProtectedState::Link);
                    if target.is_absolute() {
                        current = PathBuf::new();
                    }
                    enqueue(&mut rest, &target);
                }
                Ok(meta) => {
                    kind = if meta.is_dir() {
                        ProtectedKind::Directory
                    } else {
                        ProtectedKind::File
                    };
                    current = next;
                }
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    let mut missing = next;
                    missing.extend(rest);
                    return Ok(Resolved::Missing(missing, hops > 0));
                }
                Err(err) => return Err(io_failed(&next, &err)),
            }
        }
        Ok(Resolved::Present(current, kind))
    }

    fn finish(self) -> Result<WorkspaceProtection, SandboxError> {
        let folders: BTreeSet<&Path> = self
            .read_only
            .iter()
            .filter(|entry| entry.kind == ProtectedKind::Directory)
            .map(|entry| entry.path.as_path())
            .collect();
        // Strictly inside a read-only folder: that folder's rule covers it.
        let covered = |path: &Path| path.ancestors().skip(1).any(|up| folders.contains(up));
        for root in &self.roots {
            if covered(root) || self.read_only.iter().any(|entry| entry.path == *root) {
                return Err(SandboxError::InvalidPath {
                    field: "write_paths",
                    path: root.to_string_lossy().into_owned(),
                    reason: "a write path lies in a protected path of another write path",
                });
            }
        }
        let mut pins = self.pins.clone();
        let targets = self.read_only.iter().map(|entry| entry.path.as_path());
        for path in targets.chain(self.pins.iter().map(PathBuf::as_path)) {
            // The outermost writable root needs no pin: its parent is not writable.
            let outer = self
                .roots
                .iter()
                .filter(|root| path.starts_with(root))
                .min_by_key(|root| root.components().count());
            let Some(outer) = outer else { continue };
            let between = path
                .ancestors()
                .skip(1)
                .take_while(|up| up.starts_with(outer) && *up != outer.as_path());
            pins.extend(between.map(Path::to_path_buf));
        }
        let mut pinned_dirs: Vec<PathBuf> =
            pins.into_iter().filter(|path| !covered(path)).collect();
        pinned_dirs.sort_by_key(|path| path.components().count());
        let read_only = self
            .read_only
            .iter()
            .filter(|entry| !covered(&entry.path))
            .cloned()
            .collect();
        Ok(WorkspaceProtection {
            read_only,
            pinned_dirs,
        })
    }
}

#[cfg(test)]
#[path = "workspace_protect_tests.rs"]
mod tests;
