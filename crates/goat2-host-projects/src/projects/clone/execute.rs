//! Admitting a clone and running it: the permit, the SSH attempt and its HTTPS retry, staging and
//! publish.

use std::path::{Path, PathBuf};

use goat2_contracts::{
    ProjectCloneFailureReason, ProjectCloneInput, ProjectCloneResult, ProjectText,
    SourceControlCloneProtocol,
};

use super::destination::{
    ClaimEntry, NEXT_PERMIT, claimed, conflicts, in_progress, normalize_destination,
};
use super::process::{GitProcess, run_clone};
use super::{
    Claim, CloneEffect, CloneError, CloneOptions, ClonePathPolicy, ClonePermit, CloneProtocol,
    PinnedFolder, check_destination, clone_url_for_protocol, clone_url_protocol, redact_remote_url,
    redact_url_credentials, validate_ws_clone_destination_with_policy_struct,
};

/// Admit a clone without any side effect (P5-M admits before it answers with an operation handle): the
/// destination is resolved and checked read-only, the URL is required, and the destination is claimed in this host.
/// Every error is `CloneEffect::None`. A second admission for the same destination while a permit holds it is refused.
pub(in crate::projects) fn admit_clone(
    input: &ProjectCloneInput,
    home: Option<&Path>,
) -> Result<ClonePermit, CloneError> {
    let destination = normalize_destination(input.destination_path.as_str(), home)?;
    check_destination(&destination)?;
    let remote_url = input
        .remote_url
        .as_ref()
        .map(|u| u.as_str().trim().to_owned())
        .filter(|u| !u.is_empty());
    let remote_url = match remote_url {
        Some(url) => super::remote_url::operational_url(&url),
        None if input.provider.is_some() && input.repository.is_some() => {
            return Err(CloneError::new(
                "Looking up a repository by provider and name needs the forge module, which is not in this build yet; pass its clone URL instead.",
            ));
        }
        None => {
            return Err(
                CloneError::new("Enter a repository path or clone URL before cloning.")
                    .with_reason(ProjectCloneFailureReason::InvalidUrl),
            );
        }
    };
    let id = NEXT_PERMIT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        let mut claims = claimed();
        if conflicts(&claims, None, &destination) {
            return Err(in_progress(&destination));
        }
        claims.insert(
            id,
            ClaimEntry {
                path: destination.clone(),
                running: None,
            },
        );
    }
    let claim = std::sync::Arc::new(Claim(id));
    let explicit_ssh = matches!(input.protocol, Some(SourceControlCloneProtocol::Ssh));
    let https_fallback = (!explicit_ssh
        && clone_url_protocol(&remote_url) == Some(CloneProtocol::Ssh))
    .then(|| clone_url_for_protocol(&remote_url, CloneProtocol::Https))
    .flatten();
    Ok(ClonePermit {
        destination,
        claim,
        remote_url,
        https_fallback,
        policy: None,
    })
}

/// Admit a clone bound to a [`ClonePathPolicy`]: at execution time the allowed root is pinned
/// first and each relative path component is created/opened beneath it with `O_NOFOLLOW`, verified
/// by handle, and checked against the hard denylist on the pinned realpath.
pub fn admit_clone_with_policy(
    input: &ProjectCloneInput,
    policy: ClonePathPolicy,
) -> Result<ClonePermit, CloneError> {
    let dest =
        validate_ws_clone_destination_with_policy_struct(input.destination_path.as_str(), &policy)?;
    let normalized_input = ProjectCloneInput {
        destination_path: ProjectText::parse(&dest.to_string_lossy())
            .map_err(|_| CloneError::new("Invalid destination."))?,
        ..input.clone()
    };
    let mut permit = admit_clone(&normalized_input, policy.home.as_deref())?;
    permit.policy = Some(policy);
    Ok(permit)
}

/// Run an admitted clone (v1 cloneRepository, SourceControlRepositoryService.ts:450-483). The destination is checked
/// again first (it may have changed since admission): a refusal there is `CloneEffect::None`. After that the parent
/// folder is made and git runs, so any failure is `CloneEffect::Unknown`; the destination is never deleted (v1
/// `discardClone` is separate). An SSH URL that git refuses (authentication or host key) is tried once over HTTPS,
/// unless SSH was asked for (v1 httpsFallbackUrl, :175-184).
pub async fn execute_admitted_clone(
    permit: ClonePermit,
    options: CloneOptions,
) -> Result<ProjectCloneResult, CloneError> {
    execute_admitted_clone_with_cancel(permit, options, None)
        .await
        .map(|(result, _)| result)
        .map_err(|(error, _)| error)
}

/// Completed staged clone awaiting atomic publish into its destination (MCP path).
pub struct StagedCloneResult {
    pub result: ProjectCloneResult,
    pub staged: Option<crate::projects::clone_cleanup::StagedCloneHandle>,
    pub claim: std::sync::Arc<Claim>,
}

/// Run an admitted clone inside its private sibling staging directory WITHOUT publishing it yet,
/// returning the pinned staging handle and claim so MCP callers can run post-clone checks (run
/// liveness fence, title validation, idempotency key, project conflict pre-check) BEFORE the
/// clone ever touches the user-visible destination.
pub async fn execute_admitted_clone_staged(
    permit: ClonePermit,
    options: CloneOptions,
) -> Result<
    StagedCloneResult,
    (
        CloneError,
        Option<crate::projects::clone_cleanup::StagedCloneHandle>,
        std::sync::Arc<Claim>,
    ),
> {
    let claim = permit.claim.clone();
    let mut created = false;
    let mut cancel = None;
    let mut staged_handle = None;
    match execute_clone_inner(
        permit,
        options,
        &mut cancel,
        &mut created,
        &mut staged_handle,
        false,
    )
    .await
    {
        Ok(result) => Ok(StagedCloneResult {
            result,
            staged: staged_handle,
            claim,
        }),
        Err(error) => Err((error, staged_handle, claim)),
    }
}

pub async fn execute_admitted_clone_with_cancel(
    permit: ClonePermit,
    options: CloneOptions,
    mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
) -> Result<(ProjectCloneResult, bool), (CloneError, bool)> {
    let policy = permit.policy.clone();
    let claim = permit.claim.clone();
    let mut created = false;
    let mut staged_handle = None;
    let result = execute_clone_inner(
        permit,
        options,
        &mut cancel,
        &mut created,
        &mut staged_handle,
        true,
    )
    .await;
    if result.is_err()
        && let Some(handle) = staged_handle
        && let Some(policy) = policy
    {
        let _ = tokio::task::spawn_blocking(move || {
            let _claim = claim;
            handle.discard(&policy)
        })
        .await;
    }
    result
        .map(|result| (result, created))
        .map_err(|error| (error, created))
}

pub async fn execute_ws_clone_with_cleanup(
    mut permit: ClonePermit,
    options: CloneOptions,
    cancel: tokio::sync::watch::Receiver<bool>,
    roots: Vec<PathBuf>,
    data: PathBuf,
    named: PathBuf,
) -> Result<(ProjectCloneResult, bool), (CloneError, bool)> {
    let policy = permit.policy.clone().unwrap_or_else(|| {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(PathBuf::from);
        let worktrees = crate::worktree::directory::managed_worktrees_directories(
            "",
            &[],
            &data.join("worktrees"),
            home.as_deref(),
        );
        ClonePathPolicy::new(home, roots.clone(), data.clone(), named.clone(), worktrees)
    });
    permit.policy = Some(policy.clone());
    let claim = permit.claim.clone();
    let mut created = false;
    let mut cancel_opt = Some(cancel);
    let mut staged_handle = None;
    let mut result = execute_clone_inner(
        permit,
        options,
        &mut cancel_opt,
        &mut created,
        &mut staged_handle,
        true,
    )
    .await
    .map(|r| (r, created))
    .map_err(|e| (e, created));
    if let Err((error, _)) = &mut result
        && error.effect != CloneEffect::None
        && let Some(handle) = staged_handle
        && !handle.is_published()
    {
        #[cfg(test)]
        crate::projects::clone_race_tests::pause_at(handle.dest_display_path(), "before_cleanup");
        let cleanup = tokio::task::spawn_blocking(move || {
            let _claim = claim;
            handle.discard(&policy)
        })
        .await;
        match cleanup {
            Ok(Ok(())) => {}
            Ok(Err(cleanup_err)) => {
                let redacted_notice = redact_url_credentials(
                    cleanup_err
                        .leftover_notice
                        .as_deref()
                        .unwrap_or(&cleanup_err.detail),
                );
                tracing::warn!(target: "goat2_host_projects::projects::clone", detail = %redacted_notice, "Could not clean up partial clone staging directory");
                error.detail = crate::projects::clone_cleanup::format_error_with_leftover(
                    &error.detail,
                    &redacted_notice,
                    goat2_contracts::PROJECT_CLONE_ERROR_MAX_LENGTH,
                );
                error.leftover_notice = Some(redacted_notice);
            }
            Err(_) => {
                tracing::warn!(target: "goat2_host_projects::projects::clone", "Could not clean up partial clone staging directory");
            }
        }
    }
    result
}

async fn execute_clone_inner(
    permit: ClonePermit,
    options: CloneOptions,
    cancel: &mut Option<tokio::sync::watch::Receiver<bool>>,
    created: &mut bool,
    staged_handle: &mut Option<crate::projects::clone_cleanup::StagedCloneHandle>,
    auto_publish: bool,
) -> Result<ProjectCloneResult, CloneError> {
    let ClonePermit {
        mut destination,
        claim,
        remote_url,
        https_fallback,
        policy,
    } = permit;
    #[cfg(test)]
    crate::projects::clone_race_tests::pause_at(&destination, "before_create");
    let folder = {
        // Under the claims lock: recheck against the other claims as the disk is now, and prepare
        // the pinned folder. When a `ClonePathPolicy` is present (all WS and MCP clones), pin the
        // allowed root first, walk/create parent components with `openat(O_NOFOLLOW | O_DIRECTORY)`
        // + `mkdirat`, verify the destination leaf is absent or an empty real directory, and create
        // a private sibling staging directory (`.goat-clone-staging-<uuid>`, mode `0o700`) so `git`
        // never runs inside the user-visible destination.
        let mut claims = claimed();
        if conflicts(&claims, Some(claim.0), &destination) {
            return Err(in_progress(&destination));
        }
        let (folder, running, effect, pending_staged) = if let Some(policy) = &policy {
            let pinned =
                crate::projects::clone_policy::open_pinned_destination(&destination, policy)?;
            *created = pinned.created;
            destination = pinned.real_path;
            (
                pinned.folder,
                pinned.id,
                CloneEffect::Unknown,
                Some(pinned.staged),
            )
        } else {
            let existed = check_destination(&destination)?;
            if !existed {
                let parent = destination
                    .parent()
                    .ok_or_else(|| CloneError::new("Choose a destination path before cloning."))?;
                std::fs::create_dir_all(parent).map_err(|e| CloneError::unknown(e.to_string()))?;
                std::fs::create_dir(&destination)
                    .map_err(|e| CloneError::unknown(e.to_string()))?;
                *created = true;
            }
            let effect = if existed {
                CloneEffect::None
            } else {
                CloneEffect::Unknown
            };
            let (folder, running) = PinnedFolder::open(&destination)
                .map_err(|e| CloneError::new(e.to_string()).with_effect(effect))?;
            (folder, running, effect, None)
        };
        if running.is_some()
            && claims
                .iter()
                .any(|(id, other)| *id != claim.0 && other.running == running)
        {
            if let Some(handle) = pending_staged {
                handle.remove_empty_staging();
                return Err(in_progress(&destination).with_effect(CloneEffect::None));
            }
            return Err(in_progress(&destination).with_effect(effect));
        }
        *staged_handle = pending_staged;
        if let Some(entry) = claims.get_mut(&claim.0) {
            entry.running = running;
        }
        folder
    };
    // Keep the claim alive through `run_clone` AND atomic publish.
    let claim_guard = claim.clone();
    let mut process = GitProcess { child: None, claim };
    let cloned_url = match run_clone(
        &folder,
        &remote_url,
        &options,
        &mut process,
        cancel.as_mut(),
    )
    .await
    {
        Ok(()) => remote_url.clone(),
        Err(ssh_error) => {
            let Some(https) = https_fallback.clone().filter(|_| ssh_error.ssh_rejection) else {
                return Err(ssh_error.with_effect(CloneEffect::Unknown));
            };
            match run_clone(&folder, &https, &options, &mut process, cancel.as_mut()).await {
                Ok(()) => https,
                Err(https_error) => {
                    return Err(CloneError::unknown(format!(
                        "{} Cloning over HTTPS instead also failed: {}",
                        ssh_error.detail, https_error.detail
                    ))
                    .with_reason(https_error.reason));
                }
            }
        }
    };
    drop(process);
    if auto_publish
        && let Some(policy_ref) = &policy
        && let Some(mut handle) = staged_handle.take()
    {
        let publish_policy = policy_ref.clone();
        let publish_result = tokio::task::spawn_blocking(move || {
            let res = handle.publish(&publish_policy);
            (res, handle)
        })
        .await;
        match publish_result {
            Ok((Ok(published_path), _handle)) => {
                destination = published_path;
            }
            Ok((Err(err), handle)) => {
                *staged_handle = Some(handle);
                return Err(err.with_effect(CloneEffect::Unknown));
            }
            Err(join_err) => {
                return Err(CloneError::unknown(format!(
                    "Clone publish task failed: {join_err}"
                )));
            }
        }
    }
    drop(claim_guard);
    let text = |s: String| {
        ProjectText::parse(&s).map_err(|_| CloneError::unknown("Invalid clone result."))
    };
    Ok(ProjectCloneResult {
        // Plain on Windows (canonicalize-verbatim-path): the client registers and shows this folder.
        cwd: text(
            goat2_engine_api::verbatim::plain_path(&destination)
                .to_string_lossy()
                .into_owned(),
        )?,
        remote_url: text(redact_remote_url(&cloned_url))?,
        repository: None,
    })
}

/// Admit and run in one call (test helper; production callers use `admit_clone_with_policy`).
#[cfg(test)]
pub(in crate::projects) async fn clone_repository(
    input: &ProjectCloneInput,
    home: Option<&Path>,
    options: CloneOptions,
) -> Result<ProjectCloneResult, CloneError> {
    execute_admitted_clone(admit_clone(input, home)?, options).await
}
