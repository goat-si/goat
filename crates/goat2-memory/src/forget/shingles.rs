use super::*;

/// Normalizes text into lowercase NFC word tokens with punctuation trimmed for shingle hashing.
pub(super) fn normalize_shingle_tokens(text: &str) -> Vec<String> {
    let nfc: String = text.nfc().collect::<String>().to_lowercase();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in nfc.chars() {
        let is_token_char = ch == '-'
            || ch == '_'
            || matches!(
                get_general_category(ch),
                Gc::UppercaseLetter
                    | Gc::LowercaseLetter
                    | Gc::TitlecaseLetter
                    | Gc::ModifierLetter
                    | Gc::OtherLetter
                    | Gc::DecimalNumber
                    | Gc::LetterNumber
                    | Gc::OtherNumber
            );
        if is_token_char {
            cur.push(ch);
        } else if !cur.is_empty() {
            let trimmed = cur.trim_matches(|c| c == '-' || c == '_');
            if !trimmed.is_empty() {
                tokens.push(trimmed.to_owned());
            }
            cur.clear();
        }
    }
    if !cur.is_empty() {
        let trimmed = cur.trim_matches(|c| c == '-' || c == '_');
        if !trimmed.is_empty() {
            tokens.push(trimmed.to_owned());
        }
    }
    tokens
}

/// Computes salted SHA-256 shingle hashes for `phrase`.
///
/// - Phrases with >= 3 normalized tokens emit contiguous 3-word shingles (`w3:...`).
/// - Phrases with 2 tokens emit a 2-word shingle (`w2:...`).
/// - Single-token phrases emit a 1-word shingle (`w1:...`).
pub fn compute_salted_shingles(salt: &str, phrase: &str) -> Vec<String> {
    let tokens = normalize_shingle_tokens(phrase);
    if tokens.is_empty() {
        let ws = normalize_ws(phrase)
            .nfc()
            .collect::<String>()
            .to_lowercase();
        if ws.is_empty() {
            return Vec::new();
        }
        return vec![hash_shingle(salt, "raw", &ws)];
    }

    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    match tokens.len() {
        1 => {
            let h = hash_shingle(salt, "w1", &tokens[0]);
            out.push(h);
        }
        2 => {
            let joined = format!("{} {}", tokens[0], tokens[1]);
            out.push(hash_shingle(salt, "w2", &joined));
        }
        _ => {
            for win in tokens.windows(3) {
                let joined = format!("{} {} {}", win[0], win[1], win[2]);
                let h = hash_shingle(salt, "w3", &joined);
                if seen.insert(h.clone()) {
                    out.push(h);
                }
            }
        }
    }
    out
}

/// A text checked against forgotten sentences. Split into words once, however many there are.
pub(super) struct Candidate<'a> {
    pub(super) text: &'a str,
    tokens: OnceCell<Vec<String>>,
}

impl<'a> Candidate<'a> {
    pub(super) fn new(text: &'a str) -> Self {
        Self {
            text,
            tokens: OnceCell::new(),
        }
    }

    pub(super) fn matches_salted_shingles(&self, salt: &str, target_hashes: &[String]) -> bool {
        !target_hashes.is_empty()
            && matches_tokens(
                salt,
                target_hashes,
                self.text,
                self.tokens
                    .get_or_init(|| normalize_shingle_tokens(self.text)),
            )
    }
}

/// Checks whether `candidate` contains the forgotten sentence represented by `(salt, target_hashes)`.
pub fn matches_salted_shingles(salt: &str, target_hashes: &[String], candidate: &str) -> bool {
    Candidate::new(candidate).matches_salted_shingles(salt, target_hashes)
}

fn matches_tokens(
    salt: &str,
    target_hashes: &[String],
    candidate: &str,
    tokens: &[String],
) -> bool {
    if tokens.is_empty() {
        let ws = normalize_ws(candidate)
            .nfc()
            .collect::<String>()
            .to_lowercase();
        if ws.is_empty() {
            return false;
        }
        let h = hash_shingle(salt, "raw", &ws);
        return target_hashes.len() == 1 && target_hashes[0] == h;
    }

    let target_set: BTreeSet<&str> = target_hashes.iter().map(String::as_str).collect();
    // Raw digests: a page has thousands of windows, and a hex string for each is most of the cost.
    // A target that is not a lowercase hex digest can never match, but still counts as required.
    let targets: HashSet<[u8; 32]> = target_set.iter().filter_map(|t| decode_digest(t)).collect();
    let mut matched_set: HashSet<[u8; 32]> = HashSet::new();

    // [compute_salted_shingles] stores one hash for a phrase of one or two words, so several hashes
    // are always 3-word windows. A single hash can be any of the three.
    let kinds = [(1, "w1"), (2, "w2"), (3, "w3")];
    let kinds = if target_set.len() > 1 {
        &kinds[2..]
    } else {
        &kinds[..]
    };
    for &(words, kind) in kinds {
        let prefix = Sha256::new().chain_update(format!("{salt}:{kind}:"));
        for win in tokens.windows(words) {
            let mut hasher = prefix.clone();
            for (i, word) in win.iter().enumerate() {
                if i > 0 {
                    hasher.update(b" ");
                }
                hasher.update(word);
            }
            let digest: [u8; 32] = hasher.finalize().into();
            if targets.contains(&digest) {
                matched_set.insert(digest);
            }
        }
        if matched_set.len() == target_set.len() {
            return true;
        }
    }

    let required = if target_set.len() <= 4 {
        target_set.len()
    } else {
        // For longer sentences (>=5 shingles), require at least 75% overlap (rounded up)
        // so minor edits around a forgotten sentence still cannot resurrect it.
        (target_set.len() * 3).div_ceil(4)
    };
    matched_set.len() >= required
}

pub(super) fn hash_shingle(salt: &str, kind: &str, shingle: &str) -> String {
    let payload = format!("{salt}:{kind}:{shingle}");
    sha256_hex(payload.as_bytes())
}

fn decode_digest(hex: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    let bytes = hex.as_bytes();
    if bytes.len() != 64 {
        return None;
    }
    for (byte, pair) in out.iter_mut().zip(bytes.chunks_exact(2)) {
        let digit = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        *byte = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The rules as first written, one hex string per window.
    fn reference(salt: &str, target_hashes: &[String], candidate: &str) -> bool {
        let tokens = normalize_shingle_tokens(candidate);
        if target_hashes.is_empty() {
            return false;
        }
        if tokens.is_empty() {
            let ws: String = normalize_ws(candidate).nfc().collect::<String>();
            let ws = ws.to_lowercase();
            return !ws.is_empty()
                && target_hashes.len() == 1
                && target_hashes[0] == hash_shingle(salt, "raw", &ws);
        }
        let targets: BTreeSet<&str> = target_hashes.iter().map(String::as_str).collect();
        let mut matched = BTreeSet::new();
        for (words, kind) in [(1, "w1"), (2, "w2"), (3, "w3")] {
            for win in tokens.windows(words) {
                let hash = hash_shingle(salt, kind, &win.join(" "));
                if targets.contains(hash.as_str()) {
                    matched.insert(hash);
                }
            }
            if matched.len() == targets.len() {
                return true;
            }
        }
        let required = if targets.len() <= 4 {
            targets.len()
        } else {
            (targets.len() * 3).div_ceil(4)
        };
        matched.len() >= required
    }

    #[test]
    fn the_matcher_agrees_with_the_rules_as_first_written() {
        const WORDS: &[&str] = &[
            "red",
            "Red,",
            "kites",
            "over",
            "항구",
            "바다의",
            "e\u{301}t\u{e9}",
            "-x-",
            "42",
            "!!",
            "🙂",
        ];
        let mut seed = 7_u64;
        let mut text = |max: u64| {
            let mut next = |n: u64| {
                seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                (seed >> 33) % n
            };
            let len = next(max);
            (0..len)
                .map(|_| WORDS[next(WORDS.len() as u64) as usize])
                .collect::<Vec<_>>()
                .join(" ")
        };
        let mut hits = 0;
        for round in 0..6000 {
            let sentence = text(10);
            let mut targets = compute_salted_shingles("salt", &sentence);
            match round % 6 {
                // Hashes a peer could send: repeated, or not a digest at all.
                1 => targets.extend(targets.clone()),
                3 => targets.push("NOT A DIGEST".to_owned()),
                4 => targets.iter_mut().for_each(|t| t.make_ascii_uppercase()),
                _ => {}
            }
            let candidate = match round % 4 {
                0 => format!("{} {sentence} {}", text(6), text(6)),
                1 => sentence.replacen("over", "under", 1),
                _ => text(24),
            };
            let expected = reference("salt", &targets, &candidate);
            hits += usize::from(expected);
            assert_eq!(
                matches_salted_shingles("salt", &targets, &candidate),
                expected,
                "{sentence:?} in {candidate:?}"
            );
        }
        assert!((500..5500).contains(&hits), "{hits} matches prove little");
    }
}
