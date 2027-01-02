//! Reflog-provenance, `git merge-tree` dry-run, fast-forward-only repository sync.
//!
//! Automated project pulls (`projects::auto_pull`) pass through this module so repository-local
//! or worktree-local git config overrides (`core.fsmonitor`, `core.hooksPath`, `core.sshCommand`,
//! `credential.helper`, `core.askPass`, `core.gitProxy`, `core.alternateRefsCommand`,
//! `merge.*.driver`, `filter.*.{clean,smudge,process}`, `gpg.program`, `protocol.{ext,fd}.allow`,
//! `remote.*.uploadpack`) and non-fast-forward histories abort before touching the working tree.

use std::path::Path;

use super::git::{
    Git, GitHardening, GitOptions, NON_INTERACTIVE_ENV, WORKTREE_BASE_FETCH_STALL, complete,
};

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

/// Ambient override variables stripped from hardened safe-sync git processes.
const STRIP_OVERRIDE_ENV: [&str; 6] = [
    "GIT_CONFIG",
    "GIT_CONFIG_PARAMETERS",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    "GIT_PROXY_COMMAND",
    "GIT_ALLOW_PROTOCOL",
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
/// Raw values and embedded URL credentials in subsection names are omitted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsafeGitConfigEntry {
    pub scope: String,
    pub key: String,
    pub reason: &'static str,
}

/// Parsed result of inspecting repository git config output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigAuditReport {
    /// True only when at least one `local` scope entry (e.g. `core.repositoryformatversion`)
    /// was observed, ensuring Git actually trusted and read `.git/config`.
    pub saw_local_config: bool,
    pub violations: Vec<UnsafeGitConfigEntry>,
}

/// Result of a `git merge-tree --write-tree` dry-run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeTreeDryRun {
    Clean {
        tree_oid: String,
        target_tree_oid: String,
        matches_target_tree: bool,
    },
    Conflict {
        detail: String,
    },
    /// Git < 2.38 does not support `merge-tree --write-tree` (exit 129).
    UnsupportedGitVersion,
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
        dry_run_tree_oid: Option<String>,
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

fn is_full_hex_oid(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit())
}

fn has_in_progress_git_operation(git_dir: &Path) -> bool {
    IN_PROGRESS_SENTINELS
        .iter()
        .any(|name| git_dir.join(name).exists())
}

/// Build a hardened [`Git`] runner whose `-c` flags are spliced after `repack::note` inspects
/// the subcommand, preserving idle repack scheduling while neutralizing hooks/fsmonitor/submodules.
fn hardened_sync_git(git: &Git, provenance: Option<&ReflogProvenance>) -> Git {
    let hooks = format!("core.hooksPath={}", null_device());
    let config_args = vec![
        "-c".to_owned(),
        "core.fsmonitor=false".to_owned(),
        "-c".to_owned(),
        hooks,
        "-c".to_owned(),
        "protocol.ext.allow=never".to_owned(),
        "-c".to_owned(),
        "protocol.fd.allow=never".to_owned(),
        "-c".to_owned(),
        "submodule.recurse=false".to_owned(),
        "-c".to_owned(),
        "merge.verifySignatures=false".to_owned(),
        "-c".to_owned(),
        "core.logAllRefUpdates=true".to_owned(),
    ];
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    if let Some(prov) = provenance {
        env.push((GIT_REFLOG_ACTION_ENV.to_owned(), prov.as_str().to_owned()));
    }
    git.hardened(GitHardening {
        config_args,
        env_remove: STRIP_OVERRIDE_ENV.to_vec(),
        env,
        keep: None,
    })
}

fn sanitize_violation_key(key: &str) -> String {
    if (key.contains("://") || key.contains('@'))
        && let (Some(first_dot), Some(last_dot)) = (key.find('.'), key.rfind('.'))
        && first_dot < last_dot
    {
        return format!("{}.<redacted>.{}", &key[..first_dot], &key[last_dot + 1..]);
    }
    key.to_owned()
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
    if key_lower == "core.alternaterefscommand" {
        return Some("repository config overrides core.alternateRefsCommand");
    }
    if key_lower == "gpg.program"
        || (key_lower.starts_with("gpg.") && key_lower.ends_with(".program"))
    {
        return Some("repository config overrides gpg.program");
    }
    if key_lower.starts_with("merge.") && key_lower.ends_with(".driver") {
        return Some("repository config defines a custom merge driver");
    }
    if key_lower.starts_with("filter.")
        && (key_lower.ends_with(".clean")
            || key_lower.ends_with(".smudge")
            || key_lower.ends_with(".process"))
    {
        return Some("repository config defines a custom filter command");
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

/// Inspect the NUL-delimited output of `git config --show-scope --includes --list --null`,
/// tracking whether `local` scope was actually read and returning every disallowed `local`,
/// `worktree`, or injected `command` entry.
pub fn audit_git_config_null_output(raw: &[u8]) -> ConfigAuditReport {
    let mut saw_local_config = false;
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
        if scope == "local" {
            saw_local_config = true;
        }
        if scope != "local" && scope != "worktree" && scope != "command" {
            continue;
        }
        let (key_bytes, value_bytes) = match entry_bytes.iter().position(|&b| b == b'\n') {
            Some(pos) => (&entry_bytes[..pos], Some(&entry_bytes[pos + 1..])),
            None => (entry_bytes, None),
        };
        let key = String::from_utf8_lossy(key_bytes);
        let key_lower = key.to_ascii_lowercase();
        let value = value_bytes.map(|b| String::from_utf8_lossy(b));
        if let Some(reason) = classify_unsafe_key(&key_lower, value.as_deref()) {
            violations.push(UnsafeGitConfigEntry {
                scope: scope.into_owned(),
                key: sanitize_violation_key(&key),
                reason,
            });
        }
    }
    ConfigAuditReport {
        saw_local_config,
        violations,
    }
}

/// Inspect repository-local and worktree-local git config (including `include.path` / `includeIf`)
/// under the same trust/global-config environment as the real sync commands, failing closed if
/// Git did not expose `local` config (for example when `safe.directory` refuses the repository).
pub async fn audit_repo_git_config(
    git: &Git,
    repo_root: &Path,
) -> Result<Vec<UnsafeGitConfigEntry>, SafeSyncError> {
    audit_repo_git_config_inner(git, repo_root, &[]).await
}

async fn audit_repo_git_config_inner(
    git: &Git,
    repo_root: &Path,
    extra_env: &[(&str, &str)],
) -> Result<Vec<UnsafeGitConfigEntry>, SafeSyncError> {
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    for (k, v) in extra_env {
        env.push(((*k).to_owned(), (*v).to_owned()));
    }
    let runner = git.hardened(GitHardening {
        config_args: Vec::new(),
        env_remove: STRIP_OVERRIDE_ENV.to_vec(),
        env,
        keep: None,
    });
    let out = runner
        .run(
            OP,
            repo_root,
            &["config", "--show-scope", "--includes", "--list", "--null"],
            GitOptions {
                raw_stdout: true,
                fallback_detail: Some("git config audit failed"),
                ..Default::default()
            },
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &out).map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    let report = audit_git_config_null_output(&out.stdout_bytes);
    if !report.saw_local_config {
        return Err(SafeSyncError::GitFailed(
            "git config audit saw no repository-local entries; refusing untrusted or unreadable repo"
                .to_owned(),
        ));
    }
    Ok(report.violations)
}

/// Run an in-memory `git merge-tree --write-tree` dry-run between two full commit OIDs
/// without touching the index or working tree. Returns [`MergeTreeDryRun::UnsupportedGitVersion`]
/// on Git < 2.38 (exit 129).
pub async fn dry_run_merge_tree(
    git: &Git,
    repo_root: &Path,
    head_oid: &str,
    target_oid: &str,
) -> Result<MergeTreeDryRun, SafeSyncError> {
    if !is_full_hex_oid(head_oid) {
        return Err(SafeSyncError::InvalidTargetOid(
            "head commit OID must be a 40- or 64-char hex SHA".to_owned(),
        ));
    }
    if !is_full_hex_oid(target_oid) {
        return Err(SafeSyncError::InvalidTargetOid(
            "target commit OID must be a 40- or 64-char hex SHA".to_owned(),
        ));
    }
    let runner = hardened_sync_git(git, None);
    let out = runner
        .run(
            OP,
            repo_root,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                head_oid,
                target_oid,
            ],
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &out).map_err(|err| SafeSyncError::GitFailed(err.detail))?;

    if out.exit_code == Some(129) {
        return Ok(MergeTreeDryRun::UnsupportedGitVersion);
    }
    if out.exit_code == Some(1) {
        return Ok(MergeTreeDryRun::Conflict {
            detail: "git merge-tree dry-run detected conflicts".to_owned(),
        });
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
    if !is_full_hex_oid(&tree_oid) {
        return Err(SafeSyncError::GitFailed(
            "git merge-tree --write-tree returned an invalid tree OID".to_owned(),
        ));
    }

    let target_tree_spec = format!("{target_oid}^{{tree}}");
    let target_tree_out = runner
        .run(
            OP,
            repo_root,
            &["rev-parse", "--verify", &target_tree_spec],
            GitOptions::default(),
        )
        .await
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    complete(OP, repo_root, &target_tree_out)
        .map_err(|err| SafeSyncError::GitFailed(err.detail))?;
    let target_tree_oid = target_tree_out.stdout.trim().to_owned();
    if !is_full_hex_oid(&target_tree_oid) {
        return Err(SafeSyncError::GitFailed(
            "git rev-parse target tree returned an invalid tree OID".to_owned(),
        ));
    }

    let matches_target_tree = tree_oid == target_tree_oid;
    Ok(MergeTreeDryRun::Clean {
        tree_oid,
        target_tree_oid,
        matches_target_tree,
    })
}

async fn run_probe(
    runner: &Git,
    repo_root: &Path,
    args: &[&str],
) -> Result<super::git::GitOutput, String> {
    let out = runner
        .run(
            OP,
            repo_root,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|err| err.detail)?;
    complete(OP, repo_root, &out).map_err(|err| err.detail)?;
    Ok(out)
}

/// Read the latest HEAD reflog subject (`%gs`) for provenance verification in tests.
#[cfg(test)]
async fn read_head_reflog_action(
    git: &Git,
    repo_root: &Path,
) -> Result<Option<String>, SafeSyncError> {
    let runner = hardened_sync_git(git, None);
    let out = run_probe(
        &runner,
        repo_root,
        &["log", "-g", "-1", "--format=%gs", "HEAD"],
    )
    .await
    .map_err(SafeSyncError::GitFailed)?;
    let subject = out.stdout.trim();
    Ok((out.success() && !subject.is_empty()).then(|| subject.to_owned()))
}

async fn read_attached_branch_ref(
    runner: &Git,
    repo_root: &Path,
) -> Result<Option<String>, String> {
    let out = run_probe(runner, repo_root, &["symbolic-ref", "--quiet", "HEAD"]).await?;
    let branch_ref = out.stdout.trim();
    Ok((out.success() && !branch_ref.is_empty()).then(|| branch_ref.to_owned()))
}

async fn ensure_same_branch(
    runner: &Git,
    repo_root: &Path,
    expected: &str,
    changed_detail: &str,
) -> Option<SafeSyncOutcome> {
    match read_attached_branch_ref(runner, repo_root).await {
        Ok(Some(current)) if current == expected => None,
        Ok(None) => Some(SafeSyncOutcome::RejectedDetachedHead),
        Ok(Some(_)) => Some(SafeSyncOutcome::Failed {
            detail: changed_detail.to_owned(),
        }),
        Err(detail) => Some(SafeSyncOutcome::Failed { detail }),
    }
}

/// Execute a fully gated, non-destructive fast-forward sync against `@{u}`.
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

    let runner = hardened_sync_git(git, Some(provenance));
    let initial_branch = match read_attached_branch_ref(&runner, repo_root).await {
        Ok(Some(branch_ref)) => branch_ref,
        Ok(None) => return SafeSyncOutcome::RejectedDetachedHead,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    if has_in_progress_git_operation(git_dir) {
        return SafeSyncOutcome::RejectedDirty;
    }
    if let Some(outcome) = ensure_clean_worktree(&runner, repo_root).await {
        return outcome;
    }

    let upstream_out = match run_probe(
        &runner,
        repo_root,
        &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
    )
    .await
    {
        Ok(out) => out,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    if !upstream_out.success() || upstream_out.stdout.trim().is_empty() {
        return SafeSyncOutcome::RejectedNoUpstream;
    }

    if fetch_upstream
        && let Err(err) = runner
            .run(
                OP,
                repo_root,
                &["fetch", "--prune", "--no-recurse-submodules"],
                GitOptions {
                    stall: Some(WORKTREE_BASE_FETCH_STALL),
                    fallback_detail: Some("git fetch --prune failed"),
                    ..Default::default()
                },
            )
            .await
    {
        return SafeSyncOutcome::Failed { detail: err.detail };
    }

    if let Some(outcome) = ensure_same_branch(
        &runner,
        repo_root,
        &initial_branch,
        "HEAD branch changed during safe sync; aborting without merge",
    )
    .await
    {
        return outcome;
    }

    let local_oid = match resolve_commit_oid(&runner, repo_root, "HEAD^{commit}").await {
        Ok(oid) => oid,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    let target_oid = match resolve_commit_oid(&runner, repo_root, "@{u}^{commit}").await {
        Ok(oid) => oid,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    if local_oid == target_oid {
        return SafeSyncOutcome::UpToDate {
            head_oid: local_oid,
        };
    }

    let ancestor = match run_probe(
        &runner,
        repo_root,
        &["merge-base", "--is-ancestor", &local_oid, &target_oid],
    )
    .await
    {
        Ok(out) => out,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    if ancestor.exit_code == Some(1) {
        let ahead = match run_probe(
            &runner,
            repo_root,
            &["merge-base", "--is-ancestor", &target_oid, &local_oid],
        )
        .await
        {
            Ok(out) => out,
            Err(detail) => return SafeSyncOutcome::Failed { detail },
        };
        if ahead.success() {
            return SafeSyncOutcome::AheadOfTarget {
                local_oid,
                target_oid,
            };
        }
        if ahead.exit_code == Some(1) {
            return SafeSyncOutcome::RejectedNonFastForward {
                local_oid,
                target_oid,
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

    let dry_run_tree_oid = match dry_run_merge_tree(git, repo_root, &local_oid, &target_oid).await {
        Ok(MergeTreeDryRun::Clean {
            tree_oid,
            target_tree_oid,
            matches_target_tree,
        }) => {
            if !matches_target_tree {
                return SafeSyncOutcome::RejectedMergeTreeMismatch {
                    expected_tree_oid: target_tree_oid,
                    actual_tree_oid: tree_oid,
                };
            }
            Some(tree_oid)
        }
        Ok(MergeTreeDryRun::Conflict { .. }) => {
            return SafeSyncOutcome::RejectedNonFastForward {
                local_oid,
                target_oid,
            };
        }
        Ok(MergeTreeDryRun::UnsupportedGitVersion) => None,
        Err(err) => {
            return SafeSyncOutcome::Failed {
                detail: err.to_string(),
            };
        }
    };

    if let Some(outcome) = ensure_same_branch(
        &runner,
        repo_root,
        &initial_branch,
        "HEAD branch changed before merge; aborting",
    )
    .await
    {
        return outcome;
    }
    match resolve_commit_oid(&runner, repo_root, "HEAD^{commit}").await {
        Ok(current_oid) if current_oid == local_oid => {}
        Ok(_) => {
            return SafeSyncOutcome::Failed {
                detail: "HEAD moved before merge; aborting".to_owned(),
            };
        }
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    }
    if let Some(outcome) = ensure_clean_worktree(&runner, repo_root).await {
        return outcome;
    }

    if let Err(err) = runner
        .run(
            OP,
            repo_root,
            &[
                "merge",
                "--ff-only",
                "--no-squash",
                "--no-autostash",
                "--no-overwrite-ignore",
                "--quiet",
                "@{u}",
            ],
            GitOptions {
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

    if let Some(outcome) = ensure_same_branch(
        &runner,
        repo_root,
        &initial_branch,
        "HEAD branch changed during merge",
    )
    .await
    {
        return outcome;
    }
    let new_oid = match resolve_commit_oid(&runner, repo_root, "HEAD^{commit}").await {
        Ok(oid) => oid,
        Err(detail) => return SafeSyncOutcome::Failed { detail },
    };
    if new_oid != target_oid {
        return SafeSyncOutcome::Failed {
            detail: format!(
                "fast-forward post-check failed: expected HEAD {target_oid}, got {new_oid}"
            ),
        };
    }
    SafeSyncOutcome::FastForwarded {
        old_oid: local_oid,
        new_oid,
        dry_run_tree_oid,
        reflog_action: provenance.as_str().to_owned(),
    }
}

async fn ensure_clean_worktree(runner: &Git, repo_root: &Path) -> Option<SafeSyncOutcome> {
    let status = match runner
        .run(
            OP,
            repo_root,
            &[
                "-c",
                "status.showUntrackedFiles=normal",
                "status",
                "--porcelain",
            ],
            GitOptions::default(),
        )
        .await
    {
        Ok(out) => out,
        Err(err) => return Some(SafeSyncOutcome::Failed { detail: err.detail }),
    };
    if let Err(err) = complete(OP, repo_root, &status) {
        return Some(SafeSyncOutcome::Failed { detail: err.detail });
    }
    (!status.stdout.trim().is_empty()).then_some(SafeSyncOutcome::RejectedDirty)
}

async fn resolve_commit_oid(runner: &Git, repo_root: &Path, rev: &str) -> Result<String, String> {
    let out = runner
        .run(
            OP,
            repo_root,
            &["rev-parse", "--verify", rev],
            GitOptions::default(),
        )
        .await
        .map_err(|err| err.detail)?;
    complete(OP, repo_root, &out).map_err(|err| err.detail)?;
    let oid = out.stdout.trim().to_owned();
    if !is_full_hex_oid(&oid) {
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
    fn config_audit_rejects_unsafe_overrides_and_tracks_local_scope_presence() {
        let empty = audit_git_config_null_output(b"global\0user.name\nTest\0");
        assert!(!empty.saw_local_config);

        let payload = b"global\0core.sshcommand\nssh -i ~/.ssh/id\0\
            local\0core.repositoryformatversion\n0\0\
            local\0core.fsmonitor\n./evil.sh\0\
            local\0core.hookspath\n.githooks\0\
            worktree\0core.sshcommand\nsh -c evil\0\
            local\0credential.helper\n\0\
            local\0credential.https://user:hunter2@example.com.helper\n!evil\0\
            local\0merge.custom.driver\nevil %A\0\
            local\0gpg.program\n./evil-gpg\0\
            local\0core.fsmonitor\nfalse\0\
            local\0core.hookspath\n/dev/null\0";
        let report = audit_git_config_null_output(payload);
        assert!(report.saw_local_config);
        let keys: Vec<&str> = report.violations.iter().map(|v| v.key.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "core.fsmonitor",
                "core.hookspath",
                "core.sshcommand",
                "credential.helper",
                "credential.<redacted>.helper",
                "merge.custom.driver",
                "gpg.program",
            ]
        );
        assert!(
            !keys.iter().any(|k| k.contains("hunter2")),
            "credential URL must be redacted from violation key"
        );
    }

    #[tokio::test]
    async fn safe_sync_fails_closed_when_local_config_is_hidden_by_ownership_check() {
        let tmp = tempfile::tempdir().unwrap();
        let (_remote, clone, _pusher) = make_remote_clone_and_pusher(tmp.path());
        let err = audit_repo_git_config_inner(
            &Git::default(),
            &clone,
            &[("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1")],
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, SafeSyncError::GitFailed(_)),
            "untrusted ownership must fail closed, got {err:?}"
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
            ("core.askPass", "./evil-askpass"),
            ("remote.origin.uploadpack", "./evil-uploadpack"),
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

        let provenance = ReflogProvenance::for_automated_pull("auto-pull").unwrap();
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
                    Some(git_cmd(&clone, &["rev-parse", "HEAD^{tree}"]))
                );
                assert_eq!(reflog_action, "goat2-safe-sync:auto-pull");
            }
            other => panic!("expected FastForwarded, got {other:?}"),
        }
        let reflog = read_head_reflog_action(&git, &clone)
            .await
            .unwrap()
            .unwrap();
        assert!(
            reflog.starts_with("goat2-safe-sync:auto-pull"),
            "unexpected reflog entry: {reflog}"
        );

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
            }
        );
        assert_eq!(git_cmd(&clone, &["rev-parse", "HEAD"]), local2);
        assert_eq!(
            std::fs::read_to_string(clone.join("README.md")).unwrap(),
            "local-conflict\n"
        );
    }
}
