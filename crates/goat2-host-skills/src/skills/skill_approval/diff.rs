//! Line diff for the skill approval card: unified hunks with three lines of context.

use goat2_contracts::{SkillDiffLine, SkillDiffLineKind, SkillUnifiedHunk};

const CONTEXT: usize = 3;
/// Edit distance the Myers search explores before it shows the changed middle as one block
/// (still a correct diff, only not the shortest one).
const MAX_EDIT_DISTANCE: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Equal(usize, usize),
    Delete(usize),
    Insert(usize),
}

/// Bytes the card cannot show as text: a NUL byte or invalid UTF-8.
pub(super) fn is_binary(bytes: &[u8]) -> bool {
    bytes.contains(&0) || std::str::from_utf8(bytes).is_err()
}

/// `(is_binary, hunks)` for the change from `old` to `new`; binary content has no hunks.
pub(super) fn unified_hunks(old: &[u8], new: &[u8]) -> (bool, Vec<SkillUnifiedHunk>) {
    if is_binary(old) || is_binary(new) {
        return (true, Vec::new());
    }
    let (Ok(old), Ok(new)) = (std::str::from_utf8(old), std::str::from_utf8(new)) else {
        return (true, Vec::new());
    };
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let ops = edit_script(&a, &b);
    (false, group(&ops, &a, &b))
}

fn edit_script(a: &[&str], b: &[&str]) -> Vec<Op> {
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suffix = a[prefix..]
        .iter()
        .rev()
        .zip(b[prefix..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let a_mid = &a[prefix..a.len() - suffix];
    let b_mid = &b[prefix..b.len() - suffix];
    let mut ops: Vec<Op> = (0..prefix).map(|i| Op::Equal(i, i)).collect();
    match myers(a_mid, b_mid) {
        Some(middle) => ops.extend(middle.into_iter().map(|op| match op {
            Op::Equal(x, y) => Op::Equal(x + prefix, y + prefix),
            Op::Delete(x) => Op::Delete(x + prefix),
            Op::Insert(y) => Op::Insert(y + prefix),
        })),
        None => {
            ops.extend((0..a_mid.len()).map(|i| Op::Delete(prefix + i)));
            ops.extend((0..b_mid.len()).map(|j| Op::Insert(prefix + j)));
        }
    }
    let (a_tail, b_tail) = (a.len() - suffix, b.len() - suffix);
    ops.extend((0..suffix).map(|i| Op::Equal(a_tail + i, b_tail + i)));
    ops
}

/// Myers' O(ND) shortest edit script, or `None` past [MAX_EDIT_DISTANCE].
fn myers(a: &[&str], b: &[&str]) -> Option<Vec<Op>> {
    let n = a.len() as isize;
    let m = b.len() as isize;
    let max = (a.len() + b.len()).min(MAX_EDIT_DISTANCE) as isize;
    let offset = max + 1;
    let mut v = vec![0isize; (2 * max + 3) as usize];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for d in 0..=max {
        trace.push(v.clone());
        let mut k = -d;
        while k <= d {
            let idx = (k + offset) as usize;
            let mut x = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x < n && y < m && a[x as usize] == b[y as usize] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                return Some(backtrack(&trace, n, m, offset));
            }
            k += 2;
        }
    }
    None
}

fn backtrack(trace: &[Vec<isize>], n: isize, m: isize, offset: isize) -> Vec<Op> {
    let (mut x, mut y) = (n, m);
    let mut ops = Vec::new();
    for (d, v) in trace.iter().enumerate().rev() {
        let d = d as isize;
        let k = x - y;
        let idx = (k + offset) as usize;
        let prev_k = if k == -d || (k != d && v[idx - 1] < v[idx + 1]) {
            k + 1
        } else {
            k - 1
        };
        let prev_x = v[(prev_k + offset) as usize];
        let prev_y = prev_x - prev_k;
        while x > prev_x && y > prev_y {
            ops.push(Op::Equal((x - 1) as usize, (y - 1) as usize));
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            if x == prev_x {
                ops.push(Op::Insert((y - 1) as usize));
            } else {
                ops.push(Op::Delete((x - 1) as usize));
            }
        }
        x = prev_x;
        y = prev_y;
    }
    ops.reverse();
    ops
}

/// Groups changes into hunks, merging changes at most two context blocks apart.
fn group(ops: &[Op], a: &[&str], b: &[&str]) -> Vec<SkillUnifiedHunk> {
    // Old and new lines consumed before each op (and after the last).
    let mut before = Vec::with_capacity(ops.len() + 1);
    let (mut old_seen, mut new_seen) = (0usize, 0usize);
    for op in ops {
        before.push((old_seen, new_seen));
        match op {
            Op::Equal(..) => {
                old_seen += 1;
                new_seen += 1;
            }
            Op::Delete(_) => old_seen += 1,
            Op::Insert(_) => new_seen += 1,
        }
    }
    before.push((old_seen, new_seen));
    let changes: Vec<usize> = ops
        .iter()
        .enumerate()
        .filter(|(_, op)| !matches!(op, Op::Equal(..)))
        .map(|(i, _)| i)
        .collect();
    let mut hunks = Vec::new();
    let mut i = 0;
    while i < changes.len() {
        let start = changes[i].saturating_sub(CONTEXT);
        let mut j = i;
        while j + 1 < changes.len() && changes[j + 1] - changes[j] - 1 <= 2 * CONTEXT {
            j += 1;
        }
        let end = (changes[j] + CONTEXT + 1).min(ops.len());
        let (old_before, new_before) = before[start];
        let (old_after, new_after) = before[end];
        let (old_count, new_count) = (old_after - old_before, new_after - new_before);
        let lines = ops[start..end]
            .iter()
            .map(|op| match *op {
                Op::Equal(x, _) => line(SkillDiffLineKind::Context, a[x]),
                Op::Delete(x) => line(SkillDiffLineKind::Deletion, a[x]),
                Op::Insert(y) => line(SkillDiffLineKind::Addition, b[y]),
            })
            .collect();
        hunks.push(SkillUnifiedHunk {
            old_start: to_u32(if old_count == 0 {
                old_before
            } else {
                old_before + 1
            }),
            old_count: to_u32(old_count),
            new_start: to_u32(if new_count == 0 {
                new_before
            } else {
                new_before + 1
            }),
            new_count: to_u32(new_count),
            header: None,
            lines,
        });
        i = j + 1;
    }
    hunks
}

fn line(kind: SkillDiffLineKind, raw: &str) -> SkillDiffLine {
    let text = raw.strip_suffix('\n').unwrap_or(raw);
    let text = text.strip_suffix('\r').unwrap_or(text);
    SkillDiffLine {
        kind,
        text: text.to_owned(),
    }
}

fn to_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}
