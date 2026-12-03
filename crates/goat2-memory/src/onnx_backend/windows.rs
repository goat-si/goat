//! Bounded token windows and per-input embedding aggregation.

use tokenizers::Encoding;

use crate::MemoryError;
use crate::semantic::{BEKKO_EMBEDDING_DIM, l2_normalize};

const MAX_INPUT_TOKENS: usize = 8192;
const MAX_WINDOW_TOKENS: usize = 512;
const OVERLAP: usize = 64;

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
}
