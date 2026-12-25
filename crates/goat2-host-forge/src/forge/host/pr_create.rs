//! Request-scoped authority for opening a PR on a branch that is already pushed.
//! Fork PR REST creation adapted from T3 Code (MIT, Copyright (c) 2026 T3 Tools Inc.).
use super::*;
use crate::forge::{cli_credentials::normalize_host, credentials::CredentialSnapshot};

pub const PR_CREATE_AUTH: &str = "Forge authentication is missing or changed.";
pub const PR_CREATE_UNSUPPORTED: &str = "Pull request creation is unsupported for this provider.";
pub const PR_CREATE_FORBIDDEN: &str = "Forge access forbidden.";
pub const PR_CREATE_RATE_LIMIT: &str = "Forge rate limit reached.";
pub const PR_CREATE_DUPLICATE: &str = "A pull request for this branch already exists.";
pub const PR_CREATE_TRANSIENT: &str = "Forge temporarily unavailable.";
pub const PR_CREATE_UNKNOWN: &str = "A pull request may have been created, but its returned identity could not be verified. Check GitHub before retrying.";

pub(super) fn auth_error() -> GitActionError {
    GitActionError::Precondition(PR_CREATE_AUTH.into())
}

pub(super) fn transient() -> GitActionError {
    GitActionError::Unavailable(PR_CREATE_TRANSIENT.into())
}

pub(super) fn unknown() -> GitActionError {
    GitActionError::ForgeFailed(PR_CREATE_UNKNOWN.into())
}

pub(super) fn repository_parts(target: &str) -> Result<(&str, &str), GitActionError> {
    let invalid = || GitActionError::Precondition("Invalid pull request repository.".into());
    let (host, repo) = target.split_once('/').ok_or_else(invalid)?;
    if normalize_host(host).as_deref() != Some(host)
        || repo.split('/').count() != 2
        || !crate::forge::valid_repository(repo)
        || !repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        return Err(invalid());
    }
    if crate::forge::git_actions::provider::recognize_remote_url(&format!("https://{target}"))
        .is_none_or(|p| !matches!(p.kind.as_str(), "github" | "unknown"))
    {
        return Err(GitActionError::Precondition(PR_CREATE_UNSUPPORTED.into()));
    }
    Ok((host, repo))
}

#[derive(Debug)]
pub(super) struct PrCreatePin {
    pub base: String,
    pub snapshot: CredentialSnapshot,
    // gh must never load another login, aliases or protocol overrides from its ambient config.
    pub config: crate::forge::fenced_starts::CredentialFolder,
}

pub struct PrCreateSession {
    driver: Arc<dyn ForgePrDriver>,
    pin: Option<Arc<PrCreatePin>>,
}

impl PrCreateSession {
    pub fn driver(&self) -> &dyn ForgePrDriver {
        self.driver.as_ref()
    }

    pub async fn revalidate(&self, host: &ForgeHost) -> Result<(), GitActionError> {
        if let Some(pin) = &self.pin {
            let current = host.pr_create_snapshot(&pin.base).await?;
            if current.identity() != pin.snapshot.identity() {
                return Err(auth_error());
            }
            pin.snapshot
                .dispatch_if_current(|| ())
                .map_err(|_| auth_error())?;
        } else if !Arc::ptr_eq(&self.driver, &host.pr_driver) {
            return Err(auth_error());
        }
        Ok(())
    }
}

impl ForgeHost {
    async fn pr_create_snapshot(&self, base: &str) -> Result<CredentialSnapshot, GitActionError> {
        let (host, repo) = repository_parts(base)?;
        // Uses the same stored record (including App expiry/admission), then CLI
        // selection as other repository-scoped requests. Repeat selection on revalidation.
        let (source, authority) = self
            .resolve_credential_source_typed(Some(host), Some(repo))
            .await
            .map_err(|problem| match problem {
                SourceFailure::Cli(CliCredentialProblem::Unreachable { .. }) => transient(),
                _ => auth_error(),
            })?;
        let snapshot = source.snapshot().await.map_err(|_| auth_error())?;
        if authority.as_deref() != Some(host)
            || snapshot.identity().provider() != "github"
            || snapshot.identity().origin() != format!("https://{host}")
            || snapshot.value().is_none_or(|value| {
                value.expose().is_empty()
                    || value
                        .expose()
                        .chars()
                        .any(|c| c.is_whitespace() || c.is_control())
            })
        {
            return Err(auth_error());
        }
        Ok(snapshot)
    }

    pub async fn pr_create_session(
        &self,
        base_repository: &str,
    ) -> Result<PrCreateSession, GitActionError> {
        if self.has_explicit_pr_driver {
            return Ok(PrCreateSession {
                driver: self.pr_driver.clone(),
                pin: None,
            });
        }
        let pin = Arc::new(PrCreatePin {
            base: base_repository.to_owned(),
            snapshot: self.pr_create_snapshot(base_repository).await?,
            config: crate::forge::fenced_starts::CredentialFolder::new("goat2-gh-pr-")
                .await
                .map_err(|_| transient())?,
        });
        Ok(PrCreateSession {
            driver: Arc::new(GhCliPrDriver {
                program: self.gh_program.clone(),
                credentials: None,
                pin: Some(pin.clone()),
            }),
            pin: Some(pin),
        })
    }
}

pub(super) fn valid_sha(sha: &str) -> bool {
    sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

fn read_error() -> GitActionError {
    GitActionError::ForgeFailed("Forge response could not be verified.".into())
}

fn http_failure(status: u16, body: &Value, write: bool) -> GitActionError {
    let message = body
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let duplicate = body
        .get("errors")
        .and_then(Value::as_array)
        .is_some_and(|errors| {
            errors.iter().any(|err| {
                err.get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|msg| msg.to_ascii_lowercase().contains("already exists"))
            })
        });
    match status {
        401 => auth_error(),
        429 => GitActionError::ForgeFailed(PR_CREATE_RATE_LIMIT.into()),
        403 if message.contains("rate limit") => {
            GitActionError::ForgeFailed(PR_CREATE_RATE_LIMIT.into())
        }
        403 => GitActionError::ForgeFailed(PR_CREATE_FORBIDDEN.into()),
        422 if duplicate || message.contains("already exists") => {
            GitActionError::ForgeFailed(PR_CREATE_DUPLICATE.into())
        }
        _ if write => unknown(),
        408 | 500..=599 => transient(),
        _ => read_error(),
    }
}

impl GhCliPrDriver {
    pub(super) async fn read_pr_api(
        &self,
        cwd: &Path,
        repository: &str,
        suffix: &str,
    ) -> Result<Option<Value>, GitActionError> {
        let (host, path) = repository_parts(repository)?;
        let endpoint = format!("repos/{path}{suffix}");
        let output = self
            .capture_gh(
                cwd,
                &["api", "--hostname", host, "--include", &endpoint],
                None,
            )
            .await?;
        let (status, body) = match parse_github_included_response(&output.stdout) {
            Ok(response) => response,
            Err(_) if !output.success => {
                return Err(classify_gh_stderr(&String::from_utf8_lossy(&output.stderr)));
            }
            Err(_) => return Err(read_error()),
        };
        match status {
            200 if output.success => Ok(Some(body)),
            404 if output.exit_code == Some(1)
                && matches!(
                    body.get("message").and_then(Value::as_str),
                    Some("Not Found" | "Branch not found")
                ) =>
            {
                Ok(None)
            }
            _ => Err(http_failure(status, &body, false)),
        }
    }

    pub(super) async fn live_branch(
        &self,
        cwd: &Path,
        repository: &str,
        branch: &str,
    ) -> Result<Option<String>, GitActionError> {
        if branch.is_empty()
            || branch.starts_with('-')
            || matches!(branch, "." | "..")
            || branch.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(GitActionError::InvalidRequest(
                "Invalid branch name.".into(),
            ));
        }
        let encoded: String = url::form_urlencoded::byte_serialize(branch.as_bytes()).collect();
        let Some(body) = self
            .read_pr_api(cwd, repository, &format!("/branches/{encoded}"))
            .await?
        else {
            return Ok(None);
        };
        if body.get("name").and_then(Value::as_str) != Some(branch) {
            return Err(read_error());
        }
        body.pointer("/commit/sha")
            .and_then(Value::as_str)
            .filter(|sha| valid_sha(sha))
            .map(|sha| Some(sha.to_owned()))
            .ok_or_else(read_error)
    }

    /// The REST endpoint accepts an explicit head repository, including renamed and
    /// organization-owned forks that `gh pr create --head` cannot address reliably.
    pub(super) async fn create_rest_pr(
        &self,
        cwd: &Path,
        input: &CreatePrInput,
        target: &str,
        head: &str,
    ) -> Result<PullRequestSummary, GitActionError> {
        let invalid = || {
            GitActionError::Precondition(
                "Could not identify the fork and parent repositories.".into(),
            )
        };
        let (host, base_repository) = target.split_once('/').ok_or_else(invalid)?;
        let (head_host, head_repository) = head.split_once('/').ok_or_else(invalid)?;
        let (head_owner, _) = head_repository.split_once('/').ok_or_else(invalid)?;
        if host.starts_with('-') || !host.eq_ignore_ascii_case(head_host) {
            return Err(invalid());
        }
        let endpoint = format!("repos/{base_repository}/pulls");
        let mut payload = json!({
            "title": input.title, "body": input.body, "base": input.base_branch,
            "head": input.head_branch, "draft": input.draft,
        });
        if !target.eq_ignore_ascii_case(head) {
            payload["head"] = json!(format!("{head_owner}:{}", input.head_branch));
            payload["head_repo"] = json!(head_repository);
            payload["maintainer_can_modify"] = json!(true);
        }
        let payload = payload.to_string();
        let mut args = vec![
            "api",
            "--method",
            "POST",
            "--hostname",
            host,
            &endpoint,
            "--input",
            "-",
        ];
        let guarded = input.expected_head_sha.is_some();
        if guarded {
            args.push("--include");
        }
        let output =
            self.capture_gh(cwd, &args, Some(&payload))
                .await
                .map_err(|err| match err {
                    GitActionError::Precondition(_) => err,
                    _ if guarded => unknown(),
                    _ => err,
                })?;
        let response: Value = if guarded {
            // A failed transport or a malformed response after dispatch cannot prove a refusal.
            let (status, body) =
                parse_github_included_response(&output.stdout).map_err(|_| unknown())?;
            if status != 201 || !output.success {
                return Err(http_failure(status, &body, true));
            }
            body
        } else {
            if !output.success {
                return Err(classify_gh_stderr(&String::from_utf8_lossy(&output.stderr)));
            }
            serde_json::from_slice(&output.stdout).map_err(|_| unknown())?
        };
        let raw_url = response
            .get("html_url")
            .and_then(Value::as_str)
            .ok_or_else(unknown)?;
        // Require the entire canonical HTTPS URL, excluding userinfo, aliases, extra
        // path segments, query strings and fragments even if URL parsing normalizes them.
        let (actual_host, actual_repo, number) =
            parse_pr_url_identity(raw_url).ok_or_else(unknown)?;
        let matches = |value: Option<&str>, expected: &str| {
            value.is_some_and(|value| value.eq_ignore_ascii_case(expected))
        };
        if !raw_url.eq_ignore_ascii_case(&format!("https://{target}/pull/{number}"))
            || input.expected_head_sha.as_ref().is_some_and(|expected| {
                !matches(
                    response.pointer("/head/sha").and_then(Value::as_str),
                    expected,
                )
            })
            || !format!("{actual_host}/{actual_repo}").eq_ignore_ascii_case(target)
            || response.get("number").and_then(Value::as_u64) != Some(u64::from(number.get()))
            || !matches(
                response
                    .pointer("/base/repo/full_name")
                    .and_then(Value::as_str),
                base_repository,
            )
            || !matches(
                response
                    .pointer("/head/repo/full_name")
                    .and_then(Value::as_str),
                head_repository,
            )
            || response.pointer("/base/ref").and_then(Value::as_str)
                != Some(input.base_branch.as_str())
            || response.pointer("/head/ref").and_then(Value::as_str)
                != Some(input.head_branch.as_str())
        {
            return Err(unknown());
        }
        Ok(PullRequestSummary {
            host: actual_host,
            repository: actual_repo,
            number,
            url: raw_url.to_owned(),
            state: PullRequestState::Open,
            title: input.title.clone(),
            head_branch: input.head_branch.clone(),
            base_branch: input.base_branch.clone(),
            is_draft: input.draft,
            updated_at: None,
            synced_at: now_rfc3339(),
            author: None,
            additions: None,
            deletions: None,
            changed_files: None,
            review_decision: None,
            checks_state: None,
            mergeability: None,
            rebase_required: None,
            labels: None,
            viewer_review_requested: None,
            merged_at: None,
            closed_at: None,
            watching: None,
        })
    }
}
