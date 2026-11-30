//! The workspace's git status for the Files tree's colours (lane P3-F, PRD part3/files.md "git status
//! colours"; GOAT 1's tree dimmed only ignored files, FileBrowserPanel.tsx:531 @916b5ccc1b2).
//!
//! One `git status --porcelain=v2 -z` for the folder, run with v1's git bounds ([run_git]: 10 s,
//! 16 MiB) and `--no-optional-locks` so it never takes the index lock an agent's git may want. It is
//! a separate read from the listing: a folder lists without waiting for git (PRD: first tree paint
//! within 200 ms in a 25,000-file repository), and the colours arrive after.

use goat2_contracts::{
    WorkspaceGitStatus, WorkspaceGitStatusEntry, WorkspaceGitStatusList, limits,
};

use super::ignore_rules::run_git_without;
use super::paths::{FilesError, normalize_root};

/// Variables that would point git at another repository than the workspace's own (lane C review on
/// 931a77ebb: a host started with `GIT_DIR` set otherwise reports that repository for every folder).
const REPOSITORY_ENV: [&str; 4] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_COMMON_DIR",
];

fn run_git(root: &std::path::Path, args: &[&str]) -> Option<(i32, Vec<u8>)> {
    run_git_without(root, args, None, &REPOSITORY_ENV)
}

/// The changed paths under `cwd`, relative to it. No entries when `cwd` is not in a git work tree.
/// Blocking: run on a blocking thread.
pub fn git_status(cwd: &str) -> Result<WorkspaceGitStatusList, FilesError> {
    let root = normalize_root(cwd)?;
    let empty = WorkspaceGitStatusList {
        entries: Vec::new(),
        truncated: false,
    };
    // Whether `cwd` is in a work tree, and where in it: porcelain paths are relative to the
    // repository root. Inside `.git` or a bare repository git answers "false" (and `status` would
    // fail): nothing to colour there either.
    let Some((code, out)) = run_git(
        &root,
        &["rev-parse", "--is-inside-work-tree", "--show-prefix"],
    ) else {
        return Err(FilesError::GitStatus);
    };
    if code != 0 {
        // Not in a repository: nothing to colour.
        return Ok(empty);
    }
    let out = String::from_utf8_lossy(&out);
    // Line 1 is "true"; the rest is the prefix, which may itself hold a newline (a folder name can).
    let Some(("true", rest)) = out.split_once('\n') else {
        return Ok(empty);
    };
    let prefix = rest.trim_end_matches(['\n', '\r']).to_owned();
    let (code, out) = run_git(
        &root,
        &[
            "--no-optional-locks",
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v2",
            "-z",
            "--untracked-files=normal",
            "--",
            ".",
        ],
    )
    .ok_or(FilesError::GitStatus)?;
    if code != 0 {
        return Err(FilesError::GitStatus);
    }
    Ok(parse(&out, &prefix))
}

/// Porcelain v2 records (git-status(1) "Porcelain Format Version 2"), NUL-separated; a rename or copy
/// record is followed by one more field, the original path.
pub(crate) fn parse(out: &[u8], prefix: &str) -> WorkspaceGitStatusList {
    let mut entries = Vec::new();
    let mut bytes = 0usize;
    let mut truncated = false;
    let mut fields = out.split(|b| *b == 0).filter(|f| !f.is_empty());
    while let Some(record) = fields.next() {
        let record = String::from_utf8_lossy(record);
        let (status, path) = match record.as_bytes().first() {
            Some(b'1') => match record.splitn(9, ' ').collect::<Vec<_>>().as_slice() {
                [_, xy, _, _, _, _, _, _, path] => (ordinary(xy), *path),
                _ => continue,
            },
            Some(b'2') => {
                fields.next(); // the original path
                match record.splitn(10, ' ').collect::<Vec<_>>().as_slice() {
                    // A copy (status.renames=copies) is a new file at its path; a rename keeps its history.
                    [_, xy, _, _, _, _, _, _, _, path] if xy.contains('C') => {
                        (WorkspaceGitStatus::Added, *path)
                    }
                    [_, _, _, _, _, _, _, _, _, path] => (WorkspaceGitStatus::Renamed, *path),
                    _ => continue,
                }
            }
            // Unmerged: changed on both sides; the tree shows it as modified.
            Some(b'u') => match record.splitn(11, ' ').collect::<Vec<_>>().as_slice() {
                [.., path] => (WorkspaceGitStatus::Modified, *path),
                _ => continue,
            },
            Some(b'?') => match record.split_once(' ') {
                Some((_, path)) => (WorkspaceGitStatus::Untracked, path),
                None => continue,
            },
            _ => continue,
        };
        let Some(relative) = path.strip_prefix(prefix) else {
            continue;
        };
        if relative.is_empty() {
            continue;
        }
        if entries.len() >= limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES
            || bytes + relative.len() > limits::WORKSPACE_GIT_STATUS_MAX_PATH_BYTES
        {
            truncated = true;
            break;
        }
        bytes += relative.len();
        entries.push(WorkspaceGitStatusEntry {
            path: relative.to_owned(),
            status,
        });
    }
    WorkspaceGitStatusList { entries, truncated }
}

/// An ordinary change's `XY` (index, work tree): added in the index unless since deleted, deleted
/// on either side, otherwise modified (content, mode or type).
fn ordinary(xy: &str) -> WorkspaceGitStatus {
    let mut chars = xy.chars();
    let (x, y) = (chars.next().unwrap_or('.'), chars.next().unwrap_or('.'));
    if x == 'D' || y == 'D' {
        WorkspaceGitStatus::Deleted
    } else if x == 'A' {
        WorkspaceGitStatus::Added
    } else {
        WorkspaceGitStatus::Modified
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn entry(path: &str, status: WorkspaceGitStatus) -> WorkspaceGitStatusEntry {
        WorkspaceGitStatusEntry {
            path: path.to_owned(),
            status,
        }
    }

    #[test]
    fn porcelain_records_map_to_tree_statuses_under_the_prefix() {
        let h = "0000000000000000000000000000000000000000";
        let out = [
            format!("1 .M N... 100644 100644 100644 {h} {h} sub/a file.txt"),
            format!("2 R. N... 100644 100644 100644 {h} {h} R100 sub/b2.txt"),
            "sub/b.txt".to_owned(),
            format!("2 C. N... 100644 100644 100644 {h} {h} C100 sub/copy.txt"),
            "sub/a file.txt".to_owned(),
            format!("1 D. N... 100644 000000 000000 {h} {h} sub/deep/d.txt"),
            format!("1 A. N... 000000 100644 100644 {h} {h} sub/staged.txt"),
            format!("1 AD N... 000000 100644 000000 {h} {h} sub/gone.txt"),
            format!("u UU N... 100644 100644 100644 100644 {h} {h} {h} sub/both.txt"),
            "? sub/newdir/".to_owned(),
            format!("1 .M N... 100644 100644 100644 {h} {h} other/x.txt"),
            String::new(),
        ]
        .join("\0");
        let list = parse(out.as_bytes(), "sub/");
        use WorkspaceGitStatus::*;
        assert_eq!(
            list.entries,
            vec![
                entry("a file.txt", Modified),
                entry("b2.txt", Renamed),
                entry("copy.txt", Added),
                entry("deep/d.txt", Deleted),
                entry("staged.txt", Added),
                entry("gone.txt", Deleted),
                entry("both.txt", Modified),
                entry("newdir/", Untracked),
            ]
        );
        assert!(!list.truncated);
    }

    #[test]
    fn an_answer_stops_at_its_entry_and_byte_bounds() {
        let many: String = (0..limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES + 3)
            .map(|i| format!("? f{i}\0"))
            .collect();
        let list = parse(many.as_bytes(), "");
        assert_eq!(list.entries.len(), limits::WORKSPACE_GIT_STATUS_MAX_ENTRIES);
        assert!(list.truncated);
        let long = "x".repeat(4000);
        let wide: String = (0..400).map(|i| format!("? {long}{i}\0")).collect();
        let list = parse(wide.as_bytes(), "");
        let bytes: usize = list.entries.iter().map(|e| e.path.len()).sum();
        assert!(bytes <= limits::WORKSPACE_GIT_STATUS_MAX_PATH_BYTES);
        assert!(list.truncated && list.entries.len() < 400);
    }

    fn git(dir: &std::path::Path, args: &[&str]) {
        let status = Command::new("git")
            .args(["-c", "user.email=t@t", "-c", "user.name=t"])
            .args(args)
            .current_dir(dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
        // Hermetic: the machine's global excludes must not hide fixture files (lane G 2026-11-30).
        if args.first() == Some(&"init") && !args.contains(&"--bare") {
            let empty = dir.join(".git/no-global-excludes");
            std::fs::write(&empty, b"").unwrap();
            let status = Command::new("git")
                .args(["config", "core.excludesFile"])
                .arg(&empty)
                .current_dir(dir)
                .status()
                .unwrap();
            assert!(status.success());
        }
    }

    #[test]
    fn a_real_work_tree_reports_its_changes_relative_to_the_workspace() {
        let repo = tempfile::tempdir().unwrap();
        let root = repo.path();
        std::fs::create_dir_all(root.join("sub/deep")).unwrap();
        for (path, text) in [("sub/a.txt", "a"), ("sub/b.txt", "b"), ("top.txt", "t")] {
            std::fs::write(root.join(path), text).unwrap();
        }
        std::fs::write(root.join("sub/deep/d.txt"), "d").unwrap();
        git(root, &["init", "-q"]);
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "init"]);
        std::fs::write(root.join("sub/a.txt"), "changed").unwrap();
        git(root, &["mv", "sub/b.txt", "sub/b2.txt"]);
        std::fs::remove_file(root.join("sub/deep/d.txt")).unwrap();
        std::fs::write(root.join("sub/new.txt"), "n").unwrap();
        std::fs::write(root.join("top.txt"), "changed").unwrap();
        let index = std::fs::metadata(root.join(".git/index"))
            .unwrap()
            .modified()
            .unwrap();

        let sub = root.join("sub");
        let mut list = git_status(sub.to_str().unwrap()).unwrap();
        list.entries.sort_by(|a, b| a.path.cmp(&b.path));
        use WorkspaceGitStatus::*;
        assert_eq!(
            list.entries,
            vec![
                entry("a.txt", Modified),
                entry("b2.txt", Renamed),
                entry("deep/d.txt", Deleted),
                entry("new.txt", Untracked),
            ]
        );
        // Read without the index lock: git did not rewrite the index for the stat change.
        assert_eq!(
            std::fs::metadata(root.join(".git/index"))
                .unwrap()
                .modified()
                .unwrap(),
            index
        );
        let whole = git_status(root.to_str().unwrap()).unwrap();
        assert!(whole.entries.contains(&entry("top.txt", Modified)));
        assert!(whole.entries.contains(&entry("sub/a.txt", Modified)));
        // Inside .git, and a bare repository (the bare + worktrees layout): no work tree, no entries
        // (lane C review on 931a77ebb: git status fails there).
        assert_eq!(
            git_status(root.join(".git").to_str().unwrap())
                .unwrap()
                .entries,
            vec![]
        );
        let bare = tempfile::tempdir().unwrap();
        git(bare.path(), &["init", "-q", "--bare"]);
        assert_eq!(
            git_status(bare.path().to_str().unwrap()).unwrap().entries,
            vec![]
        );

        let plain = tempfile::tempdir().unwrap();
        // A folder whose name holds a newline: its prefix is "a\nb/", not "a" (lane C delta check).
        #[cfg(unix)]
        {
            let odd = root.join("a\nb");
            std::fs::create_dir(&odd).unwrap();
            // Tracked, so git lists the new file inside it (an untracked folder is listed whole).
            std::fs::write(odd.join("kept.txt"), "k").unwrap();
            git(root, &["add", "--", "a\nb/kept.txt"]);
            git(root, &["commit", "-qm", "odd"]);
            std::fs::write(odd.join("x.txt"), "x").unwrap();
            assert_eq!(
                git_status(odd.to_str().unwrap()).unwrap().entries,
                vec![entry("x.txt", Untracked)]
            );
        }
        assert_eq!(
            git_status(plain.path().to_str().unwrap()).unwrap().entries,
            vec![]
        );
        let missing = plain.path().join("nope");
        assert_eq!(
            git_status(missing.to_str().unwrap()).unwrap_err().reason(),
            "workspace_root_not_found"
        );
    }
}
