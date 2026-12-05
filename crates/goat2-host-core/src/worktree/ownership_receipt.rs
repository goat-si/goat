//! Evidence captured only at the ordinary thread worktree creation boundary.
use super::prepare::CreatedCheckout;
use goat2_contracts::ThreadId;
use std::path::{Path, PathBuf};

#[cfg(unix)]
#[derive(serde::Serialize)]
struct Identity {
    path: PathBuf,
    device: u64,
    inode: u64,
}

#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let path = path.canonicalize()?;
    let metadata = std::fs::metadata(&path)?;
    Ok(Identity {
        path,
        device: metadata.dev(),
        inode: metadata.ino(),
    })
}

#[cfg(unix)]
fn git_dir(root: &Path) -> std::io::Result<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() {
        return dot.canonicalize();
    }
    let text = std::fs::read_to_string(&dot)?;
    let name = text
        .trim()
        .strip_prefix("gitdir: ")
        .ok_or_else(|| std::io::Error::other("invalid gitdir"))?;
    root.join(name).canonicalize()
}

#[cfg(unix)]
fn common_dir(git: &Path) -> std::io::Result<PathBuf> {
    match std::fs::read_to_string(git.join("commondir")) {
        Ok(name) => git.join(name.trim()).canonicalize(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => git.canonicalize(),
        Err(e) => Err(e),
    }
}

/// Missing, malformed, unsupported, or changed evidence never proves ownership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ownership {
    Confirmed,
    Unknown,
}

#[cfg(unix)]
fn receipt_path(data: &Path, id: &ThreadId) -> PathBuf {
    let name: String = id
        .as_str()
        .as_bytes()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    data.join("worktree-ownership").join(format!("{name}.json"))
}

#[cfg(unix)]
fn evidence(
    id: &ThreadId,
    project: &Path,
    checkout: &CreatedCheckout,
) -> std::io::Result<serde_json::Value> {
    let worktree = Path::new(&checkout.path).canonicalize()?;
    let registration = git_dir(&worktree)?;
    let common = common_dir(&registration)?;
    if common != common_dir(&git_dir(project)?)?
        || registration.parent() != Some(common.join("worktrees").as_path())
    {
        return Err(std::io::Error::other(
            "registration does not belong to project",
        ));
    }
    let backlink = std::fs::read_to_string(registration.join("gitdir"))?;
    if Path::new(backlink.trim()).canonicalize()? != worktree.join(".git").canonicalize()? {
        return Err(std::io::Error::other(
            "registration backlink does not match checkout",
        ));
    }
    Ok(
        serde_json::json!({"version": 1, "threadId": id.as_str(), "branch": checkout.branch,
        "repository": identity(&common)?, "registration": identity(&registration)?, "worktree": identity(&worktree)?}),
    )
}

#[cfg(unix)]
pub fn check(data: &Path, id: &ThreadId, project: &Path, checkout: &CreatedCheckout) -> Ownership {
    let saved = std::fs::read(receipt_path(data, id))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    match (saved, evidence(id, project, checkout)) {
        (Some(saved), Ok(current)) if saved == current => Ownership::Confirmed,
        _ => Ownership::Unknown,
    }
}

#[cfg(not(unix))]
pub fn check(_: &Path, _: &ThreadId, _: &Path, _: &CreatedCheckout) -> Ownership {
    Ownership::Unknown
}

/// Failure to establish identity is Unknown: do not manufacture ownership evidence.
#[cfg(unix)]
pub fn record(
    data: &Path,
    id: &ThreadId,
    project: &Path,
    checkout: &CreatedCheckout,
) -> std::io::Result<()> {
    use std::io::Write;
    let evidence = evidence(id, project, checkout);
    let Ok(evidence) = evidence else {
        return Ok(());
    };
    let dir = data.join("worktree-ownership");
    std::fs::create_dir_all(&dir)?;
    let path = receipt_path(data, id);
    let mut file = match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
    {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Ok(()),
        Err(e) => return Err(e),
    };
    file.write_all(&serde_json::to_vec(&evidence)?)?;
    file.sync_all()?;
    std::fs::File::open(&dir)?.sync_all()?;
    std::fs::File::open(data)?.sync_all()
}

#[cfg(not(unix))]
pub fn record(_: &Path, _: &ThreadId, _: &Path, _: &CreatedCheckout) -> std::io::Result<()> {
    Ok(())
}
