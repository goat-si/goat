//! Opening Desktop, Documents or Downloads can block forever on an unanswered macOS prompt. Use
//! Seatbelt name rules there (`macos_credential_names.rs`). Elsewhere bound scans and hide any
//! incompletely searched directory in full.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use crate::credentials::{
    CredentialMaskKind, CredentialMaskTarget, MULTI_ACCOUNT_CONFIG_CREDENTIAL_DIRS,
    MULTI_ACCOUNT_CONFIG_CREDENTIAL_FILES, MULTI_ACCOUNT_HOME_CREDENTIAL_DIRS,
    MULTI_ACCOUNT_HOME_CREDENTIAL_FILES, MULTI_ACCOUNT_LOCAL_SHARE_FILES,
    is_account_profile_variant, is_sensitive_credential_file_name,
};
use crate::windows_paths::stays_here;
use crate::workspace_protect::{contains, real_root};

/// Folders of a home that hold a person's own files, on any system.
pub(crate) const USER_CONTENT_FOLDERS: [&str; 5] =
    ["Documents", "Downloads", "Desktop", "Library", "AppData"];

/// Whether making a policy may open the content folders on this system.
const LISTS_USER_CONTENT: bool = !cfg!(target_os = "macos");

/// More unread folders than this are hidden as the content folders they lie in.
const MAX_UNREAD_FOLDERS: usize = 4096;

/// Check deadlines between entries. A blocked filesystem call can still stall because Linux
/// namespace setup requires a single thread.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScanLimits {
    pub depth: usize,
    pub entries: usize,
    pub time: Duration,
}

/// For what a policy grants, or lies above it. An unread folder here is one the program loses.
pub(crate) const GRANTED_LIMITS: ScanLimits = ScanLimits {
    depth: 64,
    entries: 250_000,
    time: Duration::from_secs(3),
};

/// For everything else, which the program cannot reach under its own name.
const OTHER_LIMITS: ScanLimits = ScanLimits {
    depth: 64,
    entries: 50_000,
    time: Duration::from_secs(1),
};

fn mask(path: PathBuf, kind: CredentialMaskKind) -> CredentialMaskTarget {
    CredentialMaskTarget { path, kind }
}

/// Windows opens a folder under its name in any letter case, whatever case it was made with.
fn is_content_folder(name: &str) -> bool {
    USER_CONTENT_FOLDERS
        .iter()
        .any(|folder| *folder == name || (cfg!(windows) && folder.eq_ignore_ascii_case(name)))
}

fn has_sensitive_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(is_sensitive_credential_file_name)
}

/// Search `granted` first. Add matching credentials and all incompletely scanned folders.
pub(crate) fn add_home_file_targets(
    home: &Path,
    granted: &[PathBuf],
    targets: &mut Vec<CredentialMaskTarget>,
) {
    // A home that does not exist or cannot be listed has only the targets with a fixed name.
    if !stays_here(home) {
        return;
    }
    let Ok(entries) = std::fs::read_dir(home) else {
        return;
    };
    let mut budget = Budget::new(&GRANTED_LIMITS);
    let mut content = Vec::new();
    for entry in entries {
        let Some(entry) = entry.ok().filter(|_| budget.spend()) else {
            targets.push(mask(home.to_path_buf(), CredentialMaskKind::Directory));
            return;
        };
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            targets.push(mask(path, CredentialMaskKind::File));
            continue;
        };
        if has_sensitive_name(&path) && (kind.is_file() || kind.is_symlink()) {
            targets.push(mask(path, CredentialMaskKind::File));
        } else if let Some(name) = entry.file_name().to_str() {
            if (kind.is_dir() || kind.is_symlink())
                && MULTI_ACCOUNT_HOME_CREDENTIAL_DIRS
                    .iter()
                    .any(|base| is_account_profile_variant(name, base))
            {
                targets.push(mask(path, CredentialMaskKind::Directory));
            } else if (kind.is_dir() || kind.is_symlink())
                && let Some((_, rel_file)) = MULTI_ACCOUNT_HOME_CREDENTIAL_FILES
                    .iter()
                    .find(|(base, _)| is_account_profile_variant(name, base))
            {
                targets.push(mask(path.join(rel_file), CredentialMaskKind::File));
            } else if LISTS_USER_CONTENT
                && is_content_folder(name)
                && (kind.is_dir() || kind.is_symlink())
            {
                // Only a content folder itself is followed when it is a link, and never to another computer.
                if !stays_here(&path) {
                    targets.push(mask(path, CredentialMaskKind::Directory));
                } else if kind.is_dir() || path.is_dir() {
                    content.push(path);
                }
            }
        }
    }
    add_multi_account_xdg_targets(home, &mut budget, targets);
    scan_folders(&content, granted, &GRANTED_LIMITS, &OTHER_LIMITS, targets);
}

/// Mask numbered/suffixed CLI profile variants under `~/.config` and `~/.local/share` without
/// recursing into unrelated application data.
fn add_multi_account_xdg_targets(
    home: &Path,
    budget: &mut Budget,
    targets: &mut Vec<CredentialMaskTarget>,
) {
    let config_dir = home.join(".config");
    if stays_here(&config_dir)
        && let Ok(entries) = std::fs::read_dir(&config_dir)
    {
        for entry in entries {
            let Some(entry) = entry.ok().filter(|_| budget.spend()) else {
                targets.push(mask(config_dir, CredentialMaskKind::Directory));
                break;
            };
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if MULTI_ACCOUNT_CONFIG_CREDENTIAL_DIRS
                .iter()
                .any(|base| is_account_profile_variant(&name, base))
            {
                targets.push(mask(entry.path(), CredentialMaskKind::Directory));
            } else if let Some((_, rel_file)) = MULTI_ACCOUNT_CONFIG_CREDENTIAL_FILES
                .iter()
                .find(|(base, _)| is_account_profile_variant(&name, base))
            {
                targets.push(mask(entry.path().join(rel_file), CredentialMaskKind::File));
            }
        }
    }
    let local_share = home.join(".local").join("share");
    if stays_here(&local_share)
        && let Ok(entries) = std::fs::read_dir(&local_share)
    {
        for entry in entries {
            let Some(entry) = entry.ok().filter(|_| budget.spend()) else {
                targets.push(mask(local_share, CredentialMaskKind::Directory));
                break;
            };
            let Some(name) = entry.file_name().into_string().ok() else {
                continue;
            };
            if let Some((_, rel_file)) = MULTI_ACCOUNT_LOCAL_SHARE_FILES
                .iter()
                .find(|(base, _)| is_account_profile_variant(&name, base))
            {
                targets.push(mask(entry.path().join(rel_file), CredentialMaskKind::File));
            }
        }
    }
}

struct Budget {
    entries: usize,
    until: Instant,
}

impl Budget {
    fn new(limits: &ScanLimits) -> Self {
        Self {
            entries: limits.entries,
            until: Instant::now() + limits.time,
        }
    }

    /// Whether one more entry may be read.
    fn spend(&mut self) -> bool {
        if self.entries == 0 || Instant::now() >= self.until {
            return false;
        }
        self.entries -= 1;
        true
    }
}

/// Add the credential files below `roots`. Links in them are not followed. Folders on the way to a granted path
/// and in it are read first and with `limits`, the others after them with `other_limits`.
pub(crate) fn scan_folders(
    roots: &[PathBuf],
    granted: &[PathBuf],
    limits: &ScanLimits,
    other_limits: &ScanLimits,
    targets: &mut Vec<CredentialMaskTarget>,
) {
    let granted = names_below(roots, granted);
    let is_granted = |folder: &Path| {
        granted
            .iter()
            .any(|path| contains(folder, path) || contains(path, folder))
    };
    let (mut first, mut rest): (Vec<_>, Vec<_>) = roots
        .iter()
        .map(|root| (root.clone(), 0))
        .partition(|(root, _)| is_granted(root));

    let mut unread = Vec::new();
    let mut budget = Budget::new(limits);
    while let Some((folder, depth)) = first.pop() {
        let read = depth <= limits.depth
            && read_folder(&folder, &mut budget, targets, |child| {
                if is_granted(&child) {
                    first.push((child, depth + 1));
                } else {
                    rest.push((child, depth + 1));
                }
            });
        if !read {
            unread.push(folder);
        }
    }
    let mut budget = Budget::new(other_limits);
    while let Some((folder, depth)) = rest.pop() {
        let read = depth <= other_limits.depth
            && read_folder(&folder, &mut budget, targets, |child| {
                rest.push((child, depth + 1));
            });
        if !read {
            unread.push(folder);
        }
    }
    if unread.len() > MAX_UNREAD_FOLDERS {
        unread = roots.to_vec();
    }
    let unread = unread.into_iter();
    targets.extend(unread.map(|folder| mask(folder, CredentialMaskKind::Directory)));
}

/// Read one folder. False = not to its end, so nobody knows what is in it.
fn read_folder(
    folder: &Path,
    budget: &mut Budget,
    targets: &mut Vec<CredentialMaskTarget>,
    mut found_folder: impl FnMut(PathBuf),
) -> bool {
    if !budget.spend() {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(folder) else {
        return false;
    };
    for entry in entries {
        let Some(entry) = entry.ok().filter(|_| budget.spend()) else {
            return false;
        };
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => found_folder(path),
            Ok(_) if !has_sensitive_name(&path) => {}
            Ok(kind) if !kind.is_file() && !kind.is_symlink() => {}
            _ => targets.push(mask(path, CredentialMaskKind::File)),
        }
    }
    true
}

/// `granted` as given, and under the names it has below `roots` when a root is a link.
fn names_below(roots: &[PathBuf], granted: &[PathBuf]) -> Vec<PathBuf> {
    let mut names = granted.to_vec();
    for path in granted {
        let real = real_root(path).unwrap_or_else(|_| path.clone());
        for root in roots {
            let real_root = real_root(root).unwrap_or_else(|_| root.clone());
            if let Ok(rest) = real.strip_prefix(&real_root) {
                names.push(root.join(rest));
            } else if contains(&real, &real_root) {
                names.push(root.clone());
            }
        }
    }
    names
}

/// Paths without letter case, which macOS and Windows file systems usually ignore.
fn holds(folder: &Path, path: &Path) -> bool {
    let fold = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    contains(&fold(folder), &fold(path))
}

/// `home` and its content folders, as given and as they really are.
fn home_and_content(home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let forms = |path: PathBuf| {
        let real = real_root(&path).ok().filter(|real| *real != path);
        std::iter::once(path).chain(real)
    };
    let content = USER_CONTENT_FOLDERS
        .iter()
        .flat_map(|name| forms(home.join(name)))
        .collect();
    (forms(home.to_path_buf()).collect(), content)
}

/// Whether `path` has the name of a credential file and lies where that name counts. Opens nothing.
pub(crate) fn is_named_home_credential(home: &Path, path: &Path) -> bool {
    if !has_sensitive_name(path) {
        return false;
    }
    let (homes, content) = home_and_content(home);
    let parent = path.parent().unwrap_or(path);
    homes
        .iter()
        .any(|home| holds(home, parent) && holds(parent, home))
        || content.iter().any(|folder| holds(folder, path))
}

/// The parts of `path` that lie in content folders this system does not list to make a policy, so that
/// [add_home_file_targets] says nothing about them. Opens nothing.
pub(crate) fn unlisted_content(home: &Path, path: &Path) -> Vec<PathBuf> {
    if LISTS_USER_CONTENT {
        return Vec::new();
    }
    let (_, content) = home_and_content(home);
    let mut parts: Vec<PathBuf> = content
        .into_iter()
        .filter_map(|folder| {
            if holds(&folder, path) {
                Some(path.to_path_buf())
            } else {
                holds(path, &folder).then_some(folder)
            }
        })
        .collect();
    parts.sort();
    parts.dedup();
    parts
}

/// Cap pending threads because permission prompts may block them indefinitely.
const MAX_WAITING_LOOKS: usize = 4;

/// Assume credentials are present unless a complete search rules them out.
pub(crate) fn may_hold_credentials(folders: Vec<PathBuf>) -> bool {
    static WAITING: AtomicUsize = AtomicUsize::new(0);
    let look = move || {
        let mut found = Vec::new();
        scan_folders(
            &folders,
            &folders,
            &GRANTED_LIMITS,
            &OTHER_LIMITS,
            &mut found,
        );
        !found.is_empty()
    };
    let wait = GRANTED_LIMITS.time + OTHER_LIMITS.time;
    answer_in_time(&WAITING, wait, look).unwrap_or(true)
}

/// What `look` answers, or nothing when it takes longer than `wait`. A folder inside can wait for a person's
/// answer, so the look has a thread of its own, which is left behind then. `waiting` counts these threads.
fn answer_in_time(
    waiting: &'static AtomicUsize,
    wait: Duration,
    look: impl FnOnce() -> bool + Send + 'static,
) -> Option<bool> {
    struct Place(&'static AtomicUsize);
    impl Drop for Place {
        fn drop(&mut self) {
            self.0.fetch_sub(1, Ordering::SeqCst);
        }
    }

    let is_full = waiting.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING_LOOKS;
    let place = Place(waiting);
    if is_full {
        return None;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new()
        .name("credential-scan".into())
        .spawn(move || {
            let answer = look();
            drop(place);
            // The caller may have stopped waiting.
            let _ = sender.send(answer);
        });
    started.ok()?;
    receiver.recv_timeout(wait).ok()
}

#[cfg(test)]
#[path = "credential_scan_tests.rs"]
mod tests;
