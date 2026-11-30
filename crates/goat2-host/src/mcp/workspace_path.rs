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
