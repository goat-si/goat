//! Local, read-only resolution for a PR on an already published branch.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrTarget {
    pub head: String,
    pub base: String,
    pub head_remote: String,
    pub base_remote: String,
    pub head_repository: String,
    pub base_repository: String,
    pub(crate) common: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetError {
    NotCheckout,
    Detached,
    InvalidBranch,
    NoBase,
    InvalidRemote,
}

async fn repository(
    git: &Git,
    root: &Path,
    remote: &str,
    push: bool,
) -> Result<String, TargetError> {
    let invalid = TargetError::InvalidRemote;
    validate_ref_name(remote, "remote").map_err(|_| invalid)?;
    let mut args = vec!["remote", "get-url", "--all"];
    if push {
        args.push("--push");
    }
    args.extend(["--", remote]);
    let out = git
        .run(
            "pr_create.repository",
            root,
            &args,
            GitOptions {
                env: non_interactive_env(),
                timeout: Some(QUICK_TIMEOUT),
                ..Default::default()
            },
        )
        .await
        .map_err(|_| invalid)?;
    if out.stdout_unfinished || out.stdout_truncated || out.stdout.lines().count() != 1 {
        return Err(invalid);
    }
    let (host, repo) = crate::forge::host::parse_origin(out.stdout.trim_end()).ok_or(invalid)?;
    if host.starts_with('-')
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-:[]".contains(&b))
        || repo.split('/').count() != 2
        || !repo
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_./".contains(&b))
    {
        return Err(invalid);
    }
    Ok(format!("{host}/{repo}"))
}

pub(crate) async fn resolve(
    git: &Git,
    cwd: &Path,
    head: Option<&str>,
    base: Option<&str>,
) -> Result<PrTarget, TargetError> {
    use TargetError::*;
    let root = ensure_repo_root(git, cwd).await.map_err(|_| NotCheckout)?;
    let common = resolve_common_dir(git, &root)
        .await
        .map_err(|_| NotCheckout)?
        .ok_or(NotCheckout)?;
    let head = match head {
        Some(name) => name.to_owned(),
        None => read_current_branch(git, &root)
            .await
            .map_err(|_| NotCheckout)?
            .ok_or(Detached)?,
    };
    let remotes = list_remotes(git, &root).await.map_err(|_| InvalidRemote)?;
    let base_remote = crate::worktree::default_branch::resolve_primary_remote(&remotes)
        .ok_or(InvalidRemote)?
        .to_owned();
    let base = match base {
        Some(name) => name.to_owned(),
        None => resolve_remote_default_branch(git, &root, &base_remote)
            .await
            .map_err(|_| NoBase)?,
    };
    if head == base {
        return Err(InvalidBranch);
    }
    for branch in [&head, &base] {
        branches::validate_branch_format(git, &root, branch, "pull request branch")
            .await
            .map_err(|_| InvalidBranch)?;
    }
    // The local branch name is authoritative. Only inherit an upstream with that
    // exact branch name, using the same precedence as an initial publish.
    let head_remote = push::destination(git, &root, &head, false)
        .await
        .filter(|d| remotes.contains(&d.remote))
        .ok_or(InvalidRemote)?
        .remote;
    let head_repository = repository(git, &root, &head_remote, true).await?;
    let base_repository = repository(git, &root, &base_remote, false).await?;
    if head_repository.split('/').next() != base_repository.split('/').next() {
        return Err(InvalidRemote);
    }
    Ok(PrTarget {
        head,
        base,
        head_remote,
        base_remote,
        head_repository,
        base_repository,
        common,
    })
}
