//! Browse the host's folders by a typed path (C5-23, P5-U's Add project; v1 `filesystem.browse`,
//! `apps/server/src/workspace/WorkspaceEntries.ts` `resolveBrowseTarget` :131-155 and `browse`
//! :245-310 @916b5ccc1b2). The frame's doc (`ClientFrame::BrowseDirectory`) states the rules.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};
use std::time::Duration;

use goat2_contracts::{
    AgentSurfaceErrorCode, CommandError, DirectoryBrowse, DirectoryBrowseEntry, limits,
};

use super::paths::{expand_home, lexical};

/// v1 `SYMLINK_TARGET_STAT_TIMEOUT`: a link to an unresponsive share must not hold up the rest.
const SYMLINK_TARGET_STAT_TIMEOUT: Duration = Duration::from_secs(1);
/// v1 `MAX_PENDING_SYMLINK_TARGET_STATS`: a timed-out stat cannot be cancelled and keeps its
/// thread, so at most this many run at once on the whole host; a link past that is left out.
const MAX_PENDING_SYMLINK_TARGET_STATS: usize = 2;
static PENDING_SYMLINK_TARGET_STATS: AtomicUsize = AtomicUsize::new(0);

/// v1 `FilesystemBrowseFailure`; messages never carry the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowseError {
    WindowsPathUnsupported,
    CurrentProjectRequired,
    PathMissing,
    ReadDirectoryFailed,
}

impl BrowseError {
    pub fn reason(self) -> &'static str {
        match self {
            Self::WindowsPathUnsupported => "windows_path_unsupported",
            Self::CurrentProjectRequired => "current_project_required",
            Self::PathMissing => "path_missing",
            Self::ReadDirectoryFailed => "read_directory_failed",
        }
    }

    pub fn to_command_error(self) -> CommandError {
        let (code, message) = match self {
            Self::WindowsPathUnsupported => (
                AgentSurfaceErrorCode::InvalidRequest,
                "Windows paths can only be browsed on a Windows host.",
            ),
            Self::CurrentProjectRequired => (
                AgentSurfaceErrorCode::FailedPrecondition,
                "A relative path needs a current project folder.",
            ),
            Self::PathMissing => (
                AgentSurfaceErrorCode::NotFound,
                "The folder does not exist.",
            ),
            Self::ReadDirectoryFailed => (
                AgentSurfaceErrorCode::FailedPrecondition,
                "The folder could not be read.",
            ),
        };
        CommandError {
            code,
            reason: self.reason().to_owned(),
            message: message.to_owned(),
            retryable: false,
            details: None,
        }
    }
}

/// v1 `isWindowsAbsolutePath` (packages/shared/src/path.ts:1-25): a UNC path or a drive path.
fn is_windows_absolute(value: &str) -> bool {
    let b = value.as_bytes();
    value.starts_with("\\\\")
        || (b.len() >= 2
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && (b.len() == 2 || b[2] == b'/' || b[2] == b'\\'))
}

/// The folder `partialPath` names: v1 `resolveBrowseTarget`. An absolute path (after `~`
/// expansion) stands alone; anything else resolves against `cwd` and needs one (GOAT 2: a bare name
/// too, where v1 used the server process's folder).
pub fn resolve_target(partial_path: &str, cwd: Option<&str>) -> Result<PathBuf, BrowseError> {
    if !cfg!(windows) && is_windows_absolute(partial_path) {
        return Err(BrowseError::WindowsPathUnsupported);
    }
    let expanded = expand_home(partial_path);
    if expanded.is_absolute() {
        return Ok(lexical(&expanded));
    }
    let base = cwd.map(expand_home).filter(|base| base.is_absolute());
    let Some(base) = base else {
        return Err(BrowseError::CurrentProjectRequired);
    };
    Ok(lexical(&base.join(partial_path)))
}

/// v1 `browse`: the listed folder and its child folders matching the typed prefix.
/// Blocking: run on a blocking thread.
pub fn browse(partial_path: &str, cwd: Option<&str>) -> Result<DirectoryBrowse, BrowseError> {
    let resolved = resolve_target(partial_path, cwd)?;
    let lists_folder =
        partial_path.ends_with('/') || partial_path.ends_with('\\') || partial_path == "~";
    let (parent, prefix) = if lists_folder {
        (resolved, String::new())
    } else {
        match (resolved.parent(), resolved.file_name()) {
            (Some(parent), Some(name)) => {
                (parent.to_path_buf(), name.to_string_lossy().into_owned())
            }
            // The root itself: Node's dirname("/") is "/", basename "".
            _ => (resolved, String::new()),
        }
    };
    let read = match std::fs::read_dir(&parent) {
        Ok(read) => Some(read),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(BrowseError::PathMissing),
        Err(_) => return Err(BrowseError::ReadDirectoryFailed),
    };
    let show_hidden = lists_folder || prefix.starts_with('.');
    let lower_prefix = prefix.to_lowercase();
    let mut entries = Vec::new();
    let mut links = Vec::new();
    for dirent in read.into_iter().flatten().flatten() {
        let name = dirent.file_name().to_string_lossy().into_owned();
        if !name.to_lowercase().starts_with(&lower_prefix)
            || (!show_hidden && name.starts_with('.'))
        {
            continue;
        }
        let Ok(kind) = dirent.file_type() else {
            continue;
        };
        let full_path = parent.join(&name);
        if kind.is_dir() {
            entries.push((name, full_path));
        } else if kind.is_symlink() {
            links.push((name, full_path));
        }
    }
    for (name, full_path) in links {
        if link_to_folder(&full_path) {
            entries.push((name, full_path));
        }
    }
    entries.sort_by(|a, b| natural_cmp(&a.0, &b.0));
    let truncated = entries.len() > limits::BROWSE_ENTRIES_MAX;
    entries.truncate(limits::BROWSE_ENTRIES_MAX);
    Ok(DirectoryBrowse {
        parent_path: parent.to_string_lossy().into_owned(),
        entries: entries
            .into_iter()
            .map(|(name, full_path)| DirectoryBrowseEntry {
                name,
                full_path: full_path.to_string_lossy().into_owned(),
            })
            .collect(),
        truncated,
    })
}

/// A symlink whose target is a folder, checked off this thread with v1's timeout and host-wide cap.
fn link_to_folder(path: &Path) -> bool {
    if PENDING_SYMLINK_TARGET_STATS.fetch_add(1, AtomicOrdering::SeqCst)
        >= MAX_PENDING_SYMLINK_TARGET_STATS
    {
        PENDING_SYMLINK_TARGET_STATS.fetch_sub(1, AtomicOrdering::SeqCst);
        return false;
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let target = path.to_path_buf();
    let spawned = std::thread::Builder::new()
        .name("browse-link-stat".into())
        .spawn(move || {
            let folder = std::fs::metadata(&target).is_ok_and(|m| m.is_dir());
            PENDING_SYMLINK_TARGET_STATS.fetch_sub(1, AtomicOrdering::SeqCst);
            let _ = tx.send(folder);
        });
    if spawned.is_err() {
        PENDING_SYMLINK_TARGET_STATS.fetch_sub(1, AtomicOrdering::SeqCst);
        return false;
    }
    rx.recv_timeout(SYMLINK_TARGET_STAT_TIMEOUT)
        .unwrap_or(false)
}

/// Natural order: case-insensitive, runs of digits compared as numbers (GOAT 2's fixed stand-in for
/// v1's `localeCompare(other, undefined, { numeric: true })`); ties fall back to the exact names.
pub(crate) fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (la, lb) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (la.chars().peekable(), lb.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut run = String::new();
                    while let Some(ch) = it.peek().copied().filter(char::is_ascii_digit) {
                        run.push(ch);
                        it.next();
                    }
                    run
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(listing: &DirectoryBrowse) -> Vec<&str> {
        listing.entries.iter().map(|e| e.name.as_str()).collect()
    }

    fn fixture() -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        for name in ["a10", "a2", "B1", ".hidden"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        std::fs::write(root.join("f.txt"), "x").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root.join("a2"), root.join("link")).unwrap();
            std::os::unix::fs::symlink(root.join("f.txt"), root.join("flink")).unwrap();
        }
        let shown = root.to_str().unwrap().to_owned();
        (dir, shown)
    }

    #[test]
    fn a_folder_lists_its_child_folders_and_links_to_folders_in_natural_order() {
        let (_dir, root) = fixture();
        let listed = browse(&format!("{root}/"), None).unwrap();
        assert_eq!(listed.parent_path, root);
        #[cfg(unix)]
        assert_eq!(names(&listed), [".hidden", "a2", "a10", "B1", "link"]);
        let a2 = Path::new(&root).join("a2");
        assert_eq!(Path::new(&listed.entries[1].full_path), a2);
        assert!(!listed.truncated);
    }

    #[test]
    fn a_typed_name_filters_its_parent_case_insensitively_and_hides_dot_names() {
        let (_dir, root) = fixture();
        assert_eq!(
            names(&browse(&format!("{root}/a"), None).unwrap()),
            ["a2", "a10"]
        );
        assert_eq!(
            names(&browse(&format!("{root}/A"), None).unwrap()),
            ["a2", "a10"]
        );
        let all = browse(&format!("{root}/b"), None).unwrap();
        assert_eq!(all.parent_path, root);
        assert_eq!(names(&all), ["B1"]);
        assert_eq!(
            names(&browse(&format!("{root}/.h"), None).unwrap()),
            [".hidden"]
        );
    }

    #[test]
    fn relative_and_bare_paths_need_a_project_folder() {
        let (_dir, root) = fixture();
        for partial in ["./", "../x", ".", "..", ".\\a", "a", "~user/x"] {
            assert_eq!(
                browse(partial, None).unwrap_err(),
                BrowseError::CurrentProjectRequired,
                "{partial}"
            );
        }
        let here = browse("./", Some(&root)).unwrap();
        assert_eq!(here.parent_path, root);
        let bare = browse("a", Some(&root)).unwrap();
        assert_eq!(
            (bare.parent_path.as_str(), names(&bare)),
            (root.as_str(), vec!["a2", "a10"])
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_windows_path_is_refused_on_another_host_and_messages_never_carry_a_path() {
        for partial in ["C:\\Users", "c:/x", "D:", "\\\\server\\share"] {
            let error = browse(partial, Some("/tmp")).unwrap_err();
            assert_eq!(error, BrowseError::WindowsPathUnsupported, "{partial}");
        }
        let (_dir, root) = fixture();
        for error in [
            browse(&format!("{root}/nope/"), None).unwrap_err(),
            browse(&format!("{root}/f.txt/"), None).unwrap_err(),
        ] {
            assert!(!error.to_command_error().message.contains(&root));
        }
        assert_eq!(
            browse(&format!("{root}/nope/"), None).unwrap_err(),
            BrowseError::PathMissing
        );
        assert_eq!(
            browse(&format!("{root}/f.txt/"), None).unwrap_err(),
            BrowseError::ReadDirectoryFailed
        );
    }

    #[test]
    fn a_tilde_lists_the_home_folder() {
        let Some(home) = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        else {
            return;
        };
        let listed = browse("~", None).unwrap();
        assert_eq!(
            std::path::PathBuf::from(&listed.parent_path),
            lexical(std::path::Path::new(&home))
        );
    }

    #[test]
    fn more_than_the_bound_keeps_the_first_in_order_and_says_truncated() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..=limits::BROWSE_ENTRIES_MAX {
            std::fs::create_dir(dir.path().join(format!("d{i}"))).unwrap();
        }
        let listed = browse(&format!("{}/", dir.path().display()), None).unwrap();
        assert!(listed.truncated);
        assert_eq!(listed.entries.len(), limits::BROWSE_ENTRIES_MAX);
        assert_eq!(listed.entries[0].name, "d0");
        assert_eq!(
            listed.entries.last().unwrap().name,
            format!("d{}", limits::BROWSE_ENTRIES_MAX - 1)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_the_host_may_not_read_answers_an_empty_list() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let locked = dir.path().join("locked");
        std::fs::create_dir_all(locked.join("inner")).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let readable = std::fs::read_dir(&locked).is_ok(); // root reads it anyway
        let listed = browse(&format!("{}/", locked.display()), None);
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !readable {
            assert_eq!(listed.unwrap().entries, vec![]);
        }
    }

    #[test]
    fn natural_order_compares_digit_runs_as_numbers_and_ignores_case() {
        // Equal by number and case ("File2", "file02", "file2"): the exact names decide, so the order
        // never depends on what the folder read returned first.
        let mut names = vec!["file10", "File2", "file1", "a", "B", "file02", "file2"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            ["a", "B", "file1", "File2", "file02", "file2", "file10"]
        );
    }
}
