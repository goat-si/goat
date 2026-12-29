//! Per-device append-only episodic shards (`episodic/YYYY-MM-DD/<deviceId>.md`, with legacy
//! `.jsonl` read/merge compatibility) and deterministic virtual merged view
//! (`episodic/YYYY-MM-DD.md`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::io::{
    atomic_write, file_mtime_rfc3339, normalize_lf, revision_for, safe_read_bytes,
    safe_read_to_string,
};
use crate::paths::{
    episodic_date_from_path, resolve_no_symlinks, sanitize_slug, validate_iso_date,
};

/// One episodic record stored inside a per-device shard (`episodic/YYYY-MM-DD/<deviceId>.md`
/// or legacy `.jsonl`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EpisodicRecord {
    pub id: String,
    pub at: String,
    pub device_id: String,
    pub actor: String,
    pub scope: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_id: Option<String>,
    pub text: String,
}

/// Merged virtual markdown view of a date's episodic shards.
#[derive(Debug, Clone)]
pub struct MergedEpisodicView {
    pub path: String,
    pub content: String,
    pub revision: String,
    pub bytes: u64,
    pub updated_at: String,
    pub record_count: usize,
}

/// Builds the canonical v2 Markdown shard path `episodic/YYYY-MM-DD/<deviceId>.md`.
pub fn shard_logical_path(date: &str, device_id: &str) -> Result<String, MemoryError> {
    let safe_device = sanitize_slug(device_id);
    let path = format!("episodic/{date}/{safe_device}.md");
    validate_iso_date(date, &path)?;
    Ok(path)
}

/// Builds the legacy JSONL shard path `episodic/YYYY-MM-DD/<deviceId>.jsonl`.
pub fn legacy_jsonl_shard_logical_path(date: &str, device_id: &str) -> Result<String, MemoryError> {
    let safe_device = sanitize_slug(device_id);
    let path = format!("episodic/{date}/{safe_device}.jsonl");
    validate_iso_date(date, &path)?;
    Ok(path)
}

/// Builds the bot-scoped episodic Markdown shard path `bots/<botId>/episodic/YYYY-MM-DD/<deviceId>.md`.
pub fn bot_shard_logical_path(
    bot_id: &str,
    date: &str,
    device_id: &str,
) -> Result<String, MemoryError> {
    let safe_bot = sanitize_slug(bot_id);
    let safe_device = sanitize_slug(device_id);
    let path = format!("bots/{safe_bot}/episodic/{date}/{safe_device}.md");
    validate_iso_date(date, &path)?;
    Ok(path)
}

/// Marker embedded in retention-pruned episodic provenance stubs so neither dream extraction nor
/// Pen 2 sync resurrects expired raw notes over a retired shard.
pub const PRUNED_STUB_MARKER: &str = "<!-- pruned:";

/// Returns `true` if `content` is a retention-pruned episodic provenance stub matching the exact
/// two-line stub header format (`# Episodic Log — YYYY-MM-DD (pruned YYYY-MM-DD)` followed by
/// `<!-- pruned:YYYY-MM-DD retention:... -->`). Quoting `<!-- pruned:` inside a regular note body
/// will NOT falsely mark the shard as pruned.
pub fn is_pruned_stub(content: &str) -> bool {
    let mut lines = content.lines();
    let Some(first) = lines.next().map(str::trim) else {
        return false;
    };
    let Some(second) = lines.next().map(str::trim) else {
        return false;
    };
    let header_ok = first.starts_with("# Episodic Log — ")
        && first.contains(" (pruned ")
        && first.ends_with(')');
    let marker_ok = second.starts_with(PRUNED_STUB_MARKER)
        && second.contains(" retention:")
        && second.ends_with("-->");
    header_ok && marker_ok
}

/// Builds the virtual merged logical path `episodic/YYYY-MM-DD.md`.
pub fn virtual_logical_path(date: &str) -> Result<String, MemoryError> {
    let path = format!("episodic/{date}.md");
    validate_iso_date(date, &path)?;
    Ok(path)
}

/// Formats one `EpisodicRecord` as a Markdown shard entry.
///
/// Multi-line `record.text` is encoded with a 2-space continuation indent on lines 2..N so that
/// embedded headings, comments, or blank lines round-trip accurately through `parse_markdown_shard`.
pub fn format_markdown_entry(record: &EpisodicRecord, date: &str) -> String {
    let hhmm = extract_hhmm_from_rfc3339(&record.at).unwrap_or("00:00");
    // `at` comes from peers and hand-edited shards: byte 10 can be inside a character.
    let observed = record
        .at
        .get(..10)
        .filter(|day| validate_iso_date(day, &record.at).is_ok())
        .unwrap_or(date);

    let id = sanitize_meta_token(&record.id);
    let at = sanitize_meta_token(&record.at);
    let device = sanitize_meta_token(&record.device_id);
    let actor = sanitize_meta_token(&record.actor);
    let scope = sanitize_meta_token(&record.scope);
    let path_tok = record
        .path
        .as_deref()
        .map(sanitize_meta_token)
        .filter(|s| !s.is_empty());
    let source_tok = record
        .source_id
        .as_deref()
        .map(sanitize_meta_token)
        .filter(|s| !s.is_empty());

    let mut out = format!("## {hhmm} UTC · scope:{scope}");
    if let Some(ref p) = path_tok {
        out.push_str(&format!(" · path:{p}"));
    }
    out.push('\n');

    out.push_str(&format!(
        "<!-- e:{id} at:{at} device:{device} actor:{actor} observed:{observed} scope:{scope}"
    ));
    if let Some(ref p) = path_tok {
        out.push_str(&format!(" path:{p}"));
    }
    if let Some(ref s) = source_tok {
        out.push_str(&format!(" source:{s}"));
    }
    out.push_str(" -->\n");

    let norm_text = normalize_lf(&record.text);
    for (idx, line) in norm_text.split('\n').enumerate() {
        if idx == 0 {
            out.push_str("- ");
            out.push_str(line);
            out.push('\n');
        } else {
            out.push_str("  ");
            out.push_str(line);
            out.push('\n');
        }
    }

    out
}

/// Renders a complete per-device Markdown episodic shard with its standard header.
pub fn render_markdown_shard(date: &str, device_id: &str, records: &[EpisodicRecord]) -> String {
    let mut out = format!("# Episodic Log — {date} (device: {device_id})\n\n");
    for (idx, rec) in records.iter().enumerate() {
        if idx > 0 {
            out.push('\n');
        }
        out.push_str(&format_markdown_entry(rec, date));
    }
    out
}

/// Parses a Markdown episodic shard into `EpisodicRecord` entries.
///
/// Supports both the full structured comment emitted by `format_markdown_entry` and the compact
/// blueprint comment (`<!-- e:ULID src:user observed:2026-12-02 scope:shared -->`).
pub fn parse_markdown_shard(
    raw: &str,
    fallback_date: &str,
    fallback_device: &str,
) -> Vec<EpisodicRecord> {
    let norm = normalize_lf(raw);
    let lines: Vec<&str> = norm.split('\n').collect();

    let (hdr_date, hdr_device) = lines
        .iter()
        .find_map(|l| parse_shard_header(l))
        .unwrap_or((None, None));
    let default_date = if !fallback_date.is_empty() {
        fallback_date
    } else {
        hdr_date.unwrap_or("1970-01-01")
    };
    let default_device = if !fallback_device.is_empty() {
        fallback_device
    } else {
        hdr_device.unwrap_or("unknown")
    };

    let mut records = Vec::new();
    let mut last_heading_hhmm: Option<&str> = None;
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];

        if let Some(hhmm) = extract_heading_hhmm(line) {
            last_heading_hhmm = Some(hhmm);
            i += 1;
            continue;
        }

        if line.starts_with("<!-- e:") && line.trim_end().ends_with("-->") {
            let inner = line
                .strip_prefix("<!--")
                .and_then(|s| s.trim_end().strip_suffix("-->"))
                .unwrap_or("")
                .trim();

            let mut id: Option<String> = None;
            let mut at: Option<String> = None;
            let mut device: Option<String> = None;
            let mut actor: Option<String> = None;
            let mut observed: Option<String> = None;
            let mut scope: Option<String> = None;
            let mut path: Option<String> = None;
            let mut source_id: Option<String> = None;

            for token in inner.split_whitespace() {
                let Some((k, v)) = token.split_once(':') else {
                    continue;
                };
                if v.is_empty() {
                    continue;
                }
                match k {
                    "e" => id = Some(v.to_owned()),
                    "at" => at = Some(v.to_owned()),
                    "device" => device = Some(v.to_owned()),
                    "actor" => actor = Some(v.to_owned()),
                    "observed" => observed = Some(v.to_owned()),
                    "scope" => scope = Some(v.to_owned()),
                    "path" => path = Some(v.to_owned()),
                    "source" => source_id = Some(v.to_owned()),
                    "src" => {
                        if actor.is_none() && is_provenance_actor(v) {
                            actor = Some(v.to_owned());
                        } else if source_id.is_none() {
                            source_id = Some(v.to_owned());
                        }
                    }
                    _ => {}
                }
            }

            // Collect body lines until the next top-level heading or entry comment.
            let mut body_lines: Vec<&str> = Vec::new();
            let mut j = i + 1;
            while j < lines.len() {
                let cur = lines[j];
                if cur.starts_with("## ") || cur.starts_with("# ") || cur.starts_with("<!-- e:") {
                    break;
                }
                body_lines.push(cur);
                j += 1;
            }
            // Strip entry-separator blank lines (exact `""`, keeping `"  "` continuation blanks).
            while body_lines.last().is_some_and(|l| l.is_empty()) {
                body_lines.pop();
            }
            while body_lines.first().is_some_and(|l| l.is_empty()) {
                body_lines.remove(0);
            }

            let text = decode_markdown_body_lines(&body_lines);

            if let Some(rec_id) = id
                && !rec_id.is_empty()
            {
                let obs = observed.as_deref().unwrap_or(default_date);
                let rec_at = at.unwrap_or_else(|| {
                    let hhmm = last_heading_hhmm.unwrap_or("00:00");
                    format!("{obs}T{hhmm}:00.000Z")
                });
                records.push(EpisodicRecord {
                    id: rec_id,
                    at: rec_at,
                    device_id: device.unwrap_or_else(|| default_device.to_owned()),
                    actor: actor.unwrap_or_else(|| "unknown".to_owned()),
                    scope: scope.unwrap_or_else(|| "shared".to_owned()),
                    path,
                    source_id,
                    text,
                });
            }

            i = j;
            continue;
        }

        i += 1;
    }

    records
}

/// Parses episodic shard records from either `.jsonl` or `.md` shard text based on `shard_path`
/// (with automatic content fallback when needed).
pub fn parse_shard_records(raw: &str, shard_path: &str) -> Vec<EpisodicRecord> {
    let (fallback_date, fallback_device) = shard_meta_from_path(shard_path);
    if shard_path.ends_with(".jsonl") {
        parse_jsonl_records(raw)
    } else if shard_path.ends_with(".md") {
        let mut recs = parse_markdown_shard(raw, &fallback_date, &fallback_device);
        if recs.is_empty() {
            recs = parse_jsonl_records(raw);
        }
        recs
    } else if raw.contains("<!-- e:") {
        parse_markdown_shard(raw, &fallback_date, &fallback_device)
    } else {
        parse_jsonl_records(raw)
    }
}

/// Appends one `EpisodicRecord` to `episodic/YYYY-MM-DD/<deviceId>.md` in Markdown format,
/// enforcing `max_shard_bytes`.
///
/// Returns `(shard_logical_path, line_json_for_sync, full_shard_bytes)` so `AppendEpisodic`
/// sync operations remain wire-compatible across peers.
pub fn append_record(
    root: &Path,
    date: &str,
    device_id: &str,
    record: &EpisodicRecord,
    max_shard_bytes: usize,
) -> Result<(String, String, u64), MemoryError> {
    let rel_str = shard_logical_path(date, device_id)?;
    let rel = Path::new(&rel_str);
    let safe_device = sanitize_slug(device_id);

    let line_json = serde_json::to_string(record)?;
    let entry_md = format_markdown_entry(record, date);

    let mut existing = safe_read_to_string(root, rel)?
        .map(|s| normalize_lf(&s))
        .unwrap_or_default();

    if existing.trim().is_empty() {
        existing = format!("# Episodic Log — {date} (device: {safe_device})\n\n");
    } else if existing.ends_with("\n\n") {
        // Already separated by a blank line.
    } else if existing.ends_with('\n') {
        existing.push('\n');
    } else {
        existing.push_str("\n\n");
    }

    let new_len = existing.len() + entry_md.len();
    if new_len > max_shard_bytes {
        return Err(MemoryError::FileTooLarge {
            path: rel_str,
            bytes: new_len as u64,
            max_bytes: max_shard_bytes as u64,
        });
    }

    existing.push_str(&entry_md);
    atomic_write(root, rel, existing.as_bytes())?;
    Ok((rel_str, line_json, existing.len() as u64))
}

/// Merges one or more records from a remote `AppendEpisodic` op or snapshot into a shard
/// idempotently (deduplicating by `(device_id, id)` and enforcing `max_shard_bytes`).
///
/// Preserves exact JSONL read/merge/write behavior for legacy `.jsonl` shards and supports both
/// JSONL lines and Markdown shard entries as `incoming_body` for `.md` shards.
pub fn merge_shard_lines(
    root: &Path,
    shard_path: &str,
    incoming_body: &str,
    max_shard_bytes: usize,
) -> Result<bool, MemoryError> {
    if shard_path.ends_with(".md") {
        return merge_markdown_shard(root, shard_path, incoming_body, max_shard_bytes);
    }

    let rel = Path::new(shard_path);
    let existing = safe_read_to_string(root, rel)?.unwrap_or_default();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut records: Vec<EpisodicRecord> = Vec::new();

    for rec in parse_jsonl_records(&existing) {
        if seen.insert((rec.device_id.clone(), rec.id.clone())) {
            records.push(rec);
        }
    }

    let mut changed = false;
    for rec in parse_jsonl_records(incoming_body) {
        if seen.insert((rec.device_id.clone(), rec.id.clone())) {
            records.push(rec);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    sort_records(&mut records);

    let mut out = String::new();
    for rec in &records {
        let line = serde_json::to_string(rec)?;
        if out.len() + line.len() + 1 > max_shard_bytes {
            return Err(MemoryError::FileTooLarge {
                path: shard_path.to_owned(),
                bytes: (out.len() + line.len() + 1) as u64,
                max_bytes: max_shard_bytes as u64,
            });
        }
        out.push_str(&line);
        out.push('\n');
    }

    atomic_write(root, rel, out.as_bytes())?;
    Ok(true)
}

fn merge_markdown_shard(
    root: &Path,
    shard_path: &str,
    incoming_body: &str,
    max_shard_bytes: usize,
) -> Result<bool, MemoryError> {
    let rel = Path::new(shard_path);
    let (fallback_date, fallback_device) = shard_meta_from_path(shard_path);
    let existing = safe_read_to_string(root, rel)?.unwrap_or_default();

    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut records: Vec<EpisodicRecord> = Vec::new();

    for rec in parse_markdown_shard(&existing, &fallback_date, &fallback_device) {
        if seen.insert((rec.device_id.clone(), rec.id.clone())) {
            records.push(rec);
        }
    }

    let mut incoming_records = parse_jsonl_records(incoming_body);
    incoming_records.extend(parse_markdown_shard(
        incoming_body,
        &fallback_date,
        &fallback_device,
    ));

    let mut changed = false;
    for rec in incoming_records {
        if seen.insert((rec.device_id.clone(), rec.id.clone())) {
            records.push(rec);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    sort_records(&mut records);

    let header_date = if !fallback_date.is_empty() {
        fallback_date
    } else {
        records
            .first()
            .and_then(|r| r.at.get(..10))
            .unwrap_or("1970-01-01")
            .to_owned()
    };
    let header_device = if !fallback_device.is_empty() {
        fallback_device
    } else {
        records
            .first()
            .map(|r| r.device_id.clone())
            .unwrap_or_else(|| "unknown".to_owned())
    };

    let out = render_markdown_shard(&header_date, &header_device, &records);
    if out.len() > max_shard_bytes {
        return Err(MemoryError::FileTooLarge {
            path: shard_path.to_owned(),
            bytes: out.len() as u64,
            max_bytes: max_shard_bytes as u64,
        });
    }

    atomic_write(root, rel, out.as_bytes())?;
    Ok(true)
}

/// Lists all dates (`YYYY-MM-DD`, sorted ascending) that have at least one shard file
/// (`.md` or legacy `.jsonl`) under `episodic/`.
pub fn list_dates(root: &Path) -> Result<Vec<String>, MemoryError> {
    let episodic_dir = resolve_no_symlinks(root, Path::new("episodic"))?;
    if !episodic_dir.exists() {
        return Ok(Vec::new());
    }
    let mut dates = Vec::new();
    for entry in fs::read_dir(&episodic_dir)? {
        let entry = entry?;
        let meta = entry.file_type()?;
        if !meta.is_dir() {
            continue;
        }
        let Some(date) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if validate_iso_date(&date, &date).is_err() {
            continue;
        }
        let has_shard = fs::read_dir(entry.path())?
            .filter_map(Result::ok)
            .any(|f| f.file_name().to_str().is_some_and(is_shard_filename));
        if has_shard {
            dates.push(date);
        }
    }
    dates.sort();
    Ok(dates)
}

/// Logical paths of the shared daily-log files of `date`, sorted. Empty when the day has none.
pub(crate) fn shard_paths(root: &Path, date: &str) -> Result<Vec<String>, MemoryError> {
    let date_dir = resolve_no_symlinks(root, &Path::new("episodic").join(date))?;
    if !date_dir.exists() {
        return Ok(Vec::new());
    }
    let mut paths = Vec::new();
    for entry in fs::read_dir(&date_dir)? {
        if let Some(name) = entry?.file_name().to_str()
            && is_shard_filename(name)
        {
            paths.push(format!("episodic/{date}/{name}"));
        }
    }
    paths.sort();
    Ok(paths)
}

/// Deterministically merges all `<deviceId>.md` and legacy `<deviceId>.jsonl` shards for `date`
/// into virtual markdown `episodic/YYYY-MM-DD.md`, sorted by `(at, device_id, id)`.
pub fn render_merged_date(
    root: &Path,
    date: &str,
) -> Result<Option<MergedEpisodicView>, MemoryError> {
    let vpath = virtual_logical_path(date)?;
    let shards = shard_paths(root, date)?;
    if shards.is_empty() {
        return Ok(None);
    }

    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut records: Vec<EpisodicRecord> = Vec::new();
    let mut latest_at = String::new();

    for rel_logical in shards {
        let rel = Path::new(&rel_logical);
        let abs = resolve_no_symlinks(root, rel)?;
        let mtime = file_mtime_rfc3339(&abs);
        if mtime > latest_at {
            latest_at = mtime;
        }
        // A shard that is not valid UTF-8 is merged from a lossy decode, so one damaged shard
        // never fails the date's view or the memory file list (#5736).
        let Some(raw) = safe_read_bytes(root, rel)? else {
            continue;
        };
        let raw = String::from_utf8_lossy(&raw);
        for rec in parse_shard_records(&raw, &rel_logical) {
            if seen.insert((rec.device_id.clone(), rec.id.clone())) {
                if rec.at > latest_at {
                    latest_at = rec.at.clone();
                }
                records.push(rec);
            }
        }
    }

    sort_records(&mut records);

    let mut content = format!("# Episodic Memory ({date})\n\n");
    for rec in &records {
        let mut meta = format!("<!-- mem:{}", rec.id);
        if let Some(src) = &rec.source_id {
            meta.push_str(&format!(" src:{src}"));
        }
        if let Some(target_path) = &rec.path {
            meta.push_str(&format!(" path:{target_path}"));
        }
        meta.push_str(" -->");
        content.push_str(&format!(
            "- [{}] ({}) {} {}\n",
            rec.at, rec.device_id, meta, rec.text
        ));
    }

    let bytes = content.len() as u64;
    let revision = revision_for(content.as_bytes());
    Ok(Some(MergedEpisodicView {
        path: vpath,
        content,
        revision,
        bytes,
        updated_at: latest_at,
        record_count: records.len(),
    }))
}

fn is_shard_filename(name: &str) -> bool {
    !name.starts_with('.') && (name.ends_with(".md") || name.ends_with(".jsonl"))
}

fn sort_records(records: &mut [EpisodicRecord]) {
    records.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| a.device_id.cmp(&b.device_id))
            .then_with(|| a.id.cmp(&b.id))
    });
}

fn parse_jsonl_records(raw: &str) -> Vec<EpisodicRecord> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<EpisodicRecord>(trimmed) {
            out.push(rec);
        }
    }
    out
}

fn shard_meta_from_path(shard_path: &str) -> (String, String) {
    let date = episodic_date_from_path(shard_path).unwrap_or("").to_owned();
    let device = shard_path
        .rsplit('/')
        .next()
        .and_then(|f| f.strip_suffix(".md").or_else(|| f.strip_suffix(".jsonl")))
        .unwrap_or("")
        .to_owned();
    (date, device)
}

fn sanitize_meta_token(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control() && !c.is_whitespace() && !matches!(c, '<' | '>'))
        .collect::<String>()
        .replace("--", "-")
}

fn extract_hhmm_from_rfc3339(at: &str) -> Option<&str> {
    let t_pos = at.find(['T', ' '])?;
    let rest = at.get(t_pos + 1..)?;
    let hhmm = rest.get(..5)?;
    let b = hhmm.as_bytes();
    if b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
    {
        Some(hhmm)
    } else {
        None
    }
}

fn extract_heading_hhmm(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("## ")?;
    let hhmm = rest.get(..5)?;
    let b = hhmm.as_bytes();
    if b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2] == b':'
        && b[3].is_ascii_digit()
        && b[4].is_ascii_digit()
    {
        Some(hhmm)
    } else {
        None
    }
}

fn parse_shard_header(line: &str) -> Option<(Option<&str>, Option<&str>)> {
    let rest = line
        .strip_prefix("# Episodic Log — ")
        .or_else(|| line.strip_prefix("# Episodic Log - "))?;
    let (date_part, dev_part) = match rest.split_once(" (device: ") {
        Some((d, tail)) => (d.trim(), tail.strip_suffix(')').map(str::trim)),
        None => (rest.trim(), None),
    };
    let date = (!date_part.is_empty()).then_some(date_part);
    let device = dev_part.filter(|s| !s.is_empty());
    Some((date, device))
}

fn is_provenance_actor(val: &str) -> bool {
    matches!(val, "user" | "assistant" | "system")
        || val.starts_with("tool:")
        || val.starts_with("web:")
}

fn decode_markdown_body_lines(lines: &[&str]) -> String {
    if lines.is_empty() {
        return String::new();
    }
    let mut decoded = Vec::with_capacity(lines.len());
    for (idx, &line) in lines.iter().enumerate() {
        if idx == 0 {
            if let Some(stripped) = line.strip_prefix("- ") {
                decoded.push(stripped);
            } else if line == "-" {
                decoded.push("");
            } else {
                decoded.push(line);
            }
        } else if let Some(stripped) = line.strip_prefix("  ") {
            decoded.push(stripped);
        } else {
            decoded.push(line);
        }
    }
    decoded.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn shard_paths_and_bot_paths() {
        assert_eq!(
            shard_logical_path("2026-12-02", "home-mac").unwrap(),
            "episodic/2026-12-02/home-mac.md"
        );
        assert_eq!(
            legacy_jsonl_shard_logical_path("2026-12-02", "home-mac").unwrap(),
            "episodic/2026-12-02/home-mac.jsonl"
        );
        assert_eq!(
            bot_shard_logical_path("ops-bot", "2026-12-02", "home-mac").unwrap(),
            "bots/ops-bot/episodic/2026-12-02/home-mac.md"
        );
    }

    #[test]
    fn markdown_entry_roundtrips_multiline_and_parses_blueprint_format() {
        let rec = EpisodicRecord {
            id: "01JE9Z1A2B3C4D5E6F7G8H9J0K".to_owned(),
            at: "2026-12-02T14:22:10.000Z".to_owned(),
            device_id: "home-mac".to_owned(),
            actor: "user".to_owned(),
            scope: "shared".to_owned(),
            path: Some("projects/goat2.md".to_owned()),
            source_id: Some("t-1:m-2".to_owned()),
            text: "Line one\n## Fake heading\n\n<!-- e:fake -->\nLine five".to_owned(),
        };
        let rendered = render_markdown_shard("2026-12-02", "home-mac", std::slice::from_ref(&rec));
        let parsed = parse_markdown_shard(&rendered, "2026-12-02", "home-mac");
        assert_eq!(parsed, vec![rec]);

        // Compact blueprint format
        let bp = "\
# Episodic Log — 2026-12-02 (device: home-mac)

## 14:22 UTC · thread:t_88a1 · project:goat2
<!-- e:01JE9Z1A2B3C4D5E6F7G8H9J0K src:user observed:2026-12-02 scope:shared -->
- Decided to default local semantic search to bekko-a8m.
- Touched: `search.rs`
";
        let bp_parsed = parse_markdown_shard(bp, "", "");
        assert_eq!(bp_parsed.len(), 1);
        assert_eq!(bp_parsed[0].id, "01JE9Z1A2B3C4D5E6F7G8H9J0K");
        assert_eq!(bp_parsed[0].at, "2026-12-02T14:22:00.000Z");
        assert_eq!(bp_parsed[0].device_id, "home-mac");
        assert_eq!(bp_parsed[0].actor, "user");
        assert_eq!(bp_parsed[0].scope, "shared");
        assert!(bp_parsed[0].text.contains("bekko-a8m"));
        assert!(bp_parsed[0].text.contains("Touched: `search.rs`"));
    }

    #[test]
    fn append_merge_list_and_render_mixed_md_and_jsonl() {
        let dir = TempDir::new().unwrap();
        let rec_a = EpisodicRecord {
            id: "e-2".to_owned(),
            at: "2026-12-02T10:00:00.000Z".to_owned(),
            device_id: "dev-a".to_owned(),
            actor: "user".to_owned(),
            scope: "user".to_owned(),
            path: Some("MEMORY.md".to_owned()),
            source_id: Some("t-1:m-2".to_owned()),
            text: "Markdown shard record".to_owned(),
        };
        let (path, json_line, _) =
            append_record(dir.path(), "2026-12-02", "dev-a", &rec_a, 256 * 1024).unwrap();
        assert_eq!(path, "episodic/2026-12-02/dev-a.md");
        assert_eq!(
            serde_json::from_str::<EpisodicRecord>(&json_line).unwrap(),
            rec_a
        );

        // Merge incoming JSONL into `.md` shard idempotently
        assert!(
            !merge_shard_lines(dir.path(), &path, &json_line, 256 * 1024).unwrap(),
            "duplicate record should be no-op"
        );

        // Legacy `.jsonl` shard on another device
        let rec_b = EpisodicRecord {
            id: "e-1".to_owned(),
            at: "2026-12-02T09:00:00.000Z".to_owned(),
            device_id: "dev-b".to_owned(),
            actor: "user".to_owned(),
            scope: "user".to_owned(),
            path: None,
            source_id: None,
            text: "Legacy JSONL record".to_owned(),
        };
        let line_b = serde_json::to_string(&rec_b).unwrap();
        assert!(
            merge_shard_lines(
                dir.path(),
                "episodic/2026-12-02/dev-b.jsonl",
                &line_b,
                256 * 1024
            )
            .unwrap()
        );

        assert_eq!(list_dates(dir.path()).unwrap(), vec!["2026-12-02"]);
        let merged = render_merged_date(dir.path(), "2026-12-02")
            .unwrap()
            .unwrap();
        assert_eq!(merged.record_count, 2);
        let p_b = merged.content.find("Legacy JSONL record").unwrap();
        let p_a = merged.content.find("Markdown shard record").unwrap();
        assert!(p_b < p_a);
        assert!(
            merged
                .content
                .contains("<!-- mem:e-2 src:t-1:m-2 path:MEMORY.md -->")
        );
    }

    #[test]
    fn is_pruned_stub_matches_exact_header_and_rejects_quoted_markers() {
        let real_stub = "# Episodic Log — 2025-01-01 (pruned 2026-12-02)\n<!-- pruned:2026-12-02 retention:30d original_entries:3 -->\n- [pruned] Daily notes retired.\n";
        assert!(is_pruned_stub(real_stub));

        let quoted_note = "# Episodic Log — 2026-12-02 (device: dev-a)\n\n## 10:00 UTC · thread:t1\n- User asked how `<!-- pruned:2026-12-01 retention:30d -->` works.\n";
        assert!(!is_pruned_stub(quoted_note));
    }
}
