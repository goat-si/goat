//! Read generation context without changing the real Git index or object database.
use super::{GitActionError, non_interactive_env};
use crate::worktree::git::{Git, GitCommandError, GitOptions};
use std::io::Read;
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

fn context_git_error(error: GitCommandError) -> GitActionError {
    // Git::run has already redacted stderr; do not return its command or stderr to callers.
    tracing::debug!(detail = %error.detail, "git generation context failed");
    if error.reason == crate::worktree::git::GitFailureReason::Spawn
        && error.detail.contains("Vault fence")
    {
        return GitActionError::GitFailed("The Vault fence refused the Git start.".into());
    }
    GitActionError::GitFailed("Could not read the changes to describe.".into())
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
        .map_err(context_git_error)?;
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

pub(super) fn copy_index(source: &Path, destination: &Path) -> std::io::Result<()> {
    // v1 GitVcsDriverCore.ts:1959-1966 @ 064e2b2814d preserves the index's
    // whole-second timestamp so Git handles racy index entries consistently.
    let modified = goat2_host_kit::fenced_files::named_by_git::copy(source, destination)?;
    let seconds = modified
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let timestamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    std::fs::OpenOptions::new()
        .write(true)
        .open(destination)?
        .set_times(
            std::fs::FileTimes::new()
                .set_accessed(timestamp)
                .set_modified(timestamp),
        )?;
    Ok(())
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
    // git reads GIT_ALTERNATE_OBJECT_DIRECTORIES as plain paths: git for Windows cannot open a verbatim
    // `\\?\C:\...` one (canonicalize-verbatim-path), so the canonical folder is handed over in its plain form.
    let physical = std::fs::canonicalize(cwd)
        .map(|path| goat2_engine_api::verbatim::plain_path(&path).into_owned())
        .map_err(|_| {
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
    let fenced = goat2_engine_api::vault_fence::installed().is_some();
    let was_missing = !fenced && !index.exists();
    let copy = if was_missing {
        Err(std::io::ErrorKind::NotFound.into())
    } else {
        copy_index(&index, &tmp_index)
    };
    match copy {
        Ok(()) => {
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
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && (fenced || was_missing) => {
            run(git, cwd, &args(&["read-tree", "--empty"]), &env).await?;
        }
        Err(error) => {
            let detail = if error.to_string().contains("Vault fence") {
                format!("Failed to prepare temporary commit context: {error}")
            } else {
                "Failed to prepare temporary commit context.".into()
            };
            return Err(GitActionError::GitFailed(detail));
        }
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
            .map_err(context_git_error)?;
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
        check_conflict_markers(git, cwd, &env).await?;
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
        // v1 GitVcsDriverCore.ts:1988-1993 @ 064e2b2814d still permits an
        // empty staged diff when completing a merge.
        let merge_head = run(
            git,
            cwd,
            &args(&["rev-parse", "--git-path", "MERGE_HEAD"]),
            &[],
        )
        .await?;
        if !physical.join(merge_head.trim()).exists() {
            return Ok(None);
        }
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

// v1 packages/source-control-github/src/server/gitHubChangeRequestTemplate.ts:8-32, 35-208
// @ 064e2b2814d: inspect committed regular blobs, never follow worktree symlinks.
pub(super) async fn list_pr_templates(
    git: &Git,
    cwd: &Path,
    base: &str,
) -> Result<Vec<(String, String)>, GitActionError> {
    let paths = [
        ".github/pull_request_template.md",
        ".github/PULL_REQUEST_TEMPLATE.md",
        ".github/pull_request_template.txt",
        ".github/PULL_REQUEST_TEMPLATE.txt",
        "pull_request_template.md",
        "PULL_REQUEST_TEMPLATE.md",
        "pull_request_template.txt",
        "PULL_REQUEST_TEMPLATE.txt",
        "docs/pull_request_template.md",
        "docs/PULL_REQUEST_TEMPLATE.md",
        "docs/pull_request_template.txt",
        "docs/PULL_REQUEST_TEMPLATE.txt",
    ];
    let dirs = [
        ".github/PULL_REQUEST_TEMPLATE",
        ".github/pull_request_template",
        "PULL_REQUEST_TEMPLATE",
        "pull_request_template",
        "docs/PULL_REQUEST_TEMPLATE",
        "docs/pull_request_template",
    ];
    let mut grep = args(&[
        "grep",
        "-G",
        "--no-color",
        "-l",
        "-z",
        "--full-name",
        "--no-recurse-submodules",
        "-e",
        "^",
        base,
        "--",
    ]);
    grep.extend(
        paths
            .iter()
            .map(|path| format!(":(top,icase,literal){path}")),
    );
    let found = git
        .run(
            "git_actions.pr_template_paths",
            cwd,
            &grep,
            GitOptions {
                allow_non_zero_exit: true,
                max_stdout: Some(100_000),
                env: non_interactive_env(),
                ..Default::default()
            },
        )
        .await
        .map_err(context_git_error)?;
    if found.stdout_truncated || found.stdout_unfinished || !matches!(found.exit_code, Some(0 | 1))
    {
        return Err(GitActionError::GitFailed(
            "Could not list pull request templates.".into(),
        ));
    }
    let extra: Vec<String> = found
        .stdout
        .split('\0')
        .filter_map(|entry| entry.strip_prefix(&format!("{base}:")))
        .map(str::to_owned)
        .collect();
    let mut command = args(&["ls-tree", "-r", "-z", "--full-tree", base, "--"]);
    command.extend(paths.iter().map(|s| (*s).to_owned()));
    command.extend(extra);
    command.extend(dirs.iter().map(|s| (*s).to_owned()));
    let tree = run_limited(git, cwd, &command, &[], 100_000, false).await?;
    let entries: Vec<(&str, &str)> = tree
        .split('\0')
        .filter_map(|record| {
            let (meta, path) = record.split_once('\t')?;
            let mut fields = meta.split_whitespace();
            let mode = fields.next()?;
            let kind = fields.next()?;
            let oid = fields.next()?;
            if !matches!(mode, "100644" | "100755")
                || kind != "blob"
                || !(40..=64).contains(&oid.len())
                || !oid.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return None;
            }
            Some((path, oid))
        })
        .collect();
    let mut choices = Vec::new();
    let mut candidate_count = 0;
    for (path, oid) in entries {
        let regular = paths.iter().any(|name| path.eq_ignore_ascii_case(name));
        let in_directory = dirs.iter().any(|dir| {
            path.strip_prefix(&format!("{dir}/")).is_some_and(|rest| {
                !rest.is_empty()
                    && !rest.contains('/')
                    && !rest.contains('\\')
                    && (rest.to_ascii_lowercase().ends_with(".md")
                        || rest.to_ascii_lowercase().ends_with(".txt"))
            })
        });
        if !regular && !in_directory {
            continue;
        }
        candidate_count += 1;
        if candidate_count > 64 {
            return Err(GitActionError::Precondition(
                "Too many pull request templates.".into(),
            ));
        }
        let output = git
            .run(
                "git_actions.pr_template_blob",
                cwd,
                &args(&["cat-file", "blob", oid]),
                GitOptions {
                    raw_stdout: true,
                    max_stdout: Some(8000),
                    env: non_interactive_env(),
                    ..Default::default()
                },
            )
            .await
            .map_err(context_git_error)?;
        if output.stdout_truncated {
            return Err(GitActionError::Precondition(
                "A pull request template exceeds the 8000-byte limit.".into(),
            ));
        }
        if output.stdout_unfinished {
            return Err(GitActionError::GitFailed(
                "Could not read a complete pull request template.".into(),
            ));
        }
        if output
            .stdout_bytes
            .iter()
            .any(|byte| *byte == 0 || (*byte < 0x20 && !matches!(*byte, b'\n' | b'\r' | b'\t')))
        {
            continue;
        }
        let Ok(content) = std::str::from_utf8(&output.stdout_bytes) else {
            continue;
        };
        if !content.trim().is_empty() {
            choices.push((path.to_owned(), content.trim().to_owned()));
        }
    }
    Ok(choices)
}

pub(super) async fn read_pr_template(git: &Git, cwd: &Path, base: &str) -> Option<String> {
    let choices = list_pr_templates(git, cwd, base).await.ok()?;
    let groups: &[&[&str]] = &[
        &[
            ".github/pull_request_template.md",
            ".github/PULL_REQUEST_TEMPLATE.md",
            ".github/pull_request_template.txt",
            ".github/PULL_REQUEST_TEMPLATE.txt",
        ],
        &[
            "pull_request_template.md",
            "PULL_REQUEST_TEMPLATE.md",
            "pull_request_template.txt",
            "PULL_REQUEST_TEMPLATE.txt",
        ],
        &[
            "docs/pull_request_template.md",
            "docs/PULL_REQUEST_TEMPLATE.md",
            "docs/pull_request_template.txt",
            "docs/PULL_REQUEST_TEMPLATE.txt",
        ],
    ];
    for group in groups {
        for name in *group {
            if let Some((_, content)) = choices.iter().find(|(path, _)| path.as_str() == *name) {
                return Some(content.clone());
            }
        }
        if let Some((_, content)) = choices
            .iter()
            .find(|(path, _)| group.iter().any(|name| path.eq_ignore_ascii_case(name)))
        {
            return Some(content.clone());
        }
    }
    for dir in [
        ".github/PULL_REQUEST_TEMPLATE",
        ".github/pull_request_template",
        "PULL_REQUEST_TEMPLATE",
        "pull_request_template",
        "docs/PULL_REQUEST_TEMPLATE",
        "docs/pull_request_template",
    ] {
        let prefix = format!("{dir}/");
        let mut matching = choices.iter().filter(|(path, _)| path.starts_with(&prefix));
        let first = matching.next();
        if first.is_some() {
            return if matching.next().is_none() {
                first.map(|(_, content)| content.clone())
            } else {
                None
            };
        }
    }
    None
}

pub(super) async fn read_provider_template(
    git: &Git,
    cwd: &Path,
    base: &str,
    provider: super::GitTemplateProvider,
) -> Option<String> {
    use super::GitTemplateProvider;
    if provider == GitTemplateProvider::Github {
        return read_pr_template(git, cwd, base).await;
    }
    if provider == GitTemplateProvider::None {
        return None;
    }
    if provider == GitTemplateProvider::AzureDevops {
        let root = run_limited(
            git,
            cwd,
            &args(&["ls-tree", "-z", "--full-tree", base]),
            &[],
            100_000,
            false,
        )
        .await
        .ok()?;
        for directory in [".azuredevops", ".vsts", "docs", ""] {
            let mut listings = Vec::new();
            if directory.is_empty() {
                listings.push(root.clone());
            } else {
                for record in root.split('\0') {
                    let Some((meta, name)) = record.split_once('\t') else {
                        continue;
                    };
                    let mut fields = meta.split_whitespace();
                    if fields.next() != Some("040000")
                        || fields.next() != Some("tree")
                        || !name.eq_ignore_ascii_case(directory)
                    {
                        continue;
                    }
                    let Some(oid) = fields.next() else {
                        continue;
                    };
                    listings.push(
                        run_limited(
                            git,
                            cwd,
                            &args(&["ls-tree", "-z", "--full-tree", oid]),
                            &[],
                            100_000,
                            false,
                        )
                        .await
                        .ok()?,
                    );
                }
            }
            for listing in listings {
                for record in listing.split('\0') {
                    let Some((meta, name)) = record.split_once('\t') else {
                        continue;
                    };
                    if !name.eq_ignore_ascii_case("pull_request_template.md")
                        && !name.eq_ignore_ascii_case("pull_request_template.txt")
                    {
                        continue;
                    }
                    let mut fields = meta.split_whitespace();
                    if !matches!(fields.next(), Some("100644" | "100755"))
                        || fields.next() != Some("blob")
                    {
                        continue;
                    }
                    let oid = fields.next()?;
                    let content =
                        run_limited(git, cwd, &args(&["cat-file", "blob", oid]), &[], 8000, true)
                            .await
                            .ok()?;
                    return (!content.trim().is_empty()).then(|| content.trim().to_owned());
                }
            }
        }
        return None;
    }
    let paths: Vec<String> = match provider {
        GitTemplateProvider::Gitlab => vec![".gitlab/merge_request_templates/".into()],
        GitTemplateProvider::Forgejo => ["", ".forgejo/", ".gitea/", ".github/", "docs/"]
            .into_iter()
            .flat_map(|dir| {
                [
                    format!("{dir}PULL_REQUEST_TEMPLATE.md"),
                    format!("{dir}pull_request_template.md"),
                ]
            })
            .collect(),
        _ => unreachable!(),
    };
    let mut command = args(&["ls-tree", "-r", "-z", "--full-tree", base, "--"]);
    command.extend(paths.clone());
    let tree = run_limited(git, cwd, &command, &[], 100_000, false)
        .await
        .ok()?;
    let entries: Vec<(&str, &str)> = tree
        .split('\0')
        .filter_map(|record| {
            let (meta, path) = record.split_once('\t')?;
            let mut fields = meta.split_whitespace();
            let mode = fields.next()?;
            let kind = fields.next()?;
            let oid = fields.next()?;
            if !matches!(mode, "100644" | "100755")
                || kind != "blob"
                || !(40..=64).contains(&oid.len())
                || !oid.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return None;
            }
            Some((path, oid))
        })
        .collect();
    if provider == GitTemplateProvider::Forgejo {
        for candidate in &paths {
            let Some((_, oid)) = entries.iter().find(|(path, _)| path == candidate) else {
                continue;
            };
            let content = run_limited(git, cwd, &args(&["cat-file", "blob", oid]), &[], 8000, true)
                .await
                .ok()?;
            if !content.trim().is_empty() {
                return Some(content.trim().to_owned());
            }
        }
        return None;
    }
    let selected = match provider {
        GitTemplateProvider::Gitlab => entries.iter().find(|(path, _)| {
            path.eq_ignore_ascii_case(".gitlab/merge_request_templates/default.md")
        }),
        _ => None,
    }?;
    let content = run_limited(
        git,
        cwd,
        &args(&["cat-file", "blob", selected.1]),
        &[],
        8000,
        true,
    )
    .await
    .ok()?;
    (!content.trim().is_empty()).then(|| content.trim().to_owned())
}

// v1 apps/server/src/git/GitManager.ts:441-473,491-521 @ 064e2b2814d.
// CLAUDE.md depends on the selected provider, which the W2 adapter must supply.
#[cfg(test)]
pub(super) async fn read_style_examples(git: &Git, cwd: &Path) -> String {
    read_style_examples_for_writer(git, cwd, false).await
}

pub(super) async fn read_style_examples_for_writer(git: &Git, cwd: &Path, claude: bool) -> String {
    let subjects = run(
        git,
        cwd,
        &args(&[
            "log",
            "-n",
            "20",
            "--no-merges",
            "--no-show-signature",
            "--pretty=format:%s",
        ]),
        &[],
    )
    .await
    .unwrap_or_default();
    let subjects: Vec<_> = subjects
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let mut parts = Vec::new();
    if !subjects.is_empty() {
        parts.push(format!(
            "Recent commit subjects from this repository:\n{}",
            subjects.join("\n")
        ));
    }
    let agents = read_instruction_file(cwd, "AGENTS.md");
    if let Some(content) = &agents
        && !content.trim().is_empty()
    {
        parts.push(format!("Local AGENTS.md:\n{}", content.trim()));
    }
    if claude
        && let Some(content) = read_instruction_file(cwd, "CLAUDE.md")
        && !content.trim().is_empty()
        && agents.as_deref().map(str::trim) != Some(content.trim())
    {
        parts.push(format!("Local CLAUDE.md:\n{}", content.trim()));
    }
    parts.join("\n\n")
}

pub(super) fn read_bounded_agents(reader: &mut impl Read) -> Option<String> {
    let mut bytes = Vec::new();
    reader.take(20_001).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 20_000 {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn read_instruction_file(cwd: &Path, name: &str) -> Option<String> {
    let root = std::fs::canonicalize(cwd).ok()?;
    let candidate = root.join(name);
    // v1 resolves repository-internal symlinks for either instruction file.
    // Open the canonical target without following a final symlink and verify
    // the opened inode against the canonical path before reading.
    let candidate = std::fs::canonicalize(candidate).ok()?;
    if candidate == root || !candidate.starts_with(&root) {
        return None;
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let mut file = options.open(&candidate).ok()?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() || opened.len() > 20_000 {
        return None;
    }
    let canonical = std::fs::canonicalize(candidate).ok()?;
    if canonical == root || !canonical.starts_with(&root) {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let target = std::fs::metadata(canonical).ok()?;
        if opened.dev() != target.dev() || opened.ino() != target.ino() {
            return None;
        }
    }
    read_bounded_agents(&mut file)
}

// v1 apps/server/src/vcs/commitConflictMarkers.ts:17-117 @ 064e2b2814d. A lone
// `=======` can be ordinary text; reject only a file with reported opening and
// closing markers. Inspect the temporary index, never resolve the real index.
async fn check_conflict_markers(
    git: &Git,
    cwd: &Path,
    extra: &[(String, String)],
) -> Result<(), GitActionError> {
    let unmerged = run(
        git,
        cwd,
        &args(&[
            "-c",
            "diff.relative=false",
            "diff",
            "--name-only",
            "--diff-filter=U",
            "-z",
        ]),
        extra,
    )
    .await?;
    let paths: Vec<&str> = unmerged.split('\0').filter(|p| !p.is_empty()).collect();
    if paths.is_empty() {
        return Ok(());
    }
    let mut check_args = args(&[
        "-c",
        "diff.relative=false",
        "diff",
        "--check",
        "--no-color",
        "--",
    ]);
    check_args.extend(paths.iter().map(|p| format!(":(top,literal){p}")));
    let mut env = non_interactive_env();
    env.extend_from_slice(extra);
    let check = git
        .run(
            "git_actions.conflict_markers",
            cwd,
            &check_args,
            GitOptions {
                env: env.clone(),
                allow_non_zero_exit: true,
                max_stdout: Some(16 * 1024 * 1024),
                ..Default::default()
            },
        )
        .await
        .map_err(context_git_error)?;
    if check.stdout_truncated || check.stdout_unfinished || !matches!(check.exit_code, Some(0 | 2))
    {
        return Err(GitActionError::GitFailed(
            "Could not verify merge conflict markers.".into(),
        ));
    }
    let mut empty_tree = None;
    let mut conflicted = Vec::new();
    for path in paths {
        let prefix = format!("{path}:");
        let lines: std::collections::BTreeSet<usize> = check
            .stdout
            .lines()
            .filter_map(|line| line.strip_prefix(&prefix))
            .filter_map(|line| line.strip_suffix(": leftover conflict marker"))
            .filter_map(|line| line.parse::<usize>().ok())
            .filter_map(|line| line.checked_sub(1))
            .collect();
        if lines.is_empty() {
            continue;
        }
        let tree = match &empty_tree {
            Some(tree) => tree,
            None => {
                let output = git
                    .run(
                        "git_actions.empty_tree",
                        cwd,
                        &args(&["hash-object", "-t", "tree", "--stdin"]),
                        GitOptions {
                            env: env.clone(),
                            stdin: Some(String::new()),
                            ..Default::default()
                        },
                    )
                    .await
                    .map_err(context_git_error)?;
                empty_tree.insert(output.stdout.trim().to_owned())
            }
        };
        let diff = run(
            git,
            cwd,
            &args(&[
                "-c",
                "diff.relative=false",
                "diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--text",
                tree,
                "--",
                &format!(":(top,literal){path}"),
            ]),
            extra,
        )
        .await?;
        let mut diff_lines = diff.lines();
        if !diff_lines.by_ref().any(|line| line.starts_with("@@")) {
            return Err(GitActionError::GitFailed(
                "Could not verify merge conflict markers.".into(),
            ));
        }
        let content: Vec<&str> = diff_lines
            .filter_map(|line| line.strip_prefix('+'))
            .collect();
        let has_marker = |marker: char| {
            content
                .iter()
                .enumerate()
                .any(|(index, line)| lines.contains(&index) && line.starts_with(marker))
        };
        if has_marker('<') && has_marker('>') {
            conflicted.push(path);
        }
    }
    if !conflicted.is_empty() {
        return Err(GitActionError::Precondition(format!(
            "Cannot commit with unresolved merge conflicts in {}. Resolve them, then commit.",
            conflicted.join(", ")
        )));
    }
    Ok(())
}
