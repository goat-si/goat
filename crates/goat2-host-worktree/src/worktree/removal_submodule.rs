//! Submodule unpushed-commit and local-tag checks for worktree removal.
//!
//! Replaces unconditional `git rev-list --count HEAD --all --not --remotes` so fetched remote
//! release tags on detached commits do not falsely block worktree removal, while genuine local
//! unpushed commits, branches, stashes, and local-only tags remain blocked.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::git::{Git, GitOptions, complete};
use super::super::git_admin_guard::{MAX_ADMIN_CONFIG_BYTES, read_regular_admin_file};

/// Bounded timeout for non-interactive `git ls-remote --tags` against a network remote.
const LS_REMOTE_TIMEOUT: Duration = Duration::from_secs(5);

struct RefRecord {
    refname: String,
    oid: String,
    commit_oid: Option<String>,
    needs_peel: bool,
}

fn non_interactive_git_env() -> Vec<(String, String)> {
    vec![
        ("GIT_TERMINAL_PROMPT".to_owned(), "0".to_owned()),
        ("GIT_ASKPASS".to_owned(), "true".to_owned()),
        ("SSH_ASKPASS".to_owned(), "true".to_owned()),
        ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
        ("GCM_INTERACTIVE".to_owned(), "never".to_owned()),
    ]
}

async fn read_git(git: &Git, cwd: &Path, args: &[&str], stdin: Option<String>) -> Option<String> {
    let out = git
        .run(
            "worktree.removal.submodule",
            cwd,
            args,
            GitOptions {
                allow_non_zero_exit: true,
                stdin,
                env: non_interactive_git_env(),
                ..Default::default()
            },
        )
        .await
        .ok()?;
    if !out.success() {
        return None;
    }
    complete("worktree.removal.submodule", cwd, &out).ok()?;
    Some(out.stdout.trim_end_matches('\n').to_string())
}

fn parse_ref_records(output: &str) -> Vec<RefRecord> {
    let mut records = Vec::new();
    for line in output.lines() {
        let mut parts = line.split('\t');
        let (Some(refname), Some(obj_type), Some(oid), Some(peeled_type), Some(peeled_oid)) = (
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
            parts.next(),
        ) else {
            continue;
        };
        if refname.is_empty() || oid.is_empty() {
            continue;
        }
        let (commit_oid, needs_peel) = if peeled_type == "commit" && !peeled_oid.is_empty() {
            (Some(peeled_oid.to_owned()), false)
        } else if obj_type == "commit" {
            (Some(oid.to_owned()), false)
        } else if obj_type == "tag" || peeled_type == "tag" {
            (None, true)
        } else {
            (None, false)
        };
        records.push(RefRecord {
            refname: refname.to_owned(),
            oid: oid.to_owned(),
            commit_oid,
            needs_peel,
        });
    }
    records
}

async fn resolve_nested_tag_commits(git: &Git, cwd: &Path, records: &mut [RefRecord]) {
    for rec in records.iter_mut().filter(|r| r.needs_peel) {
        let spec = format!("{}^{{commit}}", rec.refname);
        if let Some(oid) =
            read_git(git, cwd, &["rev-parse", "--verify", "--quiet", &spec], None).await
            && !oid.trim().is_empty()
        {
            rec.commit_oid = Some(oid.trim().to_owned());
        }
        rec.needs_peel = false;
    }
}

/// Resolve a remote URL to a local filesystem path when it refers to a local repository (never
/// performing network I/O or Windows UNC/SMB probes).
fn local_remote_path(submodule_path: &Path, raw_url: &str) -> Option<PathBuf> {
    let url = raw_url.trim();
    if url.is_empty() {
        return None;
    }
    // Never probe Windows UNC or network share paths (`\\server\share`, `//server/share`).
    if url.starts_with(r"\\") || url.starts_with("//") {
        return None;
    }
    if let Some(rest) = url.strip_prefix("file://") {
        let local = if let Some(after_local) = rest
            .strip_prefix("localhost/")
            .or_else(|| rest.strip_prefix("LOCALHOST/"))
        {
            format!("/{after_local}")
        } else if rest.starts_with('/') {
            rest.to_owned()
        } else {
            // Non-localhost `file://<host>/...` is a remote network share; never call `is_dir()`.
            return None;
        };
        // Reject `file:////server/share` (UNC share encoded under `file://`).
        if local.starts_with("//") || local.starts_with(r"\\") {
            return None;
        }
        let local_path = if cfg!(windows)
            && local.len() >= 3
            && local.as_bytes()[0] == b'/'
            && local.as_bytes()[1].is_ascii_alphabetic()
            && local.as_bytes()[2] == b':'
        {
            PathBuf::from(&local[1..])
        } else {
            PathBuf::from(local)
        };
        return local_path.is_dir().then_some(local_path);
    }
    if url.contains("://") {
        return None;
    }
    // Reject SCP-style `user@host:path` or `host:path`, while allowing Windows drive letters `C:\`.
    let bytes = url.as_bytes();
    let is_windows_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if !is_windows_drive && let Some(colon) = url.find(':') {
        let before = &url[..colon];
        if !before.contains('/') && !before.contains('\\') {
            return None;
        }
    }
    let candidate = {
        let p = Path::new(url);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            submodule_path.join(p)
        }
    };
    candidate.is_dir().then_some(candidate)
}

struct RemoteSummary {
    local_remote_tags: BTreeMap<String, BTreeSet<String>>,
    network_remotes: Vec<String>,
    configured_remote_urls: Vec<String>,
    all_local_remotes_queried: bool,
    has_any_remote: bool,
}

async fn collect_local_remote_tags(git: &Git, submodule_path: &Path) -> RemoteSummary {
    let mut summary = RemoteSummary {
        local_remote_tags: BTreeMap::new(),
        network_remotes: Vec::new(),
        configured_remote_urls: Vec::new(),
        all_local_remotes_queried: true,
        has_any_remote: false,
    };

    let Some(raw_remotes) = read_git(
        git,
        submodule_path,
        &["config", "--get-regexp", r"^remote\..*\.url$"],
        None,
    )
    .await
    else {
        summary.all_local_remotes_queried = false;
        return summary;
    };

    for line in raw_remotes.lines() {
        let Some((key, url)) = line.split_once(' ') else {
            continue;
        };
        let Some(remote_name) = key
            .strip_prefix("remote.")
            .and_then(|rest| rest.strip_suffix(".url"))
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        summary.has_any_remote = true;
        summary.configured_remote_urls.push(url.trim().to_owned());
        let Some(remote_dir) = local_remote_path(submodule_path, url) else {
            summary.network_remotes.push(remote_name.to_owned());
            continue;
        };
        let bare = !remote_dir.join(".git").exists() && remote_dir.join("HEAD").is_file();
        let runner = if bare {
            git.for_bare_repo(&remote_dir)
        } else {
            git.clone()
        };
        let Some(output) = read_git(
            &runner,
            &remote_dir,
            &[
                "for-each-ref",
                "--format=%(refname)\t%(objecttype)\t%(objectname)\t%(*objecttype)\t%(*objectname)",
                "refs/tags",
            ],
            None,
        )
        .await
        else {
            summary.all_local_remotes_queried = false;
            continue;
        };
        let mut records = parse_ref_records(&output);
        resolve_nested_tag_commits(&runner, &remote_dir, &mut records).await;
        for rec in records {
            let entry = summary.local_remote_tags.entry(rec.refname).or_default();
            entry.insert(rec.oid);
            if let Some(commit) = rec.commit_oid {
                entry.insert(commit);
            }
        }
    }
    summary
}

/// Query a network remote's tags via bounded non-interactive `git ls-remote --tags`.
/// Returns `(tags_map, all_succeeded)`. Never prompts or hangs; failures fail closed.
async fn query_network_remote_tags(
    git: &Git,
    submodule_path: &Path,
    remotes: &[String],
) -> (BTreeMap<String, BTreeSet<String>>, bool) {
    let mut tags: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut all_succeeded = true;

    for remote in remotes {
        let out = git
            .run(
                "worktree.removal.submodule.ls_remote_tags",
                submodule_path,
                &[
                    "-c",
                    "protocol.ext.allow=never",
                    "-c",
                    "core.fsmonitor=false",
                    "ls-remote",
                    "--tags",
                    "--",
                    remote,
                ],
                GitOptions {
                    allow_non_zero_exit: true,
                    env: non_interactive_git_env(),
                    timeout: Some(LS_REMOTE_TIMEOUT),
                    ..Default::default()
                },
            )
            .await;
        let Ok(out) = out else {
            all_succeeded = false;
            continue;
        };
        if !out.success()
            || complete(
                "worktree.removal.submodule.ls_remote_tags",
                submodule_path,
                &out,
            )
            .is_err()
        {
            all_succeeded = false;
            continue;
        }
        for line in out.stdout.lines() {
            let Some((oid, raw_ref)) = line.split_once('\t') else {
                continue;
            };
            let oid = oid.trim();
            let raw_ref = raw_ref.trim();
            if oid.is_empty() || !raw_ref.starts_with("refs/tags/") {
                continue;
            }
            let refname = raw_ref.strip_suffix("^{}").unwrap_or(raw_ref);
            tags.entry(refname.to_owned())
                .or_default()
                .insert(oid.to_owned());
        }
    }

    (tags, all_succeeded)
}

fn normalize_fetch_source(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    trimmed.strip_suffix(".git").unwrap_or(trimmed).to_owned()
}

fn fetch_source_matches_configured_remote(source: &str, configured_urls: &[String]) -> bool {
    let normalized_source = normalize_fetch_source(source);
    if normalized_source.is_empty() || normalized_source == "." {
        return false;
    }
    configured_urls.iter().any(|url| {
        let normalized_url = normalize_fetch_source(url);
        normalized_url == normalized_source
            || normalized_url
                .strip_prefix("file://")
                .is_some_and(|stripped| stripped == normalized_source)
    })
}

fn parse_fetch_head_tags(
    git_dir: &Path,
    configured_remote_urls: &[String],
) -> BTreeMap<String, BTreeSet<String>> {
    let mut tags: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let Ok(Some(text)) =
        read_regular_admin_file(&git_dir.join("FETCH_HEAD"), MAX_ADMIN_CONFIG_BYTES)
    else {
        return tags;
    };
    for line in text.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(oid), Some(_), Some(desc)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        if let Some(rest) = desc.strip_prefix("tag '")
            && let Some((name, source)) = rest.split_once("' of ")
            && !name.is_empty()
            && fetch_source_matches_configured_remote(source, configured_remote_urls)
        {
            tags.entry(format!("refs/tags/{name}"))
                .or_default()
                .insert(oid.trim().to_owned());
        }
    }
    tags
}

fn tag_matches_map(map: &BTreeMap<String, BTreeSet<String>>, rec: &RefRecord) -> bool {
    map.get(&rec.refname).is_some_and(|oids| {
        oids.contains(&rec.oid)
            || rec
                .commit_oid
                .as_deref()
                .is_some_and(|commit| oids.contains(commit))
    })
}

/// Verify a submodule has no unpushed commits (on `HEAD`, local branches, other local refs, or
/// local-only tags) and no local-only tags, without falsely blocking on fetched remote release
/// tags pointing to detached commits.
///
/// Remote-tag provenance requires positive evidence only (a matching local remote ref, a matching
/// `FETCH_HEAD` tag entry, or a bounded non-interactive `git ls-remote --tags` match). Packing or
/// reflog state is never treated as proof of remote existence.
pub(super) async fn check_unpushed_commits_and_tags(
    git: &Git,
    path: &Path,
    relative: &str,
) -> Result<(), String> {
    let git_dir_raw = read_git(
        git,
        path,
        &["rev-parse", "--path-format=absolute", "--git-dir"],
        None,
    )
    .await
    .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?;
    let git_dir = PathBuf::from(
        git_dir_raw
            .lines()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?,
    );

    let refs_raw = read_git(
        git,
        path,
        &[
            "for-each-ref",
            "--format=%(refname)\t%(objecttype)\t%(objectname)\t%(*objecttype)\t%(*objectname)",
        ],
        None,
    )
    .await
    .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?;
    let mut refs = parse_ref_records(&refs_raw);
    resolve_nested_tag_commits(git, path, &mut refs).await;

    let remote_summary = collect_local_remote_tags(git, path).await;
    let fetch_head_tags = parse_fetch_head_tags(&git_dir, &remote_summary.configured_remote_urls);

    let has_unproven_tag = refs.iter().any(|rec| {
        rec.refname.starts_with("refs/tags/")
            && !tag_matches_map(&remote_summary.local_remote_tags, rec)
            && !tag_matches_map(&fetch_head_tags, rec)
    });

    let (network_remote_tags, network_remotes_queried) =
        if has_unproven_tag && !remote_summary.network_remotes.is_empty() {
            query_network_remote_tags(git, path, &remote_summary.network_remotes).await
        } else {
            (BTreeMap::new(), remote_summary.network_remotes.is_empty())
        };

    let all_remotes_queried = remote_summary.has_any_remote
        && remote_summary.all_local_remotes_queried
        && network_remotes_queried;

    let mut positive_tips: BTreeSet<String> = BTreeSet::new();
    let mut remote_exclusions: BTreeSet<String> = BTreeSet::new();
    let mut local_only_tags: Vec<String> = Vec::new();

    if let Some(head_oid) = read_git(
        git,
        path,
        &["rev-parse", "--verify", "--quiet", "HEAD"],
        None,
    )
    .await
        && !head_oid.trim().is_empty()
    {
        positive_tips.insert(head_oid.trim().to_owned());
    }

    for rec in refs {
        if rec.refname == "refs/stash" {
            continue;
        }
        if rec.refname.starts_with("refs/remotes/") {
            if let Some(commit) = rec.commit_oid {
                remote_exclusions.insert(commit);
            }
            continue;
        }
        if rec.refname.starts_with("refs/tags/") {
            let proven_remote = tag_matches_map(&remote_summary.local_remote_tags, &rec)
                || tag_matches_map(&fetch_head_tags, &rec)
                || tag_matches_map(&network_remote_tags, &rec);
            if proven_remote {
                if let Some(commit) = rec.commit_oid {
                    remote_exclusions.insert(commit);
                }
            } else {
                local_only_tags.push(rec.refname);
                if let Some(commit) = rec.commit_oid {
                    positive_tips.insert(commit);
                }
            }
            continue;
        }
        // `refs/heads/*` and any other local refs (`refs/notes/*`, etc.) stay checked.
        if let Some(commit) = rec.commit_oid {
            positive_tips.insert(commit);
        }
    }

    if !positive_tips.is_empty() {
        let mut stdin = String::new();
        for tip in &positive_tips {
            stdin.push_str(tip);
            stdin.push('\n');
        }
        for exclude in &remote_exclusions {
            stdin.push('^');
            stdin.push_str(exclude);
            stdin.push('\n');
        }
        let local_commits = read_git(git, path, &["rev-list", "--count", "--stdin"], Some(stdin))
            .await
            .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?;
        if local_commits
            .trim()
            .parse::<u64>()
            .ok()
            .is_none_or(|count| count > 0)
        {
            return Err(format!("submodule {relative} has unpushed commits"));
        }
    }

    if !local_only_tags.is_empty() {
        if all_remotes_queried {
            return Err(format!("submodule {relative} has unpushed local-only tags"));
        }
        return Err(format!(
            "submodule {relative} tags could not be verified against remotes"
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn run_git(cwd: &Path, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_AUTHOR_NAME", "GOAT Test")
            .env("GIT_AUTHOR_EMAIL", "test@goat.local")
            .env("GIT_COMMITTER_NAME", "GOAT Test")
            .env("GIT_COMMITTER_EMAIL", "test@goat.local")
            .env("GIT_ALLOW_PROTOCOL", "file")
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {args:?} failed in {}: {}",
            cwd.display(),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn setup_submodule_with_detached_remote_tag() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("sub-origin.git");
        let seed = dir.path().join("sub-seed");
        let sub = dir.path().join("sub-checkout");
        run_git(
            dir.path(),
            &[
                "init",
                "-q",
                "--bare",
                "-b",
                "main",
                origin.to_str().unwrap(),
            ],
        );
        run_git(
            dir.path(),
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                seed.to_str().unwrap(),
            ],
        );

        std::fs::write(seed.join("f.txt"), "base\n").unwrap();
        run_git(&seed, &["add", "f.txt"]);
        run_git(&seed, &["commit", "-q", "-m", "base"]);
        run_git(&seed, &["push", "-q", "origin", "HEAD:main"]);

        // Detached release commit reachable ONLY from a remote release tag, not from origin/main.
        run_git(&seed, &["checkout", "-q", "--detach", "HEAD"]);
        std::fs::write(seed.join("f.txt"), "release-1.0\n").unwrap();
        run_git(&seed, &["add", "f.txt"]);
        run_git(&seed, &["commit", "-q", "-m", "release v1.0.0"]);
        run_git(&seed, &["tag", "-a", "v1.0.0", "-m", "Release 1.0.0"]);
        run_git(&seed, &["push", "-q", "origin", "tag", "v1.0.0"]);
        run_git(&seed, &["checkout", "-q", "main"]);

        run_git(
            dir.path(),
            &[
                "clone",
                "-q",
                origin.to_str().unwrap(),
                sub.to_str().unwrap(),
            ],
        );
        (dir, origin, sub)
    }

    #[tokio::test]
    async fn allows_fetched_remote_release_tag_on_detached_commit_and_blocks_local_work() {
        let (_dir, _origin, sub) = setup_submodule_with_detached_remote_tag();
        let git = Git::default();

        // Confirm old `HEAD --all --not --remotes` would have falsely counted >= 1.
        let legacy = read_git(
            &git,
            &sub,
            &["rev-list", "--count", "HEAD", "--all", "--not", "--remotes"],
            None,
        )
        .await
        .unwrap();
        assert_eq!(legacy.trim(), "1");

        // 1. Fetched remote release tag on detached commit must NOT falsely block removal.
        check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect("fetched remote tag should not block removal");

        // 2. Detached HEAD pinned directly at the fetched remote release tag must also pass.
        run_git(&sub, &["checkout", "-q", "--detach", "v1.0.0"]);
        check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect("HEAD at fetched remote release tag should not block removal");

        // 3. Local commit on top of detached HEAD MUST block.
        std::fs::write(sub.join("local.txt"), "wip\n").unwrap();
        run_git(&sub, &["add", "local.txt"]);
        run_git(&sub, &["commit", "-q", "-m", "local detached commit"]);
        let err = check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect_err("local detached commit must block");
        assert!(err.contains("unpushed commits"), "{err}");

        // 4. Local-only tag preserving that detached commit after moving HEAD back to main MUST block.
        run_git(&sub, &["tag", "local-wip"]);
        run_git(&sub, &["checkout", "-q", "main"]);
        let err = check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect_err("local-only tag on unpushed commit must block");
        assert!(err.contains("unpushed commits"), "{err}");

        // Remove the unpushed-commit tag and verify clean again, then test local-only tag on pushed commit.
        run_git(&sub, &["tag", "-d", "local-wip"]);
        check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect("clean after removing local tag");
        run_git(&sub, &["tag", "local-only-on-main"]);
        let err = check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect_err("local-only tag on pushed commit must block");
        assert!(err.contains("local-only tags"), "{err}");
        run_git(&sub, &["tag", "-d", "local-only-on-main"]);

        // 5. Local unpushed branch MUST block.
        run_git(&sub, &["checkout", "-q", "-b", "feat/local"]);
        std::fs::write(sub.join("branch.txt"), "branch\n").unwrap();
        run_git(&sub, &["add", "branch.txt"]);
        run_git(&sub, &["commit", "-q", "-m", "local branch commit"]);
        let err = check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect_err("unpushed branch must block");
        assert!(err.contains("unpushed commits"), "{err}");
    }

    #[tokio::test]
    async fn blocks_packed_local_tag_and_nested_annotated_tag_on_unpushed_commit() {
        let (_dir, _origin, sub) = setup_submodule_with_detached_remote_tag();
        let git = Git::default();

        // Point origin to an unreachable network URL so local-remote inspection cannot answer.
        run_git(
            &sub,
            &[
                "remote",
                "set-url",
                "origin",
                "https://127.0.0.1:1/unreachable.git",
            ],
        );

        // Create a detached local commit, tag it with a nested annotated tag (tag -> tag -> commit),
        // return to main, expire reflogs, and pack all refs. This MUST remain blocked (fail-closed).
        run_git(&sub, &["checkout", "-q", "--detach", "main"]);
        std::fs::write(sub.join("secret_work.txt"), "precious\n").unwrap();
        run_git(&sub, &["add", "secret_work.txt"]);
        run_git(&sub, &["commit", "-q", "-m", "unpushed work"]);
        run_git(&sub, &["tag", "-a", "inner-tag", "-m", "inner"]);
        run_git(
            &sub,
            &["tag", "-a", "nested-tag", "-m", "outer", "inner-tag"],
        );
        run_git(&sub, &["tag", "-d", "inner-tag"]);
        run_git(&sub, &["checkout", "-q", "main"]);
        run_git(&sub, &["reflog", "expire", "--expire=now", "--all"]);
        run_git(&sub, &["pack-refs", "--all"]);

        let err = check_unpushed_commits_and_tags(&git, &sub, "vendor/lib")
            .await
            .expect_err("packed nested local tag on unpushed commit must block");
        assert!(err.contains("unpushed commits"), "{err}");
    }

    #[test]
    fn local_remote_path_rejects_unc_and_non_localhost_file_urls() {
        let base = Path::new("/tmp/sub");
        for remote in [
            r"\\server\share\repo.git",
            "//server/share/repo.git",
            "file:////server/share/repo.git",
            "file://server/share/repo.git",
            "https://example.com/org/repo.git",
            "git@github.com:org/repo.git",
        ] {
            assert!(
                local_remote_path(base, remote).is_none(),
                "must reject remote path {remote}"
            );
        }
        assert!(!fetch_source_matches_configured_remote(
            ".",
            &["https://example.com/org/repo.git".to_owned()]
        ));
    }
}
