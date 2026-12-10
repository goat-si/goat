use super::*;

/// Grammatical requirement on the syllable immediately preceding a Korean particle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BatchimRule {
    Any,
    /// Must have a final consonant (받침).
    WithBatchim,
    /// Must have NO final consonant (받침 없음).
    WithoutBatchim,
    /// Must have a final consonant OTHER than ㄹ (for 으로/으로서/으로써/으로부터/으로는/으로도).
    NonRieulBatchim,
    /// Must have NO final consonant OR ㄹ final consonant (for 로/로서/로써/로부터/로는/로도).
    NoBatchimOrRieul,
}

/// Ordered Korean particles (longest first so compound particles strip cleanly before shorter ones).
const KOREAN_PARTICLES: &[(&str, BatchimRule)] = &[
    // 4-char particles
    ("에서부터", BatchimRule::Any),
    ("에서까지", BatchimRule::Any),
    ("으로부터", BatchimRule::NonRieulBatchim),
    ("이야말로", BatchimRule::WithBatchim),
    // 3-char particles
    ("로부터", BatchimRule::NoBatchimOrRieul),
    ("으로서", BatchimRule::NonRieulBatchim),
    ("으로써", BatchimRule::NonRieulBatchim),
    ("으로는", BatchimRule::NonRieulBatchim),
    ("으로도", BatchimRule::NonRieulBatchim),
    ("께서는", BatchimRule::Any),
    ("께서도", BatchimRule::Any),
    ("에서는", BatchimRule::Any),
    ("에서도", BatchimRule::Any),
    ("에서의", BatchimRule::Any),
    ("에게서", BatchimRule::Any),
    ("에게는", BatchimRule::Any),
    ("에게도", BatchimRule::Any),
    ("한테서", BatchimRule::Any),
    ("한테는", BatchimRule::Any),
    ("한테도", BatchimRule::Any),
    ("부터는", BatchimRule::Any),
    ("부터도", BatchimRule::Any),
    ("까지는", BatchimRule::Any),
    ("까지도", BatchimRule::Any),
    ("처럼은", BatchimRule::Any),
    ("처럼도", BatchimRule::Any),
    ("보다는", BatchimRule::Any),
    ("보다도", BatchimRule::Any),
    ("이라는", BatchimRule::WithBatchim),
    ("이라도", BatchimRule::WithBatchim),
    ("이나마", BatchimRule::WithBatchim),
    ("야말로", BatchimRule::WithoutBatchim),
    // 2-char particles
    ("께서", BatchimRule::Any),
    ("에서", BatchimRule::Any),
    ("에게", BatchimRule::Any),
    ("한테", BatchimRule::Any),
    ("부터", BatchimRule::Any),
    ("까지", BatchimRule::Any),
    ("처럼", BatchimRule::Any),
    ("보다", BatchimRule::Any),
    ("하고", BatchimRule::Any),
    ("마저", BatchimRule::Any),
    ("조차", BatchimRule::Any),
    ("밖에", BatchimRule::Any),
    ("대로", BatchimRule::Any),
    ("만큼", BatchimRule::Any),
    ("에는", BatchimRule::Any),
    ("에도", BatchimRule::Any),
    ("에만", BatchimRule::Any),
    ("만은", BatchimRule::Any),
    ("만도", BatchimRule::Any),
    ("으로", BatchimRule::NonRieulBatchim),
    ("로서", BatchimRule::NoBatchimOrRieul),
    ("로써", BatchimRule::NoBatchimOrRieul),
    ("로는", BatchimRule::NoBatchimOrRieul),
    ("로도", BatchimRule::NoBatchimOrRieul),
    ("이랑", BatchimRule::WithBatchim),
    ("이나", BatchimRule::WithBatchim),
    ("이며", BatchimRule::WithBatchim),
    ("이고", BatchimRule::WithBatchim),
    ("이다", BatchimRule::WithBatchim),
    ("과는", BatchimRule::WithBatchim),
    ("과도", BatchimRule::WithBatchim),
    ("라는", BatchimRule::WithoutBatchim),
    ("라도", BatchimRule::WithoutBatchim),
    ("나마", BatchimRule::WithoutBatchim),
    ("와는", BatchimRule::WithoutBatchim),
    ("와도", BatchimRule::WithoutBatchim),
    // 1-char particles
    ("은", BatchimRule::WithBatchim),
    ("이", BatchimRule::WithBatchim),
    ("을", BatchimRule::WithBatchim),
    ("과", BatchimRule::WithBatchim),
    ("아", BatchimRule::WithBatchim),
    ("는", BatchimRule::WithoutBatchim),
    ("가", BatchimRule::WithoutBatchim),
    ("를", BatchimRule::WithoutBatchim),
    ("와", BatchimRule::WithoutBatchim),
    ("야", BatchimRule::WithoutBatchim),
    ("랑", BatchimRule::WithoutBatchim),
    ("로", BatchimRule::NoBatchimOrRieul),
    ("께", BatchimRule::Any),
    ("도", BatchimRule::Any),
    ("만", BatchimRule::Any),
    ("의", BatchimRule::Any),
    ("에", BatchimRule::Any),
];

const KOREAN_HONORIFICS: &[char] = &['님', '씨'];

#[inline]
fn is_hangul_syllable(c: char) -> bool {
    (0xAC00..=0xD7A3).contains(&(c as u32))
}

/// Returns the Hangul jongseong (final consonant) index: 0 = no 받침, 8 = ㄹ, 1..=27 = 받침 present.
#[inline]
fn hangul_jongseong(c: char) -> Option<u32> {
    if is_hangul_syllable(c) {
        Some((c as u32 - 0xAC00) % 28)
    } else {
        None
    }
}

fn matches_batchim_rule(prev: char, rule: BatchimRule) -> bool {
    let Some(jong) = hangul_jongseong(prev) else {
        return false;
    };
    match rule {
        BatchimRule::Any => true,
        BatchimRule::WithBatchim => jong != 0,
        BatchimRule::WithoutBatchim => jong == 0,
        BatchimRule::NonRieulBatchim => jong != 0 && jong != 8,
        BatchimRule::NoBatchimOrRieul => jong == 0 || jong == 8,
    }
}

pub(super) fn is_all_hangul(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_hangul_syllable)
}

/// Strips Korean honorifics (`님`, `씨`) and/or grammatical particles respecting 받침 rules
/// (including the ㄹ exception for `로`/`으로`), requiring a Hangul stem of at least 2 syllables.
/// A word in another script followed by a whole particle (`api를`, `goat2에서`) loses the particle.
pub fn strip_hangul_suffix(token: &str) -> String {
    let nfc: String = token.nfc().collect();
    if !is_all_hangul(&nfc) {
        return strip_particle_after_word(&nfc).unwrap_or(nfc);
    }

    // Step 1: Try stripping a grammatical particle while keeping stem >= 2 Hangul syllables.
    let mut stem = nfc.as_str();
    for &(particle, rule) in KOREAN_PARTICLES {
        if let Some(prefix) = stem.strip_suffix(particle)
            && prefix.chars().count() >= 2
            && let Some(last_char) = prefix.chars().last()
        {
            if matches_batchim_rule(last_char, rule) {
                stem = prefix;
                break;
            }
            // If an allomorph beginning with `으` or `이` (e.g. `으로`, `이랑`) matched on
            // suffix but failed its 받침 rule (such as `ㄹ` before `으로`), stop rather than
            // falling through to strip the shorter vowel-initial tail (`로`, `랑`) off `으`/`이`.
            if matches!(
                rule,
                BatchimRule::NonRieulBatchim | BatchimRule::WithBatchim
            ) && (particle.starts_with('으') || particle.starts_with('이'))
            {
                break;
            }
        }
    }

    // Step 2: If stem ends with an honorific (`님` or `씨`) AND removing it still leaves >= 2
    // Hangul syllables, strip the honorific as well.
    if let Some(last_char) = stem.chars().last()
        && KOREAN_HONORIFICS.contains(&last_char)
    {
        let prefix_len = stem.len() - last_char.len_utf8();
        let prefix = &stem[..prefix_len];
        if prefix.chars().count() >= 2 {
            stem = prefix;
        }
    }

    stem.to_owned()
}

/// `api를` -> `api`, `goat2에서는` -> `goat2`: the Hangul tail must be exactly one particle, so
/// `goat2앱` or `api문서를` stay whole. The syllable before the particle is not Hangul, so its 받침
/// cannot pick the allomorph and every form is accepted (`API를`, `rust로`). Like the Hangul rule's
/// two-syllable stem, the word must keep 3 characters, the shortest non-Hangul search term, so
/// `PR이` stays a searchable token instead of becoming the too-short `pr`.
fn strip_particle_after_word(token: &str) -> Option<String> {
    let (split, _) = token
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_hangul_syllable(c))
        .last()?;
    let (word, tail) = token.split_at(split);
    if word.chars().count() < 3 || !word.chars().last().is_some_and(char::is_alphanumeric) {
        return None;
    }
    KOREAN_PARTICLES
        .iter()
        .any(|&(particle, _)| particle == tail)
        .then(|| word.to_owned())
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

/// Extracts tokens, applies Hangul particle stripping, and builds the FTS5 trigram expression.
pub fn build_query_terms(query: &str) -> QueryTerms {
    let raw_trimmed = query.trim().nfc().collect::<String>();
    let raw_lower = raw_trimmed.to_lowercase();

    let mut tokens = Vec::new();
    let mut cur = String::new();
    for c in raw_lower.chars() {
        if is_word_char(c) {
            cur.push(c);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }

    let mut stemmed_tokens = Vec::with_capacity(tokens.len());
    let mut seen = BTreeSet::new();
    for tok in &tokens {
        let stripped = strip_hangul_suffix(tok);
        if seen.insert(stripped.clone()) {
            stemmed_tokens.push(stripped);
        }
    }

    // Build FTS5 trigram query using tokens of length >= 3 Unicode chars (FTS5 trigram minimum).
    let trigram_terms: Vec<String> = stemmed_tokens
        .iter()
        .filter(|t| t.chars().count() >= 3)
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();

    let fts_expr = if !trigram_terms.is_empty() {
        let joined = trigram_terms.join(" AND ");
        if raw_lower.chars().count() >= 3 && trigram_terms.len() > 1 {
            let exact_phrase = format!("\"{}\"", raw_lower.replace('"', "\"\""));
            Some(format!("({exact_phrase}) OR ({joined})"))
        } else {
            Some(joined)
        }
    } else if raw_lower.chars().count() >= 3 {
        Some(format!("\"{}\"", raw_lower.replace('"', "\"\"")))
    } else {
        None
    };

    QueryTerms {
        raw_trimmed,
        raw_lower,
        tokens,
        stemmed_tokens,
        fts_expr,
    }
}
