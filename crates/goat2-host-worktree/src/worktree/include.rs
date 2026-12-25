//! Copying the ignored files a project lists in `.worktreeinclude` into a new worktree.
//!
//! Written new (v1 has no equivalent; PRD part5/parallel-worktrees §2 "준비", owner 2026-11-29). Same
//! file name and gitignore syntax as Codex desktop and Claude Code. Files are copied as APFS clones
//! (`clonefile`, blocks shared until one side changes), never overwrite what the worktree already
//! has, and build-output or dependency folders are refused even when listed: the setup script
//! rebuilds those. Limits: 10 MB a file, 100 MB in total, 256 patterns; anything over is skipped and
//! written to the preparation log.

use std::path::{Component, Path, PathBuf};

use serde::Serialize;

use super::git::{Git, GitCommandError, GitOptions, complete};

pub const FILE_NAME: &str = ".worktreeinclude";
pub const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
pub const MAX_PATTERNS: usize = 256;
/// Folders never copied: build output and installed dependencies.
pub const REFUSED_FOLDERS: [&str; 9] = [
    "node_modules",
    "target",
    ".venv",
    "DerivedData",
    "build",
    "dist",
    ".next",
    ".gradle",
    "Pods",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IncludeReport {
    pub copied: Vec<String>,
    /// (path or pattern, why it was skipped)
    pub skipped: Vec<(String, String)>,
    pub copied_bytes: u64,
}

/// The patterns of `.worktreeinclude` (blank lines and `#` comments dropped), cut to
/// [`MAX_PATTERNS`]; the second value counts the patterns left out.
pub fn read_patterns(source_root: &Path) -> Option<(Vec<String>, usize)> {
    let text = std::fs::read_to_string(source_root.join(FILE_NAME)).ok()?;
    let all: Vec<String> = text
        .lines()
        .map(|l| l.trim_end().to_string())
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .collect();
    let extra = all.len().saturating_sub(MAX_PATTERNS);
    Some((all.into_iter().take(MAX_PATTERNS).collect(), extra))
}

fn in_refused_folder(relative: &str) -> Option<&'static str> {
    let path = Path::new(relative);
    let comps: Vec<_> = path.components().collect();
    // A refused name as a folder anywhere above the file, in any letter case (APFS is
    // case-insensitive, so `TARGET/` is `target/`).
    comps[..comps.len().saturating_sub(1)]
        .iter()
        .find_map(|c| match c {
            Component::Normal(n) => REFUSED_FOLDERS
                .iter()
                .copied()
                .find(|r| n.to_string_lossy().eq_ignore_ascii_case(r)),
            _ => None,
        })
}

/// Why one listed file was not copied.
enum Skip {
    Reason(String),
    Io(std::io::Error),
}

impl From<std::io::Error> for Skip {
    fn from(e: std::io::Error) -> Self {
        Skip::Io(e)
    }
}

/// Tests: skip the APFS clone, so the plain copy runs on macOS too.
#[cfg(test)]
pub static FORCE_PLAIN_COPY: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The project checkout and the new worktree, each opened once (its real path, not following a
/// final link) and held for the whole copy: every file is reached from these handles, so a root
/// swapped for a link later cannot redirect a copy.
#[cfg(unix)]
struct Roots {
    source: std::os::fd::OwnedFd,
    worktree: std::os::fd::OwnedFd,
}

#[cfg(unix)]
mod fd {
    //! Copying through directory handles (Unix only).

    use std::ffi::{CString, OsStr, OsString};
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Component, Path};

    use super::{MAX_FILE_BYTES, Roots, Skip};

    fn c_name(name: &OsStr) -> std::io::Result<CString> {
        CString::new(name.as_bytes())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "a NUL in a name"))
    }

    fn owned(fd: libc::c_int) -> std::io::Result<OwnedFd> {
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: fd is a fresh descriptor the caller owns from here on.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// A root folder by its real path, not following a final link.
    pub(super) fn open_root(root: &Path) -> std::io::Result<OwnedFd> {
        let real = std::fs::canonicalize(root)?;
        let path = c_name(real.as_os_str())?;
        // SAFETY: a valid NUL-terminated path.
        owned(unsafe {
            libc::open(
                path.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        })
    }

    pub(super) fn open_roots(source: &Path, worktree: &Path) -> std::io::Result<Roots> {
        Ok(Roots {
            source: open_root(source)?,
            worktree: open_root(worktree)?,
        })
    }

    /// Folder `name` under `dir`, never through a link; created (0755) when `create` and missing.
    fn open_folder(dir: &OwnedFd, name: &OsStr, create: bool) -> Result<OwnedFd, Skip> {
        let c = c_name(name)?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        for _ in 0..2 {
            // SAFETY: dir is an open directory, c a valid name.
            let fd = unsafe { libc::openat(dir.as_raw_fd(), c.as_ptr(), flags) };
            if fd >= 0 {
                return Ok(owned(fd)?);
            }
            let err = std::io::Error::last_os_error();
            match err.raw_os_error() {
                Some(libc::ELOOP) | Some(libc::ENOTDIR) => {
                    return Err(Skip::Reason(format!(
                        "{} is a link or a file, not a folder",
                        Path::new(name).display()
                    )));
                }
                Some(libc::ENOENT) if create => {
                    // SAFETY: as above; a racing create (EEXIST) is opened and checked next.
                    if unsafe { libc::mkdirat(dir.as_raw_fd(), c.as_ptr(), 0o755) } != 0 {
                        let e = std::io::Error::last_os_error();
                        if e.raw_os_error() != Some(libc::EEXIST) {
                            return Err(e.into());
                        }
                    }
                }
                _ => return Err(err.into()),
            }
        }
        Err(std::io::Error::other("the folder could not be opened").into())
    }

    /// The folder holding `relative`, reached from `root` one real folder at a time, and the
    /// file's own name.
    fn walk(root: &OwnedFd, relative: &Path, create: bool) -> Result<(OwnedFd, OsString), Skip> {
        let mut names = Vec::new();
        for comp in relative.components() {
            match comp {
                Component::Normal(n) => names.push(n.to_os_string()),
                _ => return Err(Skip::Reason("the path leaves the folder".into())),
            }
        }
        let Some(file) = names.pop() else {
            return Err(Skip::Reason("an empty path".into()));
        };
        let mut dir = root.try_clone()?;
        for name in &names {
            dir = open_folder(&dir, name, create)?;
        }
        Ok((dir, file))
    }

    /// Size of `name` in `dir`, not following a link.
    #[cfg(target_os = "macos")]
    fn size_at(dir: &OwnedFd, name: &CString) -> std::io::Result<u64> {
        // SAFETY: a zeroed stat filled by fstatat for a valid name in an open directory.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        if unsafe {
            libc::fstatat(
                dir.as_raw_fd(),
                name.as_ptr(),
                &mut st,
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return Err(std::io::Error::last_os_error());
        }
        Ok(st.st_size as u64)
    }

    #[cfg(target_os = "macos")]
    fn plain_copy_forced() -> bool {
        #[cfg(test)]
        {
            super::FORCE_PLAIN_COPY.load(std::sync::atomic::Ordering::SeqCst)
        }
        #[cfg(not(test))]
        {
            false
        }
    }

    /// Copies one listed file. The source is opened without following a link and checked on the
    /// open handle. The copy is made under a private name in the checked destination folder (an
    /// APFS clone of the handle, or a new 0600 file given the source's permission bits, read at
    /// most one byte past the limit), its real size checked, and then published by a hard link
    /// that fails rather than replace anything; only the private name is ever removed. Answers
    /// the bytes copied.
    pub(super) fn copy_one(roots: &Roots, relative: &str, budget: u64) -> Result<u64, Skip> {
        let rel = Path::new(relative);
        let (sdir, name) = walk(&roots.source, rel, false)?;
        let c = c_name(&name)?;
        // SAFETY: sdir is an open directory; O_NONBLOCK keeps a substituted fifo from blocking.
        let sfd = unsafe {
            libc::openat(
                sdir.as_raw_fd(),
                c.as_ptr(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC,
            )
        };
        let source = match owned(sfd) {
            Ok(fd) => std::fs::File::from(fd),
            Err(e) if e.raw_os_error() == Some(libc::ELOOP) => {
                return Err(Skip::Reason("it is a link, not a file".into()));
            }
            Err(e) => return Err(e.into()),
        };
        let meta = source.metadata()?;
        if !meta.file_type().is_file() {
            return Err(Skip::Reason("only regular files are copied".into()));
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(Skip::Reason("it is larger than 10 MB".into()));
        }
        if meta.len() > budget {
            return Err(Skip::Reason(
                "the 100 MB total for copied files is used up".into(),
            ));
        }
        let limit = MAX_FILE_BYTES.min(budget);
        let (ddir, dname) = walk(&roots.worktree, rel, true)?;
        let dc = c_name(&dname)?;
        // A private name this call creates; a name that already exists (a collision) is never
        // touched: another one is tried.
        let mut attempt = 0;
        let (tmp, bytes) = loop {
            attempt += 1;
            let tmp = CString::new(format!(".goat-include-{:016x}.tmp", rand::random::<u64>()))
                .map_err(|e| Skip::Io(std::io::Error::new(std::io::ErrorKind::InvalidInput, e)))?;
            let mut created = false;
            match stage(&source, &meta, &ddir, &tmp, limit, &mut created) {
                Ok(bytes) => break (tmp, bytes),
                Err(Skip::Io(e))
                    if !created && e.raw_os_error() == Some(libc::EEXIST) && attempt < 4 => {}
                Err(e) => {
                    if created {
                        // SAFETY: removes only the private name this call created.
                        unsafe { libc::unlinkat(ddir.as_raw_fd(), tmp.as_ptr(), 0) };
                    }
                    return Err(e);
                }
            }
        };
        let remove_tmp = || {
            // SAFETY: removes only the private name this call created.
            unsafe { libc::unlinkat(ddir.as_raw_fd(), tmp.as_ptr(), 0) };
        };
        // Publish without replacing: link the private name to the real one, then drop the
        // private name.
        // SAFETY: both names live in the checked folder.
        let linked = unsafe {
            libc::linkat(
                ddir.as_raw_fd(),
                tmp.as_ptr(),
                ddir.as_raw_fd(),
                dc.as_ptr(),
                0,
            )
        };
        let link_err = (linked != 0).then(std::io::Error::last_os_error);
        remove_tmp();
        match link_err {
            None => Ok(bytes),
            Some(e) if e.raw_os_error() == Some(libc::EEXIST) => {
                Err(Skip::Reason("the worktree already has it".into()))
            }
            Some(e) => Err(e.into()),
        }
    }

    /// Makes the copy under the private name; answers its real size. `created` is set once the
    /// name exists because of this call (only then may the caller remove it).
    fn stage(
        source: &std::fs::File,
        meta: &std::fs::Metadata,
        ddir: &OwnedFd,
        tmp: &CString,
        limit: u64,
        created: &mut bool,
    ) -> Result<u64, Skip> {
        #[cfg(target_os = "macos")]
        if !plain_copy_forced() {
            // SAFETY: a clone of the checked open file under a fresh private name.
            if unsafe { libc::fclonefileat(source.as_raw_fd(), ddir.as_raw_fd(), tmp.as_ptr(), 0) }
                == 0
            {
                *created = true;
                // The source may have grown since it was checked: measure the clone itself.
                let size = size_at(ddir, tmp)?;
                if size > limit {
                    return Err(Skip::Reason(
                        "it grew past the copy limits while being copied".into(),
                    ));
                }
                return Ok(size);
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EEXIST) {
                return Err(err.into());
            }
        }
        // SAFETY: a new file under the private name: O_EXCL never replaces, O_NOFOLLOW never
        // follows.
        let dfd = unsafe {
            libc::openat(
                ddir.as_raw_fd(),
                tmp.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600 as libc::c_uint,
            )
        };
        let mut dest = std::fs::File::from(owned(dfd)?);
        *created = true;
        let mut reader = source.take(limit + 1);
        let mut buf = vec![0u8; 64 * 1024];
        let mut total = 0u64;
        loop {
            let n = match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            total += n as u64;
            if total > limit {
                return Err(Skip::Reason(
                    "it grew past the copy limits while being copied".into(),
                ));
            }
            dest.write_all(&buf[..n])?;
        }
        dest.set_permissions(std::fs::Permissions::from_mode(
            meta.permissions().mode() & 0o777,
        ))?;
        Ok(total)
    }
}

/// Copies the files `.worktreeinclude` lists from the project checkout into the new worktree.
/// `None` when the project has no `.worktreeinclude`.
pub async fn copy_worktree_include(
    git: &Git,
    source_root: &Path,
    worktree: &Path,
) -> Result<Option<IncludeReport>, GitCommandError> {
    copy_worktree_include_holding(git, source_root, worktree, None).await
}

/// [copy_worktree_include] whose copy keeps `hold` until it ends.
pub(super) async fn copy_worktree_include_holding(
    git: &Git,
    source_root: &Path,
    worktree: &Path,
    hold: Option<super::blocking::Hold>,
) -> Result<Option<IncludeReport>, GitCommandError> {
    let build_outputs = super::symlinks::load_effective_build_outputs(source_root, worktree);
    copy_listed(git, source_root, worktree, &build_outputs.paths, hold).await
}

/// Copies the files `.worktreeinclude` lists while also excluding any configured `buildOutputs`
/// paths from `goat.json`.
pub async fn copy_worktree_include_with_build_outputs(
    git: &Git,
    source_root: &Path,
    worktree: &Path,
    extra_build_outputs: &[String],
) -> Result<Option<IncludeReport>, GitCommandError> {
    copy_listed(git, source_root, worktree, extra_build_outputs, None).await
}

async fn copy_listed(
    git: &Git,
    source_root: &Path,
    worktree: &Path,
    extra_build_outputs: &[String],
    hold: Option<super::blocking::Hold>,
) -> Result<Option<IncludeReport>, GitCommandError> {
    let Some((patterns, extra)) = read_patterns(source_root) else {
        return Ok(None);
    };
    let configured_outputs = super::symlinks::resolve_build_outputs(extra_build_outputs).paths;
    let mut report = IncludeReport::default();
    if extra > 0 {
        report.skipped.push((
            FILE_NAME.into(),
            format!("{extra} patterns over the limit of {MAX_PATTERNS} were not used"),
        ));
    }
    if patterns.is_empty() {
        return Ok(Some(report));
    }
    // Untracked files the patterns name, then of those the ones git ignores.
    let mut args: Vec<String> = vec![
        "ls-files".into(),
        "-z".into(),
        "--others".into(),
        "--ignored".into(),
    ];
    for p in &patterns {
        args.push(format!("--exclude={p}"));
    }
    let listed = git
        .run(
            "worktree.include",
            source_root,
            &args,
            GitOptions::default(),
        )
        .await?;
    complete("worktree.include", source_root, &listed)?;
    let candidates: Vec<String> = listed
        .stdout
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    if candidates.is_empty() {
        return Ok(Some(report));
    }
    let ignored = git
        .run(
            "worktree.include",
            source_root,
            &["check-ignore", "-z", "--stdin"],
            GitOptions {
                allow_non_zero_exit: true,
                stdin: Some(candidates.iter().map(|c| format!("{c}\0")).collect()),
                ..Default::default()
            },
        )
        .await?;
    complete("worktree.include", source_root, &ignored)?;
    let ignored = ignored
        .stdout
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    let listed = Listed {
        source_root: source_root.to_path_buf(),
        worktree: worktree.to_path_buf(),
        candidates,
        ignored,
        configured_outputs,
    };
    super::blocking::bulk(move |stop| {
        let _hold = hold;
        listed.copy(report, stop)
    })
    .await
    .map(Some)
    .map_err(|e| {
        GitCommandError::new(
            "worktree.include",
            worktree,
            super::git::GitFailureReason::Spawn,
            format!("the copy did not run: {e}"),
        )
    })
}

/// The files to copy, as git listed them.
struct Listed {
    source_root: PathBuf,
    worktree: PathBuf,
    candidates: Vec<String>,
    ignored: std::collections::HashSet<String>,
    configured_outputs: Vec<String>,
}

impl Listed {
    /// Copies one file after the other until `stop` is set.
    fn copy(self, mut report: IncludeReport, stop: &super::blocking::Stop) -> IncludeReport {
        #[cfg(test)]
        super::blocking::step_probe::hit("include copies", &self.worktree);
        let Self {
            source_root,
            worktree,
            candidates,
            ignored,
            configured_outputs,
        } = self;
        #[cfg(not(unix))]
        let _ = &source_root;
        // Both roots are opened once and held: every copy starts from these handles.
        #[cfg(unix)]
        let roots = fd::open_roots(&source_root, &worktree);
        for relative in candidates {
            if stop.check().is_err() {
                break;
            }
            if !ignored.contains(relative.as_str()) {
                report.skipped.push((
                    relative,
                    "it is not ignored by git (commit it instead)".into(),
                ));
                continue;
            }
            if let Some(folder) = in_refused_folder(&relative) {
                report.skipped.push((
                    relative,
                    format!("{folder}/ is build output; the setup script recreates it"),
                ));
                continue;
            }
            if let Some(output) =
                super::symlinks::matches_configured_build_output(&relative, &configured_outputs)
            {
                report.skipped.push((
                    relative,
                    format!(
                        "{output} is configured in buildOutputs; the setup script recreates it"
                    ),
                ));
                continue;
            }
            let budget = MAX_TOTAL_BYTES.saturating_sub(report.copied_bytes);
            #[cfg(unix)]
            let copied = match &roots {
                Ok(roots) => fd::copy_one(roots, &relative, budget),
                Err(e) => Err(Skip::Reason(format!(
                    "the folders could not be opened: {e}"
                ))),
            };
            #[cfg(not(unix))]
            let copied: Result<u64, Skip> = {
                let _ = (budget, &worktree);
                Err(Skip::Reason(
                    "copying listed files needs macOS or Linux for now".into(),
                ))
            };
            match copied {
                Ok(bytes) => {
                    report.copied_bytes += bytes;
                    report.copied.push(relative);
                }
                Err(Skip::Reason(why)) => report.skipped.push((relative, why)),
                Err(Skip::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(Skip::Io(e)) => report.skipped.push((relative, format!("copy failed: {e}"))),
            }
        }
        report
    }
}
