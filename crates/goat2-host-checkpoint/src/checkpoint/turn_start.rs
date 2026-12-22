//! Where a turn started when HEAD moved between checkpoints (port of GOAT v1
//! `apps/server/src/vcs/checkpointTurnStart.ts` @ 916b5ccc1b2).
//!
//! Switching branches rewrites files the turn never wrote, and only HEAD's reflog tells a switch
//! from a reset. Each checkpoint records where HEAD's reflog stood (a trailer); the next one, when
//! switches happened since, gets a second parent: the previous checkpoint with those switches
//! applied. Diffs and authored paths start there.

use std::ffi::OsString;
use std::path::Path;

use super::diff::CHECKPOINT_DIFF_MAX_OUTPUT_BYTES;
use super::git::{Git, Overflow};

/// v1 `HEAD_MOVES_SCAN_LIMIT`.
const HEAD_MOVES_SCAN_LIMIT: usize = 512;
/// v1 `HEAD_MARK_TRAILER` under GOAT 2's name.
const HEAD_MARK_TRAILER: &str = "Goat2-Head-Moved-At";
/// The spelling in checkpoints written by v1 and earlier GOAT 2 builds.
const LEGACY_HEAD_MARK_TRAILER: &str = "T3-Head-Moved-At";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadMove {
    pub to: String,
    pub at: String,
    pub reason: String,
}

/// Newest first: the commit each HEAD move landed on, when, and Git's reason (v1 `readHeadMoves`).
pub async fn read_head_moves(cwd: &Path) -> Vec<HeadMove> {
    let limit = HEAD_MOVES_SCAN_LIMIT.to_string();
    let out = Git::new(
        cwd,
        [
            "-c",
            "log.showSignature=false",
            "log",
            "--walk-reflogs",
            "-n",
            limit.as_str(),
            "--date=unix",
            "--format=%H %gd %gs",
            "HEAD",
            "--",
        ],
    )
    .allow_nonzero()
    .run()
    .await;
    let Ok(out) = out else { return Vec::new() };
    if out.code != 0 {
        return Vec::new();
    }
    out.text()
        .lines()
        .filter_map(|line| {
            // "^([0-9a-f]+) HEAD@\{(\d+)\} (.*)$"
            let (to, rest) = line.split_once(' ')?;
            if to.is_empty()
                || !to
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return None;
            }
            let rest = rest.strip_prefix("HEAD@{")?;
            let (at, reason) = rest.split_once("} ")?;
            if at.is_empty() || !at.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            Some(HeadMove {
                to: to.to_owned(),
                at: at.to_owned(),
                reason: reason.to_owned(),
            })
        })
        .collect()
}

/// Where HEAD's reflog stood when this checkpoint pinned head; moves share a second, so the mark
/// also counts how many of that second it has seen (v1 `headMarkFor`).
pub fn head_mark_for(moves: &[HeadMove], head: Option<&str>) -> Option<String> {
    let last = moves.first()?;
    if Some(last.to.as_str()) != head {
        return None;
    }
    let count = moves.iter().filter(|m| m.at == last.at).count();
    Some(format!("{} {count}", last.at))
}

/// v1 `headMarkTrailer`.
pub fn head_mark_trailer(mark: Option<&str>) -> String {
    match mark {
        None => String::new(),
        Some(mark) => format!("\n\n{HEAD_MARK_TRAILER}: {mark}"),
    }
}

fn parse_head_mark(message: &str) -> Option<(String, usize)> {
    // "^(Goat2|T3)-Head-Moved-At: (\d+) (\d+)$" with the m flag.
    message.lines().find_map(|line| {
        let rest = line
            .strip_prefix(HEAD_MARK_TRAILER)
            .or_else(|| line.strip_prefix(LEGACY_HEAD_MARK_TRAILER))?
            .strip_prefix(": ")?;
        let (at, count) = rest.split_once(' ')?;
        if at.is_empty() || !at.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if count.is_empty() || !count.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some((at.to_owned(), count.parse().ok()?))
    })
}

/// Locate the exact reflog record seen by a checkpoint, including its position among
/// moves in the same second. A truncated marked second cannot identify a position.
pub(super) fn checkpoint_position(moves: &[HeadMove], message: &str, head: &str) -> Option<usize> {
    let (at, count) = parse_head_mark(message)?;
    let oldest = moves.iter().rposition(|m| m.at == at)?;
    if oldest + 1 == HEAD_MOVES_SCAN_LIMIT || count == 0 {
        return None;
    }
    let index = (oldest + 1).checked_sub(count)?;
    let record = &moves[index];
    (record.at == at && record.to == head).then_some(index)
}

/// Everything `build_turn_start` needs from the capture.
pub struct TurnStartInput<'a> {
    pub cwd: &'a Path,
    pub checkpoint_ref: &'a str,
    pub previous_checkpoint_ref: Option<&'a str>,
    pub head_mark: Option<&'a str>,
    pub head_moves: &'a [HeadMove],
    pub index_config: &'a [String],
    pub durable_write: &'a [String],
    pub commit_env: &'a [(OsString, OsString)],
}

/// When the previous checkpoint's mark shows checkout switches since it, build the previous
/// checkpoint with those switches applied: where this turn started. `None` otherwise or on any
/// failure (v1 logs a warning and goes on). v1 `buildTurnStart` (`:73-190`).
pub async fn build_turn_start(input: TurnStartInput<'_>) -> Option<String> {
    let previous_ref = input.previous_checkpoint_ref?;
    input.head_mark?;
    let result = build_turn_start_inner(&input, previous_ref).await;
    if let Err(e) = &result {
        tracing::warn!(checkpoint_ref = input.checkpoint_ref, error = %e, "checkpoint branch switch turn start failed");
    }
    result.ok().flatten()
}

async fn build_turn_start_inner(
    input: &TurnStartInput<'_>,
    previous_ref: &str,
) -> Result<Option<String>, super::git::GitError> {
    let cwd = input.cwd;
    let previous = Git::new(
        cwd,
        [
            "-c".to_owned(),
            "log.showSignature=false".to_owned(),
            "log".to_owned(),
            "--no-walk".to_owned(),
            "--format=%H %T %ct %P%n%B".to_owned(),
            format!("{previous_ref}^{{commit}}"),
        ],
    )
    .allow_nonzero()
    .run()
    .await?;
    if previous.code != 0 {
        return Ok(None);
    }
    let text = previous.text();
    let first = text.lines().next().unwrap_or("");
    let mut fields = first.split(' ');
    let commit = fields.next().unwrap_or("").to_owned();
    let tree = fields.next().unwrap_or("").to_owned();
    let captured_at = fields.next().unwrap_or("").to_owned();
    let previous_head = fields.next().unwrap_or("").to_owned();
    // v1: no mark makes `since` NaN, so no move matches and there is no turn start.
    let moves = input.head_moves;
    let Some(since) = checkpoint_position(moves, &text, &previous_head) else {
        return Ok(None);
    };
    let mut switches: Vec<(String, String)> = moves[..since]
        .iter()
        .enumerate()
        .filter_map(|(index, m)| {
            let from = moves.get(index + 1)?.to.clone();
            (m.reason.starts_with("checkout: moving from ") && from != m.to)
                .then(|| (from, m.to.clone()))
        })
        .collect();
    switches.reverse();
    let Some(landed_on) = switches.last().map(|(_, to)| to.clone()) else {
        return Ok(None);
    };

    let mut read_tree: Vec<String> = input.index_config.to_vec();
    read_tree.extend([
        "-c".into(),
        "index.sparse=false".into(),
        "read-tree".into(),
        tree.clone(),
    ]);
    Git::new(cwd, read_tree)
        .envs(input.commit_env)
        .run()
        .await?;
    for (from, to) in &switches {
        let changes = Git::new(
            cwd,
            [
                "-c",
                "core.quotePath=true",
                "diff-tree",
                "-r",
                "--no-renames",
                from.as_str(),
                to.as_str(),
            ],
        )
        .max_output(CHECKPOINT_DIFF_MAX_OUTPUT_BYTES, Overflow::Error)
        .run()
        .await?;
        // A switch succeeds only where the files it replaces were unmodified, so each changed path
        // takes the destination's version. Mode 000000 drops the path. Submodules stay put.
        let entries: Vec<String> = changes
            .text()
            .lines()
            .filter(|line| !line.is_empty() && !is_gitlink_change(line))
            .filter_map(index_info_entry)
            .collect();
        if entries.is_empty() {
            continue;
        }
        let mut update: Vec<String> = input.index_config.to_vec();
        update.extend([
            "-c".into(),
            "index.sparse=false".into(),
            "update-index".into(),
            "--index-info".into(),
        ]);
        Git::new(cwd, update)
            .stdin(format!("{}\n", entries.join("\n")))
            .envs(input.commit_env)
            .run()
            .await?;
    }
    let mut write_tree: Vec<String> = input.index_config.to_vec();
    write_tree.extend(input.durable_write.iter().cloned());
    write_tree.push("write-tree".into());
    let start_tree = Git::new(cwd, write_tree)
        .envs(input.commit_env)
        .run()
        .await?
        .line();
    if start_tree.is_empty() || start_tree == tree {
        return Ok(None);
    }
    let mut commit_tree: Vec<String> = input.durable_write.to_vec();
    commit_tree.extend([
        "commit-tree".into(),
        start_tree,
        "-p".into(),
        landed_on,
        "-p".into(),
        commit,
        "-m".into(),
        format!("goat checkpoint turn start ref={}", input.checkpoint_ref),
    ]);
    // listAuthoredPaths reads commits newer than the start as the turn's own.
    let start = Git::new(cwd, commit_tree)
        .envs(input.commit_env)
        .env("GIT_COMMITTER_DATE", format!("{captured_at} +0000"))
        .run()
        .await?
        .line();
    Ok((!start.is_empty()).then_some(start))
}

/// "^:(?:160000 |[0-7]{6} 160000 )"
fn is_gitlink_change(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(':') else {
        return false;
    };
    rest.starts_with("160000 ") || rest.get(7..).is_some_and(|r| r.starts_with("160000 "))
}

/// ":<old mode> <new mode> <old oid> <new oid> <letter>\t<path>" -> "<new mode> <new oid>\t<path>".
fn index_info_entry(line: &str) -> Option<String> {
    let rest = line.strip_prefix(':')?;
    let (header, path) = rest.split_once('\t')?;
    let mut parts = header.split(' ');
    let _old_mode = parts.next()?;
    let new_mode = parts.next()?;
    let _old_oid = parts.next()?;
    let new_oid = parts.next()?;
    Some(format!("{new_mode} {new_oid}\t{path}"))
}

/// A checkpoint taken after a branch switch has a second parent: the checkpoint before it with the
/// switch applied, which is where that turn started. Other ranges start at `from` itself (v1
/// `resolveTurnStart`, `:196-225`).
pub async fn resolve_turn_start(cwd: &Path, from: &str, to: &str) -> String {
    let out = Git::new(
        cwd,
        [
            "-c".to_owned(),
            "log.showSignature=false".to_owned(),
            "log".to_owned(),
            "--no-walk=unsorted".to_owned(),
            "--format=%H %P".to_owned(),
            format!("{from}^{{commit}}"),
            format!("{to}^2"),
        ],
    )
    .allow_nonzero()
    .run()
    .await;
    let Ok(out) = out else { return from.to_owned() };
    let text = out.text();
    let mut lines = text.trim_end().split('\n');
    let from_line = lines.next().unwrap_or("");
    let start_line = lines.next().unwrap_or("");
    let mut start_fields = start_line.split(' ');
    let start = start_fields.next().unwrap_or("");
    let _landed = start_fields.next();
    let started_from = start_fields.next();
    if out.code == 0 && started_from == from_line.split(' ').next() && !start.is_empty() {
        start.to_owned()
    } else {
        from.to_owned()
    }
}

#[cfg(test)]
mod unit {
    use super::*;

    fn mv(to: &str, at: &str) -> HeadMove {
        HeadMove {
            to: to.into(),
            at: at.into(),
            reason: "commit: x".into(),
        }
    }

    #[test]
    fn head_mark_counts_moves_in_the_same_second() {
        let moves = [mv("c", "20"), mv("b", "20"), mv("a", "10")];
        assert_eq!(head_mark_for(&moves, Some("c")).as_deref(), Some("20 2"));
        assert_eq!(head_mark_for(&moves, Some("b")), None);
        assert_eq!(
            head_mark_trailer(Some("20 2")),
            "\n\nGoat2-Head-Moved-At: 20 2"
        );
        for trailer in ["Goat2-Head-Moved-At", "T3-Head-Moved-At"] {
            assert_eq!(
                parse_head_mark(&format!("goat checkpoint ref=x\n\n{trailer}: 20 2\n")),
                Some(("20".into(), 2)),
                "{trailer}"
            );
        }
    }

    #[test]
    fn diff_tree_lines_become_index_info() {
        assert_eq!(
            index_info_entry(":100644 100755 aaaa bbbb M\tsrc/a b.rs").as_deref(),
            Some("100755 bbbb\tsrc/a b.rs")
        );
        assert!(is_gitlink_change(":160000 160000 a b M\tsub"));
        assert!(is_gitlink_change(":100644 160000 a b T\tsub"));
        assert!(!is_gitlink_change(":100644 100644 a b M\tfile"));
    }
}
