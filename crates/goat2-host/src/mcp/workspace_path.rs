//! Agent workspace path checks, ported from agentWorkspacePath.ts @ 916b5ccc1b2.
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub(crate) enum AgentPathError {
    Invalid,
    Io(std::io::Error),
}

#[derive(Debug)]
pub(crate) struct AgentPath {
    pub(crate) root: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) exists: bool,
}

pub(crate) fn valid_agent_relative_path(value: &str, allow_root: bool) -> bool {
    if (value.is_empty() && !allow_root)
        || value.contains(['\0', '\\'])
        || value.starts_with('~')
        || Path::new(value).is_absolute()
        || value.as_bytes().get(1) == Some(&b':') && value.as_bytes()[0].is_ascii_alphabetic()
    {
        return false;
    }
    value.split('/').all(|segment| {
        let name = segment
            .split(':')
            .next()
            .unwrap_or("")
            .trim_end_matches(['.', ' '])
            .to_uppercase();
        segment != ".." && name != ".GIT" && name != "GIT~1"
    })
}

pub(crate) fn agent_workspace_path(
    root: &Path,
    relative: &str,
    allow_missing: bool,
) -> Result<AgentPath, AgentPathError> {
    if !valid_agent_relative_path(relative, true) {
        return Err(AgentPathError::Invalid);
    }
    let root = std::fs::canonicalize(root).map_err(AgentPathError::Io)?;
    let mut candidate = root.join(relative);
    let mut suffix = PathBuf::new();
    let mut exists = true;
    loop {
        match std::fs::canonicalize(&candidate) {
            Ok(real) => {
                let path = real.join(&suffix);
                let rel = path
                    .strip_prefix(&root)
                    .map_err(|_| AgentPathError::Invalid)?;
                let rel = rel
                    .to_str()
                    .ok_or(AgentPathError::Invalid)?
                    .replace(std::path::MAIN_SEPARATOR, "/");
                if !valid_agent_relative_path(&rel, true) {
                    return Err(AgentPathError::Invalid);
                }
                return Ok(AgentPath { root, path, exists });
            }
            Err(error) if allow_missing && error.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::symlink_metadata(&candidate) {
                    // A dangling link is refused, never treated as an absent file.
                    Ok(_) => return Err(AgentPathError::Invalid),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(AgentPathError::Io(e)),
                }
                let name = candidate
                    .file_name()
                    .ok_or(AgentPathError::Io(error))?
                    .to_owned();
                suffix = PathBuf::from(name).join(suffix);
                if !candidate.pop() {
                    return Err(AgentPathError::Invalid);
                }
                exists = false;
            }
            // A dangling link is refused, never reported as an absent path.
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(&candidate).is_ok() =>
            {
                return Err(AgentPathError::Invalid);
            }
            Err(e) => return Err(AgentPathError::Io(e)),
        }
    }
}

/// The host's own data folder, which agents never see. Its worktrees/ folder holds managed
/// worktrees: a thread whose workspace is one of them uses it like any workspace, but reaching it
/// through a workspace that contains the whole data folder counts as the data folder (as
/// files::file_io::read_anchored refuses it). On Unix both folders are recognised by identity
/// (device and inode), so another spelling, a link or a case-insensitive file system cannot slip
/// past; elsewhere by their canonical paths.
pub(crate) struct PrivateData {
    data: PathBuf,
    #[cfg(not(unix))]
    worktrees: PathBuf,
    #[cfg(unix)]
    ids: ((u64, u64), Option<(u64, u64)>),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Place {
    Outside,
    Worktrees,
    Data,
}

#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::metadata(path)?;
    Ok((meta.dev(), meta.ino()))
}

impl PrivateData {
    /// Resolves the data folder; an error means the check cannot be made, so callers refuse.
    pub(crate) fn new(data_dir: &Path) -> std::io::Result<Self> {
        let data = std::fs::canonicalize(data_dir)?;
        let worktrees = data.join("worktrees");
        #[cfg(unix)]
        {
            Ok(Self {
                ids: (identity(&data)?, identity(&worktrees).ok()),
                data,
            })
        }
        #[cfg(not(unix))]
        {
            Ok(Self { data, worktrees })
        }
    }

    /// Where a canonical path lies. A managed worktree is a folder two levels under worktrees/
    /// (<data>/worktrees/<project>/<worktree>); worktrees/ itself and its per-project folders
    /// belong to the data folder (pre-merge review: the container must not count as a worktree).
    fn place(&self, real: &Path) -> Place {
        #[cfg(unix)]
        {
            let (data, worktrees) = self.ids;
            for (depth, ancestor) in real.ancestors().enumerate() {
                let Ok(id) = identity(ancestor) else {
                    continue;
                };
                if Some(id) == worktrees {
                    return if depth >= 2 {
                        Place::Worktrees
                    } else {
                        Place::Data
                    };
                }
                if id == data {
                    return Place::Data;
                }
            }
            Place::Outside
        }
        #[cfg(not(unix))]
        {
            let fold = |p: &Path| p.to_string_lossy().to_lowercase();
            let (real, data, worktrees) = (fold(real), fold(&self.data), fold(&self.worktrees));
            let sep = std::path::MAIN_SEPARATOR;
            let under = |base: &str| real == base || real.starts_with(&format!("{}{}", base, sep));
            if under(&worktrees) {
                let depth = real[worktrees.len()..]
                    .split(sep)
                    .filter(|c| !c.is_empty())
                    .count();
                if depth >= 2 {
                    Place::Worktrees
                } else {
                    Place::Data
                }
            } else if under(&data) {
                Place::Data
            } else {
                Place::Outside
            }
        }
    }

    /// True when the canonical path real, reached from the workspace root (canonical), is in the
    /// data folder: anywhere in it, except inside a managed worktree that is itself the root's home.
    pub(crate) fn contains(&self, root: &Path, real: &Path) -> bool {
        match self.place(real) {
            Place::Outside => false,
            Place::Data => true,
            Place::Worktrees => self.place(root) != Place::Worktrees,
        }
    }

    /// True when the workspace root (canonical) contains the data folder, so a walk of the
    /// workspace passes through it.
    pub(crate) fn inside(&self, root: &Path) -> bool {
        #[cfg(unix)]
        {
            let Ok(root) = identity(root) else {
                return true;
            };
            self.data
                .ancestors()
                .any(|a| identity(a).is_ok_and(|id| id == root))
        }
        #[cfg(not(unix))]
        {
            let fold = |p: &Path| p.to_string_lossy().to_lowercase();
            let (root, data) = (fold(root), fold(&self.data));
            data == root || data.starts_with(&format!("{}{}", root, std::path::MAIN_SEPARATOR))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lexical_rules() {
        for path in [
            "",
            "a\0b",
            "a\\b",
            "~abc",
            "/foo",
            "C:foo",
            "a/../b",
            ".git/config",
            "a/GiT~1:foo",
            ".git... /config",
        ] {
            assert!(!valid_agent_relative_path(path, false), "{path:?}");
        }
        assert!(valid_agent_relative_path("", true));
        assert!(valid_agent_relative_path("a/./b", false));
    }
    #[cfg(unix)]
    #[test]
    fn private_data_is_recognised_by_identity_except_worktrees() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let data = home.join(".goat2");
        std::fs::create_dir_all(data.join("worktrees/p/w")).unwrap();
        std::fs::create_dir_all(data.join("threads")).unwrap();
        std::fs::create_dir_all(home.join("src")).unwrap();
        // Another spelling of the data folder: a link to it from inside the workspace.
        std::os::unix::fs::symlink(&data, home.join("alias")).unwrap();
        let private = PrivateData::new(&data).unwrap();
        let real = |p: &str| std::fs::canonicalize(home.join(p)).unwrap();
        let home_root = real("");
        let worktree_root = real(".goat2/worktrees/p/w");
        // Through a workspace that contains the data folder, all of it is private.
        assert!(private.contains(&home_root, &real(".goat2")));
        assert!(private.contains(&home_root, &real(".goat2/threads")));
        assert!(private.contains(&home_root, &real("alias/threads")));
        assert!(private.contains(&home_root, &real(".goat2/worktrees/p/w")));
        assert!(!private.contains(&home_root, &real("src")));
        assert!(!private.contains(&home_root, &home_root));
        // A managed worktree that is itself the workspace is an ordinary workspace.
        assert!(!private.contains(&worktree_root, &worktree_root));
        // The worktrees container and a project folder in it are not worktrees.
        for container in [".goat2/worktrees", ".goat2/worktrees/p"] {
            let container = real(container);
            assert!(private.contains(&container, &container));
            assert!(private.contains(&container, &worktree_root));
        }
        assert!(private.inside(&home_root));
        assert!(!private.inside(&worktree_root));
        assert!(!private.inside(&real("src")));
        assert!(PrivateData::new(&home.join("missing")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn resolves_and_rejects_links() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        symlink(temp.path(), root.join("outside")).unwrap();
        symlink(root.join(".git"), root.join("gitlink")).unwrap();
        symlink(root.join("missing"), root.join("dangling")).unwrap();
        for p in ["outside", "gitlink", "dangling"] {
            for allow_missing in [true, false] {
                assert!(matches!(
                    agent_workspace_path(&root, p, allow_missing),
                    Err(AgentPathError::Invalid)
                ));
            }
        }
        assert!(matches!(
            agent_workspace_path(&root, "absent", false),
            Err(AgentPathError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound
        ));
        let missing = agent_workspace_path(&root, "new/file", true).unwrap();
        assert!(!missing.exists);
        assert_eq!(missing.root, std::fs::canonicalize(&root).unwrap());
        assert_eq!(missing.path, missing.root.join("new/file"));
    }
}
