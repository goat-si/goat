//! Read generation context without changing the real Git index or object database.
use super::{map_git_error, non_interactive_env, GitActionError};
use crate::worktree::git::{Git, GitOptions};
use std::path::Path;

pub(super) struct CommitContext {
    pub summary: String,
    pub patch: String,
}
pub(super) struct RangeContext {
    pub commits: String,
    pub stat: String,
    pub patch: String,
}

async fn run(
    git: &Git,
    cwd: &Path,
    args: &[String],
    extra: &[(String, String)],
) -> Result<String, GitActionError> {
    run_limited(git, cwd, args, extra, 16 * 1024 * 1024, false).await
}

async fn run_limited(
    git: &Git,
    cwd: &Path,
    args: &[String],
    extra: &[(String, String)],
    max_stdout: usize,
    truncate: bool,
) -> Result<String, GitActionError> {
    let mut env = non_interactive_env();
    env.extend_from_slice(extra);
    let out = git
        .run(
            "git_actions.text_context",
            cwd,
            args,
            GitOptions {
                env,
                max_stdout: Some(max_stdout),
                ..Default::default()
            },
        )
        .await
        .map_err(map_git_error)?;
    if out.stdout_unfinished || (out.stdout_truncated && !truncate) {
        return Err(GitActionError::GitFailed(
            "Git context output was incomplete.".into(),
        ));
    }
    if out.stdout_truncated {
        Ok(format!("{}\n\n[truncated]", out.stdout))
    } else {
        Ok(out.stdout)
    }
}
fn args(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

// v1 apps/server/src/vcs/GitVcsDriverCore.ts:1937-2013 and
// apps/server/src/vcs/commitContextObjects.ts:26-62 @ 064e2b2814d.
pub(super) async fn prepare_commit_context(
    git: &Git,
    cwd: &Path,
    paths: Option<&[String]>,
) -> Result<Option<CommitContext>, GitActionError> {
    let tmp = tempfile::tempdir().map_err(|_| {
        GitActionError::GitFailed("Failed to prepare temporary commit context.".into())
    })?;
    let physical = std::fs::canonicalize(cwd).map_err(|_| {
        GitActionError::GitFailed("Failed to prepare temporary commit context.".into())
    })?;
    let index = run(git, cwd, &args(&["rev-parse", "--git-path", "index"]), &[]).await?;
    let objects = run(
        git,
        cwd,
        &args(&["rev-parse", "--git-path", "objects"]),
        &[],
    )
    .await?;
    let counts = run(git, cwd, &args(&["count-objects", "-v"]), &[]).await?;
    let object_dir = tmp.path().join("objects");
    std::fs::create_dir(&object_dir).map_err(|_| {
        GitActionError::GitFailed("Failed to prepare temporary commit context.".into())
    })?;
    let mut alternates = vec![physical.join(objects.trim()).to_string_lossy().into_owned()];
    alternates.extend(
        counts
            .lines()
            .filter_map(|line| line.strip_prefix("alternate: ").map(str::to_owned)),
    );
    let separator = if cfg!(windows) { ";" } else { ":" };
    let alternates = alternates
        .iter()
        .map(|s| {
            if s.starts_with('"') {
                s.clone()
            } else {
                format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
            }
        })
        .collect::<Vec<_>>()
        .join(separator);
    let tmp_index = tmp.path().join("index");
    let env = vec![
        (
            "GIT_INDEX_FILE".into(),
            tmp_index.to_string_lossy().into_owned(),
        ),
        (
            "GIT_OBJECT_DIRECTORY".into(),
            object_dir.to_string_lossy().into_owned(),
        ),
        ("GIT_ALTERNATE_OBJECT_DIRECTORIES".into(), alternates),
    ];
    let index = physical.join(index.trim());
    if index.exists() {
        std::fs::copy(index, &tmp_index).map_err(|_| {
            GitActionError::GitFailed("Failed to prepare temporary commit context.".into())
        })?;
        run(
            git,
            cwd,
            &args(&[
                "-c",
                "core.splitIndex=false",
                "-c",
                "splitIndex.sharedIndexExpire=never",
                "update-index",
                "--no-split-index",
            ]),
            &env,
        )
        .await?;
    } else {
        run(git, cwd, &args(&["read-tree", "--empty"]), &env).await?;
    }
    if let Some(paths) = paths {
        let head = git
            .run(
                "git_actions.text_context_head",
                cwd,
                &args(&["rev-parse", "--verify", "--quiet", "HEAD"]),
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_env(),
                    ..Default::default()
                },
            )
            .await
            .map_err(map_git_error)?;
        run(
            git,
            cwd,
            &args(&["read-tree", if head.success() { "HEAD" } else { "--empty" }]),
            &env,
        )
        .await?;
        let mut add = args(&["add", "-A", "--"]);
        add.extend(paths.iter().map(|p| format!(":(top,literal){p}")));
        run(git, cwd, &add, &env).await?;
    } else {
        run(git, cwd, &args(&["add", "-A"]), &env).await?;
    }
    let summary = run(
        git,
        cwd,
        &args(&[
            "-c",
            "diff.relative=false",
            "diff",
            "--cached",
            "--name-status",
        ]),
        &env,
    )
    .await?
    .trim()
    .to_owned();
    if summary.is_empty() {
        return Ok(None);
    }
    let patch = run_limited(
        git,
        cwd,
        &args(&[
            "-c",
            "diff.relative=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--cached",
            "--patch",
            "--minimal",
        ]),
        &env,
        49_000,
        true,
    )
    .await?;
    Ok(Some(CommitContext { summary, patch }))
}

// v1 apps/server/src/vcs/GitVcsDriverCore.ts:2517-2557 and gitGeneratedContextArgs.ts:1-35 @ 064e2b2814d.
pub(super) async fn read_range_context(
    git: &Git,
    cwd: &Path,
    base: &str,
) -> Result<RangeContext, GitActionError> {
    let commit_range = format!("{base}..HEAD");
    let diff_range = format!("{base}...HEAD");
    let commits = run_limited(
        git,
        cwd,
        &args(&[
            "log",
            "--oneline",
            "--no-color",
            "--no-decorate",
            "--no-show-signature",
            "--end-of-options",
            &commit_range,
        ]),
        &[],
        19_000,
        true,
    )
    .await?;
    let stat = run_limited(
        git,
        cwd,
        &args(&[
            "-c",
            "diff.relative=false",
            "diff",
            "--stat",
            "--no-color",
            "--end-of-options",
            &diff_range,
        ]),
        &[],
        19_000,
        true,
    )
    .await?;
    let patch = run_limited(
        git,
        cwd,
        &args(&[
            "-c",
            "diff.relative=false",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--patch",
            "--minimal",
            "--end-of-options",
            &diff_range,
        ]),
        &[],
        59_000,
        true,
    )
    .await?;
    Ok(RangeContext {
        commits,
        stat,
        patch,
    })
}
