//! Production GitHub CLI pull request driver (gh pr list / gh pr create).
//! Fork PR REST creation adapted from T3 Code (MIT, Copyright (c) 2026 T3 Tools Inc.).

use super::*;
use crate::forge::fenced_starts::{self, CredentialFolder};
use goat2_host_kit::fenced_start::{NEVER_RAN, never_ran};

/// Classify `gh` CLI stderr into fixed, secret-free errors (never leaks raw stderr to wire).
pub(super) fn classify_gh_stderr(raw_stderr: &str) -> GitActionError {
    // Redact before inspection so even diagnostics never hold raw secrets.
    let redacted = crate::worktree::redact::redact_log_text(raw_stderr).to_ascii_lowercase();
    if redacted.contains("not logged")
        || redacted.contains("gh auth login")
        || redacted.contains("authentication")
        || redacted.contains("unauthorized")
        || redacted.contains("401")
    {
        return pr_create::auth_error();
    }
    if redacted.contains("rate limit") || redacted.contains("429") {
        return GitActionError::ForgeFailed(PR_CREATE_RATE_LIMIT.into());
    }
    if redacted.contains("http 403") || redacted.contains("forbidden") {
        return GitActionError::ForgeFailed(PR_CREATE_FORBIDDEN.into());
    }
    if redacted.contains("already exists") {
        return GitActionError::ForgeFailed(PR_CREATE_DUPLICATE.into());
    }
    if [
        "timeout",
        "timed out",
        "dial tcp",
        "connection refused",
        "connection reset",
        "could not connect",
        "error connecting",
        "no such host",
        "network is unreachable",
        "http 408",
        "http 50",
    ]
    .iter()
    .any(|pattern| redacted.contains(pattern))
    {
        return pr_create::transient();
    }
    if redacted.contains("not found") || redacted.contains("could not resolve") {
        return GitActionError::ForgeFailed("Pull request or repository not found.".to_owned());
    }
    GitActionError::ForgeFailed("Forge CLI request failed.".to_owned())
}

/// Production GitHub CLI PR driver (`gh pr list` / `gh pr create`), running with an allowlisted
/// environment (never inheriting host tokens/secrets), bounded output, and fixed sanitized errors.
#[derive(Debug, Clone)]
pub struct GhCliPrDriver {
    pub(super) program: PathBuf,
    pub(super) credentials: Option<Arc<CliCredentials>>,
    pub(super) pin: Option<Arc<pr_create::PrCreatePin>>,
}

impl Default for GhCliPrDriver {
    fn default() -> Self {
        Self {
            program: PathBuf::from("gh"),
            credentials: None,
            pin: None,
        }
    }
}

impl GhCliPrDriver {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            credentials: None,
            pin: None,
        }
    }

    pub fn with_credentials(program: impl Into<PathBuf>, credentials: Arc<CliCredentials>) -> Self {
        Self {
            program: program.into(),
            credentials: Some(credentials),
            pin: None,
        }
    }

    pub(super) async fn run_gh(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin_body: Option<&str>,
    ) -> Result<String, GitActionError> {
        let output = self.capture_gh(cwd, args, stdin_body).await?;
        if !output.success {
            return Err(classify_gh_stderr(&String::from_utf8_lossy(&output.stderr)));
        }
        String::from_utf8(output.stdout)
            .map_err(|_| GitActionError::ForgeFailed("Forge CLI output was invalid.".into()))
    }

    pub(super) async fn capture_gh(
        &self,
        cwd: &Path,
        args: &[&str],
        stdin_body: Option<&str>,
    ) -> Result<GhProcessOutput, GitActionError> {
        // The repository of the call, with its host.
        let mut named = None;
        let binding = if let Some(pin) = &self.pin {
            let (host, _) = pr_create::repository_parts(&pin.base)?;
            let allowed = match args {
                ["api", ..] => args.windows(2).any(|pair| pair == ["--hostname", host]),
                ["pr", "list", ..] => args
                    .windows(2)
                    .any(|pair| pair[0] == "--repo" && pin.base.eq_ignore_ascii_case(pair[1])),
                _ => false,
            };
            if !allowed {
                return Err(pr_create::auth_error());
            }
            Some((host.to_owned(), pin.snapshot.clone()))
        } else if let Some(cli) = &self.credentials
            && (cli.has_account_choices() || cli.has_account_routing())
        {
            let (host, repository) = match crate::forge::account_routing::extract_gh_cli_target(
                args,
            )
            .map_err(|_| {
                GitActionError::Unavailable("Could not determine the GitHub host.".into())
            })? {
                crate::forge::account_routing::GhCliTarget::Resolved { host, repository } => {
                    (host, repository)
                }
                crate::forge::account_routing::GhCliTarget::NeedsOriginFallback => {
                    let remote = Git::default()
                        .stdout(
                            "forge.action_origin",
                            cwd,
                            &["config", "--local", "--get", "remote.origin.url"],
                        )
                        .await
                        .map_err(|_| {
                            GitActionError::Unavailable(
                                "Could not determine the GitHub host for the selected account. Check the repository origin.".into(),
                            )
                        })?;
                    let (host, repo) = parse_origin(&remote).ok_or_else(|| {
                        GitActionError::Unavailable(
                            "Could not determine the GitHub host for the selected account. Check the repository origin.".into(),
                        )
                    })?;
                    (host, Some(repo))
                }
            };
            let selected = cli
                .selected_snapshot_for_repository(&host, repository.as_deref())
                .await
                .map_err(|problem| GitActionError::Unavailable(problem.message()))?;
            named = repository.map(|repository| format!("{host}/{repository}"));
            selected.map(|snapshot| (host, snapshot))
        } else {
            None
        };
        // env_clear changes the child's PATH, and std then forks for a bare name such as the default
        // `gh`: resolve it against the PATH the child gets (goat2_engine_api::path_env::resolve_program).
        // Pinned commands use explicit targets and never run in an untrusted checkout.
        // Behind the Vault fence a token never meets a repository or settings that agents can write, because both can make gh
        // run something that would get it.
        let hidden = if self.pin.is_none() && binding.is_some() && fenced_starts::is_on() {
            Some(CredentialFolder::new("goat2-gh-").await.map_err(|_| {
                GitActionError::Unavailable("Forge CLI could not be started.".to_owned())
            })?)
        } else {
            None
        };
        let own_folder = (self.pin.as_ref().map(|pin| &pin.config)).or(hidden.as_ref());
        let cwd = own_folder.map_or(cwd, CredentialFolder::path);
        // Outside its repository gh has to be told which one is meant.
        let mut args = args.to_vec();
        if let Some(named) = named.as_deref().filter(|_| hidden.is_some())
            && args.starts_with(&["pr"])
            && !args.contains(&"--repo")
        {
            args.extend(["--repo", named]);
        }
        let child_path = GH_ENV_ALLOWLIST
            .contains(&"PATH")
            .then(|| std::env::var_os("PATH"))
            .flatten();
        let not_started = |e: std::io::Error| {
            if fenced_starts::is_outdated(&e) {
                return pr_create::auth_error();
            }
            GitActionError::Unavailable(match fenced_starts::refusal(&e) {
                Some(reason) => reason,
                None if e.kind() == std::io::ErrorKind::NotFound => {
                    "GitHub CLI (gh) is not installed.".to_owned()
                }
                None => "Forge CLI could not be started.".to_owned(),
            })
        };
        // With a credential the fence knows which gh it is.
        let program = if binding.is_some() && fenced_starts::is_on() {
            self.program.clone()
        } else {
            let path = child_path.as_deref();
            goat2_engine_api::path_env::resolve_program(&self.program, path, Some(cwd))
                .map_err(not_started)?
        };
        let secret = match &binding {
            None => None,
            Some((host, snapshot)) => Some((
                host,
                snapshot.value().ok_or_else(|| {
                    GitActionError::Unavailable("GitHub CLI credential unavailable.".into())
                })?,
            )),
        };
        let configure = |cmd: &mut std::process::Command| {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            cmd.no_console_window();
            // Clear ambient host environment completely; forward only the non-secret allowlist.
            cmd.env_clear();
            for key in GH_ENV_ALLOWLIST {
                if let Some(val) = std::env::var_os(key) {
                    cmd.env(key, val);
                }
            }
            if args.starts_with(&["repo", "create"]) {
                cmd.env("GH_HOST", "github.com");
            }
            if let Some(folder) = own_folder {
                cmd.env("GH_CONFIG_DIR", folder.path())
                    .env("GH_NO_UPDATE_NOTIFIER", "1");
            }
            if let Some((host, secret)) = &secret {
                cmd.env("GH_HOST", host);
                if crate::forge::cli_credentials::uses_gh_token(host) {
                    cmd.env("GH_TOKEN", secret.expose());
                } else {
                    cmd.env("GH_ENTERPRISE_TOKEN", secret.expose());
                }
            }
            cmd.args(&args)
                .current_dir(cwd)
                .env("GH_PROMPT_DISABLED", "1")
                // For the git that gh runs: never a repository laid out in the folder itself, which a
                // sandboxed program can make and whose config runs commands.
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "safe.bareRepository")
                .env("GIT_CONFIG_VALUE_0", "explicit")
                .env("NO_COLOR", "1");
        };
        let changed = || std::io::Error::from(std::io::ErrorKind::Interrupted);
        let plain = |cmd: &mut Command| {
            cmd.stdin(if stdin_body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
            #[cfg(unix)]
            cmd.process_group(0);
            // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
            // Windows: gh and the git it starts share a job.
            let mut spawn = || {
                goat2_engine_api::spawn_guard::ProcessTree::spawn(cmd, |cmd| {
                    goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                })
            };
            match &self.pin {
                Some(pin) => (pin.snapshot.dispatch_if_current(spawn)).map_err(|_| changed())?,
                None => spawn(),
            }
        };
        let is_current = || {
            let pin = self.pin.as_ref();
            pin.is_none_or(|pin| pin.snapshot.dispatch_if_current(|| ()).is_ok())
        };
        let private: Vec<&Path> = own_folder
            .filter(|_| fenced_starts::is_on())
            .map(CredentialFolder::path)
            .into_iter()
            .collect();
        let has_body = stdin_body.is_some();
        let started = if binding.is_some() {
            fenced_starts::start_while(
                is_current, &program, cwd, &private, has_body, configure, plain,
            )
            .await
        } else {
            fenced_starts::start(&program, cwd, &private, has_body, configure, plain).await
        };
        let started = started.map_err(not_started)?;
        let is_fenced = started.is_fenced;
        let (mut child, tree) = (started.child, started.tree);
        let mut guard = GroupGuard::new(child.id());
        if let (Some(body), Some(mut stdin)) = (stdin_body, child.stdin.take()) {
            let owned = body.to_owned();
            tokio::spawn(async move {
                let _ = stdin.write_all(owned.as_bytes()).await;
            });
        }
        let mut stdout = child.stdout.take().ok_or_else(|| {
            GitActionError::Unavailable("Forge CLI stdout was not piped.".to_owned())
        })?;
        let mut stderr = child.stderr.take().ok_or_else(|| {
            GitActionError::Unavailable("Forge CLI stderr was not piped.".to_owned())
        })?;
        let mut read_out = tokio::spawn(async move {
            let mut buf = Vec::new();
            (&mut stdout)
                .take(GH_OUTPUT_CAP as u64)
                .read_to_end(&mut buf)
                .await?;
            Ok::<_, std::io::Error>(buf)
        });
        let mut read_err = tokio::spawn(async move {
            let mut buf = Vec::new();
            (&mut stderr).take(64 * 1024).read_to_end(&mut buf).await?;
            Ok::<_, std::io::Error>(buf)
        });
        let status = match tokio::time::timeout(GH_CLI_TIMEOUT, child.wait()).await {
            Ok(Ok(status)) => {
                guard.disarm();
                tree.release();
                status
            }
            Ok(Err(_)) => {
                guard.kill();
                return Err(GitActionError::ForgeFailed(
                    "Forge CLI command failed.".to_owned(),
                ));
            }
            Err(_) => {
                guard.kill();
                tree.close();
                let _ = child.kill().await;
                return Err(pr_create::transient());
            }
        };
        let readings = tokio::time::timeout(GH_CLI_TIMEOUT, async {
            ((&mut read_out).await, (&mut read_err).await)
        })
        .await;
        let (out_bytes, err_bytes) = match readings {
            Ok((Ok(Ok(out)), Ok(Ok(err)))) => (out, err),
            _ => {
                read_out.abort();
                read_err.abort();
                return Err(GitActionError::ForgeFailed(
                    "Forge CLI output could not be read completely.".into(),
                ));
            }
        };
        if out_bytes.len() >= GH_OUTPUT_CAP || err_bytes.len() >= 64 * 1024 {
            return Err(GitActionError::ForgeFailed(
                "Forge CLI output exceeded its limit.".into(),
            ));
        }
        if never_ran(is_fenced, status.code()) {
            return Err(GitActionError::Unavailable(NEVER_RAN.to_owned()));
        }
        Ok(GhProcessOutput {
            success: status.success(),
            exit_code: status.code(),
            stdout: out_bytes,
            stderr: err_bytes,
        })
    }
    pub(super) async fn github_repository_for_remote(
        &self,
        cwd: &Path,
        remote: &str,
        push: bool,
    ) -> Result<String, GitActionError> {
        let args = if push {
            vec!["remote", "get-url", "--push", "--all", "--", remote]
        } else {
            vec!["remote", "get-url", "--all", "--", remote]
        };
        let url = Git::default()
            .stdout("forge.pr_remote_url", cwd, &args)
            .await
            .map_err(|_| {
                GitActionError::Precondition("Could not resolve the PR base remote.".into())
            })?;
        let mut urls = url.lines();
        let first = urls.next().unwrap_or("");
        if urls.next().is_some() {
            return Err(GitActionError::Precondition(
                "A PR head remote must have exactly one push URL.".into(),
            ));
        }
        let (host, repository) = parse_origin(first).ok_or_else(|| {
            GitActionError::Precondition(
                "The PR base remote is not a supported GitHub repository URL.".into(),
            )
        })?;
        if host.is_empty()
            || !host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
            || !repository
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
        {
            return Err(GitActionError::Precondition(
                "The PR remote has an invalid GitHub repository identity.".into(),
            ));
        }
        Ok(format!("{host}/{repository}"))
    }

    pub(super) fn github_head_selector(
        base: &str,
        head: &str,
        branch: &str,
    ) -> Result<String, GitActionError> {
        if base == head {
            return Ok(branch.to_owned());
        }
        let mut base_parts = base.split('/');
        let mut head_parts = head.split('/');
        let (Some(base_host), Some(_), Some(base_name), None) = (
            base_parts.next(),
            base_parts.next(),
            base_parts.next(),
            base_parts.next(),
        ) else {
            return Err(GitActionError::Precondition(
                "Could not identify the PR base repository.".into(),
            ));
        };
        let (Some(head_host), Some(owner), Some(head_name), None) = (
            head_parts.next(),
            head_parts.next(),
            head_parts.next(),
            head_parts.next(),
        ) else {
            return Err(GitActionError::Precondition(
                "Could not identify the PR head repository.".into(),
            ));
        };
        if base_host != head_host || base_name != head_name {
            return Err(GitActionError::Precondition("The pushed head repository cannot be addressed as a fork of the selected base repository.".into()));
        }
        Ok(format!("{owner}:{branch}"))
    }

    pub(super) async fn list_open_prs(
        &self,
        cwd: &Path,
        head_branch: &str,
        limit: &str,
        repository: Option<&str>,
        expected_head: Option<&str>,
        base_branch: Option<&str>,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        if head_branch.is_empty() || head_branch.starts_with('-') {
            return Err(GitActionError::InvalidRequest(
                "Invalid head branch name.".to_owned(),
            ));
        }
        let fields = if expected_head.is_some() {
            "number,title,url,state,isDraft,headRefName,baseRefName,updatedAt,mergedAt,closedAt,headRepository,headRepositoryOwner"
        } else {
            "number,title,url,state,isDraft,headRefName,baseRefName,updatedAt,mergedAt,closedAt"
        };
        let mut args = vec![
            "pr",
            "list",
            "--head",
            head_branch,
            "--state",
            "open",
            "--limit",
            limit,
            "--json",
            fields,
        ];
        if let Some(repository) = repository {
            args.extend(["--repo", repository]);
        }
        if let Some(base) = base_branch {
            args.extend(["--base", base]);
        }
        let stdout = self.run_gh(cwd, &args, None).await?;
        let list: Vec<GhPrJson> = serde_json::from_str(&stdout).map_err(|_| {
            GitActionError::ForgeFailed("Failed to parse forge pull request response.".to_owned())
        })?;
        let synced_at = now_rfc3339();
        let full_page = expected_head.is_some() && list.len() >= 100;
        let mut results = Vec::with_capacity(list.len());
        for item in list {
            if self.pin.is_some()
                && (item.head_ref_name != head_branch
                    || base_branch.is_some_and(|base| item.base_ref_name != base)
                    || !item.state.eq_ignore_ascii_case("open"))
            {
                continue;
            }
            if let Some(expected) = expected_head {
                let owner = item
                    .head_repository_owner
                    .as_ref()
                    .map(|value| value.login.as_str());
                let name = item
                    .head_repository
                    .as_ref()
                    .map(|value| value.name.as_str());
                let (Some(owner), Some(name)) = (owner, name) else {
                    return Err(GitActionError::ForgeFailed(
                        "Forge did not identify a pull request head repository.".into(),
                    ));
                };
                let expected_path = expected.split_once('/').map(|(_, path)| path).unwrap_or("");
                if !format!("{owner}/{name}").eq_ignore_ascii_case(expected_path) {
                    continue;
                }
            }
            let (host, repo_name, parsed_number) =
                parse_pr_url_identity(&item.url).ok_or_else(|| {
                    GitActionError::ForgeFailed(
                        "Forge returned an invalid pull request URL.".to_owned(),
                    )
                })?;
            if repository
                .is_some_and(|target| !format!("{host}/{repo_name}").eq_ignore_ascii_case(target))
            {
                return Err(GitActionError::ForgeFailed(
                    "Forge returned a pull request from a different repository.".into(),
                ));
            }
            if self.pin.is_some()
                && (item.number != parsed_number.get()
                    || !item.url.eq_ignore_ascii_case(&format!(
                        "https://{host}/{repo_name}/pull/{parsed_number}"
                    )))
            {
                return Err(GitActionError::ForgeFailed(
                    "Invalid pull request identity.".into(),
                ));
            }
            let number = NonZeroU32::new(item.number).unwrap_or(parsed_number);
            let merged_at = item.merged_at.filter(|s| !s.trim().is_empty());
            let closed_at = item.closed_at.filter(|s| !s.trim().is_empty());
            results.push(PullRequestSummary {
                host,
                repository: repo_name,
                number,
                url: item.url,
                state: gh_state(&item.state),
                title: item.title,
                head_branch: item.head_ref_name,
                base_branch: item.base_ref_name,
                is_draft: item.is_draft,
                updated_at: item.updated_at,
                synced_at: synced_at.clone(),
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
                merged_at,
                closed_at,
                watching: None,
            });
        }
        if full_page && results.is_empty() {
            return Err(GitActionError::Precondition("Too many pull requests matched the head branch; narrow the repository's open requests first.".into()));
        }
        Ok(results)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct GhPrJson {
    pub(super) number: u32,
    pub(super) title: String,
    pub(super) url: String,
    pub(super) state: String,
    pub(super) is_draft: bool,
    pub(super) head_ref_name: String,
    pub(super) base_ref_name: String,
    #[serde(default)]
    pub(super) head_repository: Option<GhHeadRepository>,
    #[serde(default)]
    pub(super) head_repository_owner: Option<GhHeadOwner>,
    pub(super) updated_at: Option<String>,
    #[serde(default)]
    pub(super) merged_at: Option<String>,
    #[serde(default)]
    pub(super) closed_at: Option<String>,
}

#[derive(Deserialize)]
pub(super) struct GhHeadRepository {
    pub(super) name: String,
}
#[derive(Deserialize)]
pub(super) struct GhHeadOwner {
    pub(super) login: String,
}

pub(super) fn parse_pr_url_identity(raw_url: &str) -> Option<(String, String, NonZeroU32)> {
    let parsed = url::Url::parse(raw_url.trim()).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    let host_with_port = match parsed.port() {
        Some(port) => format!("{host}:{port}"),
        None => host,
    };
    let parts: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    if parts.len() >= 4 && (parts[2] == "pull" || parts[2] == "pulls") {
        let number = parts[3].parse::<u32>().ok().and_then(NonZeroU32::new)?;
        let repository = format!("{}/{}", parts[0], parts[1]);
        return Some((host_with_port, repository, number));
    }
    None
}

pub(super) fn gh_state(state: &str) -> PullRequestState {
    match state.to_ascii_uppercase().as_str() {
        "OPEN" => PullRequestState::Open,
        "MERGED" => PullRequestState::Merged,
        "CLOSED" => PullRequestState::Closed,
        other => PullRequestState::Unknown(other.to_ascii_lowercase()),
    }
}

pub(super) fn now_rfc3339() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The provider of `base_remote` (its fetch URL, as [GhCliPrDriver::create_pr] resolves the base)
/// when the recognizer names a forge other than GitHub; GitHub and unrecognized hosts answer None and
/// keep the gh path. A remote git cannot read fails here, before anything is committed or pushed.
pub(super) async fn non_github_base_provider(
    cwd: &Path,
    base_remote: &str,
) -> Result<Option<goat2_contracts::SourceControlProviderInfo>, GitActionError> {
    let url = Git::default()
        .stdout(
            "forge.pr_base_provider",
            cwd,
            &["remote", "get-url", "--", base_remote],
        )
        .await
        .map_err(|_| {
            GitActionError::Precondition("Could not resolve the PR base remote.".into())
        })?;
    Ok(url
        .lines()
        .next()
        .and_then(crate::forge::git_actions::provider::recognize_remote_url)
        .filter(|provider| !matches!(provider.kind.as_str(), "github" | "unknown")))
}

#[async_trait]
impl ForgePrDriver for GhCliPrDriver {
    async fn lookup_published_repository(
        &self,
        cwd: &Path,
        repository: &str,
    ) -> Result<PublishRepositoryLookup, GitActionError> {
        let path = format!("repos/{repository}");
        let output = self
            .capture_gh(
                cwd,
                &[
                    "api",
                    "--hostname",
                    "github.com",
                    "--include",
                    &path,
                    "--jq",
                    "{full_name: .full_name, owner: .owner.login, visibility: .visibility, archived: .archived}",
                ],
                None,
            )
            .await?;
        parse_github_lookup_response(output)
    }
    async fn publish_account(&self, cwd: &Path) -> Result<String, GitActionError> {
        let output = self
            .run_gh(
                cwd,
                &["api", "--hostname", "github.com", "user", "--jq", ".login"],
                None,
            )
            .await?;
        let account = output.trim();
        if account.is_empty()
            || account.len() > 100
            || !account
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(GitActionError::ForgeFailed(
                "GitHub CLI returned an invalid account.".into(),
            ));
        }
        Ok(account.to_owned())
    }
    async fn check_publish_ready(&self, cwd: &Path) -> Result<(), GitActionError> {
        self.run_gh(
            cwd,
            &["auth", "status", "--hostname", "github.com", "--active"],
            None,
        )
        .await
        .map(|_| ())
    }
    async fn create_repository(
        &self,
        cwd: &Path,
        repository: &str,
        visibility: goat2_contracts::PublishVisibility,
    ) -> Result<goat2_contracts::PublishedRepository, GitActionError> {
        let flag = match visibility {
            goat2_contracts::PublishVisibility::Private => "--private",
            goat2_contracts::PublishVisibility::Public => "--public",
        };
        let output = self
            .run_gh(cwd, &["repo", "create", repository, flag], None)
            .await?;
        let expected = format!("https://github.com/{repository}");
        if !output.lines().any(|line| {
            line.trim()
                .trim_end_matches('/')
                .eq_ignore_ascii_case(&expected)
        }) {
            return Err(GitActionError::ForgeFailed("Repository may have been created, but its URL could not be verified. Check GitHub before retrying.".into()));
        }
        Ok(goat2_contracts::PublishedRepository {
            provider: "github".into(),
            name_with_owner: repository.into(),
            url: expected,
            ssh_url: format!("git@github.com:{repository}.git"),
        })
    }
    async fn remote_branch_sha(
        &self,
        cwd: &Path,
        repository: &str,
        branch: &str,
    ) -> Result<Option<String>, GitActionError> {
        self.live_branch(cwd, repository, branch).await
    }

    async fn check_ready(&self, cwd: &Path) -> Result<(), GitActionError> {
        if let Some(pin) = &self.pin {
            let (_, repo) = pr_create::repository_parts(&pin.base)?;
            let body = self.read_pr_api(cwd, &pin.base, "").await?;
            if !body
                .as_ref()
                .and_then(|b| b.get("full_name"))
                .and_then(Value::as_str)
                .is_some_and(|name| name.eq_ignore_ascii_case(repo))
            {
                return Err(GitActionError::Precondition(
                    "The PR base repository could not be verified.".into(),
                ));
            }
            return Ok(());
        }
        self.run_gh(cwd, &["auth", "status"], None)
            .await
            .map(|_| ())
    }

    /// The GitHub CLI creates pull requests on GitHub hosts only. A base remote the provider
    /// recognizer names as another forge (the rule the git actions menu uses to call it a merge or
    /// pull request there) is refused before anything is committed or pushed; GitHub and hosts it
    /// does not recognize (GitHub Enterprise on a custom domain) keep the gh path.
    async fn check_ready_for_base(
        &self,
        cwd: &Path,
        base_remote: &str,
    ) -> Result<(), GitActionError> {
        if let Some(pin) = &self.pin {
            let base = self
                .github_repository_for_remote(cwd, base_remote, false)
                .await?;
            if !pin.base.eq_ignore_ascii_case(&base) {
                return Err(GitActionError::Precondition(
                    "The PR base remote changed.".into(),
                ));
            }
            return self.check_ready(cwd).await;
        }
        if let Some(provider) = non_github_base_provider(cwd, base_remote).await? {
            return Err(GitActionError::Precondition(format!(
                "GOAT cannot create pull requests on {} yet, so nothing was committed or pushed. Push the branch and open the request on {} instead.",
                provider.name, provider.name
            )));
        }
        self.check_ready(cwd).await
    }

    async fn find_open_pr(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        Ok(self
            .list_open_prs(cwd, head_branch, "1", None, None, None)
            .await?
            .into_iter()
            .next())
    }

    async fn find_open_pr_for_base(
        &self,
        cwd: &Path,
        head_branch: &str,
        base_branch: &str,
        base_remote: &str,
        head_remote: &str,
    ) -> Result<Option<PullRequestSummary>, GitActionError> {
        let repository = self
            .github_repository_for_remote(cwd, base_remote, false)
            .await?;
        let head_repository = self
            .github_repository_for_remote(cwd, head_remote, true)
            .await?;
        let base_host = repository.split('/').next().unwrap_or("");
        let head_host = head_repository.split('/').next().unwrap_or("");
        if base_host.is_empty() || !base_host.eq_ignore_ascii_case(head_host) {
            return Err(GitActionError::Precondition(
                "The fork and parent must be on the same GitHub host.".into(),
            ));
        }
        Ok(self
            .list_open_prs(
                cwd,
                head_branch,
                "100",
                Some(&repository),
                Some(&head_repository),
                Some(base_branch),
            )
            .await?
            .into_iter()
            .find(|pr| pr.base_branch == base_branch))
    }

    async fn find_open_prs(
        &self,
        cwd: &Path,
        head_branch: &str,
    ) -> Result<Vec<PullRequestSummary>, GitActionError> {
        self.list_open_prs(
            cwd,
            head_branch,
            GH_DISCOVER_OPEN_PRS_LIMIT,
            None,
            None,
            None,
        )
        .await
    }

    async fn create_pr(
        &self,
        cwd: &Path,
        input: CreatePrInput,
    ) -> Result<PullRequestSummary, GitActionError> {
        let target_repository = self
            .github_repository_for_remote(cwd, &input.base_remote, false)
            .await?;
        let head_repository = self
            .github_repository_for_remote(cwd, &input.head_remote, true)
            .await?;
        if input
            .expected_base_repository
            .as_ref()
            .is_some_and(|expected| !expected.eq_ignore_ascii_case(&target_repository))
            || input
                .expected_head_repository
                .as_ref()
                .is_some_and(|expected| !expected.eq_ignore_ascii_case(&head_repository))
        {
            return Err(GitActionError::Precondition(
                "The fork or parent remote changed before creating the pull request.".into(),
            ));
        }
        if (self.pin.is_some() || input.expected_head_sha.is_some())
            && (self
                .pin
                .as_ref()
                .is_some_and(|pin| !pin.base.eq_ignore_ascii_case(&target_repository))
                || input.expected_base_repository.is_none()
                || input.expected_head_repository.is_none()
                || !input
                    .expected_head_sha
                    .as_deref()
                    .is_some_and(pr_create::valid_sha))
        {
            return Err(GitActionError::Precondition(
                "Missing or changed pull request target.".into(),
            ));
        }
        if input.expected_base_repository.is_some() && input.expected_head_repository.is_some() {
            return self
                .create_rest_pr(cwd, &input, &target_repository, &head_repository)
                .await;
        }
        let head =
            Self::github_head_selector(&target_repository, &head_repository, &input.head_branch)?;
        let mut args = vec![
            "pr",
            "create",
            "--repo",
            target_repository.as_str(),
            "--base",
            input.base_branch.as_str(),
            "--head",
            head.as_str(),
            "--title",
            input.title.as_str(),
            "--body-file",
            "-",
        ];
        if input.draft {
            args.push("--draft");
        }
        let stdout = self.run_gh(cwd, &args, Some(input.body.as_str())).await?;
        if let Ok(Some(found)) = self
            .find_open_pr_for_base(
                cwd,
                &input.head_branch,
                &input.base_branch,
                &input.base_remote,
                &input.head_remote,
            )
            .await
            && format!("{}/{}", found.host, found.repository)
                .eq_ignore_ascii_case(&target_repository)
        {
            return Ok(found);
        }
        let url_line = stdout
            .lines()
            .rev()
            .find(|line| line.trim().starts_with("http://") || line.trim().starts_with("https://"))
            .map(str::trim)
            .ok_or_else(|| {
                GitActionError::ForgeFailed(
                    "Pull request was created, but its URL could not be read.".to_owned(),
                )
            })?;
        let (host, repository, number) = parse_pr_url_identity(url_line).ok_or_else(|| {
            GitActionError::ForgeFailed(
                "Pull request was created, but its URL could not be parsed.".to_owned(),
            )
        })?;
        if !format!("{host}/{repository}").eq_ignore_ascii_case(&target_repository) {
            return Err(GitActionError::ForgeFailed("A pull request may have been created, but its URL names a different repository. Check GitHub before retrying.".into()));
        }
        Ok(PullRequestSummary {
            host,
            repository,
            number,
            url: url_line.to_owned(),
            state: PullRequestState::Open,
            title: input.title,
            head_branch: input.head_branch,
            base_branch: input.base_branch,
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
