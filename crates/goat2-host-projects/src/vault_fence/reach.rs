//! Whether a program behind the fence could change what a path leads to.

use std::collections::{BTreeSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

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

pub(super) fn look_up(path: &Path) -> io::Result<Lookup> {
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
        let is_link = next.symlink_metadata()?.is_symlink();
        steps.push(next.clone());
        if is_link {
            links += 1;
            if links > MAX_LINKS {
                return Err(io::Error::other("too many links"));
            }
            for part in names(&std::fs::read_link(&next)?).into_iter().rev() {
                rest.push_front(part);
            }
        } else {
            here = next;
        }
    }
    Ok(Lookup { steps, real: here })
}

/// What stays as it is for a program behind one policy. By default nothing does, except what the system protects.
#[derive(Debug, Clone, Default)]
pub(super) struct Fixed {
    /// Files, and folders with everything in them.
    whole: BTreeSet<PathBuf>,
    /// Links and folders that can be neither replaced nor moved. What a folder holds can change.
    in_place: BTreeSet<PathBuf>,
    /// Data folders. They are hidden, except for the next list.
    hidden: Vec<PathBuf>,
    open: Vec<PathBuf>,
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
                out.in_place.extend(lookup.steps);
                out.whole.insert(lookup.real);
            }
        }
        for path in data_dirs {
            if let Ok(lookup) = look_up(path) {
                out.in_place.extend(lookup.steps);
                out.hidden.push(lookup.real);
            }
        }
        out
    }

    /// Whether a program behind the policy could change what is at `path`, or put something else there. True as well when
    /// that cannot be found out.
    pub(super) fn lets_change(&self, path: &Path) -> bool {
        let Ok(Lookup { steps, real }) = look_up(path) else {
            return true;
        };
        let replaced = |step: &PathBuf| !self.stays(step) && can_be_replaced(step);
        // A second name of a file can lie where nothing protects it.
        steps.iter().any(replaced)
            || (is_changeable(&real) && (!self.keeps_content(&real) || has_second_name(&real)))
    }

    fn stays(&self, step: &Path) -> bool {
        self.is_whole(step)
            || self.in_place.contains(step)
            || self.is_hidden(step, |open| step != open && step.starts_with(open))
    }

    fn keeps_content(&self, real: &Path) -> bool {
        self.is_whole(real) || self.is_hidden(real, |open| real.starts_with(open))
    }

    fn is_whole(&self, path: &Path) -> bool {
        self.whole.iter().any(|whole| path.starts_with(whole))
    }

    fn is_hidden(&self, path: &Path, is_open: impl Fn(&Path) -> bool) -> bool {
        self.hidden.iter().any(|hidden| path.starts_with(hidden))
            && !self.open.iter().any(|open| is_open(open))
    }
}

/// The real path, also of something that does not exist yet.
fn resolved(path: &Path) -> PathBuf {
    let existing = path.ancestors().find_map(|above| {
        let real = look_up(above).ok()?.real;
        Some(real.join(path.strip_prefix(above).ok()?))
    });
    existing.unwrap_or_else(|| path.to_path_buf())
}

/// Whether this user can change a file, or what a folder holds. An owner can give itself the permission.
fn is_changeable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::MetadataExt;
        let Ok(meta) = path.symlink_metadata() else {
            return true;
        };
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
        let _ = path;
        true
    }
}

fn can_be_replaced(entry: &Path) -> bool {
    entry.parent().is_some_and(is_changeable)
}

fn has_second_name(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        path.symlink_metadata()
            .map_or(true, |meta| meta.is_file() && meta.nlink() > 1)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        true
    }
}
