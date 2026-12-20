//! Publishing a local repository to GitHub, fenced by the publish journal.

use super::*;

impl ForgeHost {
    /// Publish a local repository without a primary remote to GitHub (lane right panel row 19): create it,
    /// add the remote and push with upstream, fenced by the publish journal so a retry never creates twice.
    pub async fn publish_repository(
        self: &Arc<Self>,
        input: PublishRepositoryInput,
    ) -> Result<goat2_contracts::PublishRepositoryResult, ForgeHostError> {
        self.publish_repository_cancellable(input, None).await
    }

    /// Publish a local repository to GitHub with optional cooperative cancellation of the `git push`
    /// step (preserving `intent.stage == RemoteAdded` for safe resume if cancelled).
    pub async fn publish_repository_cancellable(
        self: &Arc<Self>,
        input: PublishRepositoryInput,
        cancel: Option<crate::worktree::git::CancellationToken>,
    ) -> Result<goat2_contracts::PublishRepositoryResult, ForgeHostError> {
        let host = Arc::clone(self);
        tokio::spawn(async move { host.publish_repository_inner(input, cancel).await })
            .await
            .map_err(|_| {
                ForgeHostError::Failed(
                    "Publishing was interrupted; check GitHub and the remote before retrying."
                        .into(),
                )
            })?
    }

    pub(super) async fn publish_repository_inner(
        &self,
        input: PublishRepositoryInput,
        cancel: Option<crate::worktree::git::CancellationToken>,
    ) -> Result<goat2_contracts::PublishRepositoryResult, ForgeHostError> {
        use crate::worktree::git::{GitOptions, NON_INTERACTIVE_ENV};
        use goat2_contracts::PublishProtocol;
        if input.provider != "github" {
            return Err(ForgeHostError::Unavailable(
                "Publishing is currently supported only for GitHub.".into(),
            ));
        }
        let components: Vec<_> = input.repository.split('/').collect();
        if components.len() != 2
            || components.iter().any(|p| {
                p.is_empty()
                    || p.starts_with('-')
                    || !p
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
                    || *p == "."
                    || *p == ".."
            })
        {
            return Err(ForgeHostError::InvalidRequest(
                "Use a GitHub owner/repository name.".into(),
            ));
        }
        if input.remote_name.is_empty()
            || input.remote_name.starts_with('-')
            || !input
                .remote_name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        {
            return Err(ForgeHostError::InvalidRequest(
                "Invalid remote name.".into(),
            ));
        }
        let common = resolve_common_dir(&self.git, &input.cwd)
            .await?
            .ok_or_else(|| ForgeHostError::Precondition("Not a Git repository.".into()))?;
        let lock = self.repo_lock(common.clone());
        let _guard = lock.lock().await;
        let existing = publish_fence::read(&common).map_err(ForgeHostError::Failed)?;
        if let Some(saved) = &existing
            && (!saved.repository.eq_ignore_ascii_case(&input.repository)
                || !saved
                    .expected_account
                    .eq_ignore_ascii_case(&input.expected_account)
                || saved.visibility != input.visibility
                || saved.remote_name != input.remote_name
                || saved.protocol != input.protocol)
        {
            return Err(ForgeHostError::Precondition(format!(
                "A previous publish for https://github.com/{} may already have created a repository. Resume that publish or reconcile it before choosing a different target.",
                saved.repository
            )));
        }
        let status = read_git_status(&self.git, &input.cwd).await?;
        if !status.is_repo || (existing.is_none() && status.has_primary_remote) {
            return Err(ForgeHostError::Precondition(
                "Repository already has a remote or is not a Git repository.".into(),
            ));
        }
        let branch = status.ref_name.ok_or_else(|| {
            ForgeHostError::Precondition("Check out a branch before publishing.".into())
        })?;
        if existing
            .as_ref()
            .is_some_and(|saved| saved.branch != branch)
        {
            return Err(ForgeHostError::Precondition("The branch changed since publishing started. Check out the original branch to resume.".into()));
        }
        let remote_ref = format!("refs/remotes/{}/probe", input.remote_name);
        self.git
            .run(
                "publish.validate_remote",
                &input.cwd,
                &["check-ref-format", &remote_ref],
                GitOptions {
                    timeout: Some(Duration::from_secs(10)),
                    max_stdout: Some(4096),
                    max_stderr: Some(4096),
                    ..Default::default()
                },
            )
            .await
            .map_err(|error| {
                if error.reason == GitFailureReason::NonZeroExit {
                    ForgeHostError::InvalidRequest("Invalid remote name.".into())
                } else {
                    ForgeHostError::Unavailable("Could not validate the remote name.".into())
                }
            })?;
        if let Some(cli) = &self.cli_credentials {
            let routed = cli
                .routed_account_for("github.com", Some(&input.repository))
                .map_err(|problem| ForgeHostError::Unavailable(problem.message()))?;
            if let Some(routed_login) = routed
                && !routed_login.eq_ignore_ascii_case(&input.expected_account)
            {
                return Err(ForgeHostError::Precondition(
                    "The configured GitHub account route for this repository does not match the confirmed publish account. Reopen the dialog and review the account before publishing.".into(),
                ));
            }
        }
        self.pr_driver
            .check_publish_ready(&input.cwd)
            .await
            .map_err(ForgeHostError::from)?;
        let account = self
            .pr_driver
            .publish_account(&input.cwd)
            .await
            .map_err(ForgeHostError::from)?;
        if !account.eq_ignore_ascii_case(&input.expected_account) {
            return Err(ForgeHostError::Precondition("The active GitHub CLI account changed. Reopen the dialog and review the account before publishing.".into()));
        }
        let remotes = crate::forge::git_actions::list_remotes(&self.git, &input.cwd).await?;
        if existing.is_none() && !remotes.is_empty() {
            return Err(ForgeHostError::Precondition(
                "Repository already has a remote.".into(),
            ));
        }
        let https = format!("https://github.com/{}", input.repository);
        let ssh = format!("git@github.com:{}.git", input.repository);
        let is_new = existing.is_none();
        let mut intent = match existing {
            Some(saved) => saved,
            None => {
                let record = publish_fence::Intent {
                    version: 1,
                    repository: input.repository.clone(),
                    expected_account: input.expected_account.clone(),
                    visibility: input.visibility,
                    remote_name: input.remote_name.clone(),
                    protocol: input.protocol,
                    remote_url: if matches!(input.protocol, PublishProtocol::Https) {
                        https.clone()
                    } else {
                        ssh.clone()
                    },
                    branch: branch.clone(),
                    stage: publish_fence::Stage::Prepared,
                };
                publish_fence::write(&common, &record, true).map_err(ForgeHostError::Failed)?;
                record
            }
        };
        let mut remote_url = intent.remote_url.clone();
        if intent.stage == publish_fence::Stage::Creating {
            let lookup_account = self.pr_driver.publish_account(&input.cwd).await.map_err(|_| ForgeHostError::Unavailable(format!("Could not verify the GitHub CLI account. Check GitHub as {} before publishing again.", input.expected_account)))?;
            if !lookup_account.eq_ignore_ascii_case(&input.expected_account) {
                return Err(ForgeHostError::Precondition(format!(
                    "The GitHub CLI account changed. Switch gh back to {} before publishing again.",
                    input.expected_account
                )));
            }
            match self
                .pr_driver
                .lookup_published_repository(&input.cwd, &input.repository)
                .await
            {
                Ok(PublishRepositoryLookup::Existing {
                    full_name,
                    owner,
                    visibility,
                    archived,
                }) => {
                    return Err(existing_publish_error(
                        &input.repository,
                        full_name,
                        owner,
                        visibility,
                        archived,
                    ));
                }
                Ok(PublishRepositoryLookup::ConfirmedAbsent) => {
                    intent.stage = publish_fence::Stage::Prepared;
                    publish_fence::write(&common, &intent, false)
                        .map_err(ForgeHostError::Failed)?;
                }
                Err(_) => {
                    return Err(ForgeHostError::Failed(format!(
                        "Could not confirm whether https://github.com/{} exists. No remote was added or pushed; the recovery record remains. Check GitHub as {} or switch gh back to that account before trying again.",
                        input.repository, input.expected_account
                    )));
                }
            }
        }
        let freshly_started = is_new || intent.stage == publish_fence::Stage::Prepared;
        // Prepared records precede the external effect. A Creating record was checked above;
        // an existing or unconfirmed repository is never attached or pushed.
        let repo = if freshly_started {
            if !remotes.is_empty() {
                return Err(ForgeHostError::Precondition(
                    "Repository already has a remote.".into(),
                ));
            }
            let current_account =
                self.pr_driver
                    .publish_account(&input.cwd)
                    .await
                    .map_err(|_| {
                        ForgeHostError::Unavailable(
                            "GitHub CLI account could not be verified.".into(),
                        )
                    })?;
            if !current_account.eq_ignore_ascii_case(&input.expected_account) {
                return Err(ForgeHostError::Precondition("The active GitHub CLI account changed. Reopen the dialog and review the account before publishing.".into()));
            }
            if !crate::forge::git_actions::list_remotes(&self.git, &input.cwd)
                .await?
                .is_empty()
            {
                return Err(ForgeHostError::Precondition(
                    "Repository already has a remote.".into(),
                ));
            }
            intent.stage = publish_fence::Stage::Creating;
            publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
            let last_remotes = crate::forge::git_actions::list_remotes(&self.git, &input.cwd).await;
            if !matches!(&last_remotes, Ok(remotes) if remotes.is_empty()) {
                // No provider call has started; retain a retryable pre-effect record.
                intent.stage = publish_fence::Stage::Prepared;
                publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
                return match last_remotes {
                    Ok(_) => Err(ForgeHostError::Precondition(
                        "Repository already has a remote.".into(),
                    )),
                    Err(error) => Err(error.into()),
                };
            }
            self.pr_driver.create_repository(&input.cwd, &input.repository, input.visibility).await.map_err(|_| ForgeHostError::Failed(format!("Repository creation outcome is unknown. Check https://github.com/{} and resume to reconcile before retrying.", input.repository)))?
        } else {
            goat2_contracts::PublishedRepository {
                provider: "github".into(),
                name_with_owner: input.repository.clone(),
                url: https.clone(),
                ssh_url: ssh.clone(),
            }
        };
        if repo.provider != "github"
            || !repo.name_with_owner.eq_ignore_ascii_case(&input.repository)
            || !repo.url.eq_ignore_ascii_case(&https)
            || !repo.ssh_url.eq_ignore_ascii_case(&ssh)
        {
            return Err(ForgeHostError::Failed(format!(
                "Repository {} may have been created, but its URLs could not be verified. Check GitHub before retrying.",
                input.repository
            )));
        }
        if intent.stage == publish_fence::Stage::Creating {
            intent.stage = publish_fence::Stage::Created;
            publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
        }
        let options = || GitOptions {
            env: NON_INTERACTIVE_ENV
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            timeout: Some(Duration::from_secs(120)),
            max_stdout: Some(64 * 1024),
            max_stderr: Some(64 * 1024),
            ..Default::default()
        };
        // A non-GOAT Git process may have added a remote while the provider call ran.
        let remotes = crate::forge::git_actions::list_remotes(&self.git, &input.cwd).await?;
        if !remotes.is_empty() && (remotes.len() != 1 || remotes[0] != input.remote_name) {
            return Err(ForgeHostError::Precondition(format!(
                "Repository {} may already exist; an unrelated Git remote prevents resuming.",
                repo.url
            )));
        }
        if remotes.is_empty() {
            self.git.run("publish.add_remote", &input.cwd, &["remote", "add", "--", &input.remote_name, &remote_url], options()).await.map_err(|_| ForgeHostError::Failed(format!("Repository {} was created, but the remote could not be added. Resume publishing to retry.", repo.url)))?;
        } else {
            let key = format!("remote.{}.url", input.remote_name);
            let configured = self
                .git
                .run(
                    "publish.remote_url",
                    &input.cwd,
                    &["config", "--local", "--get-all", &key],
                    options(),
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Precondition(
                        "Could not verify the existing remote; publishing stopped.".into(),
                    )
                })?;
            let values: Vec<_> = configured.stdout.lines().collect();
            if configured.stdout_truncated
                || configured.stdout_unfinished
                || values.len() != 1
                || (values[0] != remote_url
                    && !(matches!(input.protocol, PublishProtocol::Auto) && values[0] == https))
            {
                return Err(ForgeHostError::Precondition(format!(
                    "Repository {} may already exist; the configured remote differs from the publish target.",
                    repo.url
                )));
            }
            remote_url = values[0].to_owned();
            let push_key = format!("remote.{}.pushurl", input.remote_name);
            let mut opts = options();
            opts.allow_non_zero_exit = true;
            let push_url = self
                .git
                .run(
                    "publish.push_url",
                    &input.cwd,
                    &["config", "--local", "--get-all", &push_key],
                    opts,
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Precondition(
                        "Could not verify the push URL; publishing stopped.".into(),
                    )
                })?;
            if push_url.success()
                || push_url.exit_code != Some(1)
                || push_url.stdout_truncated
                || push_url.stdout_unfinished
            {
                return Err(ForgeHostError::Precondition(
                    "A configured push URL prevents safely resuming this publish.".into(),
                ));
            }
        }
        intent.remote_url = remote_url.clone();
        if intent.stage != publish_fence::Stage::Pushed {
            intent.stage = publish_fence::Stage::RemoteAdded;
            publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
        }
        let mut head_opts = options();
        head_opts.allow_non_zero_exit = true;
        let has_head = self
            .git
            .run(
                "publish.head",
                &input.cwd,
                &["rev-parse", "--verify", "HEAD"],
                head_opts,
            )
            .await
            .map_err(|_| {
                ForgeHostError::Failed(format!(
                    "Repository {} and remote were created, but HEAD could not be checked.",
                    input.repository
                ))
            })?
            .success();
        if !has_head {
            return Ok(goat2_contracts::PublishRepositoryResult {
                repository: repo,
                remote_name: input.remote_name,
                remote_url,
                branch,
                upstream_branch: None,
                status: goat2_contracts::PublishStatus::RemoteAdded,
            });
        }
        let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
        let mut push_opts = options();
        push_opts.cancel = cancel.clone();
        let mut push = self
            .git
            .run(
                "publish.push",
                &input.cwd,
                &["push", "--set-upstream", "--", &input.remote_name, &refspec],
                push_opts,
            )
            .await;
        if !cancel
            .as_ref()
            .is_some_and(crate::worktree::git::CancellationToken::is_cancelled)
            && matches!(input.protocol, PublishProtocol::Auto)
            && push.as_ref().err().is_some_and(|e| {
                let detail = e.detail.to_ascii_lowercase();
                e.reason == GitFailureReason::NonZeroExit
                    && (detail.contains("permission denied (publickey)")
                        || detail.contains("host key verification failed"))
            })
        {
            self.git
                .run(
                    "publish.switch_https",
                    &input.cwd,
                    &["remote", "set-url", "--", &input.remote_name, &https],
                    options(),
                )
                .await
                .map_err(|_| {
                    ForgeHostError::Failed(format!(
                        "Repository {} and remote were created, but switching to HTTPS failed.",
                        input.repository
                    ))
                })?;
            remote_url = https;
            let mut https_push_opts = options();
            https_push_opts.cancel = cancel.clone();
            push = self
                .git
                .run(
                    "publish.push_https",
                    &input.cwd,
                    &["push", "--set-upstream", "--", &input.remote_name, &refspec],
                    https_push_opts,
                )
                .await;
        }
        push.map_err(|err| {
            if err.reason == GitFailureReason::Cancelled {
                ForgeHostError::Failed(format!(
                    "Repository {} and remote were created, but the push was cancelled. Check the remote before retrying.",
                    input.repository
                ))
            } else {
                ForgeHostError::Failed(format!(
                    "Repository {} and remote were created, but the push failed. Check the remote before retrying.",
                    input.repository
                ))
            }
        })?;
        intent.remote_url = remote_url.clone();
        intent.stage = publish_fence::Stage::Pushed;
        publish_fence::write(&common, &intent, false).map_err(ForgeHostError::Failed)?;
        Ok(goat2_contracts::PublishRepositoryResult {
            repository: repo,
            remote_name: input.remote_name.clone(),
            remote_url,
            branch: branch.clone(),
            upstream_branch: Some(format!("{}/{branch}", input.remote_name)),
            status: goat2_contracts::PublishStatus::Pushed,
        })
    }
}
