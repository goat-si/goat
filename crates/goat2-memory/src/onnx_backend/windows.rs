//! Bounded token windows and per-input embedding aggregation.

use tokenizers::Encoding;

use crate::MemoryError;
use crate::semantic::{BEKKO_EMBEDDING_DIM, l2_normalize};

const MAX_INPUT_TOKENS: usize = 8192;
const MAX_WINDOW_TOKENS: usize = 512;
const OVERLAP: usize = 64;
/// Padded tokens per ONNX run (rows x the longest window in the run). Each run pads to its longest
/// window and attention grows with rows x seq^2, so 4 x 512-token windows was the measured peak
/// limit (PERF-P0-01); this budget keeps every run at or below it.
const BATCH_TOKEN_BUDGET: usize = 4 * MAX_WINDOW_TOKENS;
/// Row cap for runs of very short windows (search queries).
const MAX_BATCH_ROWS: usize = 32;

pub(super) struct Window {
    pub(super) ids: Vec<u32>,
    pub(super) mask: Vec<u32>,
    pub(super) type_ids: Vec<u32>,
    input: usize,
    weight: usize,
}

pub(super) fn split(encoding: &Encoding, input: usize) -> Result<Vec<Window>, MemoryError> {
    let ids = encoding.get_ids();
    let special = encoding.get_special_tokens_mask();
    let masks = encoding.get_attention_mask();
    let types = encoding.get_type_ids();
    if ids.len() > MAX_INPUT_TOKENS {
        return Err(MemoryError::IndexUnavailable(format!(
            "bekko input has {} tokens including special tokens; maximum is {MAX_INPUT_TOKENS}",
            ids.len()
        )));
    }
    if ids.is_empty()
        || special.len() != ids.len()
        || masks.len() != ids.len()
        || types.len() != ids.len()
    {
        return Err(MemoryError::IndexUnavailable(
            "bekko tokenizer produced an empty or inconsistent encoding".to_owned(),
        ));
    }
    let prefix = special.iter().take_while(|&&v| v != 0).count();
    let suffix = special
        .iter()
        .rev()
        .take(ids.len() - prefix)
        .take_while(|&&v| v != 0)
        .count();
    let capacity = MAX_WINDOW_TOKENS
        .checked_sub(prefix + suffix)
        .filter(|&n| n > OVERLAP)
        .ok_or_else(|| {
            MemoryError::IndexUnavailable(
                "bekko tokenizer has too many special tokens for a 512-token window".to_owned(),
            )
        })?;
    let content_end = ids.len() - suffix;
    let mut start = prefix;
    let mut windows = Vec::new();
    loop {
        let end = (start + capacity).min(content_end);
        let indices = (0..prefix).chain(start..end).chain(content_end..ids.len());
        let mut window = Window {
            ids: Vec::new(),
            mask: Vec::new(),
            type_ids: Vec::new(),
            input,
            weight: (end - start).max(1),
        };
        for i in indices {
            window.ids.push(ids[i]);
            window.mask.push(masks[i]);
            window.type_ids.push(types[i]);
        }
        windows.push(window);
        if end == content_end {
            break;
        }
        start = end - OVERLAP;
    }
    Ok(windows)
}

pub(super) struct Accumulator {
    vectors: Vec<Vec<f32>>,
}

/// Groups windows into ONNX runs: sorted by length so a short window never pads to a long one,
/// each run holding as many windows as fit [`BATCH_TOKEN_BUDGET`] padded tokens. Before, runs of
/// four windows in input order padded short chunks to their longest neighbour: 600 chunks indexed
/// in 13.7 s, now 8.4 s, with the same vectors (Apple M5 Pro; the devlog has the table).
pub(super) fn batches(windows: &[Window]) -> Vec<Vec<&Window>> {
    let mut sorted: Vec<&Window> = windows.iter().collect();
    sorted.sort_by_key(|w| w.ids.len());
    let mut out: Vec<Vec<&Window>> = Vec::new();
    let mut current: Vec<&Window> = Vec::new();
    for window in sorted {
        // Sorted ascending, so this window is the run's longest if it joins.
        let rows = current.len() + 1;
        if !current.is_empty()
            && (rows > MAX_BATCH_ROWS || rows * window.ids.len() > BATCH_TOKEN_BUDGET)
        {
            out.push(std::mem::take(&mut current));
        }
        current.push(window);
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

impl Accumulator {
    pub(super) fn new(count: usize) -> Self {
        Self {
            vectors: vec![vec![0.0; BEKKO_EMBEDDING_DIM]; count],
        }
    }

    pub(super) fn add(&mut self, window: &Window, vector: &[f32]) {
        for (sum, value) in self.vectors[window.input].iter_mut().zip(vector) {
            *sum += value * window.weight as f32;
        }
    }

    pub(super) fn finish(mut self) -> Vec<Vec<f32>> {
        for vector in &mut self.vectors {
            l2_normalize(vector);
        }
        self.vectors
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encoding(len: usize) -> Encoding {
        // Prefix and suffix are marked special; token values identify their position.
        Encoding::new(
            (0..len as u32).collect(),
            vec![0; len],
            vec![String::new(); len],
            vec![None; len],
            vec![(0, 0); len],
            (0..len)
                .map(|i| u32::from(i == 0 || i + 1 == len))
                .collect(),
            vec![1; len],
            vec![],
            Default::default(),
        )
    }

    #[test]
    fn windows_keep_specials_overlap_and_tail() {
        let parts = split(&encoding(1000), 0).unwrap();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|p| p.ids.len() <= 512
            && p.ids[0] == 0
            && *p.ids.last().unwrap() == 999
            && p.mask.iter().all(|&v| v == 1)));
        assert_eq!(&parts[0].ids[447..511], &parts[1].ids[1..65]);
        assert!(parts.last().unwrap().ids.contains(&998));
    }

    #[test]
    fn limit_includes_special_tokens() {
        let parts = split(&encoding(8192), 0).unwrap();
        assert!(parts.last().unwrap().ids.contains(&8190));
        let err = match split(&encoding(8193), 0) {
            Ok(_) => panic!("expected cap error"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("8192"));
    }

    #[test]
    fn aggregate_uses_weights_and_input_order() {
        let mut first = split(&encoding(600), 1).unwrap();
        let other = split(&encoding(3), 0).unwrap().remove(0);
        let mut sums = Accumulator::new(2);
        let mut x = vec![0.0; BEKKO_EMBEDDING_DIM];
        x[0] = 1.0;
        let mut y = vec![0.0; BEKKO_EMBEDDING_DIM];
        y[1] = 1.0;
        sums.add(&first.remove(0), &x);
        sums.add(&first.remove(0), &y);
        sums.add(&other, &y);
        let out = sums.finish();
        assert_eq!(out[0], y);
        assert!((out[1][0] / out[1][1] - 510.0 / 152.0).abs() < 0.0001);
    }

    #[test]
    fn batches_sort_windows_and_respect_the_token_budget() {
        let mut all = Vec::new();
        for (input, len) in [20, 1000, 5, 300, 60].into_iter().enumerate() {
            all.extend(split(&encoding(len), input).unwrap());
        }
        let runs = batches(&all);
        let flat: Vec<&Window> = runs.iter().flatten().copied().collect();
        assert_eq!(flat.len(), all.len());
        for window in &all {
            assert_eq!(
                flat.iter().filter(|w| std::ptr::eq(**w, window)).count(),
                1,
                "every window runs exactly once"
            );
        }
        assert!(flat.windows(2).all(|p| p[0].ids.len() <= p[1].ids.len()));
        for run in &runs {
            let longest = run.iter().map(|w| w.ids.len()).max().unwrap();
            assert!(run.len() * longest <= BATCH_TOKEN_BUDGET);
        }
        // The short windows share one run (5 x 300 padded tokens) and the two 512-token windows
        // run apart from them, instead of every run padding to a 512-token neighbour.
        let lens: Vec<Vec<usize>> = runs
            .iter()
            .map(|run| run.iter().map(|w| w.ids.len()).collect())
            .collect();
        assert_eq!(lens, [vec![5, 20, 60, 108, 300], vec![512, 512]]);
    }

    #[test]
    fn batches_cap_rows_of_short_windows() {
        let all: Vec<Window> = (0..70)
            .flat_map(|i| split(&encoding(4), i).unwrap())
            .collect();
        let sizes: Vec<usize> = batches(&all).iter().map(Vec::len).collect();
        assert_eq!(
            sizes,
            [MAX_BATCH_ROWS, MAX_BATCH_ROWS, 70 - 2 * MAX_BATCH_ROWS]
        );
    }
}
