//! Paths a turn wrote between two checkpoints, leaving out what moving HEAD brought in (port of
//! GOAT v1 `apps/server/src/vcs/checkpointAuthoredPaths.ts` @ 916b5ccc1b2).

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;

use super::diff::CHECKPOINT_DIFF_MAX_OUTPUT_BYTES;
use super::git::{Git, GitError, Overflow};

/// v1 `REF_MOVE_REFLOG_SUBJECT` (`:8-9`), case-insensitive: reflog subjects that only point a ref
/// at an existing commit. Anything else counts as creating one, so an unknown subject keeps its
/// commit attributed.
pub fn is_ref_move_subject(subject: &str) -> bool {
    let s = subject.to_lowercase();
    if s.is_empty() {
        return true;
    }
    let word_then = |word: &str| -> Option<&str> {
        let rest = s.strip_prefix(word)?;
        // \b: the next character is not a word character.
        match rest.chars().next() {
            Some(c) if c.is_alphanumeric() || c == '_' => None,
            _ => Some(rest),
        }
    };
    if ["checkout", "reset", "branch", "clone", "fetch"]
        .iter()
        .any(|w| word_then(w).is_some())
    {
        return true;
    }
    // [^:]*\((?:start|finish|abort|reset)\):
    if let Some(colon) = s.find(':') {
        let head = &s[..colon];
        if s[colon..].starts_with(": ")
            && ["(start)", "(finish)", "(abort)", "(reset)"]
                .iter()
                .any(|tag| head.ends_with(tag))
        {
            return true;
        }
    }
    // (?:merge|pull|rebase|cherry-pick)\b[^()]*: fast-forward$
    for word in ["merge", "pull", "rebase", "cherry-pick"] {
        if let Some(rest) = word_then(word)
            && let Some(middle) = rest.strip_suffix(": fast-forward")
            && !middle.contains(['(', ')'])
        {
            return true;
        }
    }
    false
}

async fn supports_remerge_diff(cwd: &Path) -> bool {
    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    if let Some(v) = SUPPORTED.get() {
        return *v;
    }
    let Ok(out) = Git::new(cwd, ["version"]).run().await else {
        return false;
    };
    let text = out.text();
    let supported = text
        .strip_prefix("git version ")
        .and_then(|v| {
            let mut parts = v.split(|c: char| !c.is_ascii_digit());
            let major: u32 = parts.next()?.parse().ok()?;
            let minor: u32 = parts.next()?.parse().ok()?;
            Some(major > 2 || (major == 2 && minor >= 36))
        })
        .unwrap_or(false);
    let _ = SUPPORTED.set(supported);
    supported
}

async fn list_lines(
    cwd: &Path,
    args: &[String],
    stdin: Option<String>,
) -> Result<Vec<String>, GitError> {
    let mut all = vec!["-c".to_owned(), "log.showSignature=false".to_owned()];
    all.extend(args.iter().cloned());
    let mut git = Git::new(cwd, all).max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, Overflow::Error);
    if let Some(stdin) = stdin {
        git = git.stdin(stdin);
    }
    Ok(git
        .run()
        .await?
        .text()
        .split('\n')
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

async fn list_paths(
    cwd: &Path,
    args: &[String],
    stdin: Option<String>,
) -> Result<Vec<String>, GitError> {
    let mut all: Vec<String> = ["-c", "diff.relative=false", "-c", "log.showSignature=false"]
        .map(String::from)
        .to_vec();
    all.extend(args.iter().cloned());
    all.extend(["--name-only", "-z", "--no-renames", "--no-ext-diff"].map(String::from));
    let mut git = Git::new(cwd, all).max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, Overflow::Error);
    if let Some(stdin) = stdin {
        git = git.stdin(stdin);
    }
    Ok(git.run().await?.nul_records())
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| (*x).to_owned()).collect()
}

/// Remerge diffs keep merge conflict fixes while excluding clean upstream changes. Older Git gets
/// dense combined diffs, which miss a conflict resolved to one side's version, so it also keeps
/// every path more than one parent changed since the merge base (v1 `:123-165`).
async fn list_commit_paths(
    cwd: &Path,
    remerge: bool,
    args: &[String],
    stdin: Option<String>,
) -> Result<Vec<String>, GitError> {
    let mut log = vec!["log".to_owned()];
    log.extend(args.iter().cloned());
    log.push("--format=".into());
    if remerge {
        log.push("--diff-merges=remerge".into());
        return list_paths(cwd, &log, stdin).await;
    }
    log.push("--cc".into());
    let mut paths = list_paths(cwd, &log, stdin.clone()).await?;
    let mut rev = s(&["rev-list", "--merges", "--parents"]);
    rev.extend(args.iter().cloned());
    for merge in list_lines(cwd, &rev, stdin).await? {
        let parents: Vec<String> = merge.split(' ').skip(1).map(str::to_owned).collect();
        let mut base_args = s(&["merge-base", "--octopus"]);
        base_args.extend(parents.iter().cloned());
        // Unrelated histories have no merge base; the combined diff still applies.
        let Some(base) = list_lines(cwd, &base_args, None)
            .await
            .ok()
            .and_then(|l| l.into_iter().next())
        else {
            continue;
        };
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for parent in &parents {
            let changed: HashSet<String> = list_paths(cwd, &s(&["diff", &base, parent]), None)
                .await?
                .into_iter()
                .collect();
            for path in changed {
                *counts.entry(path).or_default() += 1;
            }
        }
        paths.extend(counts.into_iter().filter(|(_, n)| *n > 1).map(|(p, _)| p));
    }
    Ok(paths)
}

/// v1 `makeListAuthoredPaths` (`:12-186`). `None` means HEAD is unchanged or unrecorded: every
/// changed path then belongs to the turn. `turn_start` is the range's resolved start
/// (`resolve_turn_start`), which the caller also diffs from.
pub async fn list_authored_paths(
    cwd: &Path,
    turn_start: &str,
    to: &str,
) -> Result<Option<HashSet<String>>, GitError> {
    let heads = Git::new(
        cwd,
        [
            "log".to_owned(),
            "--no-walk=unsorted".to_owned(),
            "--format=%ct %P".to_owned(),
            format!("{turn_start}^{{commit}}"),
            format!("{to}^{{commit}}"),
        ],
    )
    .run()
    .await?
    .text();
    let mut lines = heads.trim_end().split('\n');
    let from_line = lines.next().unwrap_or("");
    let to_line = lines.next().unwrap_or("");
    let mut from_fields = from_line.split(' ');
    let captured_at = from_fields.next().unwrap_or("").to_owned();
    let start_head = from_fields.next().unwrap_or("").to_owned();
    let end_head = to_line.split(' ').nth(1).unwrap_or("").to_owned();
    if start_head.is_empty() || end_head.is_empty() || start_head == end_head {
        return Ok(None);
    }

    let remerge = supports_remerge_diff(cwd).await;
    let since = format!("--since=@{captured_at}");
    let own = list_authored_commits(cwd, &since, Some(&start_head), &end_head).await?;
    let mut paths: Vec<String> = Vec::new();
    paths.extend(
        list_paths(
            cwd,
            &[
                "diff".into(),
                start_head.clone(),
                format!("{turn_start}^{{commit}}"),
            ],
            None,
        )
        .await?,
    );
    paths.extend(
        list_paths(
            cwd,
            &["diff".into(), end_head.clone(), format!("{to}^{{commit}}")],
            None,
        )
        .await?,
    );
    paths.extend(
        list_commit_paths(cwd, remerge, &[format!("{end_head}..{start_head}")], None).await?,
    );

    // A commit is an import when a fetch delivered it since the previous checkpoint and no reflog
    // in any worktree shows this repository creating it. Without readable reflogs every recent
    // commit stays attributed.
    if !own.is_empty() {
        paths.extend(
            list_commit_paths(
                cwd,
                remerge,
                &s(&["--no-walk=unsorted", "--stdin"]),
                Some(format!("{}\n", own.join("\n"))),
            )
            .await?,
        );
    }
    Ok(Some(paths.into_iter().filter(|p| !p.is_empty()).collect()))
}

/// Commits introduced between captured heads, excluding reflog-detected imports.
pub(super) async fn list_authored_commits(
    cwd: &Path,
    since: &str,
    start_head: Option<&str>,
    end_head: &str,
) -> Result<Vec<String>, GitError> {
    let range = start_head.map_or_else(
        || end_head.to_owned(),
        |start| format!("{start}..{end_head}"),
    );
    let recent = list_lines(cwd, &["rev-list".into(), since.into(), range], None).await?;
    let imported = if recent.is_empty() {
        HashSet::new()
    } else {
        list_imported_commits(cwd, since, start_head)
            .await
            .unwrap_or_default()
    };
    Ok(recent
        .into_iter()
        .filter(|c| !imported.contains(c))
        .collect())
}

async fn list_imported_commits(
    cwd: &Path,
    since: &str,
    start_head: Option<&str>,
) -> Result<HashSet<String>, GitError> {
    let entries: Vec<(String, bool, String)> = list_lines(
        cwd,
        &[
            "log".into(),
            "--walk-reflogs".into(),
            "--all".into(),
            since.to_owned(),
            "--format=%H %gD %gs".into(),
        ],
        None,
    )
    .await?
    .into_iter()
    .map(|line| {
        let mut parts = line.splitn(3, ' ');
        let commit = parts.next().unwrap_or("").to_owned();
        let selector = parts.next().unwrap_or("");
        let subject = parts.next().unwrap_or("").to_owned();
        (commit, selector.starts_with("refs/remotes/"), subject)
    })
    .collect();
    // A push records commits this repository already had.
    let fetched_tips: HashSet<String> = entries
        .iter()
        .filter(|(_, fetched, subject)| *fetched && subject != "update by push")
        .map(|(c, _, _)| c.clone())
        .collect();
    if fetched_tips.is_empty() {
        return Ok(fetched_tips);
    }
    // Fetching another branch can deliver a commit that was made here and pushed.
    let created_here: HashSet<String> = entries
        .iter()
        .filter(|(_, fetched, subject)| !*fetched && !is_ref_move_subject(subject))
        .map(|(c, _, _)| c.clone())
        .collect();
    let mut stdin: Vec<String> = fetched_tips.into_iter().collect();
    if let Some(start_head) = start_head {
        stdin.push(format!("^{start_head}"));
    }
    let fetched = list_lines(
        cwd,
        &["rev-list".into(), since.to_owned(), "--stdin".into()],
        Some(format!("{}\n", stdin.join("\n"))),
    )
    .await?;
    Ok(fetched
        .into_iter()
        .filter(|c| !created_here.contains(c))
        .collect())
}

#[cfg(test)]
mod unit {
    use super::is_ref_move_subject;

    #[test]
    fn reflog_subjects_follow_v1_pattern() {
        for subject in [
            "",
            "checkout: moving from main to x",
            "reset: moving to HEAD~1",
            "Branch: renamed",
            "fetch origin",
            "rebase (start): checkout main",
            "rebase -i (finish): returning to refs/heads/x",
            "pull: Fast-forward",
            "merge origin/main: Fast-forward",
        ] {
            assert!(is_ref_move_subject(subject), "{subject}");
        }
        for subject in [
            "commit: add file",
            "commit (amend): fix",
            "merge origin/main: Merge made by the 'ort' strategy.",
            "checkouts: x",
            "cherry-pick: some message",
            "rebase (pick): msg",
        ] {
            assert!(!is_ref_move_subject(subject), "{subject}");
        }
    }
}
