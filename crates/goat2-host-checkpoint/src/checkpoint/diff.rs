//! Checkpoint refs, diffs between checkpoints and their file lists.
//!
//! Ports of GOAT v1 @ 916b5ccc1b2:
//! - `apps/server/src/checkpointing/Utils.ts:7-9` (ref per thread turn) and
//!   `packages/contracts/src/legacyT3Names.ts:206` (`refs/goat/checkpoints`);
//! - `apps/server/src/checkpointing/Diffs.ts:1-46` (numstat parse, git imports);
//! - `apps/server/src/checkpointing/CheckpointDiffQuery.ts:30-50` (pathspec batches) and
//!   `:236-267` (10 MB cap, truncation marker);
//! - `apps/server/src/vcs/VcsDriver.ts:31` (`CHECKPOINT_DIFF_MAX_OUTPUT_BYTES`),
//!   `packages/contracts/src/checkpointDiff.ts:8` (`CHECKPOINT_DIFF_TRUNCATED_MARKER`);
//! - `apps/server/src/vcs/GitVcsDriver.ts:1591-1666` (`diffCheckpoints` arguments);
//! - `packages/contracts/src/review.ts:38-62` (`ReviewDiffFileStat` change types).

use std::collections::HashSet;
use std::path::Path;

use goat2_contracts::DiffFileStat;

use super::git::{Git, GitError, Overflow};
use super::turn_start::resolve_turn_start;

/// v1 `GOAT_CHECKPOINT_REFS_PREFIX`.
pub const CHECKPOINT_REFS_PREFIX: &str = "refs/goat/checkpoints";
/// v1 `CHECKPOINT_DIFF_MAX_OUTPUT_BYTES`.
pub const CHECKPOINT_DIFF_MAX_OUTPUT_BYTES: usize = 10_000_000;
/// v1 `CHECKPOINT_DIFF_TRUNCATED_MARKER`.
pub const CHECKPOINT_DIFF_TRUNCATED_MARKER: &str = "\n\n[truncated]";
/// v1 `CheckpointDiffQuery.ts:31`: Windows limits a command line to 32,767 characters.
const MAX_PATHSPEC_CHARS: usize = 24_000;
/// v1 `reviewDiffArgs.ts:4` (`PATCH_RENDER_PREFIX_ARGS`).
const PATCH_RENDER_PREFIX_ARGS: [&str; 2] = ["--src-prefix=a/", "--dst-prefix=b/"];

/// Unpadded URL-safe base64, as v1's `Base64Url.encode` (effect `encoding/Base64Url.ts:40`).
pub fn base64url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// `refs/goat/checkpoints/<base64url(threadId)>` (v1 `Utils.ts:7-9`, without the turn).
pub fn thread_refs_prefix(thread_id: &str) -> String {
    format!(
        "{CHECKPOINT_REFS_PREFIX}/{}",
        base64url(thread_id.as_bytes())
    )
}

/// `refs/goat/checkpoints/<base64url(threadId)>/turn/<turn>` (v1 `checkpointRefForThreadTurn`).
pub fn checkpoint_ref(thread_id: &str, turn: u32) -> String {
    format!("{}/turn/{turn}", thread_refs_prefix(thread_id))
}

/// `refs/goat/checkpoints/<base64url(threadId)>/undo`: pre-revert safety snapshot.
/// Stored outside `/turn/<n>` so `rebuild_index` never treats it as a turn checkpoint.
pub fn undo_ref(thread_id: &str) -> String {
    format!("{}/undo", thread_refs_prefix(thread_id))
}

/// `refs/goat/checkpoints/<base64url(threadId)>/restored`: durable baseline commit last restored
/// onto disk for this thread (survives host restart until a new turn starts or seals).
/// Stored outside `/turn/<n>` so `rebuild_index` never treats it as a turn checkpoint.
pub fn restored_ref(thread_id: &str) -> String {
    format!("{}/restored", thread_refs_prefix(thread_id))
}

/// `refs/goat/checkpoints/<base64url(threadId)>/redo`: the record of the latest
/// `checkpoint_restore` or `checkpoint_redo` (part 2-02 §3.2), one slot per thread. Stored outside
/// `/turn/<n>` so `rebuild_index` never treats it as a turn checkpoint.
pub fn redo_ref(thread_id: &str) -> String {
    format!("{}/redo", thread_refs_prefix(thread_id))
}

/// v1 `TurnDiffFileSummary`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnDiffFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
}

/// v1 `parseTurnDiffFilesFromNumstat` (`Diffs.ts:8-35`): `--numstat -z` records, renames as
/// `<a>\t<d>\t\0<old>\0<new>\0`, binary counts `-` read as 0. Sorted by path; GOAT 2 sorts by
/// code point where v1 used `localeCompare` (the list is shown as a tree, which sorts again).
pub fn parse_numstat(numstat: &[u8]) -> Vec<TurnDiffFile> {
    let records: Vec<&[u8]> = numstat.split(|b| *b == 0).collect();
    let mut files = Vec::new();
    let mut index = 0;
    while index < records.len() {
        let record = String::from_utf8_lossy(records[index]).into_owned();
        index += 1;
        let mut parts = record.splitn(3, '\t');
        let (Some(a), Some(d), Some(rest)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let count = |s: &str| -> Option<u32> {
            if s == "-" {
                Some(0)
            } else if !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) {
                Some(s.parse().unwrap_or(u32::MAX))
            } else {
                None
            }
        };
        let (Some(additions), Some(deletions)) = (count(a), count(d)) else {
            continue;
        };
        let mut path = rest.to_owned();
        let mut previous_path = None;
        if path.is_empty() {
            previous_path = records
                .get(index)
                .map(|r| String::from_utf8_lossy(r).into_owned());
            path = records
                .get(index + 1)
                .map(|r| String::from_utf8_lossy(r).into_owned())
                .unwrap_or_default();
            index += 2;
        }
        if path.is_empty() {
            continue;
        }
        let binary = a == "-" || d == "-";
        files.push(TurnDiffFile {
            path,
            previous_path,
            binary,
            additions: if binary { 0 } else { additions },
            deletions: if binary { 0 } else { deletions },
        });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// v1 `isGitImport` (`Diffs.ts:37-46`): a file the turn did not write (a pull or a branch switch
/// brought it in). `None` means HEAD did not move, so every path is the turn's.
pub fn is_git_import(file: &TurnDiffFile, authored: Option<&HashSet<String>>) -> bool {
    match authored {
        None => false,
        Some(paths) => {
            !paths.contains(&file.path)
                && file
                    .previous_path
                    .as_ref()
                    .is_none_or(|previous| !paths.contains(previous))
        }
    }
}

/// v1 `batchFilePaths` (`CheckpointDiffQuery.ts:33-50`).
pub fn batch_file_paths(files: &[TurnDiffFile]) -> Vec<Vec<String>> {
    let mut batches = Vec::new();
    let mut batch: Vec<String> = Vec::new();
    let mut length = 0;
    for file in files {
        let paths: Vec<String> = match &file.previous_path {
            None => vec![file.path.clone()],
            Some(previous) => vec![previous.clone(), file.path.clone()],
        };
        let size: usize = paths.iter().map(|p| p.len() + 16).sum();
        if !batch.is_empty() && length + size > MAX_PATHSPEC_CHARS {
            batches.push(std::mem::take(&mut batch));
            length = 0;
        }
        batch.extend(paths);
        length += size;
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// What `diff_checkpoints` prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffFormat {
    Patch,
    /// `--numstat -z`.
    Numstat,
    /// `--raw --numstat -z`: raw records (change letters) first, then numstat (GOAT 2: v1 read the
    /// change type from the patch the client parsed; the list comes first here, without patches).
    RawNumstat,
}

/// One `git diff` between two revisions (v1 `diffCheckpoints`, `GitVcsDriver.ts:1591-1666`).
/// `from` is resolved to the turn start of a checkpoint made after a branch switch
/// (`resolveTurnStart`). An empty `file_paths` list yields an empty diff.
pub async fn diff_checkpoints(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
    format: DiffFormat,
    max_output_bytes: usize,
    file_paths: Option<&[String]>,
) -> Result<(Vec<u8>, bool), GitError> {
    diff_range(
        cwd,
        from,
        to,
        ignore_whitespace,
        format,
        max_output_bytes,
        file_paths,
        false,
        false,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn diff_range(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
    format: DiffFormat,
    max_output_bytes: usize,
    file_paths: Option<&[String]>,
    exact: bool,
    root: bool,
) -> Result<(Vec<u8>, bool), GitError> {
    if file_paths.is_some_and(<[String]>::is_empty) {
        return Ok((Vec::new(), false));
    }
    let from = if exact {
        from.to_owned()
    } else {
        resolve_turn_start(cwd, from, to).await
    };
    let mut args: Vec<String> = vec![
        // Not --no-relative, which Git before 2.28 rejects.
        "-c".into(),
        "diff.relative=false".into(),
        "-c".into(),
        "diff.suppressBlankEmpty=false".into(),
        if root { "diff-tree" } else { "diff" }.into(),
    ];
    if root {
        args.extend(["--root", "--no-commit-id", "-r"].map(String::from));
    }
    match format {
        DiffFormat::Patch => args.push("--patch".into()),
        DiffFormat::Numstat => args.extend(["--numstat".into(), "-z".into()]),
        DiffFormat::RawNumstat => args.extend([
            "--raw".into(),
            "--numstat".into(),
            "-z".into(),
            "--no-abbrev".into(),
        ]),
    }
    args.extend(
        [
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--submodule=short",
        ]
        .map(String::from),
    );
    args.extend(PATCH_RENDER_PREFIX_ARGS.map(String::from));
    if ignore_whitespace {
        args.push("--ignore-all-space".into());
    }
    if !root {
        args.push(format!("{from}^{{commit}}"));
    }
    args.push(format!("{to}^{{commit}}"));
    if let Some(paths) = file_paths {
        // Paths are repository-relative, while cwd can be a subdirectory.
        args.push("--".into());
        args.extend(paths.iter().map(|p| format!(":(top,literal){p}")));
    }
    let overflow = if format == DiffFormat::Patch {
        Overflow::Truncate
    } else {
        Overflow::Error
    };
    let out = Git::new(cwd, args)
        .max_output(max_output_bytes, overflow)
        .allow_nonzero()
        .run()
        .await?;
    if out.code != 0 {
        return Err(GitError::Exit {
            command: "diff".into(),
            code: out.code,
            detail: if out.stderr.trim().is_empty() {
                "Checkpoint ref is unavailable for diff operation.".into()
            } else {
                out.stderr.trim().to_owned()
            },
        });
    }
    Ok((out.stdout, out.truncated))
}

/// `--raw --numstat -z` output as v1 `ReviewDiffFileStat`s: the numstat records give paths and
/// counts, the raw records the change type (`new`, `deleted`, `change`, `rename-pure`,
/// `rename-changed`, v1 `reviewFileChangeType`).
pub fn parse_raw_numstat(output: &[u8]) -> Vec<DiffFileStat> {
    let records: Vec<&[u8]> = output.split(|b| *b == 0).collect();
    let mut kinds: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut index = 0;
    let mut numstat_start = records.len();
    while index < records.len() {
        let record = records[index];
        if record.first() != Some(&b':') {
            numstat_start = index;
            break;
        }
        // ":<old mode> <new mode> <old oid> <new oid> <status>" then one or two paths.
        let header = String::from_utf8_lossy(record);
        let status = header.rsplit(' ').next().unwrap_or("");
        let letter = status.chars().next().unwrap_or('M');
        let two_paths = matches!(letter, 'R' | 'C');
        let path_at = if two_paths { index + 2 } else { index + 1 };
        let path = records
            .get(path_at)
            .map(|r| String::from_utf8_lossy(r).into_owned())
            .unwrap_or_default();
        let kind = match letter {
            'A' => "new",
            'D' => "deleted",
            'R' if status == "R100" => "rename-pure",
            'R' => "rename-changed",
            _ => "change",
        };
        kinds.insert(path, kind.to_owned());
        index = path_at + 1;
    }
    let numstat: Vec<u8> = records[numstat_start.min(records.len())..].join(&0u8);
    parse_numstat(&numstat)
        .into_iter()
        .map(|file| DiffFileStat {
            change_type: Some(kinds.get(&file.path).cloned().unwrap_or_else(|| {
                if file.previous_path.is_some() {
                    "rename-changed".to_owned()
                } else {
                    "change".to_owned()
                }
            })),
            path: file.path,
            previous_path: file.previous_path,
            additions: file.additions,
            deletions: file.deletions,
            binary: Some(file.binary),
        })
        .collect()
}

/// v1 `CheckpointDiffQuery.getTurnDiff` patch loop (`:236-267`): one patch per path batch (or one
/// for everything when no file is dropped), cut at the 10 MB cap with the truncation marker. An
/// incomplete UTF-8 character at the cut is dropped, as v1's streaming decode does.
pub async fn capped_patch(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
    batches: &[Option<Vec<String>>],
    cap: usize,
) -> Result<(String, bool), GitError> {
    capped_patch_range(cwd, from, to, ignore_whitespace, batches, cap, false, false).await
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn capped_patch_range(
    cwd: &Path,
    from: &str,
    to: &str,
    ignore_whitespace: bool,
    batches: &[Option<Vec<String>>],
    cap: usize,
    exact: bool,
    root: bool,
) -> Result<(String, bool), GitError> {
    let mut diff: Vec<u8> = Vec::new();
    let mut remaining = cap;
    for paths in batches {
        // One extra byte distinguishes an exact fit from a truncated patch.
        let (patch, _) = diff_range(
            cwd,
            from,
            to,
            ignore_whitespace,
            DiffFormat::Patch,
            remaining + 1,
            paths.as_deref(),
            exact,
            root,
        )
        .await?;
        let bytes = patch.len();
        diff.extend_from_slice(&patch);
        if bytes > remaining {
            let keep = cap.saturating_sub(CHECKPOINT_DIFF_TRUNCATED_MARKER.len());
            diff.truncate(keep);
            let text = match String::from_utf8(diff) {
                Ok(text) => text,
                Err(e) => {
                    let valid = e.utf8_error().valid_up_to();
                    let mut bytes = e.into_bytes();
                    // Only a character cut at the end is dropped; invalid bytes elsewhere are replaced.
                    if std::str::from_utf8(&bytes[valid..]).is_err() && bytes.len() - valid < 4 {
                        bytes.truncate(valid);
                    }
                    String::from_utf8_lossy(&bytes).into_owned()
                }
            };
            return Ok((text + CHECKPOINT_DIFF_TRUNCATED_MARKER, true));
        }
        remaining -= bytes;
    }
    Ok((String::from_utf8_lossy(&diff).into_owned(), false))
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn refs_match_v1_layout() {
        // effect Base64Url test vectors (Base64Url.test.ts): "hello?" -> "aGVsbG8_", [251,255] -> "-_8".
        assert_eq!(base64url(b"hello?"), "aGVsbG8_");
        assert_eq!(base64url(&[251, 255]), "-_8");
        assert_eq!(checkpoint_ref("t1", 3), "refs/goat/checkpoints/dDE/turn/3");
    }

    #[test]
    fn numstat_reads_renames_binaries_and_sorts() {
        let out = b"3\t1\tsrc/b.rs\0-\t-\timg.png\x000\t0\t\0old.rs\0new.rs\0";
        let files = parse_numstat(out);
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].path, "img.png");
        assert_eq!((files[0].additions, files[0].deletions), (0, 0));
        assert!(files[0].binary);
        assert!(!files[1].binary);
        let mixed = parse_numstat(b"-\t9\tmixed.bin\0");
        assert_eq!(
            (mixed[0].binary, mixed[0].additions, mixed[0].deletions),
            (true, 0, 0)
        );
        assert_eq!(files[1].path, "new.rs");
        assert_eq!(files[1].previous_path.as_deref(), Some("old.rs"));
        assert_eq!(files[2].path, "src/b.rs");
        assert_eq!((files[2].additions, files[2].deletions), (3, 1));
    }

    #[test]
    fn git_imports_are_files_outside_the_authored_set() {
        let file = TurnDiffFile {
            path: "a".into(),
            previous_path: Some("b".into()),
            additions: 1,
            deletions: 0,
            binary: false,
        };
        assert!(!is_git_import(&file, None));
        let mut authored = HashSet::new();
        assert!(is_git_import(&file, Some(&authored)));
        authored.insert("b".to_owned());
        assert!(!is_git_import(&file, Some(&authored)));
    }

    #[test]
    fn batches_split_near_the_pathspec_limit() {
        let files: Vec<TurnDiffFile> = (0..3000)
            .map(|i| TurnDiffFile {
                path: format!("dir/file-{i:05}.txt"),
                previous_path: None,
                additions: 1,
                deletions: 0,
                binary: false,
            })
            .collect();
        let batches = batch_file_paths(&files);
        assert!(batches.len() > 1);
        assert_eq!(batches.iter().map(Vec::len).sum::<usize>(), 3000);
        for batch in &batches {
            assert!(batch.iter().map(|p| p.len() + 16).sum::<usize>() <= MAX_PATHSPEC_CHARS);
        }
    }

    #[test]
    fn raw_numstat_gives_change_types() {
        let out = b":000000 100644 0000 aaaa A\0new.txt\0:100644 000000 bbbb 0000 D\0gone.txt\0:100644 100644 cccc dddd R100\0a.txt\0b.txt\0:100644 100644 eeee ffff M\0m.txt\0\
2\t0\tnew.txt\x000\t4\tgone.txt\x000\t0\t\0a.txt\0b.txt\x001\t1\tm.txt\0";
        let files = parse_raw_numstat(out);
        let kinds: Vec<(&str, &str)> = files
            .iter()
            .map(|f| (f.path.as_str(), f.change_type.as_deref().unwrap()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                ("b.txt", "rename-pure"),
                ("gone.txt", "deleted"),
                ("m.txt", "change"),
                ("new.txt", "new"),
            ]
        );
        assert_eq!(files[0].previous_path.as_deref(), Some("a.txt"));
        assert_eq!(files[0].binary, Some(false));
        let binary = parse_raw_numstat(
            b":000000 100644 0000 aaaa A\0img.png\0-\t-\timg.png\x000\t0\tempty.txt\0",
        );
        assert_eq!(
            binary.iter().find(|f| f.path == "img.png").unwrap().binary,
            Some(true)
        );
        assert_eq!(
            binary
                .iter()
                .find(|f| f.path == "empty.txt")
                .unwrap()
                .binary,
            Some(false)
        );
    }
}
