//! Bot notes: one markdown file per bot, one note per line, newest last.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `apps/server/src/channels/channelBotNoteLines.ts`
//! (line format, corrections with ` (replaces: "<old>")`), `channelBotNotes.ts` (append,
//! NOTE_MAX_CHARS 500) and `channelBotNotesRecall.ts` (standing 6,000 chars newest first plus
//! 3,000 chars of older notes matched by BM25, scan the last 256 KiB). GOAT 2 path:
//! `<dataDir>/bots/<botId>/MEMORY.md` (PRD injection.md layer 3). Adapted: search terms are
//! lowercase letter/number runs with v1's prefix match (v1 uses GOAT memory's recallTerms with
//! Hangul particle stripping); the v1 "(asked in <inputId>)" source names the asking MCP call.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

pub use self::select::{recall_terms, select};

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
    let note = goat2_host_kit::inline_marks::strip_inline_marks(note);
    for c in collapse(&note).chars() {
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
        &day[..day.floor_char_boundary(10)]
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
    // The empty check above uses the same text, so this only repeats its answer.
    let Some(line) = note_line(note, day, source, replaces_found.as_deref()) else {
        return Ok(Saved::Unchanged {
            reason: "empty",
            alike: None,
        });
    };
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

mod select;

#[cfg(test)]
mod tests;
