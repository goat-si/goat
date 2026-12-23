//! Turning a [VaultFencePolicy] into mounts: resolving paths, refusing overlaps, finding hard links.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::{FenceMount, FencePlan, FenceRefusal, FenceUnavailable, HiddenPath, VaultFencePolicy};
use crate::unix_paths::is_static_forbidden_write_root_bytes;

/// Most files and folders looked at in the secret folders.
const MAX_SECRET_ENTRIES: usize = 20_000;
/// The host's secret store links a new file to its name and then removes the first name, so a second
/// name can exist for a moment.
const HARD_LINK_TRIES: u32 = 3;
const HARD_LINK_PAUSE: std::time::Duration = std::time::Duration::from_millis(30);

/// A folder shown again, and the link that led to it if it lies elsewhere.
enum Place {
    Folder(PathBuf),
    Link { path: PathBuf, target: PathBuf },
}

pub(crate) fn plan_for_homes(
    policy: &VaultFencePolicy,
    homes: &[PathBuf],
) -> Result<FencePlan, FenceRefusal> {
    policy.validate()?;
    let mut aliases = Vec::new();
    let mut covers = BTreeSet::new();
    for given in &policy.data_dirs {
        let Some(real) = resolved(given)? else {
            continue;
        };
        check_data_folder(given, &real, homes)?;
        if *given != real {
            aliases.push((given.clone(), real.clone()));
        }
        covers.insert(real);
    }
    if covers.is_empty() {
        return Err(FenceRefusal::unsupported("no data folder exists"));
    }

    // Folders to show again. A path in both lists ends up read-only.
    let mut shown: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut links: BTreeMap<PathBuf, PathBuf> = BTreeMap::new();
    for (given, read_only) in (policy.visible_subdirs.iter().map(|dir| (dir, false)))
        .chain(policy.read_only_subdirs.iter().map(|dir| (dir, true)))
    {
        match visible_place(given, &covers)? {
            None => {}
            Some(Place::Folder(path)) => {
                *shown.entry(path).or_default() |= read_only;
            }
            Some(Place::Link { path, target }) => {
                links.insert(path, target);
            }
        }
    }

    let mut denied = BTreeSet::new();
    let mut existing: BTreeMap<PathBuf, std::fs::Metadata> = BTreeMap::new();
    for given in (policy.secret_paths.iter())
        .chain(&policy.control_paths)
        .chain(&policy.hidden_sockets)
    {
        denied.insert(given.clone());
        if let Some(real) = resolved(given)? {
            let meta = std::fs::metadata(&real).map_err(|err| cannot("inspect", &real, &err))?;
            denied.insert(real.clone());
            existing.insert(real, meta);
        }
    }
    refuse_overlaps(&covers, &shown, &links, &denied)?;
    check_hard_links(policy, &covers, &shown)?;

    let mounts = ordered(&covers, &shown, &links, &existing);
    let mut hidden: Vec<HiddenPath> = Vec::new();
    for path in &covers {
        let meta = std::fs::metadata(path).map_err(|err| cannot("inspect", path, &err))?;
        hidden.push(identity(path, &meta));
    }
    hidden.extend(existing.iter().map(|(path, meta)| identity(path, meta)));
    Ok(FencePlan {
        mounts,
        hidden,
        aliases,
        denied: denied.into_iter().collect(),
        denied_loopback_port: policy.denied_loopback_port,
    })
}

fn identity(path: &Path, meta: &std::fs::Metadata) -> HiddenPath {
    HiddenPath {
        path: path.to_path_buf(),
        dev: meta.dev(),
        ino: meta.ino(),
    }
}

fn cannot(what: &str, path: &Path, err: &io::Error) -> FenceRefusal {
    FenceRefusal::unsupported(format!("cannot {what} {path:?}: {err}"))
}

fn is_missing(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// Where `path` really is, or None when nothing is there. A dangling link is refused: whatever later appears
/// at its target could not be hidden.
fn resolved(path: &Path) -> Result<Option<PathBuf>, FenceRefusal> {
    match std::fs::canonicalize(path) {
        Ok(real) => Ok(Some(real)),
        Err(err) if is_missing(&err) => {
            if path.symlink_metadata().is_ok() {
                return Err(FenceRefusal::unsupported(format!(
                    "{path:?} is a link to something that does not exist"
                )));
            }
            Ok(None)
        }
        Err(err) => Err(cannot("resolve", path, &err)),
    }
}

/// Hiding a home folder or a system folder would leave the agent without its tools.
fn check_data_folder(given: &Path, real: &Path, homes: &[PathBuf]) -> Result<(), FenceRefusal> {
    use std::os::unix::ffi::OsStrExt;
    if !real.is_dir() {
        return Err(FenceRefusal::unsupported(format!(
            "data folder {given:?} is not a folder"
        )));
    }
    let holds_home = homes.iter().any(|home| {
        let real_home = std::fs::canonicalize(home);
        home.starts_with(real) || real_home.is_ok_and(|home| home.starts_with(real))
    });
    if holds_home || is_static_forbidden_write_root_bytes(real.as_os_str().as_bytes()) {
        return Err(FenceRefusal::unsupported(format!(
            "data folder {given:?} is a home or system folder"
        )));
    }
    Ok(())
}

/// Whether `path` is strictly inside `folder`.
fn inside(path: &Path, folder: &Path) -> bool {
    path != folder && path.starts_with(folder)
}

fn visible_place(given: &Path, covers: &BTreeSet<PathBuf>) -> Result<Option<Place>, FenceRefusal> {
    let (Some(parent), Some(name)) = (given.parent(), given.file_name()) else {
        return Err(FenceRefusal::unsupported(format!(
            "{given:?} cannot be shown"
        )));
    };
    let Some(parent) = resolved(parent)? else {
        return Ok(None);
    };
    let path = parent.join(name);
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(err) if is_missing(&err) => return Ok(None),
        Err(err) => return Err(cannot("inspect", &path, &err)),
    };
    if !covers.iter().any(|cover| inside(&path, cover)) {
        return Err(FenceRefusal::unsupported(format!(
            "visible folder {given:?} is not inside a data folder"
        )));
    }
    if !meta.is_symlink() {
        if !meta.is_dir() {
            return Err(FenceRefusal::unsupported(format!(
                "{given:?} is not a folder"
            )));
        }
        return Ok(Some(Place::Folder(path)));
    }
    match std::fs::canonicalize(&path) {
        Ok(target) => Ok(Some(Place::Link { path, target })),
        // Nothing to show.
        Err(err) if is_missing(&err) => Ok(None),
        Err(err) => Err(cannot("resolve", &path, &err)),
    }
}

/// Refuse a visible folder that equals, contains or lies in a hidden one. The one exception is a whole data
/// folder inside a visible folder (a development host's, in a worktree): it is covered after that folder is shown.
fn refuse_overlaps(
    covers: &BTreeSet<PathBuf>,
    shown: &BTreeMap<PathBuf, bool>,
    links: &BTreeMap<PathBuf, PathBuf>,
    denied: &BTreeSet<PathBuf>,
) -> Result<(), FenceRefusal> {
    let refuse = |visible: &Path, hidden: &Path| {
        Err(FenceRefusal::unsupported(format!(
            "visible folder {visible:?} overlaps hidden {hidden:?}"
        )))
    };
    for visible in shown.keys() {
        if covers.contains(visible) {
            return refuse(visible, visible);
        }
        for hidden in denied {
            let covered_later = covers
                .iter()
                .any(|cover| inside(cover, visible) && hidden.starts_with(cover));
            if visible.starts_with(hidden) || (hidden.starts_with(visible) && !covered_later) {
                return refuse(visible, hidden);
            }
        }
    }
    for target in links.values() {
        // Inside a data folder only a folder that is listed itself may be the target.
        if let Some(cover) = covers.iter().find(|cover| {
            cover.starts_with(target) || (target.starts_with(cover) && !shown.contains_key(target))
        }) {
            return refuse(target, cover);
        }
        if let Some(hidden) = denied
            .iter()
            .find(|hidden| hidden.starts_with(target) || target.starts_with(hidden))
        {
            return refuse(target, hidden);
        }
    }
    Ok(())
}

/// Parents first. What lies in a cover is hidden already, unless a shown folder is in between.
fn ordered(
    covers: &BTreeSet<PathBuf>,
    shown: &BTreeMap<PathBuf, bool>,
    links: &BTreeMap<PathBuf, PathBuf>,
    existing: &BTreeMap<PathBuf, std::fs::Metadata>,
) -> Vec<FenceMount> {
    let mut steps: Vec<FenceMount> = Vec::new();
    steps.extend(
        covers
            .iter()
            .map(|path| FenceMount::Cover { path: path.clone() }),
    );
    steps.extend(shown.iter().map(|(path, read_only)| FenceMount::Show {
        path: path.clone(),
        read_only: *read_only,
        create: false,
    }));
    steps.extend(links.iter().map(|(path, target)| FenceMount::Link {
        path: path.clone(),
        target: target.clone(),
    }));
    steps.extend(existing.iter().map(|(path, meta)| FenceMount::Hide {
        path: path.clone(),
        directory: meta.is_dir(),
    }));
    steps.sort_by_cached_key(|step| {
        let path = step_path(step);
        (path.components().count(), path.to_path_buf())
    });

    let mut mounts: Vec<FenceMount> = Vec::new();
    for mut step in steps {
        let path = step_path(&step).to_path_buf();
        // The deepest earlier step above this path decides what is there now.
        let above = mounts
            .iter()
            .filter(|done| path.starts_with(step_path(done)))
            .max_by_key(|done| step_path(done).components().count());
        let keep = match (&mut step, above) {
            (FenceMount::Cover { .. } | FenceMount::Hide { .. }, None) => true,
            (FenceMount::Cover { .. }, Some(FenceMount::Show { .. })) => true,
            (FenceMount::Show { create, .. }, Some(FenceMount::Cover { .. })) => {
                *create = true;
                true
            }
            (
                FenceMount::Show { read_only, .. },
                Some(FenceMount::Show {
                    read_only: outer, ..
                }),
            ) => read_only != outer,
            (FenceMount::Link { .. }, Some(FenceMount::Cover { .. })) => true,
            _ => false,
        };
        if keep {
            mounts.push(step);
        }
    }
    mounts
}

pub(crate) fn step_path(step: &FenceMount) -> &Path {
    match step {
        FenceMount::Cover { path }
        | FenceMount::Show { path, .. }
        | FenceMount::Link { path, .. }
        | FenceMount::Hide { path, .. } => path,
    }
}

fn check_hard_links(
    policy: &VaultFencePolicy,
    covers: &BTreeSet<PathBuf>,
    shown: &BTreeMap<PathBuf, bool>,
) -> Result<(), FenceRefusal> {
    let mut tries = 1;
    loop {
        match find_hard_links(policy, covers, shown) {
            Err(refusal)
                if refusal.reason == FenceUnavailable::HardLinkedSecret
                    && tries < HARD_LINK_TRIES =>
            {
                tries += 1;
                std::thread::sleep(HARD_LINK_PAUSE);
            }
            answer => return answer,
        }
    }
}

/// Refuse a secret file with a name outside the hidden folders. Names inside them do not count: the secret
/// store leaves two there when the host stops while it creates a file.
fn find_hard_links(
    policy: &VaultFencePolicy,
    covers: &BTreeSet<PathBuf>,
    shown: &BTreeMap<PathBuf, bool>,
) -> Result<(), FenceRefusal> {
    let mut queue: Vec<PathBuf> = Vec::new();
    for given in policy.secret_paths.iter().chain(&policy.control_paths) {
        queue.extend(resolved(given)?);
    }
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    // Per file: how many names it has, and those found here.
    let mut files: BTreeMap<(u64, u64), (u64, Vec<PathBuf>)> = BTreeMap::new();
    while let Some(path) = queue.pop() {
        if !seen.insert(path.clone()) {
            continue;
        }
        if seen.len() > MAX_SECRET_ENTRIES {
            return Err(FenceRefusal::unsupported(format!(
                "the secret folders hold more than {MAX_SECRET_ENTRIES} files"
            )));
        }
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(err) if is_missing(&err) => continue,
            Err(err) => return Err(cannot("inspect", &path, &err)),
        };
        if meta.is_symlink() {
            // The target is hidden only if it lies in a data folder and is not shown again.
            let Ok(target) = std::fs::canonicalize(&path) else {
                continue;
            };
            let is_hidden = covers.iter().any(|cover| target.starts_with(cover))
                && !shown.keys().any(|visible| target.starts_with(visible));
            if !is_hidden {
                return Err(FenceRefusal::unsupported(format!(
                    "secret {path:?} is a link to a place that stays visible"
                )));
            }
            queue.push(target);
        } else if meta.is_dir() {
            let entries = match std::fs::read_dir(&path) {
                Ok(entries) => entries,
                Err(err) if is_missing(&err) => continue,
                Err(err) => return Err(cannot("list", &path, &err)),
            };
            for entry in entries {
                queue.push(entry.map_err(|err| cannot("list", &path, &err))?.path());
            }
        } else if meta.nlink() > 1 {
            let (names, found) = files
                .entry((meta.dev(), meta.ino()))
                .or_insert((0, Vec::new()));
            *names = meta.nlink();
            found.push(path);
        }
    }
    for (names, found) in files.values() {
        if *names > found.len() as u64 {
            return Err(FenceRefusal::new(
                FenceUnavailable::HardLinkedSecret,
                format!(
                    "{:?} has {names} names, {} of them hidden",
                    found[0],
                    found.len()
                ),
            ));
        }
    }
    Ok(())
}
