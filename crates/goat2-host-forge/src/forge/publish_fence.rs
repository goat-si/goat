//! Durable, fail-closed journal for a repository publish operation.
use goat2_contracts::{PublishProtocol, PublishVisibility};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;

const FILE: &str = "goat2-publish-intent.json";
const MAX_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Stage {
    Prepared,
    Creating,
    Created,
    RemoteAdded,
    Pushed,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Intent {
    pub version: u8,
    pub repository: String,
    pub expected_account: String,
    pub visibility: PublishVisibility,
    pub remote_name: String,
    pub protocol: PublishProtocol,
    pub remote_url: String,
    pub branch: String,
    pub stage: Stage,
}

fn failure() -> String {
    "The publish recovery record is unavailable or invalid; inspect it before retrying.".into()
}

fn valid_branch(branch: &str) -> bool {
    !branch.is_empty()
        && branch.len() <= 1024
        && branch != "@"
        && !branch.starts_with('-')
        && !branch.ends_with('.')
        && !branch.contains("..")
        && !branch.contains("@{")
        && !branch
            .chars()
            .any(|c| c.is_control() || c == ' ' || "~^:?*[\\".contains(c))
        && branch
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

pub(super) fn read(dir: &Path) -> Result<Option<Intent>, String> {
    let path = dir.join(FILE);
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(failure()),
    };
    if !meta.file_type().is_file() || meta.len() > MAX_BYTES {
        return Err(failure());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(path).map_err(|_| failure())?;
    if !file.metadata().map_err(|_| failure())?.is_file() {
        return Err(failure());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| failure())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(failure());
    }
    let intent: Intent = serde_json::from_slice(&bytes).map_err(|_| failure())?;
    let parts: Vec<_> = intent.repository.split('/').collect();
    if intent.version != 1
        || parts.len() != 2
        || intent.repository.len() > 256
        || parts.iter().any(|part| {
            part.is_empty()
                || part.starts_with('-')
                || *part == "."
                || *part == ".."
                || !part
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        })
        || intent.expected_account.is_empty()
        || intent.expected_account.len() > 100
        || !intent
            .expected_account
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        || intent.remote_name.is_empty()
        || intent.remote_name.len() > 256
        || intent.remote_name.starts_with('-')
        || intent.remote_name.starts_with('.')
        || intent.remote_name.ends_with('.')
        || intent.remote_name.ends_with(".lock")
        || intent.remote_name.contains("..")
        || !intent
            .remote_name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
        || !valid_branch(&intent.branch)
    {
        return Err(failure());
    }
    let https = format!("https://github.com/{}", intent.repository);
    let ssh = format!("git@github.com:{}.git", intent.repository);
    let valid_url = match intent.protocol {
        PublishProtocol::Https => intent.remote_url == https,
        PublishProtocol::Ssh => intent.remote_url == ssh,
        PublishProtocol::Auto => intent.remote_url == https || intent.remote_url == ssh,
    };
    if !valid_url {
        return Err(failure());
    }
    Ok(Some(intent))
}

pub(super) fn write(dir: &Path, intent: &Intent, initial: bool) -> Result<(), String> {
    let bytes = serde_json::to_vec(intent).map_err(|_| failure())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(failure());
    }
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|_| failure())?;
    tmp.write_all(&bytes)
        .and_then(|()| tmp.as_file().sync_all())
        .map_err(|_| failure())?;
    if initial {
        tmp.persist_noclobber(dir.join(FILE))
            .map_err(|_| failure())?;
    } else {
        tmp.persist(dir.join(FILE)).map_err(|_| failure())?;
    }
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|file| file.sync_all())
        .map_err(|_| failure())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_branch_is_rejected_at_the_record_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let journal = serde_json::json!({"version":1,"repository":"owner/example","expectedAccount":"owner","visibility":"private","remoteName":"origin","protocol":"https","remoteUrl":"https://github.com/owner/example","branch":"bad branch","stage":"created"});
        std::fs::write(dir.path().join(FILE), journal.to_string()).unwrap();
        assert!(
            read(dir.path()).is_err(),
            "invalid Git branch must not be accepted as a recovery record"
        );
    }
}
