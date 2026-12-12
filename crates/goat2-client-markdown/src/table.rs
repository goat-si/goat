//! GFM table rows: cells split at unescaped pipes, and the delimiter row with its alignments.

use crate::block::trimmed_len;
use crate::model::Alignment;

/// Cells of a table row as byte ranges in `row`: split at unescaped pipes, outer pipes dropped, each
/// cell trimmed.
pub(crate) fn split_row(row: &[u8]) -> Vec<(usize, usize)> {
    let start = row.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    let end = trimmed_len(row).max(start);
    let mut i = start;
    if row.get(i) == Some(&b'|') {
        i += 1;
    }
    let mut raw = Vec::new();
    let mut cell_start = i;
    let mut ends_with_pipe = false;
    while i < end {
        match row[i] {
            b'\\' => i += 2,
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

/// A GFM delimiter row (`| :-- | --: |`); it must hold at least one pipe.
pub(crate) fn delimiter_row(rest: &[u8]) -> Option<Vec<Alignment>> {
    if !rest.contains(&b'|') {
        return None;
    }
    let cells = split_row(rest);
    if cells.is_empty() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_split_at_unescaped_pipes() {
        let row = br"| a | b \| c | `d` |";
        let cells: Vec<&[u8]> = split_row(row)
            .into_iter()
            .map(|(s, e)| &row[s..e])
            .collect();
        assert_eq!(cells, vec![&b"a"[..], &br"b \| c"[..], &b"`d`"[..]]);
        assert_eq!(split_row(b"a|b").len(), 2);
        assert_eq!(split_row(b"| a |").len(), 1);
        assert_eq!(split_row(b"| a | |").len(), 2);
        assert_eq!(
            delimiter_row(b"|:--|:-:|--:|---|"),
            Some(vec![
                Alignment::Left,
                Alignment::Center,
                Alignment::Right,
                Alignment::None
            ])
        );
        assert_eq!(delimiter_row(b"---"), None);
        assert_eq!(delimiter_row(b"| -x- |"), None);
    }
}
