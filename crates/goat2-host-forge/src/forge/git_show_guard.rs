//! Strict commit-OID, index-stage, and repo-local path validation for Forge `git show` calls.
//!
//! Prevents option injection (leading `-`), path traversal (`..`), branch-shadowed abbreviated
//! hashes, arbitrary ref or revision-range injection (`..`, `...`, `^`, `~`, `@{`, `:/`), and
//! NUL/control characters from reaching git.

use std::path::Path;

use crate::worktree::git::{Git, GitCommandError, GitOptions, NON_INTERACTIVE_ENV, complete};

const OP: &str = "forge.git_show";

/// Maximum accepted repo-local path length in bytes.
pub const MAX_REPO_LOCAL_PATH_BYTES: usize = 4096;

/// Allowed git index stage prefixes for `git show`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndexStage {
    /// Default stage (`:<path>`).
    Default,
    /// Stage 0 (`:0:<path>`).
    Stage0,
    /// Stage 1 common ancestor (`:1:<path>`).
    Stage1,
    /// Stage 2 ours (`:2:<path>`).
    Stage2,
    /// Stage 3 theirs (`:3:<path>`).
    Stage3,
}

impl IndexStage {
    fn prefix(self) -> &'static str {
        match self {
            Self::Default => ":",
            Self::Stage0 => ":0:",
            Self::Stage1 => ":1:",
            Self::Stage2 => ":2:",
            Self::Stage3 => ":3:",
        }
    }
}

/// Parsed, validated target for a Forge `git show` invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitShowTarget {
    Commit { oid: String },
    Head,
    CommitPath { oid: String, path: String },
    HeadPath { path: String },
    StagedPath { stage: IndexStage, path: String },
}

/// Validation refusal for an unsafe `git show` object or path specification.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitShowGuardError {
    #[error("git show specification must not be empty")]
    EmptySpec,
    #[error("git show specification contains a NUL byte or control character")]
    NullByteOrControlChar,
    #[error("git show specification must not start with '-'")]
    LeadingDashFlag,
    #[error("git show specification contains forbidden revision range or ref syntax")]
    RangeOrRefInjection,
    #[error("git show revision must be a full 40- or 64-char hex commit OID or HEAD")]
    InvalidCommitOid,
    #[error("git show index stage prefix must be empty or 0..=3")]
    InvalidStagePrefix,
    #[error("git show path is invalid: {0}")]
    InvalidPath(&'static str),
    #[error("git show path exceeds maximum length")]
    PathTooLong,
}

/// Error returned when executing a guarded `git show`.
#[derive(Debug, thiserror::Error)]
pub enum GitShowError {
    #[error(transparent)]
    Guard(#[from] GitShowGuardError),
    #[error(transparent)]
    Git(#[from] GitCommandError),
    #[error("git show output is not valid UTF-8")]
    NonUtf8,
}

/// A validated `git show` argument ready for execution after `--end-of-options`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedGitShowSpec {
    target: GitShowTarget,
    arg: String,
}

impl ValidatedGitShowSpec {
    /// Parse and strictly validate a raw `git show` specification.
    ///
    /// Accepted forms:
    /// - `<full-hex-oid>` (40-char SHA-1 or 64-char SHA-256 hex)
    /// - `HEAD`
    /// - `<full-hex-oid>:<repo-local-path>`
    /// - `HEAD:<repo-local-path>`
    /// - `:<repo-local-path>` or `:<0|1|2|3>:<repo-local-path>`
    pub fn parse(raw: &str) -> Result<Self, GitShowGuardError> {
        if raw.is_empty() {
            return Err(GitShowGuardError::EmptySpec);
        }
        if raw.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
            return Err(GitShowGuardError::NullByteOrControlChar);
        }
        if raw.starts_with('-') {
            return Err(GitShowGuardError::LeadingDashFlag);
        }
        if raw.trim() != raw {
            return Err(GitShowGuardError::RangeOrRefInjection);
        }
        if let Some(rest) = raw.strip_prefix(':') {
            return parse_staged_spec(rest);
        }
        if let Some((rev, path)) = raw.split_once(':') {
            if rev == "HEAD" {
                return Self::head_path(path);
            }
            return Self::commit_path(rev, path);
        }
        if raw == "HEAD" {
            return Ok(Self {
                target: GitShowTarget::Head,
                arg: "HEAD".to_owned(),
            });
        }
        Self::commit(raw)
    }

    pub fn commit(oid: &str) -> Result<Self, GitShowGuardError> {
        validate_commit_oid(oid)?;
        Ok(Self {
            target: GitShowTarget::Commit {
                oid: oid.to_owned(),
            },
            arg: oid.to_owned(),
        })
    }

    pub fn commit_path(oid: &str, path: &str) -> Result<Self, GitShowGuardError> {
        validate_commit_oid(oid)?;
        validate_repo_local_path(path)?;
        Ok(Self {
            target: GitShowTarget::CommitPath {
                oid: oid.to_owned(),
                path: path.to_owned(),
            },
            arg: format!("{oid}:{path}"),
        })
    }

    pub fn head_path(path: &str) -> Result<Self, GitShowGuardError> {
        validate_repo_local_path(path)?;
        Ok(Self {
            target: GitShowTarget::HeadPath {
                path: path.to_owned(),
            },
            arg: format!("HEAD:{path}"),
        })
    }

    pub fn staged_path(stage: IndexStage, path: &str) -> Result<Self, GitShowGuardError> {
        validate_repo_local_path(path)?;
        Ok(Self {
            target: GitShowTarget::StagedPath {
                stage,
                path: path.to_owned(),
            },
            arg: format!("{}{path}", stage.prefix()),
        })
    }

    pub fn target(&self) -> &GitShowTarget {
        &self.target
    }

    pub fn as_arg(&self) -> &str {
        &self.arg
    }

    /// Build hardened git arguments for `git show` with option termination and commit peeling.
    pub fn git_show_args(&self) -> Vec<String> {
        let null_hooks = if cfg!(windows) {
            "core.hooksPath=NUL"
        } else {
            "core.hooksPath=/dev/null"
        };
        let rev_arg = match &self.target {
            GitShowTarget::Commit { oid } => format!("{oid}^{{commit}}"),
            GitShowTarget::Head => "HEAD^{commit}".to_owned(),
            GitShowTarget::CommitPath { .. }
            | GitShowTarget::HeadPath { .. }
            | GitShowTarget::StagedPath { .. } => self.arg.clone(),
        };
        vec![
            "-c".to_owned(),
            "core.fsmonitor=false".to_owned(),
            "-c".to_owned(),
            null_hooks.to_owned(),
            "-c".to_owned(),
            "core.pager=cat".to_owned(),
            "-c".to_owned(),
            "diff.external=".to_owned(),
            "-c".to_owned(),
            "log.showSignature=false".to_owned(),
            "show".to_owned(),
            "--no-textconv".to_owned(),
            "--no-ext-diff".to_owned(),
            "--end-of-options".to_owned(),
            rev_arg,
        ]
    }
}

fn parse_staged_spec(rest: &str) -> Result<ValidatedGitShowSpec, GitShowGuardError> {
    if rest.is_empty() {
        return Err(GitShowGuardError::InvalidPath("empty staged path"));
    }
    if rest.starts_with('/') || rest.starts_with('(') {
        return Err(GitShowGuardError::RangeOrRefInjection);
    }
    if let Some((prefix, path)) = rest.split_once(':') {
        let stage = match prefix {
            "0" => IndexStage::Stage0,
            "1" => IndexStage::Stage1,
            "2" => IndexStage::Stage2,
            "3" => IndexStage::Stage3,
            _ => return Err(GitShowGuardError::InvalidStagePrefix),
        };
        return ValidatedGitShowSpec::staged_path(stage, path);
    }
    ValidatedGitShowSpec::staged_path(IndexStage::Default, rest)
}

/// Strictly validate a full commit OID (40-char SHA-1 or 64-char SHA-256 hex) so abbreviated
/// hashes can never be shadowed by branches or tags.
pub fn validate_commit_oid(oid: &str) -> Result<(), GitShowGuardError> {
    if oid.is_empty() {
        return Err(GitShowGuardError::EmptySpec);
    }
    if oid.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(GitShowGuardError::NullByteOrControlChar);
    }
    if oid.starts_with('-') {
        return Err(GitShowGuardError::LeadingDashFlag);
    }
    if oid.contains("..")
        || oid.contains('^')
        || oid.contains('~')
        || oid.contains('@')
        || oid.contains(':')
        || oid.contains('/')
        || oid.bytes().any(|b| b.is_ascii_whitespace())
    {
        return Err(GitShowGuardError::RangeOrRefInjection);
    }
    if !matches!(oid.len(), 40 | 64) || !oid.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(GitShowGuardError::InvalidCommitOid);
    }
    Ok(())
}

/// Validate that `path` is a clean repo-local POSIX path with no traversal, flags, or NUL bytes.
pub fn validate_repo_local_path(path: &str) -> Result<(), GitShowGuardError> {
    if path.is_empty() {
        return Err(GitShowGuardError::InvalidPath("empty path"));
    }
    if path.len() > MAX_REPO_LOCAL_PATH_BYTES {
        return Err(GitShowGuardError::PathTooLong);
    }
    if path.bytes().any(|b| b == 0 || b < 0x20 || b == 0x7f) {
        return Err(GitShowGuardError::NullByteOrControlChar);
    }
    if path.starts_with('-') {
        return Err(GitShowGuardError::LeadingDashFlag);
    }
    if path.starts_with('/') || path.starts_with('\\') {
        return Err(GitShowGuardError::InvalidPath("absolute path is forbidden"));
    }
    if path.contains('\\') {
        return Err(GitShowGuardError::InvalidPath(
            "backslash path separator is forbidden",
        ));
    }
    if path.len() >= 2 && path.as_bytes()[0].is_ascii_alphabetic() && path.as_bytes()[1] == b':' {
        return Err(GitShowGuardError::InvalidPath(
            "drive-letter path is forbidden",
        ));
    }
    if path.ends_with('/') {
        return Err(GitShowGuardError::InvalidPath(
            "trailing slash is forbidden",
        ));
    }
    if path.starts_with(":(") {
        return Err(GitShowGuardError::RangeOrRefInjection);
    }
    for segment in path.split('/') {
        if segment.is_empty() {
            return Err(GitShowGuardError::InvalidPath(
                "empty path segment is forbidden",
            ));
        }
        if segment == "." || segment == ".." {
            return Err(GitShowGuardError::InvalidPath(
                "dot traversal segment is forbidden",
            ));
        }
        if segment.eq_ignore_ascii_case(".git") {
            return Err(GitShowGuardError::InvalidPath(
                ".git path segment is forbidden",
            ));
        }
    }
    Ok(())
}

/// Run a guarded `git show` returning raw stdout bytes without triggering lazy promisor fetches.
pub async fn git_show_bytes(
    git: &Git,
    cwd: &Path,
    spec: &ValidatedGitShowSpec,
    max_bytes: Option<usize>,
) -> Result<Vec<u8>, GitShowError> {
    let args = spec.git_show_args();
    let mut env: Vec<(String, String)> = NON_INTERACTIVE_ENV
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect();
    env.push(("GIT_NO_LAZY_FETCH".to_owned(), "1".to_owned()));
    let out = git
        .run(
            OP,
            cwd,
            &args,
            GitOptions {
                raw_stdout: true,
                max_stdout: max_bytes,
                env,
                ..Default::default()
            },
        )
        .await?;
    complete(OP, cwd, &out)?;
    Ok(out.stdout_bytes)
}

/// Run a guarded `git show` returning UTF-8 stdout text.
pub async fn git_show_text(
    git: &Git,
    cwd: &Path,
    spec: &ValidatedGitShowSpec,
    max_bytes: Option<usize>,
) -> Result<String, GitShowError> {
    let bytes = git_show_bytes(git, cwd, spec, max_bytes).await?;
    String::from_utf8(bytes).map_err(|_| GitShowError::NonUtf8)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_cmd(dir: &Path, args: &[&str]) -> String {
        let out = goat2_host_testkit::git()
            .args(args)
            .current_dir(dir)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    #[test]
    fn accepts_valid_commit_head_and_stage_specs() {
        let oid = "0123456789abcdef0123456789abcdef01234567";
        let commit_spec = ValidatedGitShowSpec::parse(oid).unwrap();
        assert_eq!(commit_spec.as_arg(), oid);
        assert!(
            commit_spec
                .git_show_args()
                .last()
                .unwrap()
                .ends_with("^{commit}")
        );
        assert_eq!(
            ValidatedGitShowSpec::parse("HEAD").unwrap().as_arg(),
            "HEAD"
        );
        assert_eq!(
            ValidatedGitShowSpec::parse(&format!("{oid}:src/lib.rs"))
                .unwrap()
                .as_arg(),
            format!("{oid}:src/lib.rs")
        );
        assert_eq!(
            ValidatedGitShowSpec::parse("HEAD:src/lib.rs")
                .unwrap()
                .as_arg(),
            "HEAD:src/lib.rs"
        );
        for spec in [":src/lib.rs", ":0:src/lib.rs", ":1:a/b", ":2:a/b", ":3:a/b"] {
            assert_eq!(ValidatedGitShowSpec::parse(spec).unwrap().as_arg(), spec);
        }
    }

    #[test]
    fn rejects_flags_abbreviated_oids_traversal_ref_range_injection_and_null_bytes() {
        let oid = "0123456789abcdef0123456789abcdef01234567";
        let cases = [
            ("", GitShowGuardError::EmptySpec),
            ("--format=%H", GitShowGuardError::LeadingDashFlag),
            ("-s", GitShowGuardError::LeadingDashFlag),
            ("deadbee", GitShowGuardError::InvalidCommitOid),
            ("HEAD:-flag.txt", GitShowGuardError::LeadingDashFlag),
            (":-flag.txt", GitShowGuardError::LeadingDashFlag),
            (":0:-flag.txt", GitShowGuardError::LeadingDashFlag),
            (
                "HEAD:../secret.txt",
                GitShowGuardError::InvalidPath("dot traversal segment is forbidden"),
            ),
            (
                "HEAD:a/../b.txt",
                GitShowGuardError::InvalidPath("dot traversal segment is forbidden"),
            ),
            (
                ":./secret.txt",
                GitShowGuardError::InvalidPath("dot traversal segment is forbidden"),
            ),
            (
                "HEAD:/etc/passwd",
                GitShowGuardError::InvalidPath("absolute path is forbidden"),
            ),
            (
                "HEAD:a\\b.txt",
                GitShowGuardError::InvalidPath("backslash path separator is forbidden"),
            ),
            (
                "HEAD:.git/config",
                GitShowGuardError::InvalidPath(".git path segment is forbidden"),
            ),
            (
                ":/search-commit-msg",
                GitShowGuardError::RangeOrRefInjection,
            ),
            (":(top)src/lib.rs", GitShowGuardError::RangeOrRefInjection),
            (":4:src/lib.rs", GitShowGuardError::InvalidStagePrefix),
            ("main:src/lib.rs", GitShowGuardError::InvalidCommitOid),
            ("HEAD~1:src/lib.rs", GitShowGuardError::RangeOrRefInjection),
            ("HEAD^:src/lib.rs", GitShowGuardError::RangeOrRefInjection),
            (
                "HEAD@{0}:src/lib.rs",
                GitShowGuardError::RangeOrRefInjection,
            ),
            ("deadbee..cafebab", GitShowGuardError::RangeOrRefInjection),
            ("deadbee...cafebab", GitShowGuardError::RangeOrRefInjection),
            (
                &format!("{oid}:a\0b"),
                GitShowGuardError::NullByteOrControlChar,
            ),
            ("HEAD\n:file.txt", GitShowGuardError::NullByteOrControlChar),
        ];
        for (input, expected) in cases {
            assert_eq!(
                ValidatedGitShowSpec::parse(input).unwrap_err(),
                expected,
                "input={input:?}"
            );
        }
    }

    #[tokio::test]
    async fn guarded_git_show_reads_committed_and_staged_blobs_and_rejects_tree_as_commit() {
        let tmp = tempfile::tempdir().unwrap();
        git_cmd(tmp.path(), &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(tmp.path().join("src")).unwrap();
        std::fs::write(tmp.path().join("src/note.txt"), "committed-v1\n").unwrap();
        git_cmd(tmp.path(), &["add", "."]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "initial"]);
        let oid = git_cmd(tmp.path(), &["rev-parse", "HEAD"]);
        let tree_oid = git_cmd(tmp.path(), &["rev-parse", "HEAD^{tree}"]);

        std::fs::write(tmp.path().join("src/note.txt"), "staged-v2\n").unwrap();
        git_cmd(tmp.path(), &["add", "src/note.txt"]);

        let git = Git::default();
        let committed_spec = ValidatedGitShowSpec::commit_path(&oid, "src/note.txt").unwrap();
        assert_eq!(
            git_show_text(&git, tmp.path(), &committed_spec, None)
                .await
                .unwrap(),
            "committed-v1\n"
        );

        let staged_spec =
            ValidatedGitShowSpec::staged_path(IndexStage::Stage0, "src/note.txt").unwrap();
        assert_eq!(
            git_show_text(&git, tmp.path(), &staged_spec, None)
                .await
                .unwrap(),
            "staged-v2\n"
        );

        let tree_as_commit = ValidatedGitShowSpec::commit(&tree_oid).unwrap();
        assert!(
            git_show_bytes(&git, tmp.path(), &tree_as_commit, None)
                .await
                .is_err()
        );
    }
}
