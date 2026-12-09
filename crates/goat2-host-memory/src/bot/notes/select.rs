//! Query-aware selection of bot notes: Hangul particle and stopword handling, recall terms and BM25
//! scoring.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{
    BM25_B, BM25_K1, NOTES_RECENT_CHARS, NOTES_SECTION_CHARS, NoteLine, NotesSnapshot,
    QUERY_EDGE_CHARS, QUERY_HEAD_TERMS, QUERY_TAIL_TERMS, parse_lines,
};

fn is_syllable(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

fn has_batchim(c: char) -> bool {
    is_syllable(c) && !(c as u32 - 0xAC00).is_multiple_of(28)
}

fn has_rieul_batchim(c: char) -> bool {
    is_syllable(c) && (c as u32 - 0xAC00) % 28 == 8
}

/// v1 HANGUL_PARTICLE_PATTERN, in its alternation order.
const PARTICLES: [&str; 74] = [
    "에게서",
    "한테서",
    "으로부터",
    "로부터",
    "으로서",
    "으로써",
    "으로는",
    "으로도",
    "으로만",
    "에게는",
    "에게도",
    "한테는",
    "한테도",
    "이라고",
    "이라며",
    "이라서",
    "이랑은",
    "이랑도",
    "입니다",
    "입니까",
    "이에요",
    "께서도",
    "께서는",
    "에서도",
    "에서는",
    "께서",
    "에서",
    "에게",
    "한테",
    "으로",
    "로서",
    "로써",
    "로만",
    "로는",
    "로도",
    "부터",
    "까지",
    "마저",
    "조차",
    "이나",
    "이라",
    "이랑",
    "하고",
    "보다",
    "처럼",
    "같이",
    "대로",
    "마다",
    "밖에",
    "커녕",
    "인들",
    "라고",
    "라며",
    "라서",
    "이란",
    "랑은",
    "랑도",
    "예요",
    "이다",
    "이야",
    "은",
    "는",
    "이",
    "가",
    "을",
    "를",
    "의",
    "에",
    "로",
    "와",
    "과",
    "도",
    "만",
    "께",
];
const PARTICLES_TAIL: [&str; 2] = ["란", "랑"];
const BATCHIM_PARTICLES: [&str; 21] = [
    "은",
    "이",
    "을",
    "과",
    "으로",
    "으로서",
    "으로써",
    "으로부터",
    "으로는",
    "으로도",
    "으로만",
    "이나",
    "이라",
    "이랑",
    "이라고",
    "이라며",
    "이라서",
    "이란",
    "이랑은",
    "이랑도",
    "이에요",
];
const VOWEL_PARTICLES: [&str; 12] = [
    "는", "가", "를", "와", "랑", "라고", "라며", "라서", "란", "랑은", "랑도", "예요",
];
const RO_PARTICLES: [&str; 7] = ["로", "로서", "로써", "로부터", "로는", "로도", "로만"];

fn is_particle(s: &str) -> bool {
    PARTICLES.contains(&s) || PARTICLES_TAIL.contains(&s)
}

/// v1 stripHangulParticle (SearchText.ts) on one run of Hangul syllables: the shortest stem of
/// at least two syllables whose rest is an honorific (님/씨, maybe with a particle) or a
/// particle, kept only where the particle fits the stem's last syllable.
fn strip_hangul_particle(word: &str) -> String {
    let chars: Vec<char> = word.chars().collect();
    for k in 2..chars.len() {
        let stem: String = chars[..k].iter().collect();
        let rest: String = chars[k..].iter().collect();
        let honorific = ["님", "씨"].iter().any(|h| {
            rest.strip_prefix(h)
                .is_some_and(|p| p.is_empty() || is_particle(p))
        });
        if honorific {
            return stem;
        }
        if !is_particle(&rest) {
            continue;
        }
        let last = chars[k - 1];
        let r = rest.as_str();
        if BATCHIM_PARTICLES.contains(&r) {
            if !has_batchim(last) || (r.starts_with("으로") && has_rieul_batchim(last)) {
                return word.to_owned();
            }
        } else if VOWEL_PARTICLES.contains(&r) {
            if has_batchim(last) {
                return word.to_owned();
            }
        } else if RO_PARTICLES.contains(&r) && has_batchim(last) && !has_rieul_batchim(last) {
            return word.to_owned();
        }
        return stem;
    }
    word.to_owned()
}

/// v1 RECALL_STOPWORDS.
const STOPWORDS: [&str; 49] = [
    "a",
    "an",
    "and",
    "are",
    "as",
    "at",
    "be",
    "by",
    "about",
    "can",
    "could",
    "decide",
    "decided",
    "did",
    "do",
    "does",
    "how",
    "me",
    "please",
    "tell",
    "us",
    "we",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "would",
    "you",
    "for",
    "from",
    "in",
    "is",
    "it",
    "of",
    "on",
    "or",
    "the",
    "to",
    "was",
    "with",
    "지난번",
    "우리",
    "함께",
    "이야기했던",
    "내용",
    "다시",
    "한번",
];
const STOPWORDS_TAIL: [&str; 3] = ["자세하게", "찾아보고", "알려줘"];

fn is_code_sep(c: char) -> bool {
    matches!(c, '_' | '-' | '.' | ':' | '/')
}

/// v1 recallTerms (memory/store/SearchText.ts): NFC, lower case, words of letters and digits
/// joined by _ - . : / (kept whole, code-like), Hangul particles stripped, words of one
/// character and stopwords dropped; each term once, in order.
pub fn recall_terms(text: &str) -> Vec<String> {
    use unicode_normalization::UnicodeNormalization;
    let normal: String = text.nfc().collect::<String>().to_lowercase();
    let chars: Vec<char> = normal.chars().collect();
    let word = |c: char| c.is_alphanumeric();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if !word(chars[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < chars.len() && word(chars[i]) {
            i += 1;
        }
        // (?:[_\-.:/][\p{L}\p{N}]+)*
        while i + 1 < chars.len() && is_code_sep(chars[i]) && word(chars[i + 1]) {
            i += 1;
            while i < chars.len() && word(chars[i]) {
                i += 1;
            }
        }
        let token: String = chars[start..i].iter().collect();
        let term = if token.chars().any(is_code_sep) {
            token
        } else {
            let mut stripped = String::new();
            let mut run = String::new();
            for c in token.chars() {
                if is_syllable(c) {
                    run.push(c);
                } else {
                    if !run.is_empty() {
                        stripped.push_str(&strip_hangul_particle(&std::mem::take(&mut run)));
                    }
                    stripped.push(c);
                }
            }
            if !run.is_empty() {
                stripped.push_str(&strip_hangul_particle(&run));
            }
            stripped
        };
        if term.chars().count() < 2
            || STOPWORDS.contains(&term.as_str())
            || STOPWORDS_TAIL.contains(&term.as_str())
            || out.contains(&term)
        {
            continue;
        }
        out.push(term);
    }
    out
}

fn terms(text: &str) -> Vec<String> {
    recall_terms(text)
}

fn query_terms(query: &str) -> Vec<String> {
    let chars: Vec<char> = query.chars().collect();
    let head: String = chars.iter().take(QUERY_EDGE_CHARS).collect();
    let mut all: Vec<String> = terms(&head).into_iter().take(QUERY_HEAD_TERMS).collect();
    if chars.len() > QUERY_EDGE_CHARS {
        let start = QUERY_EDGE_CHARS.max(chars.len() - QUERY_EDGE_CHARS);
        let tail: String = chars[start..].iter().collect();
        all.extend(terms(&tail).into_iter().take(QUERY_TAIL_TERMS));
    }
    let mut seen = HashSet::new();
    all.retain(|t| seen.insert(t.clone()));
    all
}

fn is_hangul(s: &str) -> bool {
    s.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c))
}

/// v1 minPrefix: shorter words also match longer ones they start.
fn min_prefix(term: &str) -> usize {
    if is_hangul(term) { 2 } else { 4 }
}

/// v1 scoreLines (BM25).
fn score_lines(lines: &[&NoteLine], query: &str) -> Vec<f64> {
    let mut postings: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let lengths: Vec<usize> = lines
        .iter()
        .enumerate()
        .map(|(at, line)| {
            let t = terms(&line.text);
            for term in &t {
                postings.entry(term.clone()).or_default().push(at);
            }
            t.len()
        })
        .collect();
    let average = lengths.iter().sum::<usize>() as f64 / lines.len().max(1) as f64;
    let mut scores = vec![0.0; lines.len()];
    for term in query_terms(query) {
        let chars: Vec<char> = term.chars().collect();
        let mut words: HashSet<&String> = HashSet::new();
        if chars.len() >= min_prefix(&term) {
            for (word, _) in postings.range(term.clone()..) {
                if !word.starts_with(&term) {
                    break;
                }
                words.insert(word);
            }
        } else if let Some((w, _)) = postings.get_key_value(&term) {
            words.insert(w);
        }
        for len in min_prefix(&term)..chars.len() {
            let prefix: String = chars[..len].iter().collect();
            if let Some((w, _)) = postings.get_key_value(&prefix) {
                words.insert(w);
            }
        }
        let mut frequency: HashMap<usize, f64> = HashMap::new();
        for word in words {
            for at in &postings[word] {
                *frequency.entry(*at).or_default() += 1.0;
            }
        }
        if frequency.is_empty() {
            continue;
        }
        let n = lines.len() as f64;
        let df = frequency.len() as f64;
        let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
        for (at, count) in frequency {
            let norm = 1.0 - BM25_B + BM25_B * lengths[at] as f64 / average.max(1.0);
            scores[at] += idf * count * (BM25_K1 + 1.0) / (count + BM25_K1 * norm);
        }
    }
    scores
}

/// v1 selectChannelBotNotes.
pub fn select(text: &str, query: &str, budget: usize) -> NotesSnapshot {
    let recent_budget = budget * NOTES_RECENT_CHARS / NOTES_SECTION_CHARS;
    let parsed = parse_lines(text);
    let live: Vec<&NoteLine> = parsed.iter().filter(|l| l.replaced_by.is_none()).collect();
    // Lengths as v1 counts them (JavaScript string length: UTF-16 units).
    let chars = |s: &str| s.encode_utf16().count();
    let joined: usize = live
        .iter()
        .enumerate()
        .map(|(at, l)| chars(&l.raw) + usize::from(at != 0))
        .sum();
    let mut standing: HashSet<usize> = HashSet::new();
    let mut used = 0;
    for at in (0..live.len()).rev() {
        let length = chars(&live[at].raw);
        if joined > budget && length > recent_budget {
            continue;
        }
        let cost = length + usize::from(!standing.is_empty());
        if joined > budget && used + cost > recent_budget {
            break;
        }
        standing.insert(at);
        used += cost;
    }
    let scores = score_lines(&live, query);
    let mut ranked: Vec<(usize, f64)> = scores
        .iter()
        .enumerate()
        .filter(|(_, s)| **s > 0.0)
        .map(|(at, s)| (at, *s))
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(b.0.cmp(&a.0)));
    let mut matched = Vec::new();
    let mut room = budget.saturating_sub(recent_budget);
    for (at, _) in ranked {
        let cost = chars(&live[at].raw) + 1;
        if standing.contains(&at) || cost > room {
            continue;
        }
        matched.push(at);
        room -= cost;
    }
    matched.sort_unstable();
    let join = |ids: &mut dyn Iterator<Item = usize>| {
        ids.map(|at| live[at].raw.clone())
            .collect::<Vec<_>>()
            .join("\n")
    };
    NotesSnapshot {
        standing: join(&mut (0..live.len()).filter(|at| standing.contains(at))),
        matched: join(&mut matched.into_iter()),
        revision: None,
    }
}
