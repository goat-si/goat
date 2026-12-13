//! Unified diff text for a checkpoint restore preview: the current working file on the left, the
//! checkpoint's file on the right (part 2-02 §3.1 `unifiedDiff`). Lines compare without a trailing
//! carriage return, so a checkout with CRLF working files previews only real edits. A file pair
//! whose edit distance passes [MAX_EDIT_COST] is shown as one replacement hunk.

/// Unchanged lines kept around each change (git's default).
pub(crate) const CONTEXT: usize = 3;
/// Largest Myers edit distance searched before the middle is shown as one replacement.
pub(crate) const MAX_EDIT_COST: usize = 1000;

/// One step of an edit script over line indexes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Op {
    Equal { old: usize, new: usize },
    Delete { old: usize },
    Insert { new: usize },
}

/// `text` split into lines; each keeps no newline. The flag is false when the text has bytes
/// after its last newline (git's "No newline at end of file").
pub(crate) fn split_lines(text: &[u8]) -> (Vec<&[u8]>, bool) {
    if text.is_empty() {
        return (Vec::new(), true);
    }
    let ends_with_newline = text.ends_with(b"\n");
    let body = if ends_with_newline {
        &text[..text.len() - 1]
    } else {
        text
    };
    (body.split(|b| *b == b'\n').collect(), ends_with_newline)
}

fn key(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

/// A shortest edit script from `old` to `new` (Myers 1986), or one replacement of the middle
/// once the distance passes [MAX_EDIT_COST].
pub(crate) fn line_ops(old: &[&[u8]], new: &[&[u8]]) -> Vec<Op> {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && key(old[prefix]) == key(new[prefix]) {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < old.len() - prefix
        && suffix < new.len() - prefix
        && key(old[old.len() - 1 - suffix]) == key(new[new.len() - 1 - suffix])
    {
        suffix += 1;
    }
    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];
    let mut ops: Vec<Op> = (0..prefix).map(|i| Op::Equal { old: i, new: i }).collect();
    match myers(a, b) {
        Some(middle) => ops.extend(middle.into_iter().map(|op| match op {
            Op::Equal { old, new } => Op::Equal {
                old: old + prefix,
                new: new + prefix,
            },
            Op::Delete { old } => Op::Delete { old: old + prefix },
            Op::Insert { new } => Op::Insert { new: new + prefix },
        })),
        None => {
            ops.extend((0..a.len()).map(|i| Op::Delete { old: i + prefix }));
            ops.extend((0..b.len()).map(|i| Op::Insert { new: i + prefix }));
        }
    }
    ops.extend((0..suffix).map(|i| Op::Equal {
        old: old.len() - suffix + i,
        new: new.len() - suffix + i,
    }));
    ops
}

fn myers(a: &[&[u8]], b: &[&[u8]]) -> Option<Vec<Op>> {
    let (n, m) = (a.len(), b.len());
    if n == 0 || m == 0 {
        let mut ops: Vec<Op> = (0..n).map(|old| Op::Delete { old }).collect();
        ops.extend((0..m).map(|new| Op::Insert { new }));
        return Some(ops);
    }
    let max = (n + m).min(MAX_EDIT_COST);
    let offset = max as isize + 1;
    let mut v = vec![0usize; 2 * max + 3];
    let mut trace: Vec<Vec<usize>> = Vec::new();
    for d in 0..=max as isize {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let at = (k + offset) as usize;
            let mut x = if k == -d || (k != d && v[at - 1] < v[at + 1]) {
                v[at + 1]
            } else {
                v[at - 1] + 1
            };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && key(a[x]) == key(b[y]) {
                x += 1;
                y += 1;
            }
            v[at] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, n, m, offset));
            }
            k += 2;
        }
    }
    None
}

fn backtrack(trace: &[Vec<usize>], n: usize, m: usize, offset: isize) -> Vec<Op> {
    let mut ops = Vec::new();
    let (mut x, mut y) = (n as isize, m as isize);
    for d in (0..trace.len() as isize).rev() {
        let v = &trace[d as usize];
        let k = x - y;
        let prev_k =
            if k == -d || (k != d && v[(k - 1 + offset) as usize] < v[(k + 1 + offset) as usize]) {
                k + 1
            } else {
                k - 1
            };
        let prev_x = v[(prev_k + offset) as usize] as isize;
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            x -= 1;
            y -= 1;
            ops.push(Op::Equal {
                old: x as usize,
                new: y as usize,
            });
        }
        if d > 0 {
            if x == prev_x {
                y -= 1;
                ops.push(Op::Insert { new: y as usize });
            } else {
                x -= 1;
                ops.push(Op::Delete { old: x as usize });
            }
        }
    }
    ops.reverse();
    ops
}

/// The unified diff of one file, from `old` (`None`: the file does not exist now) to `new`
/// (`None`: the restore deletes it), with git's header lines. Empty when nothing differs.
pub(crate) fn unified(path: &str, old: Option<&[u8]>, new: Option<&[u8]>) -> String {
    let (a, a_newline) = split_lines(old.unwrap_or_default());
    let (b, b_newline) = split_lines(new.unwrap_or_default());
    let mut ops = line_ops(&a, &b);
    // Only the final newline differs on the last line: show it as a change, as git does.
    if !a.is_empty()
        && !b.is_empty()
        && a_newline != b_newline
        && let Some(Op::Equal { old: o, new: n }) = ops.last().copied()
        && o + 1 == a.len()
        && n + 1 == b.len()
    {
        ops.pop();
        ops.push(Op::Delete { old: o });
        ops.push(Op::Insert { new: n });
    }
    let changed: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| !matches!(op, Op::Equal { .. }))
        .map(|(i, _)| i)
        .collect();
    if changed.is_empty() && old.is_some() == new.is_some() {
        return String::new();
    }
    let mut out = format!("diff --git a/{path} b/{path}\n");
    match (old.is_some(), new.is_some()) {
        (false, _) => out.push_str("new file\n"),
        (_, false) => out.push_str("deleted file\n"),
        _ => {}
    }
    out.push_str(&if old.is_some() {
        format!("--- a/{path}\n")
    } else {
        "--- /dev/null\n".into()
    });
    out.push_str(&if new.is_some() {
        format!("+++ b/{path}\n")
    } else {
        "+++ /dev/null\n".into()
    });
    // The last line on each side, so a missing final newline is marked where it is printed.
    let last_old = a.len().checked_sub(1).filter(|_| !a_newline);
    let last_new = b.len().checked_sub(1).filter(|_| !b_newline);
    let mut hunks: Vec<(usize, usize)> = Vec::new();
    for i in changed {
        let start = i.saturating_sub(CONTEXT);
        let end = (i + CONTEXT + 1).min(ops.len());
        match hunks.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => hunks.push((start, end)),
        }
    }
    for (start, end) in hunks {
        let slice = &ops[start..end];
        let old_start = slice.iter().find_map(|op| match op {
            Op::Equal { old, .. } | Op::Delete { old } => Some(*old),
            Op::Insert { .. } => None,
        });
        let new_start = slice.iter().find_map(|op| match op {
            Op::Equal { new, .. } | Op::Insert { new } => Some(*new),
            Op::Delete { .. } => None,
        });
        let old_len = slice
            .iter()
            .filter(|op| !matches!(op, Op::Insert { .. }))
            .count();
        let new_len = slice
            .iter()
            .filter(|op| !matches!(op, Op::Delete { .. }))
            .count();
        let range = |first: Option<usize>, len: usize| match (first, len) {
            (_, 0) => format!("{},0", first.unwrap_or(0)),
            (Some(first), 1) => format!("{}", first + 1),
            (Some(first), len) => format!("{},{len}", first + 1),
            (None, len) => format!("0,{len}"),
        };
        out.push_str(&format!(
            "@@ -{} +{} @@\n",
            range(old_start, old_len),
            range(new_start, new_len)
        ));
        for op in slice {
            let (sign, line, no_newline) = match *op {
                Op::Equal { old, new } => {
                    (' ', a[old], last_old == Some(old) || last_new == Some(new))
                }
                Op::Delete { old } => ('-', a[old], last_old == Some(old)),
                Op::Insert { new } => ('+', b[new], last_new == Some(new)),
            };
            out.push(sign);
            out.push_str(&String::from_utf8_lossy(key(line)));
            out.push('\n');
            if no_newline {
                out.push_str("\\ No newline at end of file\n");
            }
        }
    }
    out
}

/// NUL in the first 8000 bytes (git's `buffer_is_binary`).
pub(crate) fn is_binary(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(8000)].contains(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str) -> Vec<&[u8]> {
        split_lines(text.as_bytes()).0
    }

    fn apply(old: &[&[u8]], new: &[&[u8]], ops: &[Op]) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        let (mut seen_old, mut seen_new) = (0, 0);
        for op in ops {
            match *op {
                Op::Equal { old: o, new: n } => {
                    assert_eq!((o, n), (seen_old, seen_new), "equal steps stay in order");
                    out.push(old[o].to_vec());
                    seen_old += 1;
                    seen_new += 1;
                }
                Op::Delete { old: o } => {
                    assert_eq!(o, seen_old);
                    seen_old += 1;
                }
                Op::Insert { new: n } => {
                    assert_eq!(n, seen_new);
                    out.push(new[n].to_vec());
                    seen_new += 1;
                }
            }
        }
        assert_eq!((seen_old, seen_new), (old.len(), new.len()));
        out
    }

    #[test]
    fn edit_scripts_rebuild_the_new_side_and_are_shortest_for_small_cases() {
        let cases = [
            ("a\nb\nc\n", "a\nb\nc\n"),
            ("", "x\ny\n"),
            ("x\ny\n", ""),
            ("a\nb\nc\nd\n", "a\nc\nd\ne\n"),
            ("a\nx\nb\ny\nc\n", "a\nb\nc\n"),
            (
                "1\n2\n3\n4\n5\n6\n7\n8\n9\n",
                "1\n2\nthree\n4\n5\n6\n7\neight\n9\n",
            ),
        ];
        for (old, new) in cases {
            let (a, b) = (lines(old), lines(new));
            let ops = line_ops(&a, &b);
            let rebuilt = apply(&a, &b, &ops);
            let expected: Vec<Vec<u8>> = b.iter().map(|l| l.to_vec()).collect();
            assert_eq!(rebuilt, expected, "{old:?} -> {new:?}");
        }
        let ops = line_ops(&lines("a\nb\nc\nd\n"), &lines("a\nc\nd\ne\n"));
        let edits = ops
            .iter()
            .filter(|op| !matches!(op, Op::Equal { .. }))
            .count();
        assert_eq!(edits, 2, "one delete and one insert");
    }

    #[test]
    fn crlf_lines_match_lf_lines_and_a_huge_distance_becomes_one_replacement() {
        let ops = line_ops(&lines("a\r\nb\r\n"), &lines("a\nb\n"));
        assert!(ops.iter().all(|op| matches!(op, Op::Equal { .. })));
        let old: Vec<String> = (0..2 * MAX_EDIT_COST).map(|i| format!("old {i}")).collect();
        let new: Vec<String> = (0..2 * MAX_EDIT_COST).map(|i| format!("new {i}")).collect();
        let (a, b): (Vec<&[u8]>, Vec<&[u8]>) = (
            old.iter().map(|s| s.as_bytes()).collect(),
            new.iter().map(|s| s.as_bytes()).collect(),
        );
        let ops = line_ops(&a, &b);
        assert_eq!(ops.len(), a.len() + b.len());
        assert_eq!(apply(&a, &b, &ops).len(), b.len());
    }

    #[test]
    fn unified_output_matches_git_for_a_modify_a_create_and_a_delete() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n10\n";
        assert_eq!(
            unified("src/a.txt", Some(old.as_bytes()), Some(new.as_bytes())),
            "diff --git a/src/a.txt b/src/a.txt\n--- a/src/a.txt\n+++ b/src/a.txt\n@@ -2,7 +2,7 @@\n 2\n 3\n 4\n-5\n+five\n 6\n 7\n 8\n"
        );
        assert_eq!(
            unified("n.txt", None, Some(b"hi\n")),
            "diff --git a/n.txt b/n.txt\nnew file\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+hi\n"
        );
        assert_eq!(
            unified("d.txt", Some(b"a\nb"), None),
            "diff --git a/d.txt b/d.txt\ndeleted file\n--- a/d.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n\\ No newline at end of file\n"
        );
        assert_eq!(unified("same.txt", Some(b"x\n"), Some(b"x\n")), "");
        let newline_only = unified("e.txt", Some(b"x"), Some(b"x\n"));
        assert_eq!(
            newline_only,
            "diff --git a/e.txt b/e.txt\n--- a/e.txt\n+++ b/e.txt\n@@ -1 +1 @@\n-x\n\\ No newline at end of file\n+x\n"
        );
        assert!(is_binary(b"a\0b") && !is_binary(b"plain"));
    }
}
