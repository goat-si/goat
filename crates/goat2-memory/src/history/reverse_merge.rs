use super::*;

/// Performs a line-level 3-way reverse merge to undo run `R` (`before_run` -> `after_run`)
/// against `current` while preserving later manual edits made after run `R`.
///
/// Algebraically, this is a 3-way merge with:
/// - `base`   = `after_run`
/// - `ours`   = `current` (post-run state including later user edits)
/// - `theirs` = `before_run` (pre-run state we want to revert toward)
pub fn three_way_reverse_merge(
    before_run: &str,
    after_run: &str,
    current: &str,
) -> ReverseMergeOutcome {
    if current == after_run {
        return ReverseMergeOutcome {
            merged: before_run.to_owned(),
            had_later_edits: false,
            had_conflicts: false,
        };
    }

    let base_lines: Vec<&str> = split_lines_keep_trailing(after_run);
    let ours_lines: Vec<&str> = split_lines_keep_trailing(current);
    let theirs_lines: Vec<&str> = split_lines_keep_trailing(before_run);

    let ours_hunks = compute_hunks(&base_lines, &ours_lines);
    let theirs_hunks = compute_hunks(&base_lines, &theirs_lines);

    let mut merged_lines: Vec<&str> = Vec::with_capacity(ours_lines.len().max(theirs_lines.len()));
    let mut had_conflicts = false;

    let mut base_pos: usize = 0;
    let mut oi: usize = 0;
    let mut ti: usize = 0;

    while oi < ours_hunks.len() || ti < theirs_hunks.len() {
        let next_o = ours_hunks.get(oi);
        let next_t = theirs_hunks.get(ti);

        match (next_o, next_t) {
            (Some(oh), Some(th)) => {
                // Non-overlapping: ours strictly before theirs
                if oh.base_end < th.base_start
                    || (oh.base_end == th.base_start && oh.base_start < th.base_start)
                {
                    merged_lines.extend_from_slice(&base_lines[base_pos..oh.base_start]);
                    merged_lines.extend_from_slice(&ours_lines[oh.new_start..oh.new_end]);
                    base_pos = oh.base_end;
                    oi += 1;
                } else if th.base_end < oh.base_start
                    || (th.base_end == oh.base_start && th.base_start < oh.base_start)
                {
                    // Non-overlapping: theirs strictly before ours
                    merged_lines.extend_from_slice(&base_lines[base_pos..th.base_start]);
                    merged_lines.extend_from_slice(&theirs_lines[th.new_start..th.new_end]);
                    base_pos = th.base_end;
                    ti += 1;
                } else {
                    // Overlapping region: group all mutually overlapping hunks together.
                    let region_start = oh.base_start.min(th.base_start);
                    let mut region_end = oh.base_end.max(th.base_end);
                    let o_start_idx = oi;
                    let t_start_idx = ti;
                    oi += 1;
                    ti += 1;

                    loop {
                        let mut grew = false;
                        while let Some(h) = ours_hunks.get(oi) {
                            if h.base_start <= region_end {
                                region_end = region_end.max(h.base_end);
                                oi += 1;
                                grew = true;
                            } else {
                                break;
                            }
                        }
                        while let Some(h) = theirs_hunks.get(ti) {
                            if h.base_start <= region_end {
                                region_end = region_end.max(h.base_end);
                                ti += 1;
                                grew = true;
                            } else {
                                break;
                            }
                        }
                        if !grew {
                            break;
                        }
                    }

                    merged_lines.extend_from_slice(&base_lines[base_pos..region_start]);

                    // Reconstruct ours and theirs slices over [region_start..region_end].
                    let ours_slice = reconstruct_region(
                        &base_lines,
                        &ours_lines,
                        &ours_hunks[o_start_idx..oi],
                        region_start,
                        region_end,
                    );
                    let theirs_slice = reconstruct_region(
                        &base_lines,
                        &theirs_lines,
                        &theirs_hunks[t_start_idx..ti],
                        region_start,
                        region_end,
                    );

                    if ours_slice == theirs_slice {
                        merged_lines.extend(ours_slice);
                    } else {
                        // True overlapping conflict: non-destructively preserve later manual edits (`ours`)
                        // while also retaining any pre-run lines from `theirs` that were neither in `base`
                        // nor already in `ours` (e.g. a concurrent append at EOF!).
                        let base_region = &base_lines[region_start..region_end];
                        let pure_append_both = base_region.is_empty();
                        if pure_append_both {
                            merged_lines.extend(theirs_slice.iter().copied());
                            for line in &ours_slice {
                                if !theirs_slice.contains(line) {
                                    merged_lines.push(*line);
                                }
                            }
                        } else {
                            // True overlapping conflict on the same lines: preserve later manual
                            // edits (`ours`) cleanly without duplicating both versions inline, and
                            // signal `had_conflicts = true` so the caller can materialize the
                            // displaced pre-run version under `conflicts/`.
                            had_conflicts = true;
                            merged_lines.extend(ours_slice);
                        }
                    }
                    base_pos = region_end;
                }
            }
            (Some(oh), None) => {
                merged_lines.extend_from_slice(&base_lines[base_pos..oh.base_start]);
                merged_lines.extend_from_slice(&ours_lines[oh.new_start..oh.new_end]);
                base_pos = oh.base_end;
                oi += 1;
            }
            (None, Some(th)) => {
                merged_lines.extend_from_slice(&base_lines[base_pos..th.base_start]);
                merged_lines.extend_from_slice(&theirs_lines[th.new_start..th.new_end]);
                base_pos = th.base_end;
                ti += 1;
            }
            (None, None) => break,
        }
    }

    if base_pos < base_lines.len() {
        merged_lines.extend_from_slice(&base_lines[base_pos..]);
    }

    let mut merged = merged_lines.join("\n");
    let want_trailing_nl =
        before_run.ends_with('\n') || current.ends_with('\n') || after_run.ends_with('\n');
    if !merged.is_empty() && want_trailing_nl && !merged.ends_with('\n') {
        merged.push('\n');
    }

    ReverseMergeOutcome {
        merged,
        had_later_edits: true,
        had_conflicts,
    }
}

pub(super) fn split_lines_keep_trailing(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    s.lines().collect()
}

#[derive(Debug, Clone, Copy)]
pub(super) struct DiffHunk {
    pub(super) base_start: usize,
    pub(super) base_end: usize,
    pub(super) new_start: usize,
    pub(super) new_end: usize,
}

pub(super) fn reconstruct_region<'a>(
    base: &[&'a str],
    new_lines: &[&'a str],
    hunks: &[DiffHunk],
    region_start: usize,
    region_end: usize,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut pos = region_start;
    for h in hunks {
        if h.base_start > pos {
            out.extend_from_slice(&base[pos..h.base_start]);
        }
        out.extend_from_slice(&new_lines[h.new_start..h.new_end]);
        pos = h.base_end;
    }
    if pos < region_end {
        out.extend_from_slice(&base[pos..region_end]);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DiffOp<'a> {
    Equal(&'a str),
    Delete(&'a str),
    Insert(&'a str),
}

pub(super) fn compute_hunks(base: &[&str], new_lines: &[&str]) -> Vec<DiffHunk> {
    let ops = diff_lines(base, new_lines);
    let mut hunks = Vec::new();
    let mut bi = 0usize;
    let mut ni = 0usize;
    let mut cur: Option<DiffHunk> = None;

    for op in ops {
        match op {
            DiffOp::Equal(_) => {
                if let Some(h) = cur.take() {
                    hunks.push(h);
                }
                bi += 1;
                ni += 1;
            }
            DiffOp::Delete(_) => {
                match &mut cur {
                    Some(h) => h.base_end = bi + 1,
                    None => {
                        cur = Some(DiffHunk {
                            base_start: bi,
                            base_end: bi + 1,
                            new_start: ni,
                            new_end: ni,
                        });
                    }
                }
                bi += 1;
            }
            DiffOp::Insert(_) => {
                match &mut cur {
                    Some(h) => h.new_end = ni + 1,
                    None => {
                        cur = Some(DiffHunk {
                            base_start: bi,
                            base_end: bi,
                            new_start: ni,
                            new_end: ni + 1,
                        });
                    }
                }
                ni += 1;
            }
        }
    }
    if let Some(h) = cur {
        hunks.push(h);
    }
    hunks
}

/// Pure-Rust line LCS diff with common prefix/suffix stripping and safe size fallback.
pub(super) fn diff_lines<'a>(old: &[&'a str], new: &[&'a str]) -> Vec<DiffOp<'a>> {
    let mut prefix = 0;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < (old.len() - prefix)
        && suffix < (new.len() - prefix)
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let mid_old = &old[prefix..old.len() - suffix];
    let mid_new = &new[prefix..new.len() - suffix];

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for &line in &old[..prefix] {
        ops.push(DiffOp::Equal(line));
    }

    // Bound DP matrix cells to avoid quadratic blowup on huge 64 KiB synthetic files.
    const MAX_DP_CELLS: usize = 512 * 512;
    let m = mid_old.len();
    let n = mid_new.len();

    if m == 0 {
        for &line in mid_new {
            ops.push(DiffOp::Insert(line));
        }
    } else if n == 0 {
        for &line in mid_old {
            ops.push(DiffOp::Delete(line));
        }
    } else if m.saturating_mul(n) > MAX_DP_CELLS {
        for &line in mid_old {
            ops.push(DiffOp::Delete(line));
        }
        for &line in mid_new {
            ops.push(DiffOp::Insert(line));
        }
    } else {
        let cols = n + 1;
        let mut dp = vec![0u32; (m + 1) * cols];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * cols + j] = if mid_old[i] == mid_new[j] {
                    dp[(i + 1) * cols + (j + 1)] + 1
                } else {
                    dp[(i + 1) * cols + j].max(dp[i * cols + (j + 1)])
                };
            }
        }
        let mut i = 0;
        let mut j = 0;
        while i < m && j < n {
            if mid_old[i] == mid_new[j] {
                ops.push(DiffOp::Equal(mid_old[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * cols + j] >= dp[i * cols + (j + 1)] {
                ops.push(DiffOp::Delete(mid_old[i]));
                i += 1;
            } else {
                ops.push(DiffOp::Insert(mid_new[j]));
                j += 1;
            }
        }
        while i < m {
            ops.push(DiffOp::Delete(mid_old[i]));
            i += 1;
        }
        while j < n {
            ops.push(DiffOp::Insert(mid_new[j]));
            j += 1;
        }
    }

    for &line in &old[old.len() - suffix..] {
        ops.push(DiffOp::Equal(line));
    }

    ops
}
