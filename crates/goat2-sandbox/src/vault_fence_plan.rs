//! Turning a [VaultFencePolicy] into mounts: resolving paths, refusing overlaps, finding hard links.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::paths::{self, Found, can_be_replaced, is_missing, passed};
use super::{
    FenceDataDir, FenceMount, FencePlan, FenceRefusal, FenceUnavailable, HiddenKind, HiddenPath,
    VaultFencePolicy,
};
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

/// The data folders of a policy as they are now.
#[derive(Default)]
struct DataFolders {
    /// To cover, resolved.
    covers: BTreeSet<PathBuf>,
    aliases: Vec<(PathBuf, PathBuf)>,
    /// Given paths that hold no data folder. Nothing below them counts.
    absent: BTreeSet<PathBuf>,
    /// What lies at some of the absent ones instead. It is hidden, so that no one can use the name.
    in_the_way: BTreeMap<PathBuf, HiddenKind>,
}

impl DataFolders {
    fn is_absent(&self, given: &Path) -> bool {
        self.absent.iter().any(|dir| given.starts_with(dir))
    }
}

pub(crate) fn plan_for_homes(
    policy: &VaultFencePolicy,
    homes: &[PathBuf],
) -> Result<FencePlan, FenceRefusal> {
    policy.validate()?;
    let mut data = DataFolders::default();
    for (i, dir) in policy.data_dirs.iter().enumerate() {
        add_data_folder(&mut data, dir, i == 0, homes)?;
    }
    if data.covers.is_empty() {
        return Err(FenceRefusal::unsupported("no data folder exists"));
    }
    let covers = &data.covers;

    // Kept as they are, but read-only.
    let mut protected: BTreeSet<PathBuf> = BTreeSet::new();
    for given in &policy.read_only_paths {
        let Found::At(real) = find(given)? else {
            return Err(FenceRefusal::unsupported(format!(
                "{given:?} must stay unchanged and does not exist"
            )));
        };
        if holds_home(&real, homes) {
            return Err(FenceRefusal::unsupported(format!(
                "{given:?} cannot be read-only: it holds the home folder"
            )));
        }
        protected.insert(real);
    }

    // Folders to show again. A path in both lists ends up read-only.
    let mut shown: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut links: BTreeMap<PathBuf, (PathBuf, bool)> = BTreeMap::new();
    for (given, read_only) in (policy.read_only_subdirs.iter().map(|dir| (dir, true)))
        .chain(policy.visible_subdirs.iter().map(|dir| (dir, false)))
        .filter(|(given, _)| !data.is_absent(given))
    {
        if !read_only && (policy.data_dirs.iter()).any(|dir| holds_thread_log(given, &dir.path)) {
            return Err(thread_log(given));
        }
        match visible_place(given, covers, &links)? {
            None => {}
            Some(Place::Folder(path)) => {
                if !read_only && covers.iter().any(|cover| holds_thread_log(&path, cover)) {
                    return Err(thread_log(given));
                }
                *shown.entry(path).or_default() |= read_only;
            }
            Some(Place::Link { path, target }) => {
                links.entry(path).or_insert((target, false)).1 |= read_only;
            }
        }
    }

    let mut denied = BTreeSet::new();
    let mut existing: BTreeMap<PathBuf, HiddenKind> = BTreeMap::new();
    let secrets = (policy.secret_paths.iter()).chain(&policy.control_paths);
    for (given, is_secret) in (secrets.map(|path| (path, true)))
        .chain(policy.hidden_sockets.iter().map(|path| (path, false)))
        .filter(|(given, _)| !data.is_absent(given))
    {
        denied.insert(given.clone());
        let (path, kind) = match find(given)? {
            Found::Missing => continue,
            // A secret saved through this link later would appear in a place that cannot be hidden now.
            Found::BrokenLink(link) if is_secret && !appeared_later(policy, given) => {
                return Err(FenceRefusal::unsupported(format!(
                    "{link:?} is a link to something that does not exist"
                )));
            }
            Found::BrokenLink(link) => (link, HiddenKind::Link),
            Found::At(real) if real.is_dir() => (real, HiddenKind::Folder),
            Found::At(real) => (real, HiddenKind::File),
        };
        denied.insert(path.clone());
        existing.insert(path, kind);
    }
    refuse_overlaps(covers, &shown, &links, &denied)?;
    check_hard_links(policy, &data, &shown)?;

    for (target, read_only) in links.values() {
        if !read_only {
            continue;
        }
        if let Some(listed) = shown.get_mut(target) {
            // The same folder under another name in the data folder.
            *listed = true;
        } else if holds_home(target, homes) {
            return Err(FenceRefusal::unsupported(format!(
                "{target:?} cannot be read-only: it holds the home folder"
            )));
        } else {
            protected.insert(target.clone());
        }
    }
    denied.extend(data.absent.iter().cloned());
    denied.extend(data.in_the_way.keys().cloned());
    existing.extend(data.in_the_way.clone());

    let mut steps: Vec<FenceMount> = Vec::new();
    steps.extend((covers.iter().cloned()).map(|path| FenceMount::Cover { path }));
    steps.extend(shown.into_iter().map(|(path, read_only)| FenceMount::Show {
        path,
        read_only,
        create: false,
    }));
    steps.extend((links.iter()).map(|(path, (target, _))| FenceMount::Link {
        path: path.clone(),
        target: target.clone(),
    }));
    steps.extend((existing.iter()).map(|(path, kind)| FenceMount::Hide {
        path: path.clone(),
        kind: *kind,
    }));
    steps.extend((protected.iter().cloned()).map(|path| FenceMount::Protect { path }));
    let pins = pins(policy, &data, &steps);
    steps.extend(
        pins.into_iter()
            .map(|(path, link)| FenceMount::Pin { path, link }),
    );

    let hidden = (covers.iter())
        .chain(existing.keys())
        .map(|path| identity(path))
        .collect::<Result<_, _>>()?;
    Ok(FencePlan {
        mounts: ordered(steps),
        hidden,
        aliases: data.aliases,
        denied: denied.into_iter().collect(),
        denied_loopback_ports: policy.denied_loopback_ports.clone(),
    })
}

fn add_data_folder(
    data: &mut DataFolders,
    dir: &FenceDataDir,
    is_own: bool,
    homes: &[PathBuf],
) -> Result<(), FenceRefusal> {
    let given = &dir.path;
    let now = find(given)?;
    if let Some(recorded) = &dir.found {
        let same = match &now {
            Found::At(real) => {
                paths::folder_identity(real.clone()).is_ok_and(|identity| identity == *recorded)
            }
            Found::Missing | Found::BrokenLink(_) => false,
        };
        if !same {
            return Err(FenceRefusal::new(
                FenceUnavailable::DataFolderChanged,
                format!("data folder {given:?} is not the one GOAT started with"),
            ));
        }
    }
    match now {
        Found::Missing => {
            data.absent.insert(given.clone());
        }
        Found::BrokenLink(link) => {
            data.absent.insert(given.clone());
            data.in_the_way.insert(link, HiddenKind::Link);
        }
        Found::At(real) => match check_data_folder(given, &real, homes) {
            Ok(()) => {
                if *given != real {
                    data.aliases.push((given.clone(), real.clone()));
                }
                data.covers.insert(real);
            }
            Err(refusal) if is_own => return Err(refusal),
            // No host keeps its data there. An agent may have put it there, before or after this host
            // started, to stop later sessions. So hide the name and go on.
            Err(refusal) => {
                let entry = entry_itself(given)?;
                let kind = match entry.symlink_metadata() {
                    Ok(meta) if meta.is_symlink() => HiddenKind::Link,
                    Ok(meta) if !meta.is_dir() => HiddenKind::File,
                    _ => return Err(refusal),
                };
                data.absent.insert(given.clone());
                data.in_the_way.insert(entry, kind);
            }
        },
    }
    Ok(())
}

/// `given` below its resolved folder. If it is a link, this is the link.
fn entry_itself(given: &Path) -> Result<PathBuf, FenceRefusal> {
    let (Some(parent), Some(name)) = (given.parent(), given.file_name()) else {
        return Ok(given.to_path_buf());
    };
    let parent = std::fs::canonicalize(parent).map_err(|err| cannot("resolve", parent, &err))?;
    Ok(parent.join(name))
}

/// Whether `given` lies in a data folder that was not there when the host started.
fn appeared_later(policy: &VaultFencePolicy, given: &Path) -> bool {
    (policy.data_dirs.iter()).any(|dir| dir.found.is_none() && given.starts_with(&dir.path))
}

/// Every folder and link that leads to a step's path and that this user could replace. In the covers there is
/// nothing to replace, so what a step inside them passes there does not count: [ordered] drops it.
fn pins(
    policy: &VaultFencePolicy,
    data: &DataFolders,
    steps: &[FenceMount],
) -> BTreeMap<PathBuf, bool> {
    let given = (policy.data_dirs.iter().map(|dir| &*dir.path))
        .filter(|dir| !data.is_absent(dir))
        .chain(
            (policy.read_only_paths.iter())
                .chain(&policy.secret_paths)
                .chain(&policy.control_paths)
                .chain(&policy.hidden_sockets)
                .filter(|path| !data.is_absent(path))
                .map(PathBuf::as_path),
        );
    let resolved = steps.iter().filter_map(|step| match step {
        FenceMount::Cover { path }
        | FenceMount::Hide { path, .. }
        | FenceMount::Protect { path } => Some(&**path),
        _ => None,
    });
    let mut out = BTreeMap::new();
    for path in given.chain(resolved) {
        out.extend(passed(path));
    }
    out.retain(|entry, _| can_be_replaced(entry));
    out
}

fn holds_home(folder: &Path, homes: &[PathBuf]) -> bool {
    homes.iter().any(|home| {
        let real_home = std::fs::canonicalize(home);
        home.starts_with(folder) || real_home.is_ok_and(|home| home.starts_with(folder))
    })
}

/// Whether `path` is the folder of all threads in `data_dir`, or the whole folder of one thread. The host
/// takes the log and the card in it for its own.
fn holds_thread_log(path: &Path, data_dir: &Path) -> bool {
    path.strip_prefix(data_dir.join("threads"))
        .is_ok_and(|rest| rest.components().count() < 2)
}

fn thread_log(given: &Path) -> FenceRefusal {
    FenceRefusal::unsupported(format!(
        "{given:?} holds a thread's log and cannot be writable"
    ))
}

fn identity(path: &Path) -> Result<HiddenPath, FenceRefusal> {
    let meta = path
        .symlink_metadata()
        .map_err(|err| cannot("inspect", path, &err))?;
    Ok(HiddenPath {
        path: path.to_path_buf(),
        dev: meta.dev(),
        ino: meta.ino(),
    })
}

fn cannot(what: &str, path: &Path, err: &io::Error) -> FenceRefusal {
    FenceRefusal::unsupported(format!("cannot {what} {path:?}: {err}"))
}

fn find(path: &Path) -> Result<Found, FenceRefusal> {
    paths::find(path).map_err(|err| cannot("resolve", path, &err))
}

/// Hiding a home folder or a system folder would leave the agent without its tools.
fn check_data_folder(given: &Path, real: &Path, homes: &[PathBuf]) -> Result<(), FenceRefusal> {
    use std::os::unix::ffi::OsStrExt;
    if !real.is_dir() {
        return Err(FenceRefusal::unsupported(format!(
            "data folder {given:?} is not a folder"
        )));
    }
    if holds_home(real, homes) || is_static_forbidden_write_root_bytes(real.as_os_str().as_bytes())
    {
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

fn visible_place(
    given: &Path,
    covers: &BTreeSet<PathBuf>,
    links: &BTreeMap<PathBuf, (PathBuf, bool)>,
) -> Result<Option<Place>, FenceRefusal> {
    let (Some(parent), Some(name)) = (given.parent(), given.file_name()) else {
        return Err(FenceRefusal::unsupported(format!(
            "{given:?} cannot be shown"
        )));
    };
    let Found::At(parent) = find(parent)? else {
        return Ok(None);
    };
    let path = parent.join(name);
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(err) if is_missing(&err) => return Ok(None),
        Err(err) => return Err(cannot("inspect", &path, &err)),
    };
    // A listed folder can be a link to another disk. What lies in it is as good as in the data folder.
    let is_listed = (links.values()).any(|(target, _)| inside(&path, target));
    if !is_listed && !covers.iter().any(|cover| inside(&path, cover)) {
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
    links: &BTreeMap<PathBuf, (PathBuf, bool)>,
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
    for (target, _) in links.values() {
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

/// Parents first, and only what still makes a difference: what lies in a cover is hidden already, unless a
/// shown folder is in between.
fn ordered(mut steps: Vec<FenceMount>) -> Vec<FenceMount> {
    steps.sort_by_cached_key(|step| {
        let path = step_path(step);
        let last = matches!(step, FenceMount::Pin { .. });
        (path.components().count(), path.to_path_buf(), last)
    });

    let mut mounts: Vec<FenceMount> = Vec::new();
    for mut step in steps {
        let above = deepest_above(&mounts, step_path(&step));
        // Whether the agent can still change what is here now.
        let writable = matches!(
            above,
            None | Some(FenceMount::Show {
                read_only: false,
                ..
            })
        );
        let hidden = matches!(
            above,
            Some(FenceMount::Cover { .. } | FenceMount::Hide { .. })
        );
        let keep = match &mut step {
            FenceMount::Cover { .. } | FenceMount::Hide { .. } => !hidden,
            FenceMount::Protect { .. } => writable,
            // A path that has a mount of its own cannot be moved.
            FenceMount::Pin { path, .. } => {
                writable && above.is_none_or(|above| step_path(above) != path)
            }
            FenceMount::Show {
                read_only, create, ..
            } => match above {
                Some(FenceMount::Cover { .. }) => {
                    *create = true;
                    true
                }
                Some(FenceMount::Show {
                    read_only: outer, ..
                }) => read_only != outer,
                // In a listed folder that is a link to another disk.
                Some(FenceMount::Protect { .. }) => !*read_only,
                _ => false,
            },
            FenceMount::Link { .. } => matches!(above, Some(FenceMount::Cover { .. })),
        };
        if keep {
            mounts.push(step);
        }
    }
    mounts
}

/// The step that decides what is at `path`. A pin changes nothing there.
pub(super) fn deepest_above<'a>(mounts: &'a [FenceMount], path: &Path) -> Option<&'a FenceMount> {
    mounts
        .iter()
        .filter(|done| !matches!(done, FenceMount::Pin { .. }) && path.starts_with(step_path(done)))
        .max_by_key(|done| step_path(done).components().count())
}

pub(crate) fn step_path(step: &FenceMount) -> &Path {
    match step {
        FenceMount::Cover { path }
        | FenceMount::Show { path, .. }
        | FenceMount::Link { path, .. }
        | FenceMount::Hide { path, .. }
        | FenceMount::Protect { path }
        | FenceMount::Pin { path, .. } => path,
    }
}

fn check_hard_links(
    policy: &VaultFencePolicy,
    data: &DataFolders,
    shown: &BTreeMap<PathBuf, bool>,
) -> Result<(), FenceRefusal> {
    let mut tries = 1;
    loop {
        match find_hard_links(policy, data, shown) {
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
    data: &DataFolders,
    shown: &BTreeMap<PathBuf, bool>,
) -> Result<(), FenceRefusal> {
    let mut queue: Vec<PathBuf> = Vec::new();
    for given in policy.secret_paths.iter().chain(&policy.control_paths) {
        if !data.is_absent(given)
            && let Found::At(real) = find(given)?
        {
            queue.push(real);
        }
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
            let is_hidden = data.covers.iter().any(|cover| target.starts_with(cover))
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
