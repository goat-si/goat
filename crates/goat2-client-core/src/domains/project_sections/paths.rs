//! Folder names and paths, as `packages/contracts-rs/src/folderPlacement.ts` and
//! `packages/goat2-client/src/shared/path.ts` read them. A path can come from a machine with another separator.

use super::{SectionCheckout, SectionThread, filled};

pub(super) const NO_PROJECT_TITLE: &str = "No project";

const SEPARATORS: [char; 2] = ['/', '\\'];

/// Where a thread without a known project belongs.
pub(super) enum Placement<'a> {
    /// `exact` when the machine reported the main checkout, else it is the thread's own folder.
    Checkout {
        root: &'a str,
        exact: bool,
    },
    NoProject,
}

/// The path without trailing separators. A root keeps its own.
pub(super) fn trim_folder(path: &str) -> &str {
    let path = path.trim();
    let trimmed = path.trim_end_matches(SEPARATORS);
    if trimmed.is_empty() {
        let first = path.chars().next().map_or(0, char::len_utf8);
        return &path[..first];
    }
    trimmed
}

pub(super) fn segments(path: &str) -> Vec<&str> {
    path.split(SEPARATORS)
        .filter(|part| !part.is_empty())
        .collect()
}

fn working_path(thread: &SectionThread) -> &str {
    filled(thread.workspace_root.as_ref()).unwrap_or(&thread.cwd)
}

pub(super) fn folder_of(thread: &SectionThread) -> &str {
    trim_folder(working_path(thread))
}

pub(super) fn placement_of(thread: &SectionThread) -> Placement<'_> {
    match &thread.checkout {
        SectionCheckout::OutsideRepository => Placement::NoProject,
        SectionCheckout::MainRoot(root) => match trim_folder(root) {
            "" => Placement::NoProject,
            root => Placement::Checkout { root, exact: true },
        },
        SectionCheckout::NotReported => match folder_of(thread) {
            root if root.is_empty() || is_home_folder(root) => Placement::NoProject,
            root => Placement::Checkout { root, exact: false },
        },
    }
}

fn is_home_folder(path: &str) -> bool {
    if matches!(path, "~" | "/root" | "/var/root") {
        return true;
    }
    let is_name = |rest: &str, ends: &[char]| !rest.is_empty() && !rest.contains(ends);
    if let Some(rest) = path
        .strip_prefix("/Users/")
        .or_else(|| path.strip_prefix("/home/"))
    {
        return is_name(rest, &['/']);
    }
    is_drive_path(path)
        && path[2..]
            .strip_prefix(SEPARATORS)
            .and_then(|rest| rest.strip_prefix("Users"))
            .and_then(|rest| rest.strip_prefix(SEPARATORS))
            .is_some_and(|rest| is_name(rest, &SEPARATORS))
}

/// The repository folder a thread of a linked machine works in. A managed worktree sits at
/// `worktrees/<repository>/<name>`.
pub(super) fn repository_folder_of(thread: &SectionThread) -> &str {
    let parts = segments(working_path(thread));
    let folder = match parts.as_slice() {
        [.., "worktrees", repository, _] => repository,
        [.., last] => last,
        [] => "",
    };
    strip_bare_repository_suffix(folder)
}

/// The last folder of a project's path, as `repository_folder_of` names it.
pub(super) fn folder_name(path: &str) -> &str {
    let name = path
        .split(SEPARATORS)
        .rfind(|part| !part.is_empty())
        .unwrap_or_default();
    strip_bare_repository_suffix(name)
}

fn is_hex(text: &str) -> bool {
    text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Where `--<12 hex digits>` with or without `.git` starts at the end of a cached bare repository's name.
pub(super) fn bare_repository_suffix(name: &str) -> Option<usize> {
    let end = match name.len().checked_sub(4).map(|at| (at, name.get(at..))) {
        Some((at, Some(end))) if end.eq_ignore_ascii_case(".git") => at,
        _ => name.len(),
    };
    let at = end.checked_sub(14)?;
    let suffix = name.get(at..end)?;
    (suffix.starts_with("--") && is_hex(&suffix[2..])).then_some(at)
}

pub(super) fn strip_bare_repository_suffix(name: &str) -> &str {
    match bare_repository_suffix(name) {
        Some(at) if at > 0 => &name[..at],
        _ => name,
    }
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// `-<16 hex digits>` at the end, with or without a number after it.
fn has_worktree_suffix(name: &str) -> bool {
    let ends = |name: &str| {
        name.len()
            .checked_sub(17)
            .and_then(|at| name.get(at..))
            .is_some_and(|end| end.starts_with('-') && is_hex(&end[1..]))
    };
    ends(name)
        || name.rsplit_once('-').is_some_and(|(name, number)| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()) && ends(name)
        })
}

/// `.goat`, `.goat2` or `.t3`, also with a channel after a dash.
fn is_data_folder(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [".goat2", ".goat", ".t3"].iter().any(|folder| {
        name.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
}

/// The name shown for a folder. None when neither the path nor the title has one to show.
pub(super) fn folder_label<'a>(path: &'a str, title: Option<&'a str>) -> Option<&'a str> {
    let parts = segments(path.trim());
    let leaf = parts.last().copied();
    if let Some(name) = title.map(str::trim)
        && !name.is_empty()
        && Some(name) != leaf
        && !is_uuid(name)
    {
        return Some(strip_bare_repository_suffix(name));
    }
    let leaf = leaf?;
    if leaf.len() == 2 && is_drive_path(leaf) {
        return None;
    }
    let managed = match parts.as_slice() {
        [above @ .., worktrees, repository, _] if worktrees.eq_ignore_ascii_case("worktrees") => {
            (is_uuid(leaf)
                || has_worktree_suffix(leaf)
                || above.iter().any(|part| is_data_folder(part)))
            .then_some(*repository)
        }
        _ => None,
    };
    let folder = managed.unwrap_or(leaf);
    (!is_uuid(folder)).then(|| strip_bare_repository_suffix(folder))
}

pub(super) fn thread_folder_label(thread: &SectionThread) -> Option<&str> {
    let workspace = filled(thread.workspace_root.as_ref());
    let checkout = match &thread.checkout {
        SectionCheckout::MainRoot(root) => filled(Some(root)),
        _ => None,
    };
    let cwd = thread.cwd.as_str();
    [
        Some(checkout.or(workspace).unwrap_or(cwd)),
        workspace,
        Some(cwd),
        thread.worktree_path.as_deref(),
        thread.repository_key.as_deref(),
    ]
    .into_iter()
    .flatten()
    .find_map(|path| folder_label(path, None))
}

pub(super) fn is_same_or_inside(path: &str, root: &str) -> bool {
    let Some(rest) = path.strip_prefix(root) else {
        return false;
    };
    let separator = if root.contains('\\') && !root.contains('/') {
        '\\'
    } else {
        '/'
    };
    rest.is_empty() || root.ends_with(SEPARATORS) || rest.starts_with(separator)
}

/// Starts with a drive letter and a colon, with a separator or nothing after it.
fn is_drive_path(path: &str) -> bool {
    match path.as_bytes() {
        [letter, b':'] | [letter, b':', b'/' | b'\\', ..] => letter.is_ascii_alphabetic(),
        _ => false,
    }
}

fn is_windows_path(path: &str) -> bool {
    is_drive_path(path) || path.starts_with("\\\\")
}

/// The path to compare a project's folder by. Windows paths compare without case.
pub(super) fn comparable_path(path: &str) -> String {
    let path = path.trim();
    let is_drive_root = path.len() == 3 && is_drive_path(path);
    let trimmed = if path.starts_with('/') {
        path.trim_end_matches('/')
    } else if is_drive_root {
        path
    } else {
        path.trim_end_matches(SEPARATORS)
    };
    let mut path = if trimmed.is_empty() { path } else { trimmed }.to_owned();
    if path.len() == 2 && is_drive_path(&path) {
        path.push('\\');
    }
    if is_windows_path(&path) {
        return path.replace('/', "\\").to_lowercase();
    }
    path
}

/// The folder of a project inside its repository, empty at its root. None when it is not inside.
pub(super) fn path_in_repository<'a>(project: &'a str, repository: &str) -> Option<&'a str> {
    if project.is_empty() || repository.is_empty() {
        return None;
    }
    let rest = project.strip_prefix(repository)?;
    let separator = if is_windows_path(repository)
        || (!repository.starts_with('/') && repository.contains('\\'))
    {
        '\\'
    } else {
        '/'
    };
    if rest.is_empty() || repository.ends_with(separator) {
        return Some(rest);
    }
    rest.strip_prefix(separator)
}
