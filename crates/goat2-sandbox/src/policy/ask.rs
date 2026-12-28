//! `filesystem_ask`: paths outside the granted roots that a person may approve for one run.
//!
//! A rule grants nothing by itself. [crate::evaluate_filesystem_access] answers "ask" for a request that
//! matches one, and only a grant made from a person's approval adds the requested path to the policy
//! ([SandboxPolicy::with_filesystem_grant]). The rule stays in the policy next to the granted path, so
//! the launcher can tell an approved path from a configured one and refuse it when it now resolves
//! somewhere else ([verify_approved_paths]).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::{SandboxPolicy, validate_policy_path};
#[cfg(unix)]
use crate::credential_scan::is_named_home_credential;
use crate::error::SandboxError;
use crate::workspace_protect::{contains, lies_in_protected_folder, real_root};

/// Most rules one policy may carry.
pub const MAX_FILESYSTEM_ASK_RULES: usize = 64;

const FIELD: &str = "filesystem_ask";

/// Access a rule covers. The sandbox gives read access with every write grant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemAskAccess {
    Read,
    Write,
    ReadWrite,
}

impl FilesystemAskAccess {
    pub const fn writes(self) -> bool {
        matches!(self, Self::Write | Self::ReadWrite)
    }

    /// Whether a rule with this access answers a request for `requested`.
    pub const fn covers(self, requested: Self) -> bool {
        match requested {
            Self::Read => matches!(self, Self::Read | Self::ReadWrite),
            Self::Write => self.writes(),
            Self::ReadWrite => matches!(self, Self::ReadWrite),
        }
    }
}

/// One path a program may ask for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesystemAskRule {
    /// Absolute path, never a root.
    pub path: PathBuf,
    pub access: FilesystemAskAccess,
    /// Whether the rule covers what is inside the folder. A folder can only be granted this way,
    /// because the operating systems apply a folder grant to everything in it.
    #[serde(default)]
    pub recursive: bool,
}

impl FilesystemAskRule {
    /// Whether this rule answers a request for `access` to `path`.
    pub fn matches(&self, path: &Path, access: FilesystemAskAccess) -> bool {
        self.access.covers(access)
            && (self.path == path || (self.recursive && contains(&self.path, path)))
    }
}

pub(super) fn validate_filesystem_ask(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    if policy.filesystem_ask.len() > MAX_FILESYSTEM_ASK_RULES {
        return Err(refuse(Path::new(""), "at most 64 rules are allowed"));
    }
    for rule in &policy.filesystem_ask {
        validate_policy_path(FIELD, &rule.path, true)?;
        refuse_protected(policy, &rule.path, rule.recursive)?;
    }
    Ok(())
}

fn refuse(path: &Path, reason: &'static str) -> SandboxError {
    SandboxError::InvalidPath {
        field: FIELD,
        path: path.to_string_lossy().into_owned(),
        reason,
    }
}

/// Refuse a path no approval may open: a credential store, a home, GOAT's data, a masked path, or a
/// repository control path. With `recursive`, also a folder that contains one.
pub(crate) fn refuse_protected(
    policy: &SandboxPolicy,
    path: &Path,
    recursive: bool,
) -> Result<(), SandboxError> {
    let real = real_root(path)?;
    if lies_in_protected_folder(path) || lies_in_protected_folder(&real) {
        return Err(refuse(
            path,
            "git folders and agent settings folders can never be approved",
        ));
    }
    #[cfg(unix)]
    let homes = crate::unix_paths::candidate_home_dirs_with_policy(policy);
    #[cfg(unix)]
    crate::unix_paths::validate_unix_write_os_path(FIELD, path, &real, &homes)?;

    #[cfg(unix)]
    for home in homes.iter().map(Path::new) {
        if [path, real.as_path()]
            .iter()
            .any(|path| is_named_home_credential(home, path))
        {
            return Err(refuse(path, "credential files can never be approved"));
        }
    }

    let asked = [path.to_path_buf(), real.clone()];
    let mut secrets: Vec<PathBuf> = policy.masked_paths.clone();
    #[cfg(unix)]
    for home in &homes {
        secrets.extend(
            crate::credentials::unix_credential_targets_for_home(home, true, &asked)
                .into_iter()
                .map(|target| target.path),
        );
    }
    if let Some(profile) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        secrets.extend(
            crate::credentials::windows_credential_targets_for_profile(Path::new(&profile), &asked)
                .into_iter()
                .map(|target| target.path),
        );
    }
    // Without case: macOS and Windows file systems usually ignore it.
    let fold = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    let asked = [fold(path), fold(&real)];
    for secret in secrets {
        let real_secret = real_root(&secret).unwrap_or_else(|_| secret.clone());
        for secret in [fold(&secret), fold(&real_secret)] {
            if asked
                .iter()
                .any(|ask| contains(&secret, ask) || (recursive && contains(ask, &secret)))
            {
                return Err(refuse(
                    path,
                    "credential stores and masked paths can never be approved",
                ));
            }
        }
    }
    Ok(())
}

/// Whether `path` is in `policy`'s roots because a person approved it.
pub(crate) fn is_approved_path(policy: &SandboxPolicy, path: &Path) -> bool {
    policy.filesystem_ask.iter().any(|rule| rule.path == path)
        && (policy.read_paths.iter().any(|p| p == path)
            || policy.write_paths.iter().any(|p| p == path))
}

/// Refuse an approved path that no longer resolves to itself: something on the way to it was replaced
/// by a link after the person approved it.
pub(crate) fn verify_approved_paths(policy: &SandboxPolicy) -> Result<(), SandboxError> {
    for rule in &policy.filesystem_ask {
        let real = real_root(&rule.path)?;
        // Both ways: one path, however Windows writes it.
        let same = contains(&real, &rule.path) && contains(&rule.path, &real);
        if is_approved_path(policy, &rule.path) && !same {
            return Err(refuse(
                &rule.path,
                "the approved path now resolves somewhere else",
            ));
        }
    }
    Ok(())
}
