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

/// Checks whether `candidate` contains the forgotten sentence represented by `(salt, target_hashes)`.
pub fn matches_salted_shingles(salt: &str, target_hashes: &[String], candidate: &str) -> bool {
    if target_hashes.is_empty() {
        return false;
    }
    let tokens = normalize_shingle_tokens(candidate);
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
    let mut matched_set: BTreeSet<String> = BTreeSet::new();

    // Check 1-word, 2-word, and 3-word windows from candidate against target_set.
    for tok in &tokens {
        let h1 = hash_shingle(salt, "w1", tok);
        if target_set.contains(h1.as_str()) {
            matched_set.insert(h1);
        }
    }
    if matched_set.len() == target_set.len() {
        return true;
    }

    for win in tokens.windows(2) {
        let joined = format!("{} {}", win[0], win[1]);
        let h2 = hash_shingle(salt, "w2", &joined);
        if target_set.contains(h2.as_str()) {
            matched_set.insert(h2);
        }
    }
    if matched_set.len() == target_set.len() {
        return true;
    }

    for win in tokens.windows(3) {
        let joined = format!("{} {} {}", win[0], win[1], win[2]);
        let h3 = hash_shingle(salt, "w3", &joined);
        if target_set.contains(h3.as_str()) {
            matched_set.insert(h3);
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
