//! Submodule unpushed-commit and local-tag checks for worktree removal.
//!
//! Replaces unconditional `git rev-list --count HEAD --all --not --remotes` so fetched remote
//! release tags on detached commits do not falsely block worktree removal, while genuine local
//! unpushed commits, branches, stashes, and local-only tags remain blocked.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::super::git::{Git, GitOptions, complete};
use super::super::git_admin_guard::{MAX_ADMIN_CONFIG_BYTES, read_regular_admin_file};

struct RefRecord {
    refname: String,
    oid: String,
    commit_oid: Option<String>,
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
        let commit_oid = if peeled_type == "commit" && !peeled_oid.is_empty() {
            Some(peeled_oid.to_owned())
        } else if obj_type == "commit" {
            Some(oid.to_owned())
        } else {
            None
        };
        records.push(RefRecord {
            refname: refname.to_owned(),
            oid: oid.to_owned(),
            commit_oid,
        });
    }
    records
}

/// Resolve a remote URL to a local filesystem path when it refers to a local repository (never
/// performing network I/O for `http(s)://`, `ssh://`, `git://`, or SCP-style `host:path` URLs).
fn local_remote_path(submodule_path: &Path, raw_url: &str) -> Option<PathBuf> {
    let url = raw_url.trim();
    if url.is_empty() {
        return None;
    }
    if let Some(rest) = url.strip_prefix("file://") {
        // Strip optional `localhost` host part in `file://localhost/path`.
        let local = rest.strip_prefix("localhost").unwrap_or(rest);
        let path = PathBuf::from(local);
        return path.is_dir().then_some(path);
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

async fn collect_local_remote_tags(
    git: &Git,
    submodule_path: &Path,
) -> (bool, bool, BTreeMap<String, BTreeSet<String>>) {
    let mut has_local_remote = false;
    let mut has_network_remote = false;
    let mut remote_tags: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    let Some(raw_remotes) = read_git(
        git,
        submodule_path,
        &["config", "--get-regexp", r"^remote\..*\.url$"],
        None,
    )
    .await
    else {
        return (false, false, remote_tags);
    };

    for line in raw_remotes.lines() {
        let Some((_, url)) = line.split_once(' ') else {
            continue;
        };
        let Some(remote_dir) = local_remote_path(submodule_path, url) else {
            has_network_remote = true;
            continue;
        };
        has_local_remote = true;
        let bare = !remote_dir.join(".git").exists() && remote_dir.join("HEAD").is_file();
        let runner = if bare {
            git.for_bare_repo(&remote_dir)
        } else {
            git.clone()
        };
        if let Some(output) = read_git(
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
        {
            for rec in parse_ref_records(&output) {
                let entry = remote_tags.entry(rec.refname).or_default();
                entry.insert(rec.oid);
                if let Some(commit) = rec.commit_oid {
                    entry.insert(commit);
                }
            }
        }
    }
    (has_local_remote, has_network_remote, remote_tags)
}

fn parse_fetch_head_tags(git_dir: &Path) -> BTreeMap<String, BTreeSet<String>> {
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
            && let Some((name, _)) = rest.split_once("' of ")
            && !name.is_empty()
        {
            tags.entry(format!("refs/tags/{name}"))
                .or_default()
                .insert(oid.trim().to_owned());
        }
    }
    tags
}

fn parse_packed_tags(git_dir: &Path) -> BTreeMap<String, BTreeSet<String>> {
    let mut tags: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let Ok(Some(text)) =
        read_regular_admin_file(&git_dir.join("packed-refs"), MAX_ADMIN_CONFIG_BYTES)
    else {
        return tags;
    };
    let mut last_tag: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(peeled) = trimmed.strip_prefix('^') {
            if let Some(refname) = last_tag.as_deref() {
                tags.entry(refname.to_owned())
                    .or_default()
                    .insert(peeled.trim().to_owned());
            }
            continue;
        }
        if let Some((oid, refname)) = trimmed.split_once(' ')
            && refname.starts_with("refs/tags/")
        {
            tags.entry(refname.to_owned())
                .or_default()
                .insert(oid.to_owned());
            last_tag = Some(refname.to_owned());
        } else {
            last_tag = None;
        }
    }
    tags
}

async fn collect_locally_created_commits(git: &Git, path: &Path) -> BTreeSet<String> {
    let mut created = BTreeSet::new();
    let Some(output) = read_git(git, path, &["log", "-g", "--all", "--format=%H\t%gs"], None).await
    else {
        return created;
    };
    for line in output.lines() {
        let Some((oid, subject)) = line.split_once('\t') else {
            continue;
        };
        let lower = subject.trim().to_ascii_lowercase();
        let is_local_creation = lower.starts_with("commit")
            || lower.starts_with("rebase")
            || lower.starts_with("cherry-pick")
            || lower.starts_with("merge")
            || lower.starts_with("revert")
            || lower.starts_with("pull");
        if is_local_creation && !oid.is_empty() {
            created.insert(oid.to_owned());
        }
    }
    created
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
pub(super) async fn check_unpushed_commits_and_tags(
    git: &Git,
    path: &Path,
    relative: &str,
) -> Result<(), String> {
    let git_dirs_raw = read_git(
        git,
        path,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
        None,
    )
    .await
    .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?;
    let mut dir_lines = git_dirs_raw
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let git_dir = PathBuf::from(
        dir_lines
            .next()
            .ok_or_else(|| format!("submodule {relative} commits could not be inspected"))?,
    );
    let common_dir = dir_lines
        .next()
        .map(PathBuf::from)
        .unwrap_or_else(|| git_dir.clone());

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
    let refs = parse_ref_records(&refs_raw);

    let (has_local_remote, has_network_remote, local_remote_tags) =
        collect_local_remote_tags(git, path).await;
    let fetch_head_tags = parse_fetch_head_tags(&git_dir);
    let packed_tags = parse_packed_tags(&common_dir);
    let locally_created_commits = collect_locally_created_commits(git, path).await;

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
            let loose_exists =
                common_dir.join(&rec.refname).exists() || git_dir.join(&rec.refname).exists();
            let is_locally_created = rec
                .commit_oid
                .as_deref()
                .is_some_and(|commit| locally_created_commits.contains(commit));
            let proven_remote = tag_matches_map(&local_remote_tags, &rec)
                || tag_matches_map(&fetch_head_tags, &rec)
                || (!has_local_remote
                    && has_network_remote
                    && !loose_exists
                    && !is_locally_created
                    && tag_matches_map(&packed_tags, &rec));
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

    if has_local_remote && !has_network_remote && !local_only_tags.is_empty() {
        return Err(format!("submodule {relative} has unpushed local-only tags"));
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
}
