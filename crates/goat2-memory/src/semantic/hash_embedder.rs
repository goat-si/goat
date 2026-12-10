use super::*;

/// Always-unavailable embedder that forces graceful Exact+FTS5 fallback.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEmbedder;

impl Embedder for NoopEmbedder {
    fn model_id(&self) -> &str {
        "noop"
    }

    fn dimension(&self) -> usize {
        BEKKO_EMBEDDING_DIM
    }

    fn is_ready(&self) -> bool {
        false
    }

    fn semantic_state(&self) -> MemorySemanticState {
        MemorySemanticState::FallbackFtsOnly
    }

    fn embed(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Err(MemoryError::IndexUnavailable(
            "noop embedder: semantic vectors unavailable".to_owned(),
        ))
    }
}

/// Deterministic, dependency-free L2-normalized embedding backend using SHA-256 signed sparse
/// random projections over NFC lowercased word tokens and character n-grams (English + Korean).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DeterministicHashEmbedder {
    pub(super) dim: usize,
}

impl Default for DeterministicHashEmbedder {
    fn default() -> Self {
        Self {
            dim: BEKKO_EMBEDDING_DIM,
        }
    }
}

impl DeterministicHashEmbedder {
    pub fn new(dim: usize) -> Self {
        Self { dim: dim.max(1) }
    }

    pub(super) fn embed_single(&self, text: &str) -> Vec<f32> {
        let mut vec = vec![0.0f32; self.dim];
        let normalized: String = text.nfc().collect::<String>().to_lowercase();
        let tokens = extract_word_tokens(&normalized);
        if tokens.is_empty() {
            return vec;
        }

        let mut features: BTreeMap<String, (u32, f32)> = BTreeMap::new();
        for tok in &tokens {
            // Only all-Hangul tokens are stemmed here, as before the mixed-script particle rule in
            // `strip_hangul_suffix`: this embedder's model id names its features, so they must not move.
            let stem = if tok.chars().all(is_hangul_syllable) {
                crate::search::strip_hangul_suffix(tok)
            } else {
                tok.clone()
            };
            let entry = features.entry(format!("w:{stem}")).or_insert((0, 2.2));
            entry.0 = entry.0.saturating_add(1);

            let chars: Vec<char> = stem.chars().collect();
            if chars.len() >= 3 {
                for window in chars.windows(3) {
                    let gram: String = window.iter().collect();
                    let e = features.entry(format!("g3:{gram}")).or_insert((0, 1.0));
                    e.0 = e.0.saturating_add(1);
                }
            }
            if chars.len() >= 2 && chars.iter().all(|&c| is_hangul_syllable(c)) {
                for window in chars.windows(2) {
                    let gram: String = window.iter().collect();
                    let e = features.entry(format!("g2:{gram}")).or_insert((0, 1.4));
                    e.0 = e.0.saturating_add(1);
                }
            }
        }

        for (feat, (count, base_weight)) in features {
            let weight = base_weight * (1.0 + (count as f32).ln());
            let digest = Sha256::digest(feat.as_bytes());
            // Project each feature into 4 sparse signed coordinates for low-variance cosines.
            for k in 0..4 {
                let idx_raw = u16::from_le_bytes([digest[k * 4], digest[k * 4 + 1]]) as usize;
                let idx = idx_raw % self.dim;
                let sign = if (digest[k * 4 + 2] & 1) == 0 {
                    1.0f32
                } else {
                    -1.0f32
                };
                vec[idx] += sign * weight;
            }
        }

        l2_normalize(&mut vec);
        vec
    }
}

impl Embedder for DeterministicHashEmbedder {
    fn model_id(&self) -> &str {
        "deterministic-hash-v1"
    }

    fn model_sha256(&self) -> &str {
        "deterministic-hash-v1"
    }

    fn dimension(&self) -> usize {
        self.dim
    }

    fn is_ready(&self) -> bool {
        true
    }

    fn semantic_state(&self) -> MemorySemanticState {
        MemorySemanticState::ReadyWarm
    }

    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        Ok(texts.iter().map(|t| self.embed_single(t)).collect())
    }
}

#[inline]
pub(super) fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

pub(super) fn is_word_char(c: char) -> bool {
    c == '_'
        || matches!(
            get_general_category(c),
            Gc::UppercaseLetter
                | Gc::LowercaseLetter
                | Gc::TitlecaseLetter
                | Gc::ModifierLetter
                | Gc::OtherLetter
                | Gc::DecimalNumber
                | Gc::LetterNumber
                | Gc::OtherNumber
        )
}

pub(super) fn extract_word_tokens(text: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for c in text.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

/// Normalizes `vec` in place to unit L2 norm (leaves zero/non-finite vectors unchanged).
pub fn l2_normalize(vec: &mut [f32]) {
    let norm_sq: f32 = vec.iter().map(|&v| v * v).sum();
    let norm = norm_sq.sqrt();
    if norm > f32::EPSILON && norm.is_finite() {
        let inv = 1.0 / norm;
        for v in vec.iter_mut() {
            *v *= inv;
        }
    }
}

/// Symmetric per-vector `i8` quantization (`v_i8 = round(v / scale)` where `scale = max(|v|) / 127`).
pub fn quantize_i8(vec: &[f32]) -> (Vec<i8>, f32) {
    let max_abs = vec.iter().fold(
        0.0f32,
        |acc, &v| {
            if v.is_finite() { acc.max(v.abs()) } else { acc }
        },
    );
    if max_abs <= f32::EPSILON || !max_abs.is_finite() {
        return (vec![0i8; vec.len()], 0.0);
    }
    let scale = max_abs / 127.0;
    let inv_scale = 127.0 / max_abs;
    let quantized = vec
        .iter()
        .map(|&v| {
            if v.is_finite() {
                (v * inv_scale).round().clamp(-127.0, 127.0) as i8
            } else {
                0i8
            }
        })
        .collect();
    (quantized, scale)
}

/// Computes the dot product between a float query vector and a quantized `i8` vector with per-vector `scale`.
pub fn dot_f32_i8(query: &[f32], quantized: &[i8], scale: f32) -> f32 {
    if query.len() != quantized.len() || scale == 0.0 || !scale.is_finite() {
        return 0.0;
    }
    let acc: f32 = query
        .iter()
        .zip(quantized.iter())
        .map(|(&q, &v)| q * f32::from(v))
        .sum();
    acc * scale
}
