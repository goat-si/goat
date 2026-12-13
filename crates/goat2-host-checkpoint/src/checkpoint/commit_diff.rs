//! Read a single authorized local commit without checkpoint range rewriting.

use std::path::Path;

use goat2_contracts::{DiffList, DiffListState, DiffScope, RunId, ThreadId};

use super::{CheckpointService, Git, GitError, diff, is_oid, parse_raw_numstat, totals};

impl CheckpointService {
    pub async fn commit_diff(
        &self,
        thread: &ThreadId,
        cwd: &str,
        run_id: Option<&RunId>,
        commit_sha: &str,
        ignore_whitespace: bool,
    ) -> Result<DiffList, GitError> {
        let invalid = || GitError::Exit {
            command: "commit diff".into(),
            code: 1,
            detail: "Commit is not in the thread's local commit list.".into(),
        };
        if !matches!(commit_sha.len(), 40 | 64)
            || !commit_sha.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(invalid());
        }
        let commits = self.local_commits(thread, cwd, run_id).await?;
        let commit = commits
            .commits
            .iter()
            .find(|c| c.sha.eq_ignore_ascii_case(commit_sha))
            .ok_or_else(invalid)?;
        let commit_sha = commit.sha.as_str();
        let root = commit.parents.is_empty();
        let from = if let Some(parent) = commit.parents.first() {
            if !is_oid(parent) {
                return Err(invalid());
            }
            parent.clone()
        } else {
            // Compute the repository's empty-tree ID without writing an object to its database.
            Git::new(Path::new(cwd), ["hash-object", "-t", "tree", "--stdin"])
                .stdin(Vec::new())
                .run()
                .await?
                .text()
                .trim()
                .to_owned()
        };
        if !is_oid(&from) {
            return Err(invalid());
        }
        let (out, _) = diff::diff_range(
            Path::new(cwd),
            &from,
            commit_sha,
            ignore_whitespace,
            diff::DiffFormat::RawNumstat,
            diff::CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
            None,
            true,
            root,
        )
        .await?;
        let files = parse_raw_numstat(&out);
        let list = DiffList {
            scope: DiffScope::Commit,
            state: DiffListState::Ready,
            run_id: run_id.cloned(),
            turn: None,
            from: Some(from),
            to: Some(commit_sha.to_owned()),
            totals: totals(&files),
            files,
            base_ref: None,
            head_ref: None,
            turns: Vec::new(),
            message: None,
            has_undo: None,
            restore_safety: None,
            redo_id: None,
            redo_phase: None,
        };
        self.issue_range(thread, &list, true, root);
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(cwd: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "init.defaultBranch=main",
            ])
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }

    #[tokio::test]
    async fn root_diff_is_read_only_and_patchable() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        git(cwd, &["init", "-q"]);
        std::fs::write(cwd.join("first.txt"), "first\n").unwrap();
        git(cwd, &["add", "first.txt"]);
        git(cwd, &["commit", "-qm", "root"]);
        let sha = git(cwd, &["rev-parse", "HEAD"]);
        let empty = git(cwd, &["hash-object", "-t", "tree", "--stdin"]);
        let objects_before = git(cwd, &["count-objects", "-v"]);
        let (bytes, _) = diff::diff_range(
            cwd,
            &empty,
            &sha,
            false,
            diff::DiffFormat::RawNumstat,
            diff::CHECKPOINT_DIFF_MAX_OUTPUT_BYTES,
            None,
            true,
            true,
        )
        .await
        .unwrap();
        let files = parse_raw_numstat(&bytes);
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "first.txt");
        let (patch, _) = diff::capped_patch_range(
            cwd,
            &empty,
            &sha,
            false,
            &[Some(vec!["first.txt".into()])],
            10000,
            true,
            true,
        )
        .await
        .unwrap();
        assert!(patch.contains("+first"));
        assert_eq!(git(cwd, &["count-objects", "-v"]), objects_before);
    }

    #[tokio::test]
    async fn commit_membership_and_rename_paths() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path();
        git(cwd, &["init", "-q"]);
        std::fs::write(cwd.join("old.txt"), "hello\n").unwrap();
        git(cwd, &["add", "old.txt"]);
        git(cwd, &["commit", "-qm", "base"]);
        let base = git(cwd, &["rev-parse", "HEAD"]);
        git(cwd, &["checkout", "-qb", "feature"]);
        git(cwd, &["mv", "old.txt", "new.txt"]);
        git(cwd, &["commit", "-qm", "rename"]);
        let sha = git(cwd, &["rev-parse", "HEAD"]);
        let svc = CheckpointService::new(cwd.join("data"));
        let thread = ThreadId::new("t");
        let cwd_str = cwd.to_str().unwrap();
        assert!(
            svc.commit_diff(&thread, cwd_str, None, &base, false)
                .await
                .is_err()
        );
        let list = svc
            .commit_diff(&thread, cwd_str, None, &sha.to_ascii_uppercase(), false)
            .await
            .unwrap();
        assert_eq!(list.files[0].previous_path.as_deref(), Some("old.txt"));
        let from = list.from.as_deref().unwrap();
        let patch = svc
            .patch(
                &thread,
                cwd_str,
                from,
                &sha,
                &["old.txt".into(), "new.txt".into()],
                false,
            )
            .await
            .unwrap();
        assert!(patch.patch.contains("rename from old.txt"));
        let contents = svc
            .file_contents(
                &thread,
                cwd_str,
                from,
                &sha,
                "old.txt",
                "new.txt",
                goat2_contracts::DiffFileChangeType::RenamePure,
            )
            .await
            .unwrap();
        assert_eq!(contents.old_contents, "hello\n");
        assert_eq!(contents.new_contents, "hello\n");
        assert!(
            svc.patch(&thread, cwd_str, from, &sha, &["other.txt".into()], false)
                .await
                .is_err()
        );
    }
}
