//! Per-device append-only episodic shards (`episodic/YYYY-MM-DD/<deviceId>.jsonl`)
//! and deterministic virtual merged view (`episodic/YYYY-MM-DD.md`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::MemoryError;
use crate::io::{atomic_write, file_mtime_rfc3339, revision_for, safe_read_to_string};
use crate::paths::{resolve_no_symlinks, sanitize_slug, validate_iso_date};

/// One JSONL record inside `episodic/YYYY-MM-DD/<deviceId>.jsonl`.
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

/// Builds the logical path `episodic/YYYY-MM-DD/<deviceId>.jsonl`.
pub fn shard_logical_path(date: &str, device_id: &str) -> Result<String, MemoryError> {
    let safe_device = sanitize_slug(device_id);
    let path = format!("episodic/{date}/{safe_device}.jsonl");
    validate_iso_date(date, &path)?;
    Ok(path)
}

/// Builds the virtual merged logical path `episodic/YYYY-MM-DD.md`.
pub fn virtual_logical_path(date: &str) -> Result<String, MemoryError> {
    let path = format!("episodic/{date}.md");
    validate_iso_date(date, &path)?;
    Ok(path)
}

/// Appends one `EpisodicRecord` line to `episodic/YYYY-MM-DD/<deviceId>.jsonl` enforcing `max_shard_bytes`.
/// Returns `(shard_logical_path, line_json, full_shard_bytes)`.
pub fn append_record(
    root: &Path,
    date: &str,
    device_id: &str,
    record: &EpisodicRecord,
    max_shard_bytes: usize,
) -> Result<(String, String, u64), MemoryError> {
    let rel_str = shard_logical_path(date, device_id)?;
    let rel = Path::new(&rel_str);
    let mut existing = safe_read_to_string(root, rel)?.unwrap_or_default();
    if !existing.is_empty() && !existing.ends_with('\n') {
        existing.push('\n');
    }
    let line = serde_json::to_string(record)?;
    let new_len = existing.len() + line.len() + 1;
    if new_len > max_shard_bytes {
        return Err(MemoryError::FileTooLarge {
            path: rel_str,
            bytes: new_len as u64,
            max_bytes: max_shard_bytes as u64,
        });
    }
    existing.push_str(&line);
    existing.push('\n');
    atomic_write(root, rel, existing.as_bytes())?;
    Ok((rel_str, line, existing.len() as u64))
}

/// Merges one or more JSONL lines from a remote `AppendEpisodic` op into a shard idempotently
/// (deduplicating by `(device_id, id)` and enforcing `max_shard_bytes`).
pub fn merge_shard_lines(
    root: &Path,
    shard_path: &str,
    incoming_body: &str,
    max_shard_bytes: usize,
) -> Result<bool, MemoryError> {
    let rel = Path::new(shard_path);
    let existing = safe_read_to_string(root, rel)?.unwrap_or_default();
    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut records: Vec<EpisodicRecord> = Vec::new();

    for line in existing.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<EpisodicRecord>(t)
            && seen.insert((rec.device_id.clone(), rec.id.clone()))
        {
            records.push(rec);
        }
    }

    let mut changed = false;
    for line in incoming_body.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(rec) = serde_json::from_str::<EpisodicRecord>(t)
            && seen.insert((rec.device_id.clone(), rec.id.clone()))
        {
            records.push(rec);
            changed = true;
        }
    }

    if !changed {
        return Ok(false);
    }

    records.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| a.device_id.cmp(&b.device_id))
            .then_with(|| a.id.cmp(&b.id))
    });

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

/// Lists all dates (`YYYY-MM-DD`, sorted ascending) that have at least one shard file under `episodic/`.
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
        let has_shard = fs::read_dir(entry.path())?.filter_map(Result::ok).any(|f| {
            f.file_name()
                .to_str()
                .is_some_and(|n| n.ends_with(".jsonl") && !n.starts_with('.'))
        });
        if has_shard {
            dates.push(date);
        }
    }
    dates.sort();
    Ok(dates)
}

/// Deterministically merges all `<deviceId>.jsonl` shards for `date` into virtual markdown
/// `episodic/YYYY-MM-DD.md`, sorted by `(at, device_id, id)`.
pub fn render_merged_date(
    root: &Path,
    date: &str,
) -> Result<Option<MergedEpisodicView>, MemoryError> {
    let vpath = virtual_logical_path(date)?;
    let date_dir_rel = Path::new("episodic").join(date);
    let date_dir = resolve_no_symlinks(root, &date_dir_rel)?;
    if !date_dir.exists() {
        return Ok(None);
    }

    let mut shard_names = Vec::new();
    for entry in fs::read_dir(&date_dir)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name.ends_with(".jsonl") && !name.starts_with('.') {
            shard_names.push(name);
        }
    }
    if shard_names.is_empty() {
        return Ok(None);
    }
    shard_names.sort();

    let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
    let mut records: Vec<EpisodicRecord> = Vec::new();
    let mut latest_at = String::new();

    for name in shard_names {
        let rel = date_dir_rel.join(&name);
        let abs = resolve_no_symlinks(root, &rel)?;
        let mtime = file_mtime_rfc3339(&abs);
        if mtime > latest_at {
            latest_at = mtime;
        }
        let Some(raw) = safe_read_to_string(root, &rel)? else {
            continue;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<EpisodicRecord>(trimmed)
                && seen.insert((rec.device_id.clone(), rec.id.clone()))
            {
                if rec.at > latest_at {
                    latest_at = rec.at.clone();
                }
                records.push(rec);
            }
        }
    }

    records.sort_by(|a, b| {
        a.at.cmp(&b.at)
            .then_with(|| a.device_id.cmp(&b.device_id))
            .then_with(|| a.id.cmp(&b.id))
    });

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
