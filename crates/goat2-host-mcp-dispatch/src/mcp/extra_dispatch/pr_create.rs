//! Open an already pushed branch. Only the router owns the write receipt.
use super::*;
use crate::forge::git_actions::{
    CreatePrInput, ForgePrDriver, GitActionError,
    pr_create::{PrTarget, TargetError},
};
use crate::forge::host::{
    PR_CREATE_AUTH, PR_CREATE_DUPLICATE, PR_CREATE_FORBIDDEN, PR_CREATE_RATE_LIMIT,
    PR_CREATE_UNSUPPORTED,
};
use goat2_contracts::{PullRequestCreateMcpInput as Input, PullRequestCreateMcpResult as Output};
use goat2_host_kit::fenced_files::FencedCaller;
use sha2::{Digest, Sha256};

const PATH: &str = "pull_request.create";

fn valid_sha(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn target(host: &Host, caller: &Caller, input: &Input) -> Result<ThreadCard, Box<SurfaceResult>> {
    extra_write_check_preconditions(host, caller)?;
    let card = resolve_thread_target(host, caller, input.thread_id.as_ref())
        .map_err(|err| SurfaceResult::from(*err))?;
    check_caller_ceiling(host, caller, &card)?;
    if host.card_in_plan_mode(&card) {
        return Err(Box::new(crate::core::plan_mode_read_only_error(PATH)));
    }
    Ok(card)
}

/// Check access even on replay. A receipt must survive a branch switch or checkout removal.
pub(super) fn validate(
    host: &Host,
    caller: &Caller,
    args: &Value,
) -> Result<(Input, ThreadCard), Box<SurfaceResult>> {
    let input: Input = serde_json::from_value(args.clone())
        .map_err(|_| invalid_params("Invalid pull request arguments."))?;
    if input.title.trim().is_empty()
        || input.title.chars().count() > 256
        || input
            .title
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
    {
        return Err(Box::new(invalid_params(
            "Provide a single-line title of 1 to 256 characters.",
        )));
    }
    if input.client_request_id.trim().is_empty() || input.client_request_id.chars().count() > 256 {
        return Err(Box::new(invalid_params(
            "Provide a clientRequestId of 1 to 256 characters.",
        )));
    }
    if input
        .body
        .as_ref()
        .is_some_and(|b| b.chars().count() > 65_536)
    {
        return Err(Box::new(invalid_params(
            "The body exceeds 65536 characters.",
        )));
    }
    if input
        .expected_head_sha
        .as_deref()
        .is_some_and(|s| !valid_sha(s))
    {
        return Err(Box::new(invalid_params(
            "expectedHeadSha must be 40 hexadecimal digits.",
        )));
    }
    for name in [input.head.as_deref(), input.base.as_deref()]
        .into_iter()
        .flatten()
    {
        if name.trim().is_empty() || name.chars().count() > 255 {
            return Err(Box::new(invalid_params(
                "Provide branch names of 1 to 255 characters.",
            )));
        }
    }
    if let Some(raw_cwd) = input.cwd.as_deref()
        && let Err(msg) = goat2_host_ports::mcp::pr_cwd::validate_pr_cwd_lexical(raw_cwd)
    {
        return Err(Box::new(invalid_params(msg)));
    }
    let card = target(host, caller, &input)?;
    Ok((input, card))
}

fn approval(input: &Input, card: &ThreadCard, pair: &PrTarget) -> ExtraWritePolicy {
    let encoded = serde_json::to_vec(&(
        input,
        &card.id,
        &pair.head_repository,
        &pair.head,
        &pair.base_repository,
        &pair.base,
    ))
    .expect("typed PR arguments serialize");
    let scope = format!("pr.create:{:x}", Sha256::digest(encoded));
    let state = if input.draft.unwrap_or(false) {
        "draft"
    } else {
        "ready"
    };
    let link = if input.link.unwrap_or(true) {
        "Link to"
    } else {
        "Do not link to"
    };
    let fork = if pair.head_repository != pair.base_repository {
        " Maintainers may edit the fork branch."
    } else {
        ""
    };
    let guard = input
        .expected_head_sha
        .as_deref()
        .map(|s| format!(" at {s}"))
        .unwrap_or_default();
    let cwd_note = input
        .cwd
        .as_deref()
        .map(|c| format!(" (cwd: {c})"))
        .unwrap_or_default();
    ExtraWritePolicy {
        scope,
        allow_session: false,
        summary: format!("Open a {state} pull request in {}?", pair.base_repository),
        detail: format!(
            "{}:{}{guard} → {}:{}. {link} thread {}.{cwd_note}{fork} Title: {}",
            pair.head_repository, pair.head, pair.base_repository, pair.base, card.id, input.title
        ),
        handoff_title:
            "Opening this pull request needs approval. Retry the same call after approval.".into(),
    }
}

fn local_error(error: TargetError) -> SurfaceResult {
    let (reason, message) = match error {
        TargetError::NotCheckout => (
            "not_a_repository",
            "The thread workspace must be a Git checkout.",
        ),
        TargetError::Detached => (
            "detached_head",
            "HEAD is detached. Check out a branch or specify head.",
        ),
        TargetError::InvalidBranch => {
            return invalid_params("Use distinct, valid short branch names for head and base.");
        }
        TargetError::NoBase => (
            "base_not_found",
            "The remote default branch is unknown. Specify base.",
        ),
        TargetError::InvalidRemote => (
            "invalid_remote",
            "Configure unambiguous head and base remotes on the same forge.",
        ),
    };
    SurfaceResult::err(ErrorCode::FailedPrecondition, reason, message, false)
}

fn unknown() -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::UnknownOutcome,
        "unknown_outcome",
        "Creation may have succeeded. Check pull_request.list with scope search, relation all and repositories set to the base repository. Do not resend with a new clientRequestId.",
        false,
    )
}

// Only fixed classifications cross MCP. Unknown diagnostics after dispatch cannot prove refusal.
fn driver_error(error: GitActionError, sent: bool) -> SurfaceResult {
    use GitActionError::*;
    match error {
        Precondition(m) if m == PR_CREATE_AUTH => SurfaceResult::err(
            ErrorCode::Unauthenticated,
            "auth_required",
            "Forge sign-in is missing or changed. Check the selected host account.",
            false,
        ),
        Precondition(m) if m == PR_CREATE_UNSUPPORTED => SurfaceResult::err(
            ErrorCode::FailedPrecondition,
            "unsupported_forge",
            PR_CREATE_UNSUPPORTED,
            false,
        ),
        ForgeFailed(m) if m == PR_CREATE_FORBIDDEN => SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "forbidden",
            "The selected forge account lacks access to this repository.",
            false,
        ),
        ForgeFailed(m) if m == PR_CREATE_RATE_LIMIT => {
            forge_error_to_surface(ForgeHostError::RateLimited { retry_at: None })
        }
        Precondition(_) | InvalidRequest(_) => {
            forge_error_to_surface(ForgeHostError::Precondition(
                "The forge target changed or is unsupported. Check the repository and branches."
                    .into(),
            ))
        }
        _ if sent => unknown(),
        _ => forge_error_to_surface(ForgeHostError::Unavailable(
            "Could not verify the remote branch or pull request. Check the forge connection."
                .into(),
        )),
    }
}

fn read_error(error: GitActionError) -> SurfaceResult {
    driver_error(error, false)
}

/// Trust only a canonical URL for the admitted repository and exact pair.
/// Never propagate a query string, userinfo or an unrelated repository.
fn matches_pair(pr: &PullRequestSummary, pair: &PrTarget) -> bool {
    pr.head_branch == pair.head
        && pr.base_branch == pair.base
        && format!("{}/{}", pr.host, pr.repository).eq_ignore_ascii_case(&pair.base_repository)
        && parse_pr_url(&pr.url).is_ok_and(|parsed| {
            parsed.number == pr.number
                && parsed.canonical_url == pr.url
                && parsed.host.eq_ignore_ascii_case(&pr.host)
                && parsed.repository.eq_ignore_ascii_case(&pr.repository)
        })
}

async fn existing(
    driver: &dyn ForgePrDriver,
    cwd: &Path,
    pair: &PrTarget,
) -> Result<Option<SurfaceResult>, GitActionError> {
    let found = driver
        .find_open_pr_for_base(
            cwd,
            &pair.head,
            &pair.base,
            &pair.base_remote,
            &pair.head_remote,
        )
        .await?;
    let Some(pr) = found else { return Ok(None) };
    if !matches_pair(&pr, pair) {
        return Err(GitActionError::Precondition(
            "Invalid duplicate identity.".into(),
        ));
    }
    Ok(Some(
        SurfaceError::new(
            ErrorCode::Conflict,
            "already_exists",
            format!("Pull request #{} already exists at {}", pr.number, pr.url),
            false,
        )
        .with_details(json!({"number":pr.number,"url":pr.url}))
        .into(),
    ))
}

async fn observe(
    driver: &dyn ForgePrDriver,
    cwd: &Path,
    pair: &PrTarget,
    input: &Input,
) -> Result<String, SurfaceResult> {
    driver
        .check_ready_for_base(cwd, &pair.base_remote)
        .await
        .map_err(read_error)?;
    if let Some(refusal) = existing(driver, cwd, pair).await.map_err(read_error)? {
        return Err(refusal);
    }
    if driver
        .remote_branch_sha(cwd, &pair.base_repository, &pair.base)
        .await
        .map_err(read_error)?
        .is_none()
    {
        return Err(SurfaceResult::err(
            ErrorCode::NotFound,
            "base_not_found",
            "The base branch does not exist on the base remote. Check base.",
            false,
        ));
    }
    let head = driver
        .remote_branch_sha(cwd, &pair.head_repository, &pair.head)
        .await
        .map_err(read_error)?
        .ok_or_else(|| {
            SurfaceResult::err(
                ErrorCode::FailedPrecondition,
                "branch_not_pushed",
                "Push the head branch to its remote before opening a pull request.",
                false,
            )
        })?;
    if !valid_sha(&head) {
        return Err(forge_error_to_surface(ForgeHostError::Unavailable(
            "The forge returned an invalid head SHA.".into(),
        )));
    }
    if input
        .expected_head_sha
        .as_ref()
        .is_some_and(|expected| !expected.eq_ignore_ascii_case(&head))
    {
        return Err(SurfaceResult::err(
            ErrorCode::Conflict,
            "stale_head",
            "The pushed head differs from expectedHeadSha. Read the remote head again.",
            false,
        ));
    }
    Ok(head)
}

pub(super) async fn handle(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match create(host, caller, args).await {
        Ok(output) => SurfaceResult::ok(json!(output)),
        Err(error) => error,
    }
}

async fn resolve_pr_cwd(
    host: &Host,
    card: &ThreadCard,
    requested: Option<&str>,
    fenced: Option<&FencedCaller>,
) -> Result<PathBuf, SurfaceResult> {
    let thread_cwd = crate::worktree::wiring::resolve_thread_cwd(card)
        .await
        .map_err(|_| local_error(TargetError::NotCheckout))?;
    let Some(raw) = requested else {
        return Ok(PathBuf::from(thread_cwd));
    };
    let data_dir = host.options().data_dir.clone();
    let home = host
        .options()
        .skills_home_dir
        .clone()
        .or_else(goat2_engine_api::home::home_dir);
    let scratch_dir = crate::core::actor::resolve_thread_scratch_dir(
        card.workspace.as_ref(),
        &thread_cwd,
        home.as_deref(),
        &data_dir,
    );
    let ws = PathBuf::from(thread_cwd);
    let raw_owned = raw.to_owned();
    let fenced = fenced.cloned();
    // The folder itself is the key, so a disk that does not answer is known for this check too.
    let asked = ws.join(raw);
    let probed = goat2_host_worktree::fs_gate::probe(asked, move || {
        goat2_host_ports::mcp::pr_cwd::resolve_bounded_pr_cwd_for(
            &data_dir,
            home.as_deref(),
            &ws,
            scratch_dir.as_deref(),
            &raw_owned,
            fenced.as_ref(),
        )
    })
    .await
    .map_err(|_| {
        SurfaceResult::err(
            ErrorCode::Unavailable,
            "cwd_unavailable",
            "Could not verify cwd within the thread workspace boundary.",
            true,
        )
    })?;
    probed.map_err(|err| match err {
        goat2_host_ports::mcp::pr_cwd::PrCwdError::Invalid(msg) => invalid_params(msg),
        goat2_host_ports::mcp::pr_cwd::PrCwdError::OutsideWorkspace => SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "cwd_outside_workspace",
            "cwd must stay inside the target thread's workspace or scratch directory.",
            false,
        ),
        goat2_host_ports::mcp::pr_cwd::PrCwdError::Fence(rule) => {
            crate::mcp::fenced_paths::rule_refusal(rule)
        }
        goat2_host_ports::mcp::pr_cwd::PrCwdError::NotDirectory => {
            local_error(TargetError::NotCheckout)
        }
    })
}

async fn create(host: &Host, caller: &Caller, args: Value) -> Result<Output, SurfaceResult> {
    let (input, card) = validate(host, caller, &args).map_err(|r| *r)?;
    let fenced = crate::mcp::fenced_paths::fenced(caller);
    let cwd = resolve_pr_cwd(host, &card, input.cwd.as_deref(), fenced.as_ref()).await?;
    let forge = host.forge();
    let resolve =
        || forge.resolve_pr_create_target(&cwd, input.head.as_deref(), input.base.as_deref());
    let pair = resolve().await.map_err(local_error)?;
    let policy = approval(&input, &card, &pair);
    enforce_extra_write_policy(host, caller, PATH, policy.clone()).await?;
    let guard = forge.lock_pr_create(&pair).await;
    extra_write_check_preconditions(host, caller)?;
    let locked_card = target(host, caller, &input).map_err(|e| *e)?;
    if resolve_pr_cwd(host, &locked_card, input.cwd.as_deref(), fenced.as_ref())
        .await
        .ok()
        .as_ref()
        != Some(&cwd)
    {
        return Err(forge_error_to_surface(ForgeHostError::Precondition(
            "The thread workspace changed.".into(),
        )));
    }
    let session = forge
        .pr_create_session(&pair.base_repository)
        .await
        .map_err(read_error)?;
    let driver = session.driver();
    let observed = observe(driver, &cwd, &pair, &input).await?;
    if resolve().await.map_err(local_error)? != pair {
        return Err(forge_error_to_surface(ForgeHostError::Precondition(
            "PR target changed during verification.".into(),
        )));
    }
    session.revalidate(&forge).await.map_err(read_error)?;
    let current = target(host, caller, &input).map_err(|e| *e)?;
    if resolve_pr_cwd(host, &current, input.cwd.as_deref(), fenced.as_ref())
        .await
        .ok()
        .as_ref()
        != Some(&cwd)
    {
        return Err(forge_error_to_surface(ForgeHostError::Precondition(
            "The thread workspace changed.".into(),
        )));
    }
    enforce_extra_write_policy(host, caller, PATH, policy).await?;
    let request = CreatePrInput {
        head_branch: pair.head.clone(),
        head_remote: pair.head_remote.clone(),
        base_branch: pair.base.clone(),
        base_remote: pair.base_remote.clone(),
        expected_base_repository: Some(pair.base_repository.clone()),
        expected_head_repository: Some(pair.head_repository.clone()),
        expected_head_sha: Some(observed),
        title: input.title,
        body: input.body.unwrap_or_default(),
        draft: input.draft.unwrap_or(false),
    };
    let summary = match driver.create_pr(&cwd, request).await {
        Ok(pr) if matches_pair(&pr, &pair) => pr,
        Ok(_) => return Err(unknown()),
        Err(GitActionError::ForgeFailed(m)) if m == PR_CREATE_DUPLICATE => {
            return Err(existing(driver, &cwd, &pair)
                .await
                .ok()
                .flatten()
                .unwrap_or_else(unknown));
        }
        Err(error) => return Err(driver_error(error, true)),
    };
    forge.invalidate_discovery_cache(&cwd, Some(&pair.head));
    forge.bump_refresh_epoch();
    drop(guard);
    let link = input.link.unwrap_or(true);
    let linked = link
        && persist_pr_link(host, caller, &card, cwd, &summary)
            .await
            .is_ok();
    let link_error = (link && !linked).then(|| {
        "Created but could not confirm linking. Use pull_request.link with this URL. Do not create again.".into()
    });
    Ok(Output {
        thread_id: card.id,
        url: summary.url.clone(),
        pull_request: summary,
        linked,
        link_error,
    })
}
