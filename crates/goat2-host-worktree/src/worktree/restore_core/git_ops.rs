//! Git helpers for applying a snapshot (v1 `restoreSnapshot.ts`).

use super::*;

pub async fn git_text(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<String, String> {
    let out = git
        .run(
            OP,
            cwd,
            args,
            GitOptions {
                timeout: Some(timeout),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.detail)?;
    complete(OP, cwd, &out).map_err(|e| e.detail)?;
    Ok(out.stdout.trim().to_string())
}

pub async fn git_raw(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    env: Vec<(String, String)>,
    stdin: Option<String>,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let out = git
        .run(
            OP,
            cwd,
            args,
            GitOptions {
                env,
                raw_stdout: true,
                stdin,
                timeout: Some(timeout),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| e.detail)?;
    complete(OP, cwd, &out).map_err(|e| e.detail)?;
    Ok(out.stdout_bytes)
}

pub async fn head_of(git: &Git, cwd: &Path) -> String {
    git_text(git, cwd, &["rev-parse", "HEAD"], QUICK_TIMEOUT)
        .await
        .unwrap_or_default()
}

pub struct TempIndexDir(pub PathBuf);

impl TempIndexDir {
    pub fn new() -> std::io::Result<Self> {
        let path =
            std::env::temp_dir().join(format!("goat-restore-{}", uuid::Uuid::new_v4().simple()));
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self(path))
    }

    pub fn index_path(&self) -> PathBuf {
        self.0.join("index")
    }
}

impl Drop for TempIndexDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn copy_index_preserving_mtime(source: &Path, target: &Path) -> std::io::Result<()> {
    let modified = std::fs::metadata(source)?.modified()?;
    std::fs::copy(source, target)?;
    std::fs::OpenOptions::new()
        .write(true)
        .open(target)?
        .set_modified(modified)
}

/// Ensures a relative path from git stays strictly inside `root` without traversal or symlinks.
pub fn confined_snapshot_path(root: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() || rel.contains('\0') {
        return Err("Invalid snapshot path".into());
    }
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err("Invalid snapshot path".into());
    }
    let mut current = root.to_path_buf();
    let components: Vec<_> = rel_path.components().collect();
    if components.is_empty() {
        return Err("Invalid snapshot path".into());
    }
    for (idx, comp) in components.iter().enumerate() {
        match comp {
            Component::Normal(part) => {
                current.push(part);
                // Reject escaping through a symlink on any parent directory.
                if idx + 1 < components.len()
                    && std::fs::symlink_metadata(&current).is_ok_and(|m| m.file_type().is_symlink())
                {
                    return Err("Invalid snapshot path".into());
                }
            }
            _ => return Err("Invalid snapshot path".into()),
        }
    }
    if !current.starts_with(root) || current == root {
        return Err("Invalid snapshot path".into());
    }
    Ok(current)
}
