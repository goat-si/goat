//! Turning a [VaultFencePolicy] into mounts: resolving paths, refusing overlaps, finding hard links.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::paths::{self, Found, can_be_replaced, holds, is_inside, is_missing, passed, real_path};
use super::session::{self, Leading};
use super::{
    FenceDataDir, FenceMount, FencePlan, FenceRefusal, FenceUnavailable, HiddenKind, HiddenPath,
    VaultFencePolicy,
};
use crate::unix_paths::is_static_forbidden_write_root_bytes;

/// Most files and folders looked at in the secret folders.
const MAX_SECRET_ENTRIES: usize = 20_000;
/// Most files and folders looked at for other names of a program.
const MAX_INSTALL_ENTRIES: usize = 4_096;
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
    /// The covers that are not the host's own and that a link leads to.
    leading: Vec<Leading>,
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
    for folder in &policy.required_folders {
        super::install::check_private_folder(folder)
            .map_err(|err| cannot("rely on", folder, &err))?;
    }
    let mut data = DataFolders::default();
    let elsewhere = leading_elsewhere(policy)?;
    for (i, dir) in policy.data_dirs.iter().enumerate() {
        if elsewhere.contains(&i) {
            check_unchanged(dir, &find(&dir.path)?)?;
            data.absent.insert(dir.path.clone());
            (data.in_the_way).insert(entry_itself(&dir.path)?, HiddenKind::Link);
        } else {
            add_data_folder(&mut data, dir, i == 0, homes)?;
        }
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

    // Folders to show again. A path in both lists ends up read-only. What cannot be shown in a data folder that is
    // not the host's own stays hidden: an agent may have put it there to stop later sessions.
    let mut shown: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut links: BTreeMap<PathBuf, (PathBuf, bool)> = BTreeMap::new();
    // The entries of the host's own data folder.
    let mut own: BTreeSet<PathBuf> = BTreeSet::new();
    for (given, read_only) in (policy.read_only_subdirs.iter().map(|dir| (dir, true)))
        .chain(policy.visible_subdirs.iter().map(|dir| (dir, false)))
        .filter(|(given, _)| !data.is_absent(given))
    {
        let is_own = is_own(policy, given);
        if !read_only && (policy.data_dirs.iter()).any(|dir| holds_thread_log(given, &dir.path)) {
            return Err(thread_log(given));
        }
        match visible_place(given, covers, &links) {
            Err(refusal) if is_own => return Err(refusal),
            Err(_) | Ok(None) => {}
            Ok(Some(Place::Folder(path))) => {
                if !read_only && covers.iter().any(|cover| holds_thread_log(&path, cover)) {
                    return Err(thread_log(given));
                }
                if is_own {
                    own.insert(path.clone());
                }
                *shown.entry(path).or_default() |= read_only;
            }
            Ok(Some(Place::Link { path, target })) => {
                if is_own {
                    own.insert(path.clone());
                }
                links.entry(path).or_insert((target, false)).1 |= read_only;
            }
        }
    }

    let mut leading: Vec<Leading> = data.leading.clone();
    let mut denied = BTreeSet::new();
    let mut missing_parents: BTreeSet<PathBuf> = BTreeSet::new();
    let mut existing: BTreeMap<PathBuf, HiddenKind> = BTreeMap::new();
    let secrets = (policy.secret_paths.iter()).chain(&policy.control_paths);
    for (given, is_secret) in (secrets.map(|path| (path, true)))
        .chain(policy.hidden_sockets.iter().map(|path| (path, false)))
        .filter(|(given, _)| !data.is_absent(given))
    {
        denied.insert(given.clone());
        let is_own = is_own(policy, given);
        let found = match find(given) {
            // It stays hidden with its data folder.
            Err(_) if !is_own => continue,
            found => found?,
        };
        // What an earlier agent planted there must not stop this session. The name itself is denied in any case.
        if !is_secret
            && matches!(found, Found::Missing | Found::BrokenLink(_))
            && let Ok((names, parents)) = session::missing_above(given)
        {
            denied.extend(names);
            missing_parents.extend(parents);
        }
        let (path, kind) = match found {
            Found::Missing => continue,
            // A secret saved through this link later would appear in a place that cannot be hidden now.
            Found::BrokenLink(link) if is_secret && is_own => {
                return Err(FenceRefusal::unsupported(format!(
                    "{link:?} is a link to something that does not exist"
                )));
            }
            Found::BrokenLink(link) => (link, HiddenKind::Link),
            Found::At(real) if real.is_dir() => (real, HiddenKind::Folder),
            Found::At(real) => (real, HiddenKind::File),
        };
        let is_needed = || {
            let near = |other: &PathBuf| path.starts_with(other) || other.starts_with(&path);
            is_home_or_system(&path, homes)
                || covers.iter().chain(&protected).any(near)
                || (policy.workspaces.iter())
                    .any(|work| real_path(work).is_ok_and(|work| work.starts_with(&path)))
        };
        let entry = entry_itself(given)?;
        // Only on Linux, where agents can make such a name and no session counts as enforced: what the link leads to stays
        // reachable. On macOS nobody behind the fence can make it, and the session is refused.
        let (path, kind) = if cfg!(target_os = "linux")
            && !is_secret
            && kind == HiddenKind::Folder
            && entry != path
            && entry.is_symlink()
            && is_needed()
        {
            // An agent may have aimed the name of a service there, to stop later sessions.
            (entry, HiddenKind::Link)
        } else {
            (path, kind)
        };
        if kind == HiddenKind::Folder && is_home_or_system(&path, homes) {
            if is_own {
                return Err(FenceRefusal::unsupported(format!(
                    "{given:?} leads to a home or system folder"
                )));
            }
            continue;
        }
        // Hiding it would take away a folder of the host's own that this session needs.
        let needed = |folder: &PathBuf| folder.starts_with(&path) || path.starts_with(folder);
        let link_target = |entry: &PathBuf| links.get(entry).map(|(target, _)| target.clone());
        if !is_own
            && (own.iter()).any(|entry| {
                needed(entry) || link_target(entry).is_some_and(|target| needed(&target))
            })
        {
            continue;
        }
        if is_secret && entry_itself(given)? != path {
            leading.push(Leading {
                link: given.clone(),
                target: path.clone(),
            });
        }
        denied.insert(path.clone());
        existing.insert(path, kind);
    }
    drop_overlaps(covers, &mut shown, &mut links, &denied, &own);
    keep_own_writable(&shown, &mut links, &own);
    links.retain(|path, (target, read_only)| {
        own.contains(path) || !*read_only || !holds_home(target, homes)
    });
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
    leading.extend((links.iter()).filter(|(_, (_, read_only))| *read_only).map(
        |(link, (target, _))| Leading {
            link: link.clone(),
            target: target.clone(),
        },
    ));
    // What lies in a data folder is hidden there anyway.
    leading.retain(|to| !covers.iter().any(|cover| inside(&to.target, cover)));

    let writable = own_writable(&shown, &links, &own);
    let startup = session::startup(policy, |folder| {
        is_home_or_system(folder, homes) || writable.iter().any(|own| holds(folder, own))
    })?;
    protected.extend(startup.protected);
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
    let mounts = ordered(steps);
    session::check_workspaces(policy, &leading, &mounts)?;
    Ok(FencePlan {
        mounts,
        hidden,
        aliases: data.aliases,
        denied: denied.into_iter().collect(),
        denied_prefixes: prefixes(&policy.hidden_prefixes)?,
        denied_loopback_ports: policy.denied_loopback_ports.clone(),
        host_program: policy.host_program.clone(),
        startup: startup.names.into_iter().collect(),
        missing_parents: (startup.parents.into_iter())
            .chain(missing_parents)
            .collect(),
    })
}

/// Each beginning as given and in the resolved folder. In a folder that is not there, nothing is hidden yet.
fn prefixes(given: &[PathBuf]) -> Result<Vec<PathBuf>, FenceRefusal> {
    let mut all = BTreeSet::new();
    for path in given {
        let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(FenceRefusal::unsupported(format!(
                "{path:?} is not the beginning of a name"
            )));
        };
        all.insert(path.clone());
        match find(folder)? {
            Found::At(real) => all.insert(real.join(name)),
            Found::Missing | Found::BrokenLink(_) => false,
        };
    }
    Ok(all.into_iter().collect())
}

/// Whether `given` belongs to the running host: it lies in the host's data folder and not in another one below that,
/// or in no data folder at all.
fn is_own(policy: &VaultFencePolicy, given: &Path) -> bool {
    (policy.data_dirs.iter().enumerate())
        .filter(|(_, dir)| given.starts_with(&dir.path))
        .max_by_key(|(i, dir)| (dir.path.components().count(), std::cmp::Reverse(*i)))
        .is_none_or(|(i, _)| i == 0)
}

/// The data folders that are links from or to a place that has to do with another data folder. The names of
/// subfolders to show again would then count in a folder where they mean something else, or a cover would lie over
/// more than a data folder.
fn leading_elsewhere(policy: &VaultFencePolicy) -> Result<BTreeSet<usize>, FenceRefusal> {
    let mut found: Vec<(usize, PathBuf, bool)> = Vec::new();
    for (i, dir) in policy.data_dirs.iter().enumerate() {
        if let Found::At(real) = find(&dir.path)? {
            let is_link = entry_itself(&dir.path)? != real;
            found.push((i, real, is_link));
        }
    }
    let mut out = BTreeSet::new();
    for (i, real, _) in found.iter().filter(|(i, _, is_link)| *i != 0 && *is_link) {
        let others = || found.iter().filter(|(other, ..)| other != i);
        if others().any(|(_, other, _)| is_inside(real, other) || is_inside(other, real)) {
            out.insert(*i);
        }
    }
    if let Some((0, real, true)) = found.first()
        && (found.iter()).any(|(i, other, _)| !out.contains(i) && is_inside(real, other))
    {
        return Err(FenceRefusal::unsupported(format!(
            "data folder {:?} is a link into another data folder",
            policy.data_dirs[0].path
        )));
    }
    Ok(out)
}

/// Refuse when `dir` is not what the host recorded.
fn check_unchanged(dir: &FenceDataDir, now: &Found) -> Result<(), FenceRefusal> {
    let given = &dir.path;
    if let Some(recorded) = &dir.found {
        let same = match now {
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
    Ok(())
}

fn add_data_folder(
    data: &mut DataFolders,
    dir: &FenceDataDir,
    is_own: bool,
    homes: &[PathBuf],
) -> Result<(), FenceRefusal> {
    let given = &dir.path;
    let now = find(given)?;
    check_unchanged(dir, &now)?;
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
                if !is_own && entry_itself(given)? != real {
                    data.leading.push(Leading {
                        link: given.clone(),
                        target: real.clone(),
                    });
                }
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
pub(super) fn entry_itself(given: &Path) -> Result<PathBuf, FenceRefusal> {
    let (Some(parent), Some(name)) = (given.parent(), given.file_name()) else {
        return Ok(given.to_path_buf());
    };
    let parent = real_path(parent).map_err(|err| cannot("resolve", parent, &err))?;
    Ok(parent.join(name))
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
                .chain(&policy.startup_paths)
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
    homes
        .iter()
        .any(|home| holds(folder, home) || real_path(home).is_ok_and(|home| holds(folder, &home)))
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

pub(super) fn cannot(what: &str, path: &Path, err: &io::Error) -> FenceRefusal {
    FenceRefusal::unsupported(format!("cannot {what} {path:?}: {err}"))
}

pub(super) fn find(path: &Path) -> Result<Found, FenceRefusal> {
    paths::find(path).map_err(|err| cannot("resolve", path, &err))
}

/// Hiding a home folder or a system folder would leave the agent without its tools.
fn is_home_or_system(real: &Path, homes: &[PathBuf]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    holds_home(real, homes) || is_static_forbidden_write_root_bytes(real.as_os_str().as_bytes())
}

fn check_data_folder(given: &Path, real: &Path, homes: &[PathBuf]) -> Result<(), FenceRefusal> {
    if !real.is_dir() {
        return Err(FenceRefusal::unsupported(format!(
            "data folder {given:?} is not a folder"
        )));
    }
    if is_home_or_system(real, homes) {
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
    match real_path(&path) {
        Ok(target) => Ok(Some(Place::Link { path, target })),
        // Nothing to show.
        Err(err) if is_missing(&err) => Ok(None),
        Err(err) => Err(cannot("resolve", &path, &err)),
    }
}

/// Leave out what [refuse_overlaps] would refuse, except in the host's own data folder.
fn drop_overlaps(
    covers: &BTreeSet<PathBuf>,
    shown: &mut BTreeMap<PathBuf, bool>,
    links: &mut BTreeMap<PathBuf, (PathBuf, bool)>,
    denied: &BTreeSet<PathBuf>,
    own: &BTreeSet<PathBuf>,
) {
    shown.retain(|path, read_only| {
        let alone = BTreeMap::from([(path.clone(), *read_only)]);
        own.contains(path) || refuse_overlaps(covers, &alone, &BTreeMap::new(), denied).is_ok()
    });
    // After the folders, because a link inside a data folder may only lead to a folder that is shown.
    let folders = shown.clone();
    links.retain(|path, link| {
        let alone = BTreeMap::from([(path.clone(), link.clone())]);
        own.contains(path) || check_link_targets(covers, &folders, &alone, denied).is_ok()
    });
}

/// Leave out links of other data folders whose target would make a writable folder of the host's own read-only. An agent
/// can write to that target anyway.
fn keep_own_writable(
    shown: &BTreeMap<PathBuf, bool>,
    links: &mut BTreeMap<PathBuf, (PathBuf, bool)>,
    own: &BTreeSet<PathBuf>,
) {
    let writable = own_writable(shown, links, own);
    links.retain(|path, (target, read_only)| {
        own.contains(path)
            || !*read_only
            || !(writable.iter()).any(|own| holds(target, own) || holds(own, target))
    });
}

/// The folders of the host's own data folder that the agent writes to, where they really are.
fn own_writable(
    shown: &BTreeMap<PathBuf, bool>,
    links: &BTreeMap<PathBuf, (PathBuf, bool)>,
    own: &BTreeSet<PathBuf>,
) -> Vec<PathBuf> {
    (shown.iter())
        .map(|(path, read_only)| (path, path, read_only))
        .chain((links.iter()).map(|(path, (target, read_only))| (path, target, read_only)))
        .filter(|(path, _, read_only)| !**read_only && own.contains(*path))
        .map(|(_, folder, _)| folder.clone())
        .collect()
}

/// Refuse a visible folder that equals, contains or lies in a hidden one. The one exception is a whole data
/// folder inside a visible folder (a development host's, in a worktree): it is covered after that folder is shown.
fn refuse_overlaps(
    covers: &BTreeSet<PathBuf>,
    shown: &BTreeMap<PathBuf, bool>,
    links: &BTreeMap<PathBuf, (PathBuf, bool)>,
    denied: &BTreeSet<PathBuf>,
) -> Result<(), FenceRefusal> {
    for visible in shown.keys() {
        if covers.contains(visible) {
            return Err(overlap(visible, visible));
        }
        for hidden in denied {
            let covered_later = covers
                .iter()
                .any(|cover| inside(cover, visible) && hidden.starts_with(cover));
            if visible.starts_with(hidden) || (hidden.starts_with(visible) && !covered_later) {
                return Err(overlap(visible, hidden));
            }
        }
    }
    check_link_targets(covers, shown, links, denied)
}

fn overlap(visible: &Path, hidden: &Path) -> FenceRefusal {
    FenceRefusal::unsupported(format!(
        "visible folder {visible:?} overlaps hidden {hidden:?}"
    ))
}

fn check_link_targets(
    covers: &BTreeSet<PathBuf>,
    shown: &BTreeMap<PathBuf, bool>,
    links: &BTreeMap<PathBuf, (PathBuf, bool)>,
    denied: &BTreeSet<PathBuf>,
) -> Result<(), FenceRefusal> {
    for (target, _) in links.values() {
        // Inside a data folder only a folder that is listed itself may be the target.
        if let Some(cover) = covers.iter().find(|cover| {
            holds(target, cover) || (target.starts_with(cover) && !shown.contains_key(target))
        }) {
            return Err(overlap(target, cover));
        }
        if let Some(hidden) = denied
            .iter()
            .find(|hidden| holds(target, hidden) || target.starts_with(hidden))
        {
            return Err(overlap(target, hidden));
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

/// Refuse when `program`, which must be resolved, has a name that the agent could write to. A build folder holds two
/// names of each program, so names in the same read-only folder count as found.
pub(super) fn check_program_names(plan: &FencePlan, program: &Path) -> Result<(), FenceRefusal> {
    let meta = (program.symlink_metadata()).map_err(|err| cannot("inspect", program, &err))?;
    if meta.nlink() == 1 {
        return Ok(());
    }
    let root = deepest_above(&plan.mounts, program).map_or(program, step_path);
    let mut names = 0;
    let mut looked_at = 0;
    let mut queue = vec![root.to_path_buf()];
    while let Some(path) = queue.pop() {
        looked_at += 1;
        if looked_at > MAX_INSTALL_ENTRIES {
            break;
        }
        let Ok(found) = path.symlink_metadata() else {
            continue;
        };
        if found.is_dir() {
            let entries = std::fs::read_dir(&path).map_err(|err| cannot("list", &path, &err))?;
            queue.extend(entries.flatten().map(|entry| entry.path()));
        } else if (found.dev(), found.ino()) == (meta.dev(), meta.ino()) && plan.protects(&path) {
            names += 1;
            if names == meta.nlink() {
                return Ok(());
            }
        }
    }
    Err(FenceRefusal::unsupported(format!(
        "{program:?} has {} names, and only {names} were found where the agent cannot write",
        meta.nlink()
    )))
}

/// the secret store leaves two there when the host stops while it creates a file. Other data folders are not
/// searched, because an agent could have filled them to stop later sessions.
fn find_hard_links(
    policy: &VaultFencePolicy,
    data: &DataFolders,
    shown: &BTreeMap<PathBuf, bool>,
) -> Result<(), FenceRefusal> {
    let mut queue: Vec<PathBuf> = Vec::new();
    for given in policy.secret_paths.iter().chain(&policy.control_paths) {
        if !data.is_absent(given)
            && is_own(policy, given)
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
            let Ok(target) = real_path(&path) else {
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
