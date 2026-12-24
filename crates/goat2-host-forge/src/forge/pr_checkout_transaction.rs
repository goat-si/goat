//! Temporary fetch refs and compensating actions for PR checkout.
use super::*;

pub(super) async fn verify_released_worktree(
    git: &Git,
    cwd: &Path,
    path: &Path,
    branch: &str,
) -> Result<(), ForgeHostError> {
    let rows = list_worktrees(git, "prCheckout.verifyReleased", cwd)
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    let ready = rows.iter().any(|row| {
        crate::worktree::directory::same_real_path(&row.path, path)
            && row.branch.as_deref() == Some(branch)
            && row.locked.is_none()
            && !row.prunable
    });
    if !ready {
        return Err(ForgeHostError::Precondition(
            "The created worktree could not be verified as ready.".into(),
        ));
    }
    Ok(())
}

type TemporaryRefState = std::sync::Arc<std::sync::Mutex<Vec<(String, Option<String>)>>>;
type WorktreeAccess = std::sync::Arc<dyn Fn(&Path) -> bool + Send + Sync>;

pub(super) struct StagedHeads {
    pub target: String,
    pub upstream: String,
    pub plan: UpstreamPlan,
    cleanup: std::sync::Arc<TemporaryRefs>,
}

struct TemporaryRefs {
    git: Git,
    cwd: PathBuf,
    refs: TemporaryRefState,
    armed: std::sync::atomic::AtomicBool,
}

impl Drop for TemporaryRefs {
    fn drop(&mut self) {
        if !self.armed.load(std::sync::atomic::Ordering::Relaxed) {
            return;
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let git = self.git.clone();
            let cwd = self.cwd.clone();
            let refs = self.refs.clone();
            handle.spawn(async move {
                let refs = refs
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .clone();
                let _ = remove_temporary_refs(&git, &cwd, &refs).await;
            });
        }
    }
}

fn partial(message: impl Into<String>, recovery: Vec<String>) -> ForgeHostError {
    ForgeHostError::Partial {
        message: message.into(),
        recovery,
    }
}

async fn run_git(git: &Git, cwd: &Path, args: &[&str]) -> Result<String, ForgeHostError> {
    git.stdout("prCheckout.transaction", cwd, args)
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))
}

/// Adds a key that must not exist yet, waiting out another git's config lock.
async fn add_config(git: &Git, cwd: &Path, key: &str, value: &str) -> Result<(), ForgeHostError> {
    crate::forge::git_actions::git_config::write(
        git,
        "prCheckout.transaction",
        cwd,
        &["config", "--add", key, value],
        GitOptions::default,
        || async {
            matches!(
                optional_output(git, cwd, &["config", "--get-all", key]).await,
                Ok(None)
            )
        },
    )
    .await
    .map(|_| ())
    .map_err(|e| ForgeHostError::Failed(e.to_string()))
}

/// How often `key` holds exactly `value`. `None`: the config could not be read.
async fn owned_values(git: &Git, cwd: &Path, key: &str, value: &str) -> Option<usize> {
    let values = optional_output(git, cwd, &["config", "--null", "--get-all", key])
        .await
        .ok()?
        .unwrap_or_default();
    Some(values.split('\0').filter(|entry| *entry == value).count())
}

pub(super) async fn optional_output(
    git: &Git,
    cwd: &Path,
    args: &[&str],
) -> Result<Option<String>, ForgeHostError> {
    let out = git
        .run(
            "prCheckout.transactionRead",
            cwd,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                ..Default::default()
            },
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    crate::worktree::git::complete("prCheckout.transactionRead", cwd, &out)
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    match out.exit_code {
        Some(0) => Ok(Some(out.stdout)),
        Some(1) => Ok(None),
        _ => Err(ForgeHostError::Failed(
            "Could not inspect Git state during checkout recovery.".into(),
        )),
    }
}

pub(super) async fn ref_oid(
    git: &Git,
    cwd: &Path,
    reference: &str,
) -> Result<Option<String>, ForgeHostError> {
    Ok(
        optional_output(git, cwd, &["rev-parse", "--verify", "--quiet", reference])
            .await?
            .map(|s| s.trim().to_owned()),
    )
}

async fn unset_owned_value(git: &Git, cwd: &Path, key: &str, value: &str) -> bool {
    match owned_values(git, cwd, key, value).await {
        Some(0) => return true,
        Some(1) => {}
        _ => return false,
    }
    crate::forge::git_actions::git_config::write(
        git,
        "prCheckout.transaction",
        cwd,
        &["config", "--fixed-value", "--unset-all", key, value],
        GitOptions::default,
        || async { owned_values(git, cwd, key, value).await == Some(1) },
    )
    .await
    .is_ok()
        // The process that held the lock may have removed it already.
        || owned_values(git, cwd, key, value).await == Some(0)
}

async fn remove_temporary_refs(
    git: &Git,
    cwd: &Path,
    refs: &[(String, Option<String>)],
) -> Result<(), ForgeHostError> {
    for (reference, expected) in refs {
        if let Some(old) = ref_oid(git, cwd, reference).await? {
            if expected.as_deref() != Some(old.as_str()) {
                return Err(ForgeHostError::Failed(
                    "A temporary checkout ref changed during cleanup.".into(),
                ));
            }
            run_git(git, cwd, &["update-ref", "-d", reference, &old]).await?;
        }
    }
    Ok(())
}

impl StagedHeads {
    pub async fn cleanup(&self, git: &Git, cwd: &Path) -> Result<(), ForgeHostError> {
        let refs = self
            .cleanup
            .refs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        remove_temporary_refs(git, cwd, &refs)
            .await
            .map_err(|_| {
                partial(
                    "PR checkout left temporary fetch refs.",
                    refs
                        .iter()
                        .map(|(r, _)| format!("Inspect temporary Git ref {r}; remove it only if it is still owned by this checkout."))
                        .collect(),
                )
            })?;
        self.cleanup
            .armed
            .store(false, std::sync::atomic::Ordering::Relaxed);
        Ok(())
    }
}

async fn fetch_ref(
    git: &Git,
    cwd: &Path,
    remote: &str,
    source: &str,
    dest: &str,
    cleanup: std::sync::Arc<TemporaryRefs>,
) -> Result<(), ForgeHostError> {
    let refspec = format!("+{source}:{dest}");
    git.run(
        "prCheckout.stage",
        cwd,
        &[
            "fetch",
            "--no-tags",
            "--no-write-fetch-head",
            "--refmap=",
            "--",
            remote,
            &refspec,
        ],
        GitOptions {
            env: NON_INTERACTIVE_ENV
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            timeout: Some(Duration::from_secs(180)),
            hold_until_exit: Some(cleanup),
            ..Default::default()
        },
    )
    .await
    .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    Ok(())
}

pub(super) async fn stage_heads(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
    existing_branch: Option<&str>,
) -> Result<StagedHeads, ForgeHostError> {
    let mut plan = plan_upstream(git, cwd, info).await?;
    if let Some(branch) = existing_branch {
        let key = format!("branch.{branch}.remote");
        plan.remote = run_git(git, cwd, &["config", "--get", &key]).await?;
        plan.create_url = None;
    }
    let primary = primary_remote(git, cwd).await?;
    let prefix = format!("refs/goat2/pr-checkout/{}", uuid::Uuid::new_v4().simple());
    let refs = [format!("{prefix}/head"), format!("{prefix}/upstream")];
    let ref_state = std::sync::Arc::new(std::sync::Mutex::new(
        refs.iter()
            .cloned()
            .map(|reference| (reference, None))
            .collect::<Vec<_>>(),
    ));
    let cleanup = std::sync::Arc::new(TemporaryRefs {
        git: git.clone(),
        cwd: cwd.to_path_buf(),
        refs: ref_state.clone(),
        armed: std::sync::atomic::AtomicBool::new(true),
    });
    let staged = async {
        // Claim fresh names with compare-and-swap before fetching; never overwrite a ref that
        // happened to exist already. The fetches may then update only refs this call owns.
        let seed = run_git(git, cwd, &["rev-parse", "--verify", "HEAD^{commit}"]).await?;
        for (index, reference) in refs.iter().enumerate() {
            run_git(git, cwd, &["update-ref", reference, &seed, ""]).await?;
            ref_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)[index]
                .1 = Some(seed.clone());
        }
        fetch_ref(
            git,
            cwd,
            &primary,
            &info.head_ref,
            &refs[0],
            cleanup.clone(),
        )
        .await?;
        let target = run_git(
            git,
            cwd,
            &["rev-parse", "--verify", &format!("{}^{{commit}}", refs[0])],
        )
        .await?;
        ref_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[0]
            .1 = Some(target.clone());
        let upstream_source = plan.create_url.as_deref().unwrap_or(&plan.remote);
        fetch_ref(
            git,
            cwd,
            upstream_source,
            &format!("refs/heads/{}", info.head_branch),
            &refs[1],
            cleanup.clone(),
        )
        .await?;
        let upstream = run_git(
            git,
            cwd,
            &["rev-parse", "--verify", &format!("{}^{{commit}}", refs[1])],
        )
        .await?;
        ref_state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)[1]
            .1 = Some(upstream.clone());
        if target != upstream {
            return Err(ForgeHostError::RetryablePrecondition(
                "The pull request head moved while checking out; try again.".into(),
            ));
        }
        if let Some(head) = &info.head_sha
            && (head.len() < 7
                || !head.bytes().all(|b| b.is_ascii_hexdigit())
                || !target
                    .to_ascii_lowercase()
                    .starts_with(&head.to_ascii_lowercase()))
        {
            return Err(ForgeHostError::Precondition(
                "The pull request head changed while it was being fetched; try again.".into(),
            ));
        }
        Ok((target, upstream))
    }
    .await;
    match staged {
        Ok((target, upstream)) => Ok(StagedHeads {
            target,
            upstream,
            plan,
            cleanup,
        }),
        Err(error) => {
            let state = ref_state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone();
            match remove_temporary_refs(git, cwd, &state).await {
                Ok(()) => {
                    cleanup.armed.store(false, std::sync::atomic::Ordering::Relaxed);
                    Err(error)
                }
                Err(_) => Err(partial(
                    "PR checkout failed and left temporary fetch refs.",
                    refs.iter().map(|r| format!("Inspect temporary Git ref {r}; remove it only if it is still owned by this checkout.")).collect(),
                )),
            }
        }
    }
}

#[derive(Default)]
pub(super) struct CheckoutUndo {
    pub original_branch: Option<String>,
    pub original_head: String,
    pub switched_to: Option<String>,
    pub created_branch: Option<(String, String)>,
    pub created_remote: Option<(String, String)>,
    pub tracking: Option<(String, Option<String>, String)>,
    pub created_worktree: Option<PathBuf>,
    pub branch_config: Vec<(String, String)>,
    pub branch_marker: Option<(String, String)>,
    pub advanced_existing: bool,
    pub lease: Option<std::sync::Arc<crate::worktree::lease::WorkspaceLease>>,
    pub allowed_worktree: Option<WorktreeAccess>,
    cleanup: Option<(Git, PathBuf)>,
}

impl Drop for CheckoutUndo {
    fn drop(&mut self) {
        let Some((git, cwd)) = self.cleanup.take() else {
            return;
        };
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let mut pending = Self {
                original_branch: self.original_branch.clone(),
                original_head: self.original_head.clone(),
                switched_to: self.switched_to.clone(),
                created_branch: self.created_branch.clone(),
                created_remote: self.created_remote.clone(),
                tracking: self.tracking.clone(),
                created_worktree: self.created_worktree.clone(),
                branch_config: self.branch_config.clone(),
                branch_marker: self.branch_marker.clone(),
                advanced_existing: self.advanced_existing,
                lease: self.lease.clone(),
                allowed_worktree: self.allowed_worktree.clone(),
                cleanup: None,
            };
            handle.spawn(async move {
                let _ = pending.rollback(&git, &cwd).await;
            });
        }
    }
}

impl CheckoutUndo {
    pub async fn capture(git: &Git, cwd: &Path) -> Result<Self, ForgeHostError> {
        let branch = optional_output(git, cwd, &["symbolic-ref", "--short", "--quiet", "HEAD"])
            .await?
            .map(|value| value.trim().to_owned());
        Ok(Self {
            original_branch: branch.filter(|value| !value.is_empty()),
            original_head: run_git(git, cwd, &["rev-parse", "--verify", "HEAD^{commit}"]).await?,
            switched_to: None,
            created_branch: None,
            created_remote: None,
            tracking: None,
            created_worktree: None,
            branch_config: Vec::new(),
            branch_marker: None,
            advanced_existing: false,
            lease: None,
            allowed_worktree: None,
            cleanup: Some((git.clone(), cwd.to_path_buf())),
        })
    }

    pub async fn rollback(&mut self, git: &Git, cwd: &Path) -> Vec<String> {
        let mut recovery = Vec::new();
        let mut can_remove_branch = true;
        if let Some(path) = &self.created_worktree {
            let path_text = path.to_string_lossy();
            let registered = list_worktrees(git, "prCheckout.rollbackWorktrees", cwd)
                .await
                .ok()
                .map(|rows| rows.iter().any(|row| row.path == *path));
            let allowed = self
                .allowed_worktree
                .as_ref()
                .is_none_or(|check| check(path));
            let removed = if !allowed {
                false
            } else if registered == Some(false) && !path.exists() {
                true
            } else if registered == Some(true) {
                let acquired = if self.lease.is_none() {
                    crate::worktree::lease::try_lease(path)
                } else {
                    None
                };
                if self.lease.is_some() || acquired.is_some() {
                    let clean = run_git(
                        git,
                        path,
                        &[
                            "status",
                            "--porcelain",
                            "--ignored",
                            "--untracked-files=all",
                        ],
                    )
                    .await
                    .is_ok_and(|status| status.is_empty());
                    clean
                        && run_git(git, cwd, &["worktree", "remove", "--", &path_text])
                            .await
                            .is_ok()
                } else {
                    false
                }
            } else {
                false
            };
            if !removed {
                can_remove_branch = false;
                recovery.push(format!(
                    "Inspect and remove the worktree at {} if safe.",
                    path.display()
                ));
            }
        }
        if let Some(switched) = &self.switched_to {
            let current =
                optional_output(git, cwd, &["symbolic-ref", "--short", "--quiet", "HEAD"])
                    .await
                    .map(|value| value.map(|text| text.trim().to_owned()).unwrap_or_default());
            let already_original = match &self.original_branch {
                Some(branch) => current.as_ref().is_ok_and(|current| current == branch),
                None => {
                    current.as_ref().is_ok_and(String::is_empty)
                        && run_git(git, cwd, &["rev-parse", "--verify", "HEAD^{commit}"])
                            .await
                            .ok()
                            .as_deref()
                            == Some(self.original_head.as_str())
                }
            };
            let restored = if already_original {
                true
            } else if current.as_ref().is_ok_and(|current| current == switched) {
                match &self.original_branch {
                    Some(branch) => {
                        run_git(git, cwd, &["switch", "--no-overwrite-ignore", "--", branch])
                            .await
                            .is_ok()
                    }
                    None => run_git(
                        git,
                        cwd,
                        &[
                            "switch",
                            "--no-overwrite-ignore",
                            "--detach",
                            &self.original_head,
                        ],
                    )
                    .await
                    .is_ok(),
                }
            } else {
                false
            };
            if !restored {
                can_remove_branch = false;
                recovery.push(format!("Inspect the checkout at {} and restore its previous branch or commit {} if safe.", cwd.display(), self.original_head));
            }
        }
        if let Some((branch, oid)) = &self.created_branch {
            let reference = format!("refs/heads/{branch}");
            let current = ref_oid(git, cwd, &reference).await;
            let no_checkout = list_worktrees(git, "prCheckout.rollbackWorktrees", cwd)
                .await
                .ok()
                .is_some_and(|rows| {
                    !rows
                        .iter()
                        .any(|row| row.branch.as_deref() == Some(branch.as_str()))
                });
            if matches!(&current, Ok(None)) {
                // A failed Git operation can leave the intended branch uncreated.
            } else if !can_remove_branch
                || !no_checkout
                || !matches!(&current, Ok(Some(current)) if current == oid)
                || run_git(git, cwd, &["update-ref", "-d", &reference, oid])
                    .await
                    .is_err()
            {
                can_remove_branch = false;
                recovery.push(format!(
                    "Inspect the created branch {branch}; remove it only if no work depends on it."
                ));
            }
        }
        if let Some((key, value)) = &self.branch_marker
            && can_remove_branch
            && !unset_owned_value(git, cwd, key, value).await
        {
            recovery.push(format!("Inspect the PR ownership marker {key}."));
        }
        if can_remove_branch {
            for (key, value) in &self.branch_config {
                if !unset_owned_value(git, cwd, key, value).await {
                    recovery.push(format!("Inspect the tracking configuration {key}."));
                }
            }
        }
        if let Some((reference, old, new)) = &self.tracking
            && can_remove_branch
        {
            let current = ref_oid(git, cwd, reference).await;
            let result = if current.as_ref().is_ok_and(|current| current == old) {
                Ok(String::new())
            } else if current
                .as_ref()
                .is_ok_and(|current| current.as_deref() == Some(new.as_str()))
            {
                match old {
                    Some(old) => run_git(git, cwd, &["update-ref", reference, old, new]).await,
                    None => run_git(git, cwd, &["update-ref", "-d", reference, new]).await,
                }
            } else {
                Err(ForgeHostError::Failed(
                    "Tracking ref changed during checkout recovery.".into(),
                ))
            };
            if result.is_err() {
                recovery.push(format!("Inspect the changed tracking ref {reference}."));
            }
        }
        if let Some((remote, url)) = &self.created_remote
            && can_remove_branch
        {
            let fetch = format!("+refs/heads/*:refs/remotes/{remote}/*");
            for (key, value) in [
                (format!("remote.{remote}.url"), url.as_str()),
                (format!("remote.{remote}.fetch"), fetch.as_str()),
            ] {
                if !unset_owned_value(git, cwd, &key, value).await {
                    recovery.push(format!(
                        "Inspect the created remote {remote} and remove it if safe."
                    ));
                }
            }
        }
        if !can_remove_branch {
            if let Some((reference, _, _)) = &self.tracking {
                recovery.push(format!(
                    "Inspect the tracking ref {reference} after resolving the worktree or branch."
                ));
            }
            if let Some((remote, _)) = &self.created_remote {
                recovery.push(format!(
                    "Inspect the created remote {remote} after resolving the worktree or branch."
                ));
            }
        }
        if self.advanced_existing {
            recovery.push(
                "An existing PR branch may have advanced; inspect its history before changing it."
                    .into(),
            );
        }
        self.cleanup = None;
        recovery
    }
}

pub(super) async fn branch_config_exists(
    git: &Git,
    cwd: &Path,
    branch: &str,
) -> Result<bool, ForgeHostError> {
    for suffix in ["remote", "merge", "goatPullRequest"] {
        let key = format!("branch.{branch}.{suffix}");
        if optional_output(git, cwd, &["config", "--get-all", &key])
            .await?
            .is_some()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) async fn mark_branch(
    git: &Git,
    cwd: &Path,
    branch: &str,
    info: &CheckoutInfo,
    undo: &mut CheckoutUndo,
) -> Result<(), ForgeHostError> {
    let key = format!("branch.{branch}.goatPullRequest");
    let value = pr_marker(info)?;
    if optional_output(git, cwd, &["config", "--get-all", &key])
        .await?
        .is_some()
    {
        return Err(ForgeHostError::Precondition(
            "The branch already has a PR ownership marker.".into(),
        ));
    }
    add_config(git, cwd, &key, &value).await?;
    undo.branch_marker = Some((key, value));
    Ok(())
}

pub(super) async fn apply_upstream(
    git: &Git,
    cwd: &Path,
    info: &CheckoutInfo,
    branch: &str,
    heads: &StagedHeads,
    new_branch: bool,
    undo: &mut CheckoutUndo,
) -> Result<(), ForgeHostError> {
    let remote = &heads.plan.remote;
    if let Some(url) = &heads.plan.create_url {
        if run_git(git, cwd, &["remote", "add", "--", remote, url])
            .await
            .is_err()
        {
            return Err(partial(
                "Could not confirm whether the fork remote was created.",
                vec![format!(
                    "Inspect remote {remote} and remove it only if it belongs to this checkout."
                )],
            ));
        }
        undo.created_remote = Some((remote.clone(), url.clone()));
    }
    let tracking = format!("refs/remotes/{remote}/{}", info.head_branch);
    let old = git
        .lenient(
            "prCheckout.tracking",
            cwd,
            &["rev-parse", "--verify", "--quiet", &tracking],
        )
        .await
        .map_err(|e| ForgeHostError::Failed(e.to_string()))?;
    let old = (!old.is_empty()).then_some(old);
    undo.tracking = Some((tracking.clone(), old.clone(), heads.upstream.clone()));
    run_git(
        git,
        cwd,
        &[
            "update-ref",
            &tracking,
            &heads.upstream,
            old.as_deref().unwrap_or(""),
        ],
    )
    .await?;
    if new_branch {
        let remote_key = format!("branch.{branch}.remote");
        let merge_key = format!("branch.{branch}.merge");
        for (key, value) in [
            (&remote_key, remote.as_str()),
            (&merge_key, &format!("refs/heads/{}", info.head_branch)),
        ] {
            if optional_output(git, cwd, &["config", "--get-all", key])
                .await?
                .is_some()
            {
                return Err(ForgeHostError::Precondition(
                    "Branch configuration appeared during checkout; try again.".into(),
                ));
            }
            add_config(git, cwd, key, value).await?;
            undo.branch_config.push((key.clone(), value.to_owned()));
        }
    }
    Ok(())
}

pub(super) async fn finish<T>(
    git: &Git,
    cwd: &Path,
    heads: &StagedHeads,
    undo: &mut CheckoutUndo,
    result: Result<T, ForgeHostError>,
) -> Result<T, ForgeHostError> {
    match result {
        Ok(value) => {
            undo.cleanup = None;
            match heads.cleanup(git, cwd).await {
                Ok(()) => {}
                Err(ForgeHostError::Partial { recovery, .. }) => {
                    return Err(partial(
                        "PR checkout completed, but temporary-ref cleanup failed; inspect the repository before retrying.",
                        recovery,
                    ));
                }
                Err(error) => return Err(error),
            }
            Ok(value)
        }
        Err(error) => {
            let mut recovery = undo.rollback(git, cwd).await;
            match heads.cleanup(git, cwd).await {
                Ok(()) => {}
                Err(ForgeHostError::Partial {
                    recovery: temporary_refs,
                    ..
                }) => recovery.extend(temporary_refs),
                Err(_) => {
                    recovery.push("Inspect and remove this checkout's temporary Git refs.".into())
                }
            }
            if recovery.is_empty() {
                Err(error)
            } else {
                if let ForgeHostError::Partial {
                    recovery: previous, ..
                } = error
                {
                    recovery.extend(previous);
                }
                Err(partial(
                    "PR checkout only partially completed; inspect the repository before retrying.",
                    recovery,
                ))
            }
        }
    }
}

#[cfg(all(test, unix))]
#[path = "pr_checkout_config_lock_tests.rs"]
mod config_lock_tests;
