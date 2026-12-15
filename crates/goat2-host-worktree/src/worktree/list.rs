//! `git worktree list --porcelain -z`, and on git before 2.36 (no `-z`, #5650) its line form.
//!
//! Ported from v1 `apps/server/src/vcs/worktreeListParsing.ts:20-49` and the worktree records v1
//! reads for its creation lock (`GitVcsDriverCore.ts` `readWorktreeRecords`). The `-z` form never
//! C-quotes paths, so the line-form unquoting (`worktreeListParsing.ts:7-18`) is not needed there.
//!
//! The line form of git 2.31-2.35 prints paths raw (a line break in a path splits its record) and C-quotes lock
//! reasons. It is read only when every record provably names a real worktree: see [accept_line_form].

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use super::git::{Git, GitCommandError, GitFailureReason, GitOptions, complete};

const LIST_Z: [&str; 4] = ["worktree", "list", "--porcelain", "-z"];
const LIST_LINES: [&str; 3] = ["worktree", "list", "--porcelain"];
/// git's exit code for a usage error, such as `-z` on a git before 2.36.
const GIT_USAGE_EXIT: i32 = 129;
/// Reads of the line form before a listing that does not match git's own records is refused (a worktree
/// removed between the listing and the read of its record does not match once).
const LINE_FORM_ATTEMPTS: usize = 3;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeRecord {
    pub path: PathBuf,
    pub head: Option<String>,
    /// Short branch name (`refs/heads/` removed).
    pub branch: Option<String>,
    pub detached: bool,
    pub bare: bool,
    /// `Some("")` when locked without a reason.
    pub locked: Option<String>,
    pub prunable: bool,
}

pub fn parse_worktree_list_z(stdout: &str) -> Vec<WorktreeRecord> {
    let mut records = Vec::new();
    let mut current: Option<WorktreeRecord> = None;
    for field in stdout.split('\0') {
        if field.is_empty() {
            if let Some(r) = current.take() {
                records.push(r);
            }
            continue;
        }
        if let Some(path) = field.strip_prefix("worktree ") {
            if let Some(r) = current.take() {
                records.push(r);
            }
            current = Some(WorktreeRecord {
                path: PathBuf::from(path),
                ..Default::default()
            });
            continue;
        }
        let Some(r) = current.as_mut() else { continue };
        if let Some(head) = field.strip_prefix("HEAD ") {
            r.head = Some(head.to_string());
        } else if let Some(branch) = field.strip_prefix("branch refs/heads/") {
            r.branch = Some(branch.to_string());
        } else if field == "detached" {
            r.detached = true;
        } else if field == "bare" {
            r.bare = true;
        } else if field == "locked" {
            r.locked = Some(String::new());
        } else if let Some(reason) = field.strip_prefix("locked ") {
            r.locked = Some(reason.to_string());
        } else if field == "prunable" || field.starts_with("prunable ") {
            r.prunable = true;
        }
    }
    if let Some(r) = current.take() {
        records.push(r);
    }
    records
}

/// v1 `parseWorktreeBranchPaths`: branch -> checkout path, skipping prunable records.
pub fn worktree_branch_paths(records: &[WorktreeRecord]) -> BTreeMap<String, PathBuf> {
    records
        .iter()
        .filter(|r| !r.prunable)
        .filter_map(|r| r.branch.clone().map(|b| (b, r.path.clone())))
        .collect()
}

pub async fn list_worktrees(
    git: &Git,
    operation: &'static str,
    cwd: &Path,
) -> Result<Vec<WorktreeRecord>, GitCommandError> {
    let out = match git.run(operation, cwd, &LIST_Z, list_options()).await {
        // git before 2.36 stops at the unknown `-z` with a usage error (#5650).
        Err(e) if e.exit_code == Some(GIT_USAGE_EXIT) => {
            return list_worktrees_line_form(git, operation, cwd).await;
        }
        other => other?,
    };
    // A cut listing would hide worktrees (and the locks GOAT owns); it is refused, not parsed.
    complete(operation, cwd, &out)?;
    Ok(parse_worktree_list_z(&out.stdout))
}

fn list_options() -> GitOptions<'static> {
    GitOptions {
        fallback_detail: Some("git worktree list failed"),
        ..Default::default()
    }
}

/// [list_worktrees] on git before 2.36: the line form, checked against git's own worktree records.
async fn list_worktrees_line_form(
    git: &Git,
    operation: &'static str,
    cwd: &Path,
) -> Result<Vec<WorktreeRecord>, GitCommandError> {
    let mut why = "";
    for _ in 0..LINE_FORM_ATTEMPTS {
        let out = git.run(operation, cwd, &LIST_LINES, list_options()).await?;
        complete(operation, cwd, &out)?;
        let common = git
            .stdout(
                operation,
                cwd,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
            .await?;
        // git before 2.31 prints the unknown --path-format back; its line form also lacks the lock lines GOAT's own
        // worktree locks need, so it is refused at once.
        if !Path::new(&common).is_absolute() {
            why = "git 2.31 or newer is needed";
            break;
        }
        match registered_paths(Path::new(&common))
            .and_then(|(main, linked)| accept_line_form(&out.stdout, &main, &linked))
        {
            Ok(records) => return Ok(records),
            Err(reason) => why = reason,
        }
    }
    Err(GitCommandError {
        operation,
        command: "git worktree list --porcelain".into(),
        cwd: cwd.to_path_buf(),
        detail: format!(
            "git before 2.36 lists worktrees one field per line, and this listing cannot be read safely ({why}); update git to 2.36 or newer"
        ),
        reason: GitFailureReason::NonZeroExit,
        exit_code: Some(GIT_USAGE_EXIT),
    })
}

/// The main worktree's path and every linked worktree's path as git itself derives them (git 2.34
/// `get_main_worktree`: the real path of the common git folder without "/.git"; `get_linked_worktree`: each
/// `worktrees/<id>/gitdir`, trailing whitespace and "/.git" removed). A path with a line break is refused.
fn registered_paths(common: &Path) -> Result<(String, Vec<String>), &'static str> {
    const LINE_BREAK: &str = "a worktree path holds a line break";
    let real = std::fs::canonicalize(common)
        .map_err(|_| "the repository's git folder cannot be resolved")?;
    // Git for Windows lists plain forward-slash paths even for a canonical local directory.
    #[cfg(windows)]
    let real = goat2_engine_api::verbatim::plain_path(&real)
        .to_string_lossy()
        .replace('\\', "/");
    #[cfg(not(windows))]
    let real = real.to_string_lossy();
    let main = real.strip_suffix("/.git").unwrap_or(&real).to_owned();
    if main.contains('\n') {
        return Err(LINE_BREAK);
    }
    let mut linked = Vec::new();
    if let Ok(entries) = std::fs::read_dir(common.join("worktrees")) {
        for entry in entries.flatten() {
            let Ok(raw) = std::fs::read(entry.path().join("gitdir")) else {
                continue;
            };
            let text = String::from_utf8_lossy(&raw);
            let text = text.trim_end_matches([' ', '\t', '\n', '\r']);
            if text.is_empty() {
                continue;
            }
            if text.contains('\n') {
                return Err(LINE_BREAK);
            }
            linked.push(text.strip_suffix("/.git").unwrap_or(text).to_owned());
        }
    }
    Ok((main, linked))
}

/// The line form, accepted only when nothing in it can come from a line break inside a path: every line is a field
/// git prints, no field repeats within a record, the first record is the main worktree (`main`) and every other
/// record names a distinct registered worktree (`linked`). A record fabricated by a path with a line break either
/// names no registered worktree or repeats the real record of one.
fn accept_line_form(
    listing: &str,
    main: &str,
    linked: &[String],
) -> Result<Vec<WorktreeRecord>, &'static str> {
    let mut records: Vec<WorktreeRecord> = Vec::new();
    let mut fields: HashSet<&str> = HashSet::new();
    for line in listing.split('\n') {
        if line.is_empty() {
            fields.clear();
            continue;
        }
        if let Some(path) = line.strip_prefix("worktree ") {
            fields.clear();
            fields.insert("worktree");
            records.push(WorktreeRecord {
                path: PathBuf::from(path),
                ..Default::default()
            });
            continue;
        }
        let Some(r) = records.last_mut().filter(|_| !fields.is_empty()) else {
            return Err("a field stands outside a worktree record");
        };
        if !fields.insert(line.split_once(' ').map_or(line, |(key, _)| key)) {
            return Err("a worktree record repeats a field");
        }
        if let Some(head) = line.strip_prefix("HEAD ") {
            r.head = Some(head.to_owned());
        } else if let Some(branch) = line.strip_prefix("branch ") {
            r.branch = branch.strip_prefix("refs/heads/").map(str::to_owned);
        } else if line == "detached" {
            r.detached = true;
        } else if line == "bare" {
            r.bare = true;
        } else if line == "locked" {
            r.locked = Some(String::new());
        } else if let Some(reason) = line.strip_prefix("locked ") {
            r.locked = Some(unquote_c(reason));
        } else if line == "prunable" || line.starts_with("prunable ") {
            r.prunable = true;
        } else {
            return Err("the listing holds a line git does not print");
        }
    }
    let Some((first, rest)) = records.split_first() else {
        return Err("the listing names no worktree");
    };
    if first.path != Path::new(main) {
        return Err("the first worktree is not the repository's main worktree");
    }
    let mut unclaimed: Vec<&str> = linked.iter().map(String::as_str).collect();
    for record in rest {
        let path = record.path.to_string_lossy();
        let Some(i) = unclaimed.iter().position(|p| *p == path) else {
            return Err("a listed worktree is not one git has registered");
        };
        unclaimed.swap_remove(i);
    }
    Ok(records)
}

/// git's C quoting (`quote_c_style`), as the line form prints a lock reason that needs it; any other text as is.
fn unquote_c(text: &str) -> String {
    let Some(inner) = text.strip_prefix('"').and_then(|t| t.strip_suffix('"')) else {
        return text.to_owned();
    };
    let bytes = inner.as_bytes();
    let octal = |b: u8| (b'0'..=b'7').contains(&b);
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\\' || i + 1 == bytes.len() {
            out.push(bytes[i]);
            i += 1;
            continue;
        }
        let escaped = match bytes[i + 1] {
            b'a' => 0x07,
            b'b' => 0x08,
            b'f' => 0x0c,
            b'n' => b'\n',
            b'r' => b'\r',
            b't' => b'\t',
            b'v' => 0x0b,
            b'\\' => b'\\',
            b'"' => b'"',
            d @ b'0'..=b'3'
                if i + 3 < bytes.len() && octal(bytes[i + 2]) && octal(bytes[i + 3]) =>
            {
                out.push(((d - b'0') << 6) | ((bytes[i + 2] - b'0') << 3) | (bytes[i + 3] - b'0'));
                i += 4;
                continue;
            }
            other => {
                out.extend([b'\\', other]);
                i += 2;
                continue;
            }
        };
        out.push(escaped);
        i += 2;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The line form (#5650), fed fixtures captured from git 2.34.1 (Ubuntu 22.04) with their folders renamed.
#[cfg(test)]
mod line_form_tests {
    use super::*;

    const SHA: &str = "3648420aac8ec32aec7c68096fb3bc4f71966715";

    fn linked(paths: &[&str]) -> Vec<String> {
        paths.iter().map(|p| (*p).to_owned()).collect()
    }

    fn listing() -> String {
        format!(
            "worktree /r/main\nHEAD {SHA}\nbranch refs/heads/main\n\n\
             worktree /r/wt-feat\nHEAD {SHA}\nbranch refs/heads/feat\n\n\
             worktree /r/wt-detached\nHEAD {SHA}\ndetached\n\n\
             worktree /r/wt-gone\nHEAD {SHA}\nbranch refs/heads/gone\nprunable gitdir file points to non-existent location\n\n\
             worktree /r/wt-locked\nHEAD {SHA}\nbranch refs/heads/lk\nlocked busy now\n\n\
             worktree /r/wt-locked-noreason\nHEAD {SHA}\nbranch refs/heads/lk2\nlocked\n\n\
             worktree /r/wt-lockevil\nHEAD {SHA}\nbranch refs/heads/le\nlocked \"a\\n\\nworktree /victim\"\n\n"
        )
    }

    const REGISTERED: [&str; 6] = [
        "/r/wt-lockevil",
        "/r/wt-feat",
        "/r/wt-detached",
        "/r/wt-gone",
        "/r/wt-locked",
        "/r/wt-locked-noreason",
    ];

    #[test]
    fn a_listing_of_registered_worktrees_reads_like_the_z_form() {
        let records = accept_line_form(&listing(), "/r/main", &linked(&REGISTERED)).unwrap();
        let z = parse_worktree_list_z(&listing().replace("\n\n", "\0\0").replace('\n', "\0"));
        assert_eq!(records.len(), 7);
        assert_eq!(records[..6], z[..6]);
        assert_eq!(records[0].branch.as_deref(), Some("main"));
        assert!(records[2].detached && records[3].prunable);
        assert_eq!(records[4].locked.as_deref(), Some("busy now"));
        assert_eq!(records[5].locked.as_deref(), Some(""));
        // 2.34 C-quotes a lock reason: read back as the reason GOAT wrote, never as a record.
        assert_eq!(records[6].locked.as_deref(), Some("a\n\nworktree /victim"));
        let bare = accept_line_form("worktree /r/bare.git\nbare\n\n", "/r/bare.git", &[]).unwrap();
        assert!(bare[0].bare);
    }

    /// git 2.34.1 printed a worktree added at "wt<LF>evil" as these two lines.
    #[test]
    fn a_path_split_by_a_line_break_is_refused() {
        let split = format!(
            "worktree /r/main\nHEAD {SHA}\nbranch refs/heads/main\n\nworktree /r/wt\nevil\nHEAD {SHA}\nbranch refs/heads/nl\n\n"
        );
        assert_eq!(
            accept_line_form(&split, "/r/main", &linked(&["/r/wt\nevil"])),
            Err("the listing holds a line git does not print")
        );
    }

    /// What a path with a line break followed by whole fields could print: every record must be a distinct
    /// registered worktree, and the first one the main worktree.
    #[test]
    fn records_that_name_no_registered_worktree_are_refused() {
        let main = format!("worktree /r/main\nHEAD {SHA}\nbranch refs/heads/main\n\n");
        let forged = format!(
            "{main}worktree /r/x\nHEAD {SHA}\ndetached\n\nworktree /victim\nHEAD {SHA}\nbranch refs/heads/b\n\n"
        );
        assert_eq!(
            accept_line_form(&forged, "/r/main", &linked(&["/r/x"])),
            Err("a listed worktree is not one git has registered")
        );
        let twice = format!(
            "{main}worktree /r/x\nHEAD {SHA}\ndetached\n\nworktree /r/x\nHEAD {SHA}\nbranch refs/heads/b\n\n"
        );
        assert_eq!(
            accept_line_form(&twice, "/r/main", &linked(&["/r/x"])),
            Err("a listed worktree is not one git has registered")
        );
        assert_eq!(
            accept_line_form(&forged, "/r/other", &linked(&["/r/x", "/victim"])),
            Err("the first worktree is not the repository's main worktree")
        );
        let repeated = format!(
            "{main}worktree /r/x\nHEAD {SHA}\ndetached\nbranch refs/heads/b\nbranch refs/heads/c\n\n"
        );
        assert_eq!(
            accept_line_form(&repeated, "/r/main", &linked(&["/r/x"])),
            Err("a worktree record repeats a field")
        );
        assert_eq!(
            accept_line_form(&format!("HEAD {SHA}\n{main}"), "/r/main", &[]),
            Err("a field stands outside a worktree record")
        );
        assert_eq!(
            accept_line_form("", "/r/main", &[]),
            Err("the listing names no worktree")
        );
    }

    #[test]
    fn c_quoted_lock_reasons_are_unquoted() {
        assert_eq!(
            unquote_c("\"\\303\\251t\\303\\251 \\\"x\\\" \\\\ \\t\""),
            "\u{e9}t\u{e9} \"x\" \\ \t"
        );
        assert_eq!(unquote_c("plain reason"), "plain reason");
        assert_eq!(unquote_c("\""), "\"");
        assert_eq!(unquote_c("\"\\q\""), "\\q");
    }

    #[cfg(windows)]
    #[test]
    fn windows_line_form_accepts_only_the_registered_main_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("main folder");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = goat2_host_testkit::git()
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q"]);
        let listing = git(&LIST_LINES);
        let (main, linked) = registered_paths(&repo.join(".git")).unwrap();
        assert!(accept_line_form(&listing, &main, &linked).is_ok());
        let other = listing.replace("main folder", "other folder");
        assert!(accept_line_form(&other, &main, &linked).is_err());
    }

    #[test]
    fn registered_paths_refuses_a_line_break_in_a_gitdir_record() {
        let tmp = tempfile::tempdir().unwrap();
        let common = tmp.path().join("main/.git");
        std::fs::create_dir_all(common.join("worktrees/a")).unwrap();
        std::fs::create_dir_all(common.join("worktrees/b")).unwrap();
        std::fs::create_dir_all(common.join("worktrees/empty")).unwrap();
        std::fs::write(common.join("worktrees/a/gitdir"), "/r/wt-a/.git\n").unwrap();
        let (main, paths) = registered_paths(&common).unwrap();
        assert!(main.ends_with("/main"), "{main}");
        assert_eq!(paths, vec!["/r/wt-a".to_owned()]);
        std::fs::write(common.join("worktrees/b/gitdir"), "/r/wt\nevil/.git\n").unwrap();
        assert_eq!(
            registered_paths(&common),
            Err("a worktree path holds a line break")
        );
    }
}
