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
    // A refused name as a folder anywhere above the file.
    comps[..comps.len().saturating_sub(1)]
        .iter()
        .find_map(|c| match c {
            Component::Normal(n) => REFUSED_FOLDERS.iter().copied().find(|r| n == r),
            _ => None,
        })
}

/// Copies one file as an APFS clone when the volume supports it, else as a plain copy; never
/// replaces an existing file.
pub(crate) fn clone_new(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(target_os = "macos")]
    {
        use std::os::unix::ffi::OsStrExt;
        let s = std::ffi::CString::new(src.as_os_str().as_bytes())?;
        let d = std::ffi::CString::new(dst.as_os_str().as_bytes())?;
        // SAFETY: valid NUL-terminated paths; clonefile fails with EEXIST rather than overwrite.
        /// `CLONE_NOFOLLOW` from macOS `<sys/clonefile.h>` (libc does not export it).
        const CLONE_NOFOLLOW: u32 = 0x0001;
        if unsafe { libc::clonefile(s.as_ptr(), d.as_ptr(), CLONE_NOFOLLOW) } == 0 {
            return Ok(());
        }
        let err = std::io::Error::last_os_error();
        if err.kind() == std::io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    let mut from = std::fs::File::open(src)?;
    let mut to = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dst)?;
    std::io::copy(&mut from, &mut to)?;
    Ok(())
}

/// Copies the files `.worktreeinclude` lists from the project checkout into the new worktree.
/// `None` when the project has no `.worktreeinclude`.
pub async fn copy_worktree_include(
    git: &Git,
    source_root: &Path,
    worktree: &Path,
) -> Result<Option<IncludeReport>, GitCommandError> {
    let Some((patterns, extra)) = read_patterns(source_root) else {
        return Ok(None);
    };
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
    let ignored: std::collections::HashSet<&str> = ignored
        .stdout
        .split('\0')
        .filter(|p| !p.is_empty())
        .collect();
    for relative in candidates {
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
        let src: PathBuf = source_root.join(&relative);
        let dst: PathBuf = worktree.join(&relative);
        let Ok(meta) = std::fs::symlink_metadata(&src) else {
            continue;
        };
        if !meta.is_file() {
            report
                .skipped
                .push((relative, "only regular files are copied".into()));
            continue;
        }
        if meta.len() > MAX_FILE_BYTES {
            report
                .skipped
                .push((relative, "it is larger than 10 MB".into()));
            continue;
        }
        if report.copied_bytes + meta.len() > MAX_TOTAL_BYTES {
            report.skipped.push((
                relative,
                "the 100 MB total for copied files is used up".into(),
            ));
            continue;
        }
        if dst.symlink_metadata().is_ok() {
            report
                .skipped
                .push((relative, "the worktree already has it".into()));
            continue;
        }
        match clone_new(&src, &dst) {
            Ok(()) => {
                report.copied_bytes += meta.len();
                report.copied.push(relative);
            }
            Err(e) => report.skipped.push((relative, format!("copy failed: {e}"))),
        }
    }
    Ok(Some(report))
}
