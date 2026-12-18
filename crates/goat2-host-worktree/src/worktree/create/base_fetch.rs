//! Safe classification and bounded auto-fetching of unfetched worktree base refs and commit OIDs.

use std::sync::Arc;

use super::*;

/// Total wall-clock ceiling for bounded fetches so continuous progress cannot run forever.
pub(super) const WORKTREE_BASE_FETCH_TOTAL: Duration = Duration::from_secs(300);

/// Whether `name` is a full SHA-1 (40 hex) or SHA-256 (64 hex) commit OID.
pub fn looks_like_commit_oid(name: &str) -> bool {
    (name.len() == 40 || name.len() == 64) && name.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Strict branch-name allowlist for constructing fetch refspecs safely: rejects option flags,
/// force markers (`+`), refspec colons (`:`), wildcards (`*`), leading/trailing/empty path
/// segments, and `HEAD`.
pub fn is_safe_fetch_branch_name(name: &str) -> bool {
    !name.is_empty()
        && name != "HEAD"
        && !name.starts_with('-')
        && !name.starts_with('+')
        && !name.starts_with('/')
        && !name.ends_with('/')
        && !name.contains("//")
        && is_plain_branch_name(name)
}

/// Classify a caller-supplied `base_ref` into a safe remote fetch target (never a raw refspec).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SafeFetchTarget {
    /// A full 40- or 64-hex commit OID fetched from `remote_name`.
    CommitOid { remote_name: String, oid: String },
    /// A validated branch name fetched via explicit `+refs/heads/<b>:refs/remotes/<r>/<b>`.
    Branch {
        remote_name: String,
        branch_name: String,
        explicit_remote: bool,
    },
}

pub(crate) fn classify_fetch_target(base_ref: &str, remotes: &[String]) -> Option<SafeFetchTarget> {
    if base_ref.starts_with('-') || base_ref.starts_with('+') || base_ref.contains(':') {
        return None;
    }
    if looks_like_commit_oid(base_ref) {
        return primary_remote(remotes).map(|remote_name| SafeFetchTarget::CommitOid {
            remote_name,
            oid: base_ref.to_owned(),
        });
    }
    let longest = longest_first(remotes);
    if let Some(rest) = base_ref.strip_prefix("refs/remotes/") {
        let (remote_name, branch_name) = parse_remote_ref(rest, &longest)?;
        return is_safe_fetch_branch_name(&branch_name).then_some(SafeFetchTarget::Branch {
            remote_name,
            branch_name,
            explicit_remote: true,
        });
    }
    if let Some(branch_name) = base_ref.strip_prefix("refs/heads/") {
        return is_safe_fetch_branch_name(branch_name)
            .then(|| primary_remote(remotes))
            .flatten()
            .map(|remote_name| SafeFetchTarget::Branch {
                remote_name,
                branch_name: branch_name.to_owned(),
                explicit_remote: false,
            });
    }
    if base_ref.starts_with("refs/") {
        return None;
    }
    if let Some((remote_name, branch_name)) = parse_remote_ref(base_ref, &longest) {
        return is_safe_fetch_branch_name(&branch_name).then_some(SafeFetchTarget::Branch {
            remote_name,
            branch_name,
            explicit_remote: true,
        });
    }
    if is_safe_fetch_branch_name(base_ref) {
        return primary_remote(remotes).map(|remote_name| SafeFetchTarget::Branch {
            remote_name,
            branch_name: base_ref.to_owned(),
            explicit_remote: false,
        });
    }
    None
}

/// Whether `reference` already resolves locally to a commit object.
pub async fn has_local_commit(
    git: &Git,
    cwd: &Path,
    reference: &str,
) -> Result<bool, GitCommandError> {
    let resolved = git
        .lenient(
            OP,
            cwd,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{reference}^{{commit}}"),
            ],
        )
        .await?;
    Ok(!resolved.is_empty())
}

/// Result of resolving (and if needed, auto-fetching) a worktree base ref before `git worktree add`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedWorktreeBase {
    pub start_ref: String,
    pub base_ref_name: String,
    pub fetched: bool,
}

/// Run a bounded `git fetch` under the repository's fetch mutex with ref-lock and stall retries.
async fn run_bounded_fetch(
    git: &Git,
    cwd: &Path,
    args: &[&str],
    on_line: Option<LineSink<'_>>,
    stall: Duration,
) -> Result<crate::worktree::git::GitOutput, GitCommandError> {
    let mutex = fetch_mutex(crate::worktree::admin::key(git, cwd).await?);
    let mut held = Arc::new(match mutex.clone().try_lock_owned() {
        Ok(guard) => guard,
        Err(_) => {
            if let Some(sink) = on_line {
                sink("Waiting for another worktree fetch in this repository.");
            }
            mutex.clone().lock_owned().await
        }
    });
    let mut backoff = [50, 100].into_iter();
    let mut stalled = false;
    loop {
        let attempt = git
            .run(
                "worktree.fetchBase",
                cwd,
                args,
                GitOptions {
                    env: NON_INTERACTIVE_ENV
                        .into_iter()
                        .chain([("LANGUAGE", "C")])
                        .map(|(k, v)| (k.to_string(), v.to_string()))
                        .collect(),
                    allow_non_zero_exit: true,
                    stall: Some(stall),
                    timeout: Some(WORKTREE_BASE_FETCH_TOTAL),
                    on_line,
                    hold_until_exit: Some(held.clone()),
                    ..Default::default()
                },
            )
            .await;
        match attempt {
            Ok(out) if !out.success() && is_ref_lock_failure(&out.stderr) => {
                let Some(ms) = backoff.next() else {
                    return Ok(out);
                };
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            Ok(out) => return Ok(out),
            Err(mut e) if e.reason == GitFailureReason::Stalled => {
                if stalled {
                    e.detail
                        .push_str(" It had already stalled once and was retried.");
                    return Err(e);
                }
                stalled = true;
                drop(held);
                held = Arc::new(mutex.clone().lock_owned().await);
                let removed = remove_stale_temporary_packs(git, cwd, stall).await;
                tracing::warn!(target: "goat2_host_worktree::worktree::create", cwd = %cwd.display(), removed, "worktree base fetch stalled; retrying once");
                if let Some(sink) = on_line {
                    let packs = match removed {
                        0 => String::new(),
                        1 => " after removing 1 abandoned temporary pack file".into(),
                        n => format!(" after removing {n} abandoned temporary pack files"),
                    };
                    sink(&format!("{} Retrying once{packs}.", e.detail));
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// Ensure `base_ref` resolves to a local commit before `git worktree add`, performing a bounded
/// best-effort fetch from `origin` (or the ref's named / primary remote) when it is not yet local.
///
/// Only validated commit OIDs and safe branch names are fetched; caller-supplied refspecs (`:`,
/// `+`, `*`) are never forwarded to `git fetch`.
pub async fn ensure_worktree_base_commit(
    git: &Git,
    cwd: &Path,
    base_ref: &str,
    allow_cached_tracking: bool,
    on_line: Option<LineSink<'_>>,
) -> Result<Option<ResolvedWorktreeBase>, GitCommandError> {
    refuse_option_like_ref(OP, cwd, Some(base_ref))?;
    if has_local_commit(git, cwd, base_ref).await? {
        return Ok(Some(ResolvedWorktreeBase {
            start_ref: base_ref.to_owned(),
            base_ref_name: base_ref.to_owned(),
            fetched: false,
        }));
    }
    let remotes = remote_names(git, cwd).await?;
    let Some(target) = classify_fetch_target(base_ref, &remotes) else {
        return Ok(None);
    };
    match target {
        SafeFetchTarget::Branch {
            remote_name,
            branch_name,
            explicit_remote,
        } => {
            if allow_cached_tracking && !explicit_remote {
                let tracking = format!("refs/remotes/{remote_name}/{branch_name}");
                if has_local_commit(git, cwd, &tracking).await? {
                    return Ok(Some(ResolvedWorktreeBase {
                        start_ref: tracking.clone(),
                        base_ref_name: tracking,
                        fetched: false,
                    }));
                }
            }
            if let Some(sink) = on_line {
                sink(&format!("Fetching {base_ref} from {remote_name}."));
            }
            let remote = RemoteBranch {
                remote_name,
                branch_name,
            };
            Ok(fetch_worktree_base_commit(git, cwd, &remote, on_line)
                .await?
                .map(|fetched| ResolvedWorktreeBase {
                    start_ref: fetched.commit_sha,
                    base_ref_name: format!("refs/remotes/{}", fetched.remote_ref_name),
                    fetched: true,
                }))
        }
        SafeFetchTarget::CommitOid { remote_name, oid } => {
            if let Some(sink) = on_line {
                sink(&format!("Fetching {oid} from {remote_name}."));
            }
            // Only a validated 40/64-char hex OID reaches git fetch here — never an arbitrary refspec.
            let direct = run_bounded_fetch(
                git,
                cwd,
                &[
                    "fetch",
                    "--progress",
                    "--no-tags",
                    "--",
                    remote_name.as_str(),
                    oid.as_str(),
                ],
                on_line,
                WORKTREE_BASE_FETCH_STALL,
            )
            .await?;
            if direct.success() && has_local_commit(git, cwd, &oid).await? {
                return Ok(Some(ResolvedWorktreeBase {
                    start_ref: oid.clone(),
                    base_ref_name: oid,
                    fetched: true,
                }));
            }
            // Fallback when the remote rejects direct SHA fetch (`allowAnySHA1InWant` off).
            if let Some(sink) = on_line {
                sink(&format!(
                    "Fetching updates from {remote_name} to resolve {oid}."
                ));
            }
            let fallback_args = [
                "fetch",
                "--progress",
                "--no-tags",
                "--",
                remote_name.as_str(),
            ];
            let fallback =
                run_bounded_fetch(git, cwd, &fallback_args, on_line, WORKTREE_BASE_FETCH_STALL)
                    .await?;
            if !fallback.success() {
                let detail = crate::worktree::git::stderr_summary(&fallback.stderr)
                    .unwrap_or_else(|| format!("git fetch {remote_name} failed"));
                return Err(GitCommandError {
                    operation: "worktree.fetchBase",
                    command: format!("git {}", fallback_args.join(" ")),
                    cwd: cwd.to_path_buf(),
                    detail,
                    reason: GitFailureReason::NonZeroExit,
                    exit_code: fallback.exit_code,
                });
            }
            if has_local_commit(git, cwd, &oid).await? {
                return Ok(Some(ResolvedWorktreeBase {
                    start_ref: oid.clone(),
                    base_ref_name: oid,
                    fetched: true,
                }));
            }
            Ok(None)
        }
    }
}
