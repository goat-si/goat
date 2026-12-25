//! The bounded walk over the markdown files of one external folder.

use super::*;

pub(super) struct WalkedFile {
    pub(super) rel: String,
    pub(super) abs: PathBuf,
    pub(super) size: u64,
    pub(super) mtime_ns: i64,
}

fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d: Duration| d.as_nanos().min(i64::MAX as u128) as i64)
}

fn is_markdown(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".md") || lower.ends_with(".markdown")
}

/// What one walk saw: the markdown files, and the relative paths it could not list or inspect
/// completely (`""` is the whole folder). Earlier rows under those paths are kept, not removed.
pub(super) struct Walk {
    pub(super) files: Vec<WalkedFile>,
    pub(super) incomplete: Vec<String>,
}

/// Whether `rel` is `prefix` or lies under it (`""` covers every path).
pub(super) fn is_within(rel: &str, prefix: &str) -> bool {
    prefix.is_empty()
        || rel
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// Walks `root` (canonical) without following symlinks, skipping hidden entries and denied folders.
/// Fails when the root itself cannot be listed (#5758): that pass knows nothing about the files.
pub(super) fn walk(root: &Path, skipped: &mut MemoryExternalSkipCounts) -> std::io::Result<Walk> {
    let mut out = Vec::new();
    let mut incomplete = Vec::new();
    let mut stack: Vec<(PathBuf, String, usize)> = vec![(root.to_path_buf(), String::new(), 0)];
    let mut total_bytes: u64 = 0;
    while let Some((dir, rel_dir, depth)) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(e) if rel_dir.is_empty() => return Err(e),
            Err(_) => {
                skipped.unreadable += 1;
                incomplete.push(rel_dir);
                continue;
            }
        };
        let mut listed = Vec::new();
        for entry in entries {
            match entry {
                Ok(entry) => listed.push(entry),
                Err(_) if !incomplete.contains(&rel_dir) => incomplete.push(rel_dir.clone()),
                Err(_) => {}
            }
        }
        let mut entries = listed;
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                skipped.unreadable += 1;
                continue;
            };
            if name.starts_with('.') {
                skipped.denied += 1;
                continue;
            }
            let abs = entry.path();
            let rel = if rel_dir.is_empty() {
                name.clone()
            } else {
                format!("{rel_dir}/{name}")
            };
            let Ok(meta) = fs::symlink_metadata(&abs) else {
                skipped.unreadable += 1;
                incomplete.push(rel);
                continue;
            };
            if meta.file_type().is_symlink() {
                skipped.symlink += 1;
                continue;
            }
            if meta.is_dir() {
                if depth + 1 > EXTERNAL_MAX_DEPTH {
                    skipped.truncated = true;
                    continue;
                }
                match fs::canonicalize(&abs) {
                    Ok(c) if c.starts_with(root) && denied_reason(&c).is_none() => {
                        stack.push((abs, rel, depth + 1));
                    }
                    _ => skipped.denied += 1,
                }
                continue;
            }
            if !meta.is_file() || !is_markdown(&name) {
                continue;
            }
            if meta.len() > EXTERNAL_MAX_FILE_BYTES {
                skipped.too_large += 1;
                continue;
            }
            if out.len() >= EXTERNAL_MAX_FILES
                || total_bytes.saturating_add(meta.len()) > EXTERNAL_MAX_SOURCE_BYTES
            {
                skipped.truncated = true;
                return Ok(Walk {
                    files: out,
                    incomplete,
                });
            }
            total_bytes += meta.len();
            out.push(WalkedFile {
                rel,
                abs,
                size: meta.len(),
                mtime_ns: mtime_ns(&meta),
            });
        }
    }
    Ok(Walk {
        files: out,
        incomplete,
    })
}
