//! Reflog-provenance, `git merge-tree` dry-run, fast-forward-only workspace sync.
//!
//! Automated workspace and instruction pulls pass through this module so repository-local or
//! worktree-local git config overrides (`core.fsmonitor`, `core.hooksPath`, `core.sshCommand`,
//! `credential.helper`, `core.askPass`, `core.gitProxy`, `protocol.{ext,fd}.allow`,
//! `remote.*.uploadpack`) and non-fast-forward histories abort before touching the working tree.

use std::path::Path;

use super::git::{Git, GitOptions, NON_INTERACTIVE_ENV, WORKTREE_BASE_FETCH_STALL, complete};

const OP: &str = "worktree.safe_sync";

/// Environment variable recording reflog provenance on automated sync operations.
pub const GIT_REFLOG_ACTION_ENV: &str = "GIT_REFLOG_ACTION";
/// Maximum byte length of a reflog provenance label.
pub const MAX_REFLOG_ACTION_LEN: usize = 128;

const AUTOMATED_PREFIX: &str = "goat2-safe-sync:";
const IN_PROGRESS_SENTINELS: [&str; 6] = [
    "MERGE_HEAD",
    "CHERRY_PICK_HEAD",
    "REVERT_HEAD",
    "BISECT_LOG",
    "rebase-merge",
    "rebase-apply",
];

/// Validated `GIT_REFLOG_ACTION` provenance tag required for automated syncs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogProvenance(String);

impl ReflogProvenance {
    /// Validate an explicit reflog provenance action label.
    pub fn new(action: &str) -> Result<Self, SafeSyncError> {
        if action.is_empty() || action.len() > MAX_REFLOG_ACTION_LEN {
            return Err(SafeSyncError::InvalidProvenance(
                "reflog provenance action must be 1..=128 bytes".to_owned(),
            ));
        }
        if action.trim() != action {
            return Err(SafeSyncError::InvalidProvenance(
                "reflog provenance action must not have leading or trailing whitespace".to_owned(),
            ));
        }
        let bytes = action.as_bytes();
        if !bytes[0].is_ascii_alphanumeric() {
            return Err(SafeSyncError::InvalidProvenance(
                "reflog provenance action must start with an ASCII letter or digit".to_owned(),
            ));
        }
        if !bytes.iter().all(|&b| {
            b.is_ascii_alphanumeric() || matches!(b, b':' | b'/' | b'.' | b'-' | b'_' | b' ')
        }) {
            return Err(SafeSyncError::InvalidProvenance(
                "reflog provenance action contains disallowed characters".to_owned(),
            ));
        }
        Ok(Self(action.to_owned()))
    }

    /// Build a canonical provenance label for an automated GOAT sync source (e.g. `auto-pull`).
    pub fn for_automated_pull(source: &str) -> Result<Self, SafeSyncError> {
        if source.is_empty() || source.len() > 64 {
            return Err(SafeSyncError::InvalidProvenance(
                "automated pull source must be 1..=64 bytes".to_owned(),
            ));
        }
        let bytes = source.as_bytes();
        if !bytes[0].is_ascii_lowercase() && !bytes[0].is_ascii_digit() {
            return Err(SafeSyncError::InvalidProvenance(
                "automated pull source must start with a lowercase ASCII letter or digit"
                    .to_owned(),
            ));
        }
        if !bytes.iter().all(|&b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_' | b'.')
        }) {
            return Err(SafeSyncError::InvalidProvenance(
                "automated pull source contains disallowed characters".to_owned(),
            ));
        }
        Self::new(&format!("{AUTOMATED_PREFIX}{source}"))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// A disallowed repository-local or worktree-local git config entry.
/// Raw values are intentionally omitted so credential helpers or commands are never logged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsafeGitConfigEntry {
    pub scope: String,
    pub key: String,
    pub reason: &'static str,
}

/// Result of a clean `git merge-tree --write-tree` dry-run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MergeTreeDryRun {
    pub tree_oid: String,
    pub target_tree_oid: String,
    pub matches_target_tree: bool,
}

/// Outcome of a safe fast-forward-only upstream sync.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafeSyncOutcome {
    UpToDate {
        head_oid: String,
    },
    AheadOfTarget {
        local_oid: String,
        target_oid: String,
    },
    FastForwarded {
        old_oid: String,
        new_oid: String,
        dry_run_tree_oid: String,
        reflog_action: String,
    },
    RejectedUnsafeConfig {
        violations: Vec<UnsafeGitConfigEntry>,
    },
    RejectedDirty,
    RejectedDetachedHead,
    RejectedNoUpstream,
    RejectedNonFastForward {
        local_oid: String,
        target_oid: String,
        dry_run_conflict: bool,
    },
    RejectedMergeTreeMismatch {
        expected_tree_oid: String,
        actual_tree_oid: String,
    },
    Failed {
        detail: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SafeSyncError {
    #[error("invalid reflog provenance: {0}")]
    InvalidProvenance(String),
    #[error("invalid commit object id: {0}")]
    InvalidTargetOid(String),
    #[error("safe sync git command failed: {0}")]
    GitFailed(String),
}

fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

fn is_null_device_value(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed == "/dev/null" || trimmed.eq_ignore_ascii_case("nul")
}

fn is_explicit_false(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "false" | "0" | "no" | "off"
    )
}

fn is_hex_oid(oid: &str, min_len: usize) -> bool {
    (min_len..=64).contains(&oid.len()) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

fn has_in_progress_git_operation(git_dir: &Path) -> bool {
    IN_PROGRESS_SENTINELS
        .iter()
        .any(|name| git_dir.join(name).exists())
}

fn sync_env(provenance: &ReflogProvenance) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.push((
        GIT_REFLOG_ACTION_ENV.to_owned(),
        provenance.as_str().to_owned(),
    ));
    env
}

fn hardened_args(extra: &[&str]) -> Vec<String> {
    let hooks = format!("core.hooksPath={}", null_device());
    let mut args = vec![
        "-c".to_owned(),
        "core.fsmonitor=false".to_owned(),
        "-c".to_owned(),
        hooks,
        "-c".to_owned(),
        "protocol.ext.allow=never".to_owned(),
        "-c".to_owned(),
        "protocol.fd.allow=never".to_owned(),
    ];
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    args
}

fn classify_unsafe_key(key_lower: &str, value: Option<&str>) -> Option<&'static str> {
    if key_lower == "core.fsmonitor" {
        let safe = value.is_some_and(is_explicit_false);
        return (!safe).then_some("repository config enables core.fsmonitor");
    }
    if key_lower == "core.hookspath" {
        let safe = value.is_some_and(is_null_device_value);
        return (!safe).then_some("repository config overrides core.hooksPath");
    }
    if key_lower == "core.sshcommand" {
        return Some("repository config overrides core.sshCommand");
    }
    if key_lower == "credential.helper"
        || (key_lower.starts_with("credential.") && key_lower.ends_with(".helper"))
    {
        return Some("repository config overrides credential.helper");
    }
    if key_lower == "core.askpass" {
        return Some("repository config overrides core.askPass");
    }
    if key_lower == "core.gitproxy" {
        return Some("repository config overrides core.gitProxy");
    }
    if key_lower == "protocol.ext.allow" || key_lower == "protocol.fd.allow" {
        let safe = value.is_some_and(|v| v.trim().eq_ignore_ascii_case("never"));
        return (!safe).then_some("repository config weakens dangerous transport protocol policy");
    }
    if key_lower.starts_with("remote.") && key_lower.ends_with(".uploadpack") {
        return Some("repository config overrides remote uploadpack executable");
    }
    None
}

/// Inspect the NUL-delimited output of `git config --show-scope --includes --list --null`
/// and return every disallowed `local` or `worktree` config entry.
pub fn audit_git_config_null_output(raw: &[u8]) -> Vec<UnsafeGitConfigEntry> {
    let mut violations = Vec::new();
    let mut records = raw.split(|&b| b == 0);
    while let Some(scope_bytes) = records.next() {
        if scope_bytes.is_empty() {
            continue;
        }
        let Some(entry_bytes) = records.next() else {
            break;
        };
        let scope = String::from_utf8_lossy(scope_bytes);
        if scope != "local" && scope != "worktree" {
            continue;
        }
        let (key_bytes, value_bytes) = match entry_bytes.iter().position(|&b| b == b'\n') {
            Some(pos) => (&entry_bytes[..pos], Some(&entry_bytes[pos + 1..])),
            None => (entry_bytes, None),
        };
        let key = String::from_utf8_lossy(key_bytes).into_owned();
        let key_lower = key.to_ascii_lowercase();
        let value = value_bytes.map(|b| String::from_utf8_lossy(b));
        if let Some(reason) = classify_unsafe_key(&key_lower, value.as_deref()) {
            violations.push(UnsafeGitConfigEntry {
                scope: scope.into_owned(),
                key,
                reason,
            });
        }
    }
    violations
}

/// Inspect repository-local and worktree-local git config (including `include.path` / `includeIf`)
/// in an isolated config environment so ambient `GIT_CONFIG_*` variables cannot interfere.
pub async fn audit_repo_git_config(
    git: &Git,
    repo_root: &Path,
) -> Result<Vec<UnsafeGitConfigEntry>, SafeSyncError> {
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.push(("GIT_CONFIG_NOSYSTEM".to_owned(), "1".to_owned()));
    env.push(("GIT_CONFIG_GLOBAL".to_owned(), null_device().to_owned()));

    let out = git
        .run(
            OP,
            repo_root,
            &["config", "--show-scope", "--includes", "--list", "--null"],
            GitOptions {
                env,
                raw_stdout: true,
                isolate_git_config: true,
                fallback_detail: Some("git config audit failed"),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &out).map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    Ok(audit_git_config_null_output(&out.stdout_bytes))
}

/// Run an in-memory `git merge-tree --write-tree` dry-run between two validated commit OIDs
/// without touching the index or working tree.
pub async fn dry_run_merge_tree(
    git: &Git,
    repo_root: &Path,
    head_oid: &str,
    target_oid: &str,
) -> Result<Result<MergeTreeDryRun, String>, SafeSyncError> {
    if !is_hex_oid(head_oid, 7) {
        return Err(SafeSyncError::InvalidTargetOid(
            "head commit OID must be 7..=64 hex characters".to_owned(),
        ));
    }
    if !is_hex_oid(target_oid, 7) {
        return Err(SafeSyncError::InvalidTargetOid(
            "target commit OID must be 7..=64 hex characters".to_owned(),
        ));
    }
    let env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    let args = hardened_args(&[
        "merge-tree",
        "--write-tree",
        "--no-messages",
        head_oid,
        target_oid,
    ]);
    let out = git
        .run(
            OP,
            repo_root,
            &args,
            GitOptions {
                env: env.clone(),
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &out).map_err(|err| SafeSyncError::GitFailed(err.detail))?;

    if out.exit_code == Some(1) {
        return Ok(Err("git merge-tree dry-run detected conflicts".to_owned()));
    }
    if !out.success() {
        return Err(SafeSyncError::GitFailed(format!(
            "git merge-tree --write-tree failed: {}",
            out.stderr.trim()
        )));
    }
    let tree_oid = out
        .stdout
        .lines()
        .next()
        .map(str::trim)
        .unwrap_or_default()
        .to_owned();
    if !is_hex_oid(&tree_oid, 40) {
        return Err(SafeSyncError::GitFailed(
            "git merge-tree --write-tree returned an invalid tree OID".to_owned(),
        ));
    }

    let target_tree_spec = format!("{target_oid}^{{tree}}");
    let tree_args = hardened_args(&["rev-parse", "--verify", &target_tree_spec]);
    let target_tree_out = git
        .run(
            OP,
            repo_root,
            &tree_args,
            GitOptions {
                env,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &target_tree_out)
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    let target_tree_oid = target_tree_out.stdout.trim().to_owned();
    if !is_hex_oid(&target_tree_oid, 40) {
        return Err(SafeSyncError::GitFailed(
            "git rev-parse target tree returned an invalid tree OID".to_owned(),
        ));
    }

    let matches_target_tree = tree_oid == target_tree_oid;
    Ok(Ok(MergeTreeDryRun {
        tree_oid,
        target_tree_oid,
        matches_target_tree,
    }))
}

/// Read the latest HEAD reflog subject (`%gs`) for provenance verification.
pub async fn read_head_reflog_action(
    git: &Git,
    repo_root: &Path,
) -> Result<Option<String>, SafeSyncError> {
    let args = hardened_args(&["log", "-g", "-1", "--format=%gs", "HEAD"]);
    let out = git
        .run(
            OP,
            repo_root,
            &args,
            GitOptions {
                allow_non_zero_exit: true,
                env: NON_INTERACTIVE_ENV
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &out).map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    if !out.success() {
        return Ok(None);
    }
    let subject = out.stdout.trim();
    Ok((!subject.is_empty()).then(|| subject.to_owned()))
}

/// Execute a fully gated, non-destructive fast-forward sync against `@{u}`:
/// 1. Audit and reject unsafe repository/worktree git config overrides before any other git step.
/// 2. Verify attached HEAD, no in-progress operation, clean working tree, and configured upstream.
/// 3. Optionally fetch upstream non-interactively with hardened config and `GIT_REFLOG_ACTION`.
/// 4. Verify fast-forward ancestry and run `git merge-tree --write-tree` dry-run without touching
///    the working tree.
/// 5. Fast-forward to the pinned target OID with `--ff-only --no-autostash --no-overwrite-ignore`
///    and `GIT_REFLOG_ACTION`.
pub async fn safe_ff_sync_upstream(
    git: &Git,
    repo_root: &Path,
    git_dir: &Path,
    provenance: &ReflogProvenance,
    fetch_upstream: bool,
) -> SafeSyncOutcome {
    match audit_repo_git_config(git, repo_root).await {
        Ok(violations) if !violations.is_empty() => {
            return SafeSyncOutcome::RejectedUnsafeConfig { violations };
        }
        Ok(_) => {}
        Err(err) => {
            return SafeSyncOutcome::Failed {
                detail: err.to_string(),
            };
        }
    }

    let env = sync_env(provenance);

    let branch_args = hardened_args(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
    let branch_out = match git
        .run(
            OP,
            repo_root,
            &branch_args,
            GitOptions {
                env: env.clone(),
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return SafeSyncOutcome::Failed { detail: err.detail },
    };
    if !branch_out.success() || branch_out.stdout.trim().is_empty() {
        return SafeSyncOutcome::RejectedDetachedHead;
    }

    if has_in_progress_git_operation(git_dir) {
        return SafeSyncOutcome::RejectedDirty;
    }
    let status_args = hardened_args(&[
        "-c",
        "status.showUntrackedFiles=normal",
        "status",
        "--porcelain",
    ]);
    let status = match git
        .run(
            OP,
            repo_root,
            &status_args,
            GitOptions {
                env: env.clone(),
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return SafeSyncOutcome::Failed { detail: err.detail },
    };
    if let Err(err) = complete(OP, repo_root, &status) {
        return SafeSyncOutcome::Failed { detail: err.detail };
    }
    if !status.stdout.trim().is_empty() {
        return SafeSyncOutcome::RejectedDirty;
    }

    let upstream_args =
        hardened_args(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
    let upstream_out = match git
        .run(
            OP,
            repo_root,
            &upstream_args,
            GitOptions {
                env: env.clone(),
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return SafeSyncOutcome::Failed { detail: err.detail },
    };
    if !upstream_out.success() || upstream_out.stdout.trim().is_empty() {
        return SafeSyncOutcome::RejectedNoUpstream;
    }

    if fetch_upstream {
        let fetch_args = hardened_args(&["fetch", "--prune"]);
        if let Err(err) = git
            .run(
                OP,
                repo_root,
                &fetch_args,
                GitOptions {
                    env: env.clone(),
                    stall: Some(WORKTREE_BASE_FETCH_STALL),
                    fallback_detail: Some("git fetch --prune failed"),
                    ..Default::default()
                },
            )
            .await
        {
            return SafeSyncOutcome::Failed { detail: err.detail };
        }
    }

    let local_oid = match resolve_commit_oid(git, repo_root, &env, "HEAD^{commit}").await {
        Ok(oid) => oid,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    let target_oid = match resolve_commit_oid(git, repo_root, &env, "@{u}^{commit}").await {
        Ok(oid) => oid,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };

    if local_oid == target_oid {
        return SafeSyncOutcome::UpToDate {
            head_oid: local_oid,
        };
    }

    let ancestor_args = hardened_args(&["merge-base", "--is-ancestor", &local_oid, &target_oid]);
    let ancestor = match git
        .run(
            OP,
            repo_root,
            &ancestor_args,
            GitOptions {
                env: env.clone(),
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return SafeSyncOutcome::Failed { detail: err.detail },
    };
    if ancestor.exit_code == Some(1) {
        let ahead_args = hardened_args(&["merge-base", "--is-ancestor", &target_oid, &local_oid]);
        let ahead = match git
            .run(
                OP,
                repo_root,
                &ahead_args,
                GitOptions {
                    env: env.clone(),
                    allow_non_zero_exit: true,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(out) => out,
            Err(err) => return SafeSyncOutcome::Failed { detail: err.detail },
        };
        if ahead.success() {
            return SafeSyncOutcome::AheadOfTarget {
                local_oid,
                target_oid,
            };
        }
        if ahead.exit_code == Some(1) {
            let dry_run_conflict = matches!(
                dry_run_merge_tree(git, repo_root, &local_oid, &target_oid).await,
                Ok(Err(_))
            );
            return SafeSyncOutcome::RejectedNonFastForward {
                local_oid,
                target_oid,
                dry_run_conflict,
            };
        }
        return SafeSyncOutcome::Failed {
            detail: format!(
                "git merge-base --is-ancestor failed: {}",
                ahead.stderr.trim()
            ),
        };
    }
    if !ancestor.success() {
        return SafeSyncOutcome::Failed {
            detail: format!(
                "git merge-base --is-ancestor failed: {}",
                ancestor.stderr.trim()
            ),
        };
    }

    let dry_run = match dry_run_merge_tree(git, repo_root, &local_oid, &target_oid).await {
        Ok(Ok(report)) => report,
        Ok(Err(_)) => {
            return SafeSyncOutcome::RejectedNonFastForward {
                local_oid,
                target_oid,
                dry_run_conflict: true,
            };
        }
        Err(err) => {
            return SafeSyncOutcome::Failed {
                detail: err.to_string(),
            };
        }
    };
    if !dry_run.matches_target_tree {
        return SafeSyncOutcome::RejectedMergeTreeMismatch {
            expected_tree_oid: dry_run.target_tree_oid,
            actual_tree_oid: dry_run.tree_oid,
        };
    }

    let merge_args = hardened_args(&[
        "-c",
        "core.logAllRefUpdates=true",
        "merge",
        "--ff-only",
        "--no-autostash",
        "--no-overwrite-ignore",
        "--quiet",
        &target_oid,
    ]);
    if let Err(err) = git
        .run(
            OP,
            repo_root,
            &merge_args,
            GitOptions {
                env: env.clone(),
                fallback_detail: Some(
                    "git merge --ff-only --no-autostash --no-overwrite-ignore failed",
                ),
                ..Default::default()
            },
        )
        .await
    {
        return SafeSyncOutcome::Failed { detail: err.detail };
    }

    let new_oid = match resolve_commit_oid(git, repo_root, &env, "HEAD^{commit}").await {
        Ok(oid) => oid,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    SafeSyncOutcome::FastForwarded {
        old_oid: local_oid,
        new_oid,
        dry_run_tree_oid: dry_run.tree_oid,
        reflog_action: provenance.as_str().to_owned(),
    }
}

async fn resolve_commit_oid(
    git: &Git,
    repo_root: &Path,
    env: &[(String, String)],
    rev: &str,
) -> Result<String, String> {
    let args = hardened_args(&["rev-parse", "--verify", rev]);
    let out = git
        .run(
            OP,
            repo_root,
            &args,
            GitOptions {
                env: env.to_vec(),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| err.detail)?;
    complete(OP, repo_root, &out).map_err(|err| err.detail)?;
    let oid = out.stdout.trim().to_owned();
    if !is_hex_oid(&oid, 40) {
        return Err(format!("rev-parse {rev} returned invalid commit OID"));
    }
    Ok(oid)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_cmd(dir: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args(args)
            .current_dir(dir)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn make_remote_clone_and_pusher(
        root: &Path,
    ) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let remote = root.join("remote.git");
        let pusher = root.join("pusher");
        let clone = root.join("clone");
        std::fs::create_dir_all(&remote).unwrap();
        git_cmd(&remote, &["init", "--bare", "-q", "-b", "main"]);
        git_cmd(root, &["clone", "-q", remote.to_str().unwrap(), "pusher"]);
        std::fs::write(pusher.join("README.md"), "initial\n").unwrap();
        git_cmd(&pusher, &["add", "."]);
        git_cmd(&pusher, &["commit", "-q", "-m", "initial"]);
        git_cmd(&pusher, &["push", "-q", "-u", "origin", "main"]);
        git_cmd(root, &["clone", "-q", remote.to_str().unwrap(), "clone"]);
        (remote, clone, pusher)
    }

    #[test]
    fn reflog_provenance_validation_accepts_clean_and_rejects_control_or_empty() {
        let valid = ReflogProvenance::for_automated_pull("auto-pull").unwrap();
        assert_eq!(valid.as_str(), "goat2-safe-sync:auto-pull");
        for bad in [
            "",
            " ",
            "auto\npull",
            "auto\0pull",
            "-leading",
            "a\tb",
            "../x",
        ] {
            assert!(ReflogProvenance::new(bad).is_err(), "{bad:?}");
        }
        assert!(ReflogProvenance::for_automated_pull("BadUpper").is_err());
    }

    #[test]
    fn config_audit_rejects_unsafe_local_and_worktree_overrides_only() {
        let payload = b"global\0core.sshcommand\nssh -i ~/.ssh/id\0\
            local\0core.fsmonitor\n./evil.sh\0\
            local\0core.hookspath\n.githooks\0\
            worktree\0core.sshcommand\nsh -c evil\0\
            local\0credential.helper\n\0\
            local\0credential.https://example.com.helper\n!evil\0\
            local\0core.fsmonitor\nfalse\0\
            local\0core.hookspath\n/dev/null\0";
        let violations = audit_git_config_null_output(payload);
        let keys: Vec<&str> = violations.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "core.fsmonitor",
                "core.hookspath",
                "core.sshcommand",
                "credential.helper",
                "credential.https://example.com.helper",
            ]
        );
    }

    #[tokio::test]
    async fn safe_sync_rejects_unsafe_repo_configs_without_touching_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let (_remote, clone, pusher) = make_remote_clone_and_pusher(tmp.path());
        std::fs::write(pusher.join("UPDATE.txt"), "remote\n").unwrap();
        git_cmd(&pusher, &["add", "."]);
        git_cmd(&pusher, &["commit", "-q", "-m", "remote update"]);
        git_cmd(&pusher, &["push", "-q", "origin", "main"]);

        let head_before = git_cmd(&clone, &["rev-parse", "HEAD"]);
        let git_dir = clone.join(".git");
        let provenance = ReflogProvenance::for_automated_pull("workspace-pull").unwrap();
        let git = Git::default();

        for (key, value) in [
            ("core.fsmonitor", "./evil-fsmonitor.sh"),
            ("core.hooksPath", ".evil-hooks"),
            ("core.sshCommand", "sh -c evil"),
            ("credential.helper", "!sh -c evil"),
        ] {
            git_cmd(&clone, &["config", "--local", key, value]);
            let outcome = safe_ff_sync_upstream(&git, &clone, &git_dir, &provenance, true).await;
            match outcome {
                SafeSyncOutcome::RejectedUnsafeConfig { violations } => {
                    assert!(
                        violations.iter().any(|v| v.key.eq_ignore_ascii_case(key)),
                        "expected {key} violation, got {violations:?}"
                    );
                }
                other => panic!("expected RejectedUnsafeConfig for {key}, got {other:?}"),
            }
            assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), head_before);
            assert!(!clone.join("UPDATE.txt").exists());
            git_cmd(&clone, &["config", "--local", "--unset-all", key]);
        }
    }

    #[tokio::test]
    async fn safe_sync_fast_forwards_with_reflog_provenance_and_blocks_non_ff() {
        let tmp = tempfile::tempdir().unwrap();
        let (_remote, clone, pusher) = make_remote_clone_and_pusher(tmp.path());
        let head0 = git_cmd(&clone, &["rev-parse", "HEAD"]);

        std::fs::write(pusher.join("REMOTE.txt"), "synced\n").unwrap();
        git_cmd(&pusher, &["add", "."]);
        git_cmd(&pusher, &["commit", "-q", "-m", "remote ff"]);
        git_cmd(&pusher, &["push", "-q", "origin", "main"]);
        let remote1 = git_cmd(&pusher, &["rev-parse", "HEAD"]);

        let provenance = ReflogProvenance::for_automated_pull("instruction-pull").unwrap();
        let git = Git::default();
        let outcome =
            safe_ff_sync_upstream(&git, &clone, &clone.join(".git"), &provenance, true).await;
        match outcome {
            SafeSyncOutcome::FastForwarded {
                old_oid,
                new_oid,
                dry_run_tree_oid,
                reflog_action,
            } => {
                assert_eq!(old_oid, head0);
                assert_eq!(new_oid, remote1);
                assert_eq!(
                    dry_run_tree_oid,
                    git_cmd(&clone, &["rev-parse", "HEAD^{tree}"])
                );
                assert_eq!(reflog_action, "goat2-safe-sync:instruction-pull");
            }
            other => panic!("expected FastForwarded, got {other:?}"),
        }
        let reflog = read_head_reflog_action(&git, &clone)
            .await
            .unwrap()
            .unwrap();
        assert!(
            reflog.starts_with("goat2-safe-sync:instruction-pull"),
            "unexpected reflog entry: {reflog}"
        );

        // Diverged conflicting history aborts without touching working tree.
        std::fs::write(pusher.join("README.md"), "remote-conflict\n").unwrap();
        git_cmd(&pusher, &["add", "."]);
        git_cmd(&pusher, &["commit", "-q", "-m", "remote conflict"]);
        git_cmd(&pusher, &["push", "-q", "origin", "main"]);
        let remote2 = git_cmd(&pusher, &["rev-parse", "HEAD"]);

        std::fs::write(clone.join("README.md"), "local-conflict\n").unwrap();
        git_cmd(&clone, &["add", "."]);
        git_cmd(&clone, &["commit", "-q", "-m", "local conflict"]);
        let local2 = git_cmd(&clone, &["rev-parse", "HEAD"]);

        let diverged =
            safe_ff_sync_upstream(&git, &clone, &clone.join(".git"), &provenance, true).await;
        assert_eq!(
            diverged,
            SafeSyncOutcome::RejectedNonFastForward {
                local_oid: local2.clone(),
                target_oid: remote2,
                dry_run_conflict: true,
            }
        );
        assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), local2);
        assert_eq!(
            std::fs::read_to_string(clone.join("README.md")).unwrap(),
            "local-conflict\n"
        );
    }
}
