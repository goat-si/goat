//! Whether a program behind the fence could change what a path leads to.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

/// Most links followed for one path, as in the kernel.
const MAX_LINKS: usize = 40;

/// How a path is looked up.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Lookup {
    /// Every link and folder on the way and what the path ends at, from the root down, each below its resolved folder.
    pub(super) steps: Vec<PathBuf>,
    /// Where it ends.
    pub(super) real: PathBuf,
}

/// What was found on the disk, each name looked at once. It is made for one question and thrown away with it, because agents
/// can change the disk at any moment. Whoever protects something asks again afterwards.
#[derive(Debug, Default)]
pub(super) struct Disk {
    names: Mutex<HashMap<OsString, Arc<Seen>>>,
    paths: Mutex<HashMap<OsString, Arc<Lookup>>>,
}

#[derive(Debug)]
struct Seen {
    meta: std::fs::Metadata,
    /// Where a link leads.
    target: Option<PathBuf>,
    is_changeable: OnceLock<bool>,
}

impl Disk {
    /// What is at a name, without following a link there.
    fn see(&self, path: &Path) -> io::Result<Arc<Seen>> {
        let known = || self.names.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = known().get(path.as_os_str()) {
            return Ok(seen.clone());
        }
        let meta = path.symlink_metadata()?;
        let target = meta.is_symlink().then(|| std::fs::read_link(path));
        let seen = Arc::new(Seen {
            meta,
            target: target.transpose()?,
            is_changeable: OnceLock::new(),
        });
        known().insert(path.into(), seen.clone());
        Ok(seen)
    }

    pub(super) fn look_up(&self, path: &Path) -> io::Result<Arc<Lookup>> {
        let known = || self.paths.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = known().get(path.as_os_str()) {
            return Ok(found.clone());
        }
        let found = Arc::new(self.follow(path)?);
        known().insert(path.into(), found.clone());
        Ok(found)
    }

    fn follow(&self, path: &Path) -> io::Result<Lookup> {
        if !path.is_absolute() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let names = |path: &Path| -> Vec<OsString> {
            (path.components())
                .map(|part| part.as_os_str().to_os_string())
                .collect()
        };
        let mut rest = VecDeque::from(names(path));
        let mut here = PathBuf::from("/");
        let mut steps = Vec::new();
        let mut links = 0;
        while let Some(name) = rest.pop_front() {
            match Path::new(&name).components().next() {
                Some(Component::Normal(_)) => {}
                Some(Component::RootDir) => {
                    here = PathBuf::from("/");
                    continue;
                }
                Some(Component::ParentDir) => {
                    here.pop();
                    continue;
                }
                _ => continue,
            }
            let next = here.join(&name);
            let seen = self.see(&next)?;
            steps.push(next.clone());
            if let Some(target) = &seen.target {
                links += 1;
                if links > MAX_LINKS {
                    return Err(io::Error::other("too many links"));
                }
                for part in names(target).into_iter().rev() {
                    rest.push_front(part);
                }
            } else {
                here = next;
            }
        }
        Ok(Lookup { steps, real: here })
    }

    /// Whether something is at the end of all links.
    pub(super) fn has(&self, path: &Path) -> bool {
        self.look_up(path).is_ok()
    }

    /// Whether nothing is at `path`, not even a link.
    pub(super) fn is_free(&self, path: &Path) -> bool {
        let error = self.see(path).err();
        error.is_some_and(|error| error.kind() == io::ErrorKind::NotFound)
    }

    /// Whether this user can change a file, or what a folder holds. An owner can give itself the permission.
    pub(super) fn is_changeable(&self, path: &Path) -> bool {
        let Ok(seen) = self.see(path) else {
            return true;
        };
        *(seen.is_changeable).get_or_init(|| lets_this_user_change(path, &seen.meta))
    }

    pub(super) fn can_be_replaced(&self, entry: &Path) -> bool {
        entry
            .parent()
            .is_some_and(|folder| self.is_changeable(folder))
    }

    pub(super) fn has_second_name(&self, path: &Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            (self.see(path)).map_or(true, |seen| seen.meta.is_file() && seen.meta.nlink() > 1)
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            true
        }
    }
}

/// [Disk::look_up] for a question about one path.
pub(super) fn look_up(path: &Path) -> io::Result<Lookup> {
    Disk::default().follow(path)
}

/// The same place without `..` on the way, because a policy cannot name such a path.
pub(super) fn without_climbs(path: &Path) -> PathBuf {
    let parts: Vec<Component<'_>> = path.components().collect();
    let Some(last) = (parts.iter()).rposition(|part| *part == Component::ParentDir) else {
        return path.to_path_buf();
    };
    let climbing: PathBuf = parts[..=last].iter().collect();
    match look_up(&climbing) {
        Ok(found) => found
            .real
            .join(parts[last + 1..].iter().collect::<PathBuf>()),
        Err(_) => path.to_path_buf(),
    }
}

/// What stays as it is for a program behind one policy. By default nothing does, except what the system protects.
#[derive(Debug, Clone, Default)]
pub(super) struct Fixed {
    /// Files, and folders with everything in them.
    whole: BTreeSet<PathBuf>,
    /// Links and folders that can be neither replaced nor moved. What a folder holds can change.
    in_place: HashSet<OsString>,
    /// Data folders. They are hidden, except for the next list.
    hidden: Vec<PathBuf>,
    open: Vec<PathBuf>,
    /// Names at which nothing was, and nobody behind the policy can make something.
    free: BTreeSet<PathBuf>,
    /// None = look anew for each path.
    disk: Option<Arc<Disk>>,
}

impl Fixed {
    /// `read_only` is what the policy protects, `data_dirs` what it hides and `open` the folders in those that some agent
    /// may write to.
    pub(super) fn new(read_only: &[PathBuf], data_dirs: &[PathBuf], open: &[PathBuf]) -> Self {
        let mut out = Self {
            open: open.iter().map(|path| resolved(path)).collect(),
            ..Self::default()
        };
        for path in read_only {
            if let Ok(lookup) = look_up(path) {
                out.in_place.extend(names_of(&lookup));
                out.whole.insert(lookup.real);
            }
        }
        for path in data_dirs {
            if let Ok(lookup) = look_up(path) {
                out.in_place.extend(names_of(&lookup));
                out.hidden.push(lookup.real);
            }
        }
        out
    }

    /// For one question with many paths: look at each name on the disk once.
    pub(super) fn for_one_question(mut self) -> Self {
        self.disk = Some(Arc::default());
        self
    }

    pub(super) fn disk(&self) -> Arc<Disk> {
        self.disk.clone().unwrap_or_default()
    }

    /// The policy protects this too.
    pub(super) fn protect(&mut self, path: &Path) {
        if let Ok(lookup) = self.disk().look_up(path) {
            self.in_place.extend(names_of(&lookup));
            self.whole.insert(lookup.real.clone());
        }
    }

    /// The policy refuses to make something at `names`. Only those that are free now count.
    pub(super) fn with_free_names(mut self, names: &[PathBuf]) -> Self {
        let disk = self.disk();
        let free = names.iter().filter(|name| disk.is_free(name));
        self.free = free.map(|name| resolved(name)).collect();
        self
    }

    /// Whether a program behind the policy could change what is at `path`, or put something else there. True as well when
    /// that cannot be found out.
    pub(super) fn lets_change(&self, path: &Path) -> bool {
        let disk = self.disk();
        let Ok(found) = disk.look_up(path) else {
            return !(disk.is_free(path) && self.free.contains(&resolved(path)));
        };
        let Lookup { steps, real } = &*found;
        let replaced = |step: &PathBuf| !self.stays(step) && disk.can_be_replaced(step);
        // A second name of a file can lie where nothing protects it.
        steps.iter().any(replaced)
            || (disk.is_changeable(real)
                && (!self.keeps_content(real) || disk.has_second_name(real)))
    }

    /// The same, and for something that is not there whether a program behind the policy could make it. It cannot in a
    /// folder that is protected or belongs to somebody else.
    pub(super) fn lets_appear(&self, path: &Path) -> bool {
        let disk = self.disk();
        let above = path.ancestors().find(|above| !disk.is_free(above));
        let Some(above) = above else {
            return true;
        };
        let rest = path.strip_prefix(above).unwrap_or(path);
        rest.components().any(|part| part == Component::ParentDir) || self.lets_change(above)
    }

    /// The same for something that need not be there yet. Then it stays away only in a hidden folder.
    pub(super) fn lets_make(&self, path: &Path) -> bool {
        let disk = self.disk();
        if !disk.is_free(path) {
            return self.lets_change(path);
        }
        let plain = !path.components().any(|part| part == Component::ParentDir);
        let above = path.ancestors().find(|above| !disk.is_free(above));
        let Some(above) = above.filter(|_| plain) else {
            return true;
        };
        let Ok(found) = disk.look_up(above) else {
            return true;
        };
        let real = &found.real;
        let later = real.join(path.strip_prefix(above).unwrap_or(path));
        !real.is_dir()
            || self.lets_change(above)
            || !self.is_hidden(&later, |open| is_in(&later, open))
    }

    fn stays(&self, step: &Path) -> bool {
        self.is_whole(step)
            || self.in_place.contains(step.as_os_str())
            || self.is_hidden(step, |open| {
                step.parent().is_some_and(|above| is_in(above, open))
            })
    }

    fn keeps_content(&self, real: &Path) -> bool {
        self.is_whole(real) || self.is_hidden(real, |open| is_in(real, open))
    }

    fn is_whole(&self, path: &Path) -> bool {
        self.whole.iter().any(|whole| is_below(path, whole))
    }

    fn is_hidden(&self, path: &Path, is_open: impl Fn(&Path) -> bool) -> bool {
        self.hidden.iter().any(|hidden| is_below(path, hidden))
            && !self.open.iter().any(|open| is_open(open))
    }
}

/// Whether `path` is `folder` or lies in it, also when the two are spelled differently, as macOS allows. Both must be
/// resolved.
pub(super) fn is_in(path: &Path, folder: &Path) -> bool {
    path.starts_with(folder)
        || file_id(folder)
            .is_some_and(|id| path.ancestors().any(|above| file_id(above) == Some(id)))
}

fn names_of(lookup: &Lookup) -> impl Iterator<Item = OsString> + '_ {
    lookup
        .steps
        .iter()
        .map(|step| step.clone().into_os_string())
}

fn file_id(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = path.symlink_metadata().ok()?;
        Some((meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Where something would be made that is made at `path`: a link on the way can lead to nothing. None when the links have no end.
#[cfg(unix)]
pub(super) fn end_of_links(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..MAX_LINKS {
        let above = (path.ancestors()).find(|above| above.symlink_metadata().is_ok())?;
        if look_up(above).is_ok() {
            return Some(path);
        }
        let target = std::fs::read_link(above).ok()?;
        let rest = path.strip_prefix(above).ok()?;
        path = above
            .parent()
            .unwrap_or(Path::new("/"))
            .join(target)
            .join(rest);
    }
    None
}

/// Whether this user can make something at `path`, at which nothing is. A link on the way can lead to a disk that is not there.
#[cfg(unix)]
pub(super) fn can_appear(path: &Path) -> bool {
    let end = end_of_links(path);
    let above = end
        .as_deref()
        .and_then(|path| path.ancestors().find(|above| look_up(above).is_ok()));
    let Some(above) = above else {
        return true;
    };
    let (disk, real) = (Disk::default(), resolved(above));
    // Below a file nothing can be made, unless somebody puts a folder in its place.
    let can_change = if real.is_dir() {
        disk.is_changeable(&real)
    } else {
        disk.can_be_replaced(&real)
    };
    can_change && !is_read_only_disk(&real)
}

#[cfg(unix)]
fn is_read_only_disk(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(name) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: the structure is plain numbers, for which zeros are valid.
    let mut about: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: `name` ends with a zero byte, and both outlive the call.
    let answer = unsafe { libc::statvfs(name.as_ptr(), &mut about) };
    answer == 0 && about.f_flag & libc::ST_RDONLY != 0
}

/// The real path, also of something that does not exist yet.
pub(super) fn resolved(path: &Path) -> PathBuf {
    let existing = path.ancestors().find_map(|above| {
        let real = look_up(above).ok()?.real;
        Some(real.join(path.strip_prefix(above).ok()?))
    });
    existing.unwrap_or_else(|| path.to_path_buf())
}

fn lets_this_user_change(path: &Path, meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        // SAFETY: infallible query.
        if meta.uid() == unsafe { libc::geteuid() } {
            return true;
        }
        std::ffi::CString::new(path.as_os_str().as_bytes()).map_or(true, |name| {
            // SAFETY: `name` is NUL-terminated.
            unsafe { libc::access(name.as_ptr(), libc::W_OK) == 0 }
        })
    }
    #[cfg(not(unix))]
    {
        let _ = (path, meta);
        true
    }
}

/// [Path::starts_with] for paths that are resolved, which needs no look at the single names.
fn is_below(path: &Path, folder: &Path) -> bool {
    let (path, folder) = (
        path.as_os_str().as_encoded_bytes(),
        folder.as_os_str().as_encoded_bytes(),
    );
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.is_empty() || rest[0] == b'/' || folder.ends_with(b"/"))
}
