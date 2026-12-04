//! Bot notes: one markdown file per bot, one note per line, newest last.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `apps/server/src/channels/channelBotNoteLines.ts`
//! (line format, corrections with ` (replaces: "<old>")`), `channelBotNotes.ts` (append,
//! NOTE_MAX_CHARS 500) and `channelBotNotesRecall.ts` (standing 6,000 chars newest first plus
//! 3,000 chars of older notes matched by BM25, scan the last 256 KiB). GOAT 2 path:
//! `<dataDir>/bots/<botId>/MEMORY.md` (PRD injection.md layer 3). Adapted: search terms are
//! lowercase letter/number runs with v1's prefix match (v1 uses GOAT memory's recallTerms with
//! Hangul particle stripping); the v1 "(asked in <inputId>)" source names the asking MCP call.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// v1 NOTES_HEADER.
pub const NOTES_HEADER: &str = "# GOAT Bot notes\n\nStanding notes people asked GOAT Bot to keep, newest last. Edit or delete lines freely.\n\n";
/// v1 NOTE_MAX_CHARS.
pub const NOTE_MAX_CHARS: usize = 500;
/// v1 NOTES_RECENT_CHARS.
pub const NOTES_RECENT_CHARS: usize = 6_000;
/// v1 NOTES_MATCHED_CHARS.
pub const NOTES_MATCHED_CHARS: usize = 3_000;
/// v1 NOTES_SECTION_CHARS.
pub const NOTES_SECTION_CHARS: usize = NOTES_RECENT_CHARS + NOTES_MATCHED_CHARS;
/// v1 NOTES_SCAN_BYTES.
pub const NOTES_SCAN_BYTES: u64 = 256 * 1024;
/// v1 NOTES_REPLACED_RULE.
pub const NOTES_REPLACED_RULE: &str = "A note line ending in (replaces: \"<old text>\") replaces the earlier note with that text; follow the newer note.";
const MARKER: &str = " (replaces: ";
const BM25_K1: f64 = 1.2;
const BM25_B: f64 = 0.75;
const QUERY_EDGE_CHARS: usize = 2_000;
const QUERY_HEAD_TERMS: usize = 48;
const QUERY_TAIL_TERMS: usize = 16;

/// The legacy pre-v2 notes file of a bot (`<dataDir>/bots/<botId>/MEMORY.md`), kept only for
/// automatic lossless migration into [`canonical_notes_path`].
pub fn legacy_notes_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    data_dir.join("bots").join(bot_id).join("MEMORY.md")
}

/// Canonical notes file of a bot (`<dataDir>/memory/bots/<botId>/MEMORY.md`).
pub fn notes_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    canonical_notes_path(data_dir, bot_id)
}

/// Ensures any legacy `<dataDir>/bots/<botId>/MEMORY.md` has been losslessly migrated into the
/// canonical `<dataDir>/memory/bots/<botId>/MEMORY.md` path, then returns the canonical path.
///
/// Must be called outside `NOTES_LOCK` because `migrate_legacy_bot_notes` acquires `NOTES_LOCK`.
pub fn resolved_notes_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    if let Err(err) = crate::memory::bot_notes::migrate_legacy_bot_notes(data_dir, bot_id) {
        tracing::warn!(bot = %bot_id, %err, "failed to migrate legacy bot notes before access");
    }
    canonical_notes_path(data_dir, bot_id)
}

/// Logical path of a bot's Memory v2 file inside `<dataDir>/memory/`.
pub fn v2_notes_rel_path(bot_id: &str) -> PathBuf {
    Path::new("bots").join(bot_id).join("MEMORY.md")
}

/// Full filesystem path of a bot's Memory v2 file (`<dataDir>/memory/bots/<botId>/MEMORY.md`).
pub fn v2_notes_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    data_dir.join("memory").join(v2_notes_rel_path(bot_id))
}

/// Canonical filesystem path for a bot's unified notes (`<dataDir>/memory/bots/<botId>/MEMORY.md`).
pub fn canonical_notes_path(data_dir: &Path, bot_id: &str) -> PathBuf {
    v2_notes_path(data_dir, bot_id)
}

/// Safely reads `<memory_root>/bots/<botId>/MEMORY.md` (refusing symlinks and invalid bot IDs).
/// Returns `Ok(None)` when the file does not exist or `bot_id` is invalid.
pub fn read_v2_bot_memory(memory_root: &Path, bot_id: &str) -> Option<String> {
    if crate::memory::bot_notes::validate_bot_id(bot_id).is_err() {
        return None;
    }
    let rel = v2_notes_rel_path(bot_id);
    match goat2_memory::io::safe_read_to_string(memory_root, &rel) {
        Ok(content) => content,
        Err(err) => {
            tracing::warn!(bot = %bot_id, %err, "refused or failed to read Memory v2 bot file");
            None
        }
    }
}

/// Returns the SHA-256 revision of `<memory_root>/bots/<botId>/MEMORY.md` when it exists and has
/// non-empty verified content; `None` otherwise.
pub fn v2_bot_memory_revision(memory_root: &Path, bot_id: &str) -> Option<String> {
    let raw = read_v2_bot_memory(memory_root, bot_id)?;
    let fm = goat2_memory::io::parse_frontmatter(&raw);
    if fm.is_unverified() {
        return None;
    }
    let body = raw[fm.body_start_offset..].trim();
    if body.is_empty() {
        return None;
    }
    Some(goat2_memory::io::revision_for(raw.as_bytes()))
}

/// One line of the notes file (v1 ChannelBotNoteLine).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoteLine {
    pub index: usize,
    pub date: Option<String>,
    pub text: String,
    pub raw: String,
    pub source: Option<String>,
    pub replaces: Option<String>,
    pub replaced_by: Option<usize>,
}

/// v1 collapseNoteText.
pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// v1 replacesMarker: JSON keeps quotes and parentheses exact.
pub fn replaces_marker(text: &str) -> String {
    format!(
        "{MARKER}{})",
        serde_json::to_string(text).unwrap_or_default()
    )
}

fn is_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b.iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// "- YYYY-MM-DD: text" -> (date, rest).
fn dated(raw: &str) -> Option<(String, String)> {
    let rest = raw.strip_prefix("- ")?;
    let date = rest.get(..10)?;
    let text = rest.get(10..)?.strip_prefix(": ")?;
    (is_date(date) && !text.is_empty()).then(|| (date.to_owned(), text.to_owned()))
}

/// "text (asked in <id>)" -> (text, id), v1 SOURCED.
fn sourced(text: &str) -> Option<(String, String)> {
    let body = text.strip_suffix(')')?;
    let at = body.rfind(" (asked in ")?;
    let id = &body[at + " (asked in ".len()..];
    (!id.is_empty() && !id.contains(char::is_whitespace))
        .then(|| (body[..at].to_owned(), id.to_owned()))
}

fn parse_line(raw: &str, index: usize) -> NoteLine {
    if raw.ends_with(')') {
        let mut from = 0;
        while let Some(found) = raw[from..].find(MARKER) {
            let at = from + found;
            let json = &raw[at + MARKER.len()..raw.len() - 1];
            if let Ok(serde_json::Value::String(replaces)) = serde_json::from_str(json)
                && let Some((date, text)) = dated(&raw[..at])
                && let Some((text, source)) = sourced(&text)
            {
                return NoteLine {
                    index,
                    date: Some(date),
                    text,
                    raw: raw.to_owned(),
                    source: Some(source),
                    replaces: Some(replaces),
                    replaced_by: None,
                };
            }
            from = at + 1;
        }
    }
    if let Some((date, text)) = dated(raw) {
        let (text, source) = match sourced(&text) {
            Some((t, s)) => (t, Some(s)),
            None => (text, None),
        };
        return NoteLine {
            index,
            date: Some(date),
            text,
            raw: raw.to_owned(),
            source,
            replaces: None,
            replaced_by: None,
        };
    }
    let text = raw
        .strip_prefix("- ")
        .or_else(|| raw.strip_prefix("* "))
        .unwrap_or(raw)
        .trim_start()
        .to_owned();
    NoteLine {
        index,
        date: None,
        text,
        raw: raw.to_owned(),
        source: None,
        replaces: None,
        replaced_by: None,
    }
}

/// v1 parseChannelBotNoteLines: every line, oldest first, without header, blanks or headings;
/// a correction replaces the nearest earlier note still in force with that text.
pub fn parse_lines(text: &str) -> Vec<NoteLine> {
    let normal = text.replace("\r\n", "\n");
    let body = normal.strip_prefix(NOTES_HEADER).unwrap_or(&normal);
    let mut lines: Vec<NoteLine> = Vec::new();
    for raw in body.split('\n') {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let n = lines.len();
        lines.push(parse_line(line, n));
    }
    let mut in_force: HashMap<String, Vec<usize>> = HashMap::new();
    let mut replaced_by: HashMap<usize, usize> = HashMap::new();
    for line in &lines {
        if let Some(old) = &line.replaces
            && let Some(earlier) = in_force.get_mut(&collapse(old)).and_then(Vec::pop)
        {
            replaced_by.insert(earlier, line.index);
        }
        in_force
            .entry(collapse(&line.text))
            .or_default()
            .push(line.index);
    }
    for line in &mut lines {
        line.replaced_by = replaced_by.get(&line.index).copied();
    }
    lines
}

/// Notes chosen for one message (v1 ChannelBotNotesSnapshot without `ranked`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NotesSnapshot {
    pub standing: String,
    pub matched: String,
    /// Digest of the text read; None = no file.
    pub revision: Option<String>,
}

impl NotesSnapshot {
    /// v1 channelBotNotesSection: matched older notes, then the standing ones.
    pub fn section(&self) -> String {
        [self.matched.as_str(), self.standing.as_str()]
            .into_iter()
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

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

/// [revision_of] fed in pieces: the same FNV digest as `util::stable_id(&[text])`, over the
/// file's bytes (identical for UTF-8 text), so the whole file never has to be in memory.
struct RevisionHasher([u64; 2]);

impl RevisionHasher {
    fn new() -> Self {
        Self([0xcbf2_9ce4_8422_2325, 0x8422_2325_cbf2_9ce4])
    }

    fn update(&mut self, bytes: &[u8]) {
        for h in &mut self.0 {
            for b in bytes {
                *h ^= u64::from(*b);
                *h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
    }

    fn finish(mut self) -> String {
        self.update(&[0xff]);
        format!("{:016x}{:016x}", self.0[0], self.0[1])
    }
}

/// One pass over the notes file.
struct Scan {
    /// The newest `NOTES_SCAN_BYTES`, from a whole line (v1 channelBotNotesTail).
    tail: String,
    /// Digest of the whole file ([revision_of]).
    revision: String,
    /// The file is longer than the tail.
    truncated: bool,
}

/// Read the notes file once, from one opened handle (a rename that replaces it mid-read cannot
/// mix two versions): the revision is streamed over every byte and only the last
/// `NOTES_SCAN_BYTES` (+1, to find the first whole line) are kept, so a large file costs a scan,
/// never its size in memory. None when there is no file; a non-regular file is refused.
fn scan(path: &Path) -> std::io::Result<Option<Scan>> {
    // Checked before opening too: opening a FIFO would block.
    match std::fs::metadata(path) {
        Ok(m) if !m.is_file() => {
            return Err(std::io::Error::other("notes file is not a regular file"));
        }
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    }
    let mut file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::other("notes file is not a regular file"));
    }
    let keep = NOTES_SCAN_BYTES as usize + 1;
    let mut hasher = RevisionHasher::new();
    let mut kept: Vec<u8> = Vec::new();
    let mut total: u64 = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = match file.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        hasher.update(&chunk[..n]);
        total += n as u64;
        kept.extend_from_slice(&chunk[..n]);
        if kept.len() > 2 * keep {
            kept.drain(..kept.len() - keep);
        }
    }
    let truncated = total > NOTES_SCAN_BYTES;
    if truncated {
        kept.drain(..kept.len() - keep);
        match kept.iter().position(|b| *b == b'\n') {
            Some(end) => kept.drain(..=end),
            None => kept.drain(..),
        };
    }
    Ok(Some(Scan {
        tail: String::from_utf8_lossy(&kept).into_owned(),
        revision: hasher.finish(),
        truncated,
    }))
}

/// The newest `NOTES_SCAN_BYTES` of the file from a whole line; None when there is no file.
/// A non-regular file is refused (v1 channelBotNotesTail).
pub fn read_tail(path: &Path) -> std::io::Result<Option<String>> {
    Ok(scan(path)?.map(|s| s.tail))
}

/// The notes to show for `query` (v1 readChannelBotNotesSnapshot). Err = unreadable.
pub fn snapshot(path: &Path, query: &str) -> std::io::Result<NotesSnapshot> {
    // One read: the notes shown and the revision describe the same file.
    let Some(file) = scan(path)? else {
        return Ok(NotesSnapshot::default());
    };
    let mut snap = select(&file.tail, query, NOTES_SECTION_CHARS);
    snap.revision = Some(file.revision);
    Ok(snap)
}

/// v1 ChannelBotNoteSaved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saved {
    Wrote {
        line: String,
        correction: Option<&'static str>,
    },
    /// Nothing written: empty note, the same source already saved, or a correction whose words
    /// several current notes read (`alike`).
    Unchanged {
        reason: &'static str,
        alike: Option<usize>,
    },
}

/// v1 channelBotNoteLine: one dated line, collapsed, at most NOTE_MAX_CHARS.
pub fn note_line(
    note: &str,
    day: &str,
    source: Option<&str>,
    replaces: Option<&str>,
) -> Option<String> {
    // v1 slices by JavaScript length (UTF-16 units), never splitting a character.
    let mut text = String::new();
    let mut units = 0;
    for c in collapse(note).chars() {
        if units + c.len_utf16() > NOTE_MAX_CHARS {
            break;
        }
        units += c.len_utf16();
        text.push(c);
    }
    if text.is_empty() {
        return None;
    }
    let source = source
        .map(|s| format!(" (asked in {})", s.split_whitespace().collect::<String>()))
        .unwrap_or_default();
    let marker = replaces.map(replaces_marker).unwrap_or_default();
    Some(format!(
        "- {}: {text}{source}{marker}",
        &day[..10.min(day.len())]
    ))
}

/// The note words name (v1 NamedNote): exactly one, or how many they could mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    One(usize),
    Alike(usize),
}

fn only_one(candidates: &[usize]) -> Named {
    match candidates {
        [one] => Named::One(*one),
        _ => Named::Alike(candidates.len()),
    }
}

/// v1 noteNamedBy (channelBotNoteLines.ts): a whole dated line counts by its text; words no
/// current note reads but a replaced one does lead to the note that replaced it (the end of its
/// chain), so corrections saved one after another each replace the latest; a note is named only
/// when exactly one candidate fits.
pub fn note_named_by(lines: &[NoteLine], named: &str) -> Named {
    let collapsed = collapse(named);
    let parsed = parse_line(&collapsed, 0);
    let words = if parsed.date.is_none() {
        collapse(named)
    } else {
        collapse(&parsed.text)
    };
    let current: Vec<usize> = lines
        .iter()
        .filter(|l| l.replaced_by.is_none() && collapse(&l.text) == words)
        .map(|l| l.index)
        .collect();
    let named = only_one(&current);
    if matches!(named, Named::One(_)) || current.len() > 1 {
        return named;
    }
    // Where each line's corrections end, filled newest first (a correction always comes later).
    let mut latest: Vec<usize> = (0..lines.len()).collect();
    for at in (0..lines.len()).rev() {
        if let Some(by) = lines[at].replaced_by {
            latest[at] = latest[by];
        }
    }
    let mut ends: Vec<usize> = Vec::new();
    for line in lines {
        let end = latest[line.index];
        if collapse(&line.text) == words && !ends.contains(&end) {
            ends.push(end);
        }
    }
    only_one(&ends)
}

/// v1 appendChannelBotNote. `source` names the call that asked, so a repeated call saves
/// nothing. The caller holds the bot's notes lock.
pub fn append(
    path: &Path,
    note: &str,
    day: &str,
    source: Option<&str>,
    replaces: Option<&str>,
) -> std::io::Result<Saved> {
    if note_line(note, day, source, None).is_none() {
        return Ok(Saved::Unchanged {
            reason: "empty",
            alike: None,
        });
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let existing = match std::fs::read_to_string(path) {
        Ok(t) => Some(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let text = existing.clone().unwrap_or_default();
    if let Some(src) = source
        && text.contains(&format!(" (asked in {src})"))
    {
        return Ok(Saved::Unchanged {
            reason: "already_saved",
            alike: None,
        });
    }
    let mut correction = None;
    let mut replaces_found = None;
    if let Some(old) = replaces {
        let lines = parse_lines(&text);
        match note_named_by(&lines, old) {
            Named::One(index) => {
                replaces_found = Some(lines[index].text.clone());
                correction = Some("replaced");
            }
            Named::Alike(0) => correction = Some("unmatched"),
            Named::Alike(n) => {
                return Ok(Saved::Unchanged {
                    reason: "alike",
                    alike: Some(n),
                });
            }
        }
    }
    let line = note_line(note, day, source, replaces_found.as_deref()).expect("non-empty");
    let prefix = match &existing {
        None => NOTES_HEADER,
        Some(t) if t.is_empty() || t.ends_with('\n') => "",
        Some(_) => "\n",
    };
    // The whole new file goes to a temporary file first, then replaces the notes at once: a
    // reader sees the old notes or the new ones, never a torn line.
    replace_file(path, &format!("{text}{prefix}{line}\n"))?;
    Ok(Saved::Wrote { line, correction })
}

/// Write `body` to a unique temporary file next to `path`, sync it, and rename it over `path`.
fn replace_file(path: &Path, body: &str) -> std::io::Result<()> {
    let tmp = path.with_extension(format!("{}.tmp", crate::util::new_id("w")));
    let written = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(body.as_bytes())?;
        file.sync_all()
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// `list_bot_notes`: the newest 256 KiB of the notes as lines (v1 channelBotNotes list shape).
/// `revision` is a digest of the whole file (None = no file), the token `write_bot_notes`
/// checks.
pub fn list(path: &Path) -> std::io::Result<goat2_contracts::ChannelListBotNotesResult> {
    // One read: the lines and the revision describe the same file.
    let Some(file) = scan(path)? else {
        return Ok(goat2_contracts::ChannelListBotNotesResult {
            revision: None,
            notes: Vec::new(),
            truncated: false,
        });
    };
    let notes = parse_lines(&file.tail)
        .into_iter()
        .map(|l| goat2_contracts::ChannelBotNote {
            index: l.index as u32,
            date: l.date,
            text: l.text,
            replaces: l.replaces,
            replaced_by: l.replaced_by.map(|i| i as u32),
        })
        .collect();
    Ok(goat2_contracts::ChannelListBotNotesResult {
        revision: Some(file.revision),
        notes,
        truncated: file.truncated,
    })
}

/// The notes file's revision token.
pub fn revision_of(text: &str) -> String {
    crate::util::stable_id(&[text])
}

/// Why a notes write did not happen.
#[derive(Debug)]
pub enum WriteError {
    /// The file changed since `expected_revision` (v1 has no direct edit; GOAT 2 refuses a stale one).
    Changed,
    TooLarge,
    Io(std::io::Error),
}

/// `write_bot_notes`: replace the whole notes file (the person's own edit). The caller holds the
/// notes lock.
pub fn write(path: &Path, text: &str, expected: Option<&str>) -> Result<(), WriteError> {
    if text.len() as u64 > NOTES_SCAN_BYTES {
        return Err(WriteError::TooLarge);
    }
    let current = scan(path).map_err(WriteError::Io)?.map(|s| s.revision);
    // The edit must start from the file as it is now: a revision names that file, and no
    // revision means the person edited while there was no file (list gave revision null), so a
    // note saved since then is never overwritten silently.
    if current.as_deref() != expected {
        return Err(WriteError::Changed);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(WriteError::Io)?;
    }
    let body = if text.is_empty() || text.ends_with('\n') {
        text.to_owned()
    } else {
        format!("{text}\n")
    };
    replace_file(path, &body).map_err(WriteError::Io)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file four times the tail: list keeps only the newest whole lines, the revision covers
    /// the whole file and equals the one-shot digest, and a write checks against it.
    #[test]
    fn a_large_file_is_read_as_its_tail_with_a_whole_file_revision() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.md");
        let mut text = String::new();
        let mut i = 0;
        while (text.len() as u64) < 4 * NOTES_SCAN_BYTES {
            text.push_str(&format!("- 2026-11-30: note number {i} é\n"));
            i += 1;
        }
        std::fs::write(&path, &text).unwrap();
        let listed = list(&path).unwrap();
        assert!(listed.truncated);
        assert_eq!(
            listed.revision.as_deref(),
            Some(revision_of(&text).as_str())
        );
        let last = listed.notes.last().unwrap();
        assert_eq!(last.text, format!("note number {} é", i - 1));
        let first = &listed.notes[0].text;
        let shown: usize = listed.notes.len();
        assert!(shown < i && first.starts_with("note number "), "{first}");
        let tail = read_tail(&path).unwrap().unwrap();
        assert!(tail.len() as u64 <= NOTES_SCAN_BYTES);
        assert!(tail.starts_with("- 2026-11-30: note number "));
        let snap = snapshot(&path, "").unwrap();
        assert_eq!(snap.revision, listed.revision);
        assert!(matches!(
            write(&path, "- a\n", Some("stale")),
            Err(WriteError::Changed)
        ));
        write(&path, "- a\n", listed.revision.as_deref()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "- a\n");
    }

    #[test]
    fn the_streamed_revision_is_the_one_shot_digest() {
        for text in ["", "a", "- 2026-11-30: tea\n", &"x".repeat(200_000)] {
            let mut h = RevisionHasher::new();
            for piece in text.as_bytes().chunks(7) {
                h.update(piece);
            }
            assert_eq!(h.finish(), revision_of(text));
        }
    }

    #[test]
    fn the_note_cap_counts_utf16_units_like_v1() {
        let line = note_line(&"😀".repeat(500), "2026-11-30", None, None).unwrap();
        let text = line.strip_prefix("- 2026-11-30: ").unwrap();
        assert_eq!(text.encode_utf16().count(), 500);
        assert_eq!(text.chars().count(), 250);
    }

    #[test]
    fn an_edit_from_a_missing_file_never_overwrites_a_note_saved_since() {
        let dir = tempfile::tempdir().unwrap();
        let path = notes_path(dir.path(), "goat");
        assert_eq!(list(&path).unwrap().revision, None);
        append(&path, "Use tabs", "2026-11-28", Some("s1"), None).unwrap();
        assert!(matches!(
            write(&path, "my edit", None),
            Err(WriteError::Changed)
        ));
        assert!(std::fs::read_to_string(&path).unwrap().contains("Use tabs"));
        let rev = list(&path).unwrap().revision.unwrap();
        write(&path, "my edit", Some(&rev)).unwrap();
    }

    #[test]
    fn recall_terms_follow_v1() {
        assert_eq!(recall_terms("보고서는"), vec!["보고서"]);
        assert_eq!(recall_terms("보고서를"), vec!["보고서"]);
        // A particle that does not fit the last syllable stays (v1 batchim rules).
        assert_eq!(recall_terms("나무은"), vec!["나무은"]);
        assert_eq!(recall_terms("김민수님께"), vec!["김민수"]);
        assert_eq!(
            recall_terms("What is the deploy-script for src/main.rs?"),
            vec!["deploy-script", "src/main.rs"]
        );
        assert_eq!(recall_terms("Deploy deploy DEPLOY"), vec!["deploy"]);
        assert_eq!(recall_terms("a b 우리 내용"), Vec::<String>::new());
    }

    #[test]
    fn corrections_follow_the_chain_like_v1() {
        let lines = parse_lines(&format!(
            "{NOTES_HEADER}- 2026-11-28: Use tabs (asked in s1)\n- 2026-11-29: Use spaces (asked in s2) (replaces: \"Use tabs\")\n"
        ));
        // "Use tabs" no longer reads a current note: it leads to the note that replaced it.
        assert_eq!(note_named_by(&lines, "Use tabs"), Named::One(1));
        // A whole dated line counts by its text.
        assert_eq!(
            note_named_by(&lines, "- 2026-11-29: Use spaces"),
            Named::One(1)
        );
        assert_eq!(note_named_by(&lines, "Use semicolons"), Named::Alike(0));
    }

    #[test]
    fn an_append_replaces_the_file_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = notes_path(dir.path(), "goat");
        append(&path, "Use tabs", "2026-11-28", Some("s1"), None).unwrap();
        append(
            &path,
            "Use spaces",
            "2026-11-29",
            Some("s2"),
            Some("Use tabs"),
        )
        .unwrap();
        let saved = append(
            &path,
            "Use two spaces",
            "2026-11-30",
            Some("s3"),
            Some("Use tabs"),
        )
        .unwrap();
        assert!(
            matches!(
                saved,
                Saved::Wrote {
                    correction: Some("replaced"),
                    ..
                }
            ),
            "{saved:?}"
        );
        let lines = parse_lines(&std::fs::read_to_string(&path).unwrap());
        let live: Vec<&str> = lines
            .iter()
            .filter(|l| l.replaced_by.is_none())
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(live, vec!["Use two spaces"], "the latest correction wins");
        let leftovers = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter(|e| e.as_ref().unwrap().path() != path)
            .count();
        assert_eq!(leftovers, 0, "no temporary file left");
    }

    #[test]
    fn correction_replaces_the_earlier_note() {
        let text = format!(
            "{NOTES_HEADER}- 2026-11-01: open PRs as drafts\n- 2026-11-02: open PRs ready (asked in in_1){}\n",
            replaces_marker("open PRs as drafts")
        );
        let lines = parse_lines(&text);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].replaced_by, Some(1));
        assert_eq!(lines[1].replaces.as_deref(), Some("open PRs as drafts"));
        let snap = select(&text, "", NOTES_SECTION_CHARS);
        assert!(!snap.standing.contains("- 2026-11-01: open PRs as drafts"));
        assert!(snap.standing.contains("open PRs ready"));
    }

    #[test]
    fn older_notes_that_match_join_the_standing_ones() {
        let mut text = String::from(NOTES_HEADER);
        text.push_str("- 2026-01-01: the deploy key lives in vault path ops/deploy\n");
        for i in 0..400 {
            text.push_str(&format!(
                "- 2026-02-01: filler note number {i} about nothing much at all\n"
            ));
        }
        let snap = select(&text, "where is the deploy key?", NOTES_SECTION_CHARS);
        assert!(snap.matched.contains("vault path"));
        assert!(!snap.standing.contains("vault path"));
        assert!(snap.standing.contains("number 399"));
        assert!(snap.standing.chars().count() <= NOTES_RECENT_CHARS);
    }

    #[test]
    fn append_writes_header_once_and_skips_a_repeated_source() {
        let dir = tempfile::tempdir().unwrap();
        let path = notes_path(dir.path(), "goat");
        let first = append(
            &path,
            "  likes   short answers ",
            "2026-11-28T00:00:00Z",
            Some("call_1"),
            None,
        )
        .unwrap();
        assert!(matches!(first, Saved::Wrote { .. }));
        let again = append(
            &path,
            "likes short answers",
            "2026-11-28",
            Some("call_1"),
            None,
        )
        .unwrap();
        assert!(matches!(
            again,
            Saved::Unchanged {
                reason: "already_saved",
                ..
            }
        ));
        let fix = append(
            &path,
            "likes long answers",
            "2026-11-29",
            Some("call_2"),
            Some("likes short answers"),
        )
        .unwrap();
        assert!(matches!(
            fix,
            Saved::Wrote {
                correction: Some("replaced"),
                ..
            }
        ));
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(NOTES_HEADER));
        assert_eq!(text.matches("# GOAT Bot notes").count(), 1);
        let snap = snapshot(&path, "").unwrap();
        assert_eq!(
            snap.standing,
            "- 2026-11-29: likes long answers (asked in call_2) (replaces: \"likes short answers\")"
        );
        assert!(snap.revision.is_some());
    }

    #[test]
    fn missing_file_is_empty_and_a_directory_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            snapshot(&dir.path().join("none.md"), "x").unwrap(),
            NotesSnapshot::default()
        );
        assert!(snapshot(dir.path(), "x").is_err());
    }
}
