//! GFM table rows: backtick-safe cells split at unescaped pipes, delimiter row alignments, and
//! amplification safety caps (`MAX_TABLE_COLUMNS`, `MAX_TABLE_ROWS`, `MAX_TABLE_CELLS`).

use crate::block::trimmed_len;
use crate::model::Alignment;
use std::collections::HashMap;

/// Maximum columns allowed in a GFM table before degrading to a paragraph.
pub const MAX_TABLE_COLUMNS: usize = 32;
/// Maximum body data rows allowed in a GFM table before degrading to a paragraph.
pub const MAX_TABLE_ROWS: usize = 200;
/// Maximum total grid cells (`columns * (1 + body_rows)`) allowed in a GFM table.
pub const MAX_TABLE_CELLS: usize = 2_000;

const BACKTICK: u8 = b'\x60';

/// Strictly O(N) forward-only index of maximal backtick runs within one table row slice.
struct BacktickRuns {
    by_len: HashMap<usize, (Vec<usize>, usize)>,
}

impl BacktickRuns {
    fn build(row: &[u8], start: usize, end: usize) -> Self {
        let mut by_len: HashMap<usize, (Vec<usize>, usize)> = HashMap::new();
        let mut i = start;
        while i < end {
            if row[i] == BACKTICK {
                let run_start = i;
                while i < end && row[i] == BACKTICK {
                    i += 1;
                }
                by_len.entry(i - run_start).or_default().0.push(run_start);
            } else {
                i += 1;
            }
        }
        Self { by_len }
    }

    fn closer(&mut self, len: usize, from: usize) -> Option<usize> {
        let (runs, cursor) = self.by_len.get_mut(&len)?;
        while *cursor < runs.len() && runs[*cursor] < from {
            *cursor += 1;
        }
        runs.get(*cursor).copied()
    }
}

/// Cells of a table row as byte ranges in `row`: split at unescaped pipes outside inline backtick
/// code runs, outer pipes dropped, each cell trimmed. Strictly O(N).
pub(crate) fn split_row(row: &[u8]) -> Vec<(usize, usize)> {
    let start = row.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    let end = trimmed_len(row).max(start);
    let mut i = start;
    if row.get(i) == Some(&b'|') {
        i += 1;
    }
    let mut ticks = if row[i..end].contains(&BACKTICK) {
        Some(BacktickRuns::build(row, i, end))
    } else {
        None
    };
    let mut raw = Vec::new();
    let mut cell_start = i;
    let mut ends_with_pipe = false;
    while i < end {
        match row[i] {
            b'\\' => i += 2,
            BACKTICK => {
                let run_start = i;
                while i < end && row[i] == BACKTICK {
                    i += 1;
                }
                let width = i - run_start;
                if let Some(close) = ticks.as_mut().and_then(|idx| idx.closer(width, i)) {
                    i = close + width;
                }
            }
            b'|' => {
                raw.push((cell_start, i));
                i += 1;
                cell_start = i;
                ends_with_pipe = i >= end;
            }
            _ => i += 1,
        }
    }
    if !ends_with_pipe && (cell_start < end || raw.is_empty()) {
        raw.push((cell_start, end.max(cell_start)));
    }
    raw.into_iter()
        .map(|(s, e)| {
            let e = e.min(end).max(s);
            let cell = &row[s..e];
            let tl = trimmed_len(cell);
            let lead = cell
                .iter()
                .take_while(|&&b| b == b' ' || b == b'\t')
                .count()
                .min(tl);
            (s + lead, s + tl)
        })
        .collect()
}

/// A GFM delimiter row (`| :-- | --: |`); it must hold at least one pipe, or with `colon` a colon (`:--` alone,
/// as micromark reads a table of one column).
pub(crate) fn delimiter_row(rest: &[u8], colon: bool) -> Option<Vec<Alignment>> {
    if !rest.iter().any(|&b| b == b'|' || (colon && b == b':')) {
        return None;
    }
    let cells = split_row(rest);
    if cells.is_empty() || cells.len() > MAX_TABLE_COLUMNS {
        return None;
    }
    cells
        .iter()
        .map(|&(s, e)| {
            let cell = &rest[s..e];
            let left = cell.first() == Some(&b':');
            let right = cell.len() > 1 && cell.last() == Some(&b':');
            let dashes = &cell[usize::from(left)..cell.len() - usize::from(right)];
            if dashes.is_empty() || !dashes.iter().all(|&b| b == b'-') {
                return None;
            }
            Some(match (left, right) {
                (true, true) => Alignment::Center,
                (true, false) => Alignment::Left,
                (false, true) => Alignment::Right,
                (false, false) => Alignment::None,
            })
        })
        .collect()
}

/// Whether a table with `cols` columns and `body_rows` data rows fits within the amplification caps.
pub(crate) fn table_within_caps(cols: usize, body_rows: usize) -> bool {
    cols > 0
        && cols <= MAX_TABLE_COLUMNS
        && body_rows <= MAX_TABLE_ROWS
        && cols.saturating_mul(body_rows.saturating_add(1)) <= MAX_TABLE_CELLS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_split_at_unescaped_pipes_and_skip_backtick_code() {
        let row = br"| a | b \| c | `string | number` | ``x | `y` | z`` |";
        let cells: Vec<&[u8]> = split_row(row)
            .into_iter()
            .map(|(s, e)| &row[s..e])
            .collect();
        assert_eq!(
            cells,
            vec![
                &b"a"[..],
                &br"b \| c"[..],
                &b"`string | number`"[..],
                &b"``x | `y` | z``"[..],
            ]
        );
        assert_eq!(split_row(b"a|b").len(), 2);
        assert_eq!(split_row(b"| a |").len(), 1);
        assert_eq!(split_row(b"| a | |").len(), 2);
        let cells_of = |row: &str| -> Vec<String> {
            split_row(row.as_bytes())
                .into_iter()
                .map(|(s, e)| row[s..e].to_string())
                .collect()
        };
        assert_eq!(cells_of("| \x60 | a | b |"), ["\x60", "a", "b"]);
        assert_eq!(cells_of("| \\\x60 | a | b |"), ["\\\x60", "a", "b"]);
        assert_eq!(cells_of("|C:\\\\|next|"), ["C:\\\\", "next"]);
        assert_eq!(cells_of("| C:\\Users\\me | a |"), ["C:\\Users\\me", "a"]);
        assert_eq!(
            delimiter_row(b"|:--|:-:|--:|---|", false),
            Some(vec![
                Alignment::Left,
                Alignment::Center,
                Alignment::Right,
                Alignment::None
            ])
        );
        assert_eq!(delimiter_row(b"---", false), None);
        assert_eq!(delimiter_row(b"---", true), None);
        assert_eq!(delimiter_row(b":--", false), None);
        assert_eq!(delimiter_row(b":--", true), Some(vec![Alignment::Left]));
        assert_eq!(delimiter_row(b"| -x- |", false), None);
    }
}
