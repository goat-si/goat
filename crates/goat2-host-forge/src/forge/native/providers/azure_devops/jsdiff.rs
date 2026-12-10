//! A port of jsdiff 8.0.3 (`diff` on npm, BSD-3-Clause): `diffLines` (`libesm/diff/base.js`,
//! `line.js`) and `structuredPatch` (`libesm/patch/create.js`), kept line for line so hunks match
//! the helper's byte for byte: the same Myers walk with jsdiff's diagonal pruning and tie-breaking,
//! its edit-length and time limits, and its context and "No newline" rules.

use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
struct Component {
    count: usize,
    added: bool,
    removed: bool,
    previous: Option<usize>,
}

#[derive(Clone, Copy)]
struct Path {
    old_pos: isize,
    last: Option<usize>,
}

/// One run of a line diff.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Change<'a> {
    pub added: bool,
    pub removed: bool,
    pub lines: Vec<&'a str>,
}

/// jsdiff's line tokens: each line with its newline.
fn tokenize(value: &str) -> Vec<&str> {
    value
        .split_inclusive('\n')
        .filter(|line| !line.is_empty())
        .collect()
}

struct Walk {
    components: Vec<Component>,
}

impl Walk {
    fn add_to_path(&mut self, path: Path, added: bool, removed: bool, old_inc: isize) -> Path {
        let component = match path.last.map(|index| self.components[index]) {
            Some(last) if last.added == added && last.removed == removed => Component {
                count: last.count + 1,
                added,
                removed,
                previous: last.previous,
            },
            _ => Component {
                count: 1,
                added,
                removed,
                previous: path.last,
            },
        };
        self.components.push(component);
        Path {
            old_pos: path.old_pos + old_inc,
            last: Some(self.components.len() - 1),
        }
    }

    fn extract_common(
        &mut self,
        path: &mut Path,
        new: &[&str],
        old: &[&str],
        diagonal: isize,
    ) -> isize {
        let (new_len, old_len) = (new.len() as isize, old.len() as isize);
        let mut old_pos = path.old_pos;
        let mut new_pos = old_pos - diagonal;
        let mut common = 0;
        while new_pos + 1 < new_len
            && old_pos + 1 < old_len
            && old[(old_pos + 1) as usize] == new[(new_pos + 1) as usize]
        {
            new_pos += 1;
            old_pos += 1;
            common += 1;
        }
        if common > 0 {
            self.components.push(Component {
                count: common,
                added: false,
                removed: false,
                previous: path.last,
            });
            path.last = Some(self.components.len() - 1);
        }
        path.old_pos = old_pos;
        new_pos
    }

    fn build<'a>(&self, last: Option<usize>, new: &[&'a str], old: &[&'a str]) -> Vec<Change<'a>> {
        let mut chain = Vec::new();
        let mut next = last;
        while let Some(index) = next {
            chain.push(self.components[index]);
            next = self.components[index].previous;
        }
        chain.reverse();
        let (mut new_pos, mut old_pos) = (0, 0);
        chain
            .into_iter()
            .map(|component| {
                let lines = if component.removed {
                    let lines = old[old_pos..old_pos + component.count].to_vec();
                    old_pos += component.count;
                    lines
                } else {
                    let lines = new[new_pos..new_pos + component.count].to_vec();
                    new_pos += component.count;
                    if !component.added {
                        old_pos += component.count;
                    }
                    lines
                };
                Change {
                    added: component.added,
                    removed: component.removed,
                    lines,
                }
            })
            .collect()
    }
}

/// `diffLines(old, new, { maxEditLength, timeout })`: `None` once either limit is passed.
pub(super) fn diff_lines<'a>(
    old_text: &'a str,
    new_text: &'a str,
    max_edit_length: usize,
    timeout: Duration,
) -> Option<Vec<Change<'a>>> {
    let old = tokenize(old_text);
    let new = tokenize(new_text);
    let (new_len, old_len) = (new.len() as isize, old.len() as isize);
    let max_edit = (old.len() + new.len()).min(max_edit_length) as isize;
    let deadline = Instant::now() + timeout;
    let mut walk = Walk {
        components: Vec::new(),
    };
    let mut best: HashMap<isize, Path> = HashMap::new();
    let mut first = Path {
        old_pos: -1,
        last: None,
    };
    let new_pos = walk.extract_common(&mut first, &new, &old, 0);
    if first.old_pos + 1 >= old_len && new_pos + 1 >= new_len {
        return Some(walk.build(first.last, &new, &old));
    }
    best.insert(0, first);
    let (mut min_diagonal, mut max_diagonal) = (isize::MIN, isize::MAX);
    let mut edit_length: isize = 1;
    while edit_length <= max_edit && Instant::now() <= deadline {
        let mut diagonal = min_diagonal.max(-edit_length);
        while diagonal <= max_diagonal.min(edit_length) {
            let remove_path = best.get(&(diagonal - 1)).copied();
            let add_path = best.get(&(diagonal + 1)).copied();
            if remove_path.is_some() {
                best.remove(&(diagonal - 1));
            }
            let can_add = add_path.is_some_and(|add| {
                let new_pos = add.old_pos - diagonal;
                0 <= new_pos && new_pos < new_len
            });
            let can_remove = remove_path.is_some_and(|remove| remove.old_pos + 1 < old_len);
            if !can_add && !can_remove {
                best.remove(&diagonal);
                diagonal += 2;
                continue;
            }
            // Branch from the prior path farthest from the origin that stays inside the graph.
            let use_add = !can_remove
                || (can_add
                    && remove_path
                        .zip(add_path)
                        .is_some_and(|(remove, add)| remove.old_pos < add.old_pos));
            let mut base = match (use_add, add_path, remove_path) {
                (true, Some(add), _) => walk.add_to_path(add, true, false, 0),
                (false, _, Some(remove)) => walk.add_to_path(remove, false, true, 1),
                _ => return None,
            };
            let new_pos = walk.extract_common(&mut base, &new, &old, diagonal);
            if base.old_pos + 1 >= old_len && new_pos + 1 >= new_len {
                return Some(walk.build(base.last, &new, &old));
            }
            best.insert(diagonal, base);
            if base.old_pos + 1 >= old_len {
                max_diagonal = max_diagonal.min(diagonal - 1);
            }
            if new_pos + 1 >= new_len {
                min_diagonal = min_diagonal.max(diagonal + 1);
            }
            diagonal += 2;
        }
        edit_length += 1;
    }
    None
}

/// One hunk of `structuredPatch` (starts are not yet adjusted for empty ranges).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hunk {
    pub old_start: usize,
    pub old_lines: usize,
    pub new_start: usize,
    pub new_lines: usize,
    pub lines: Vec<String>,
}

/// `structuredPatch(..., { context, maxEditLength, timeout })`: the hunks, or `None` past a limit.
pub(super) fn structured_patch(
    old_text: &str,
    new_text: &str,
    context: usize,
    max_edit_length: usize,
    timeout: Duration,
) -> Option<Vec<Hunk>> {
    let mut diff = diff_lines(old_text, new_text, max_edit_length, timeout)?;
    diff.push(Change {
        added: false,
        removed: false,
        lines: Vec::new(),
    });
    let context_lines = |lines: &[&str]| {
        lines
            .iter()
            .map(|line| format!(" {line}"))
            .collect::<Vec<_>>()
    };
    let mut hunks = Vec::new();
    let (mut old_range_start, mut new_range_start) = (0usize, 0usize);
    let mut current: Vec<String> = Vec::new();
    let (mut old_line, mut new_line) = (1usize, 1usize);
    for i in 0..diff.len() {
        let change = &diff[i];
        let lines = &change.lines;
        if change.added || change.removed {
            if old_range_start == 0 {
                old_range_start = old_line;
                new_range_start = new_line;
                if i > 0 {
                    let previous = &diff[i - 1].lines;
                    let from = previous.len().saturating_sub(context);
                    current = if context > 0 {
                        context_lines(&previous[from..])
                    } else {
                        Vec::new()
                    };
                    old_range_start -= current.len();
                    new_range_start -= current.len();
                }
            }
            let sign = if change.added { '+' } else { '-' };
            current.extend(lines.iter().map(|line| format!("{sign}{line}")));
            if change.added {
                new_line += lines.len();
            } else {
                old_line += lines.len();
            }
        } else {
            if old_range_start != 0 {
                if lines.len() <= context * 2 && i + 2 < diff.len() {
                    current.extend(context_lines(lines));
                } else {
                    let size = lines.len().min(context);
                    current.extend(context_lines(&lines[..size]));
                    hunks.push(Hunk {
                        old_start: old_range_start,
                        old_lines: old_line - old_range_start + size,
                        new_start: new_range_start,
                        new_lines: new_line - new_range_start + size,
                        lines: std::mem::take(&mut current),
                    });
                    old_range_start = 0;
                    new_range_start = 0;
                }
            }
            old_line += lines.len();
            new_line += lines.len();
        }
    }
    for hunk in &mut hunks {
        let mut tidy = Vec::with_capacity(hunk.lines.len());
        for line in hunk.lines.drain(..) {
            match line.strip_suffix('\n') {
                Some(stripped) => tidy.push(stripped.to_owned()),
                None => {
                    tidy.push(line);
                    tidy.push("\\ No newline at end of file".to_owned());
                }
            }
        }
        hunk.lines = tidy;
    }
    Some(hunks)
}

#[cfg(test)]
#[path = "jsdiff_tests.rs"]
mod tests;
