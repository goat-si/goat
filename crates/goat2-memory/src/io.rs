//! Atomic filesystem I/O, SHA-256 revisions, timestamps, and frontmatter helpers.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::MemoryError;
use crate::paths::resolve_no_symlinks;

/// Computes lowercase hex SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Computes canonical file revision `sha256:<lowercase hex>`.
pub fn revision_for(bytes: &[u8]) -> String {
    format!("sha256:{}", sha256_hex(bytes))
}

/// Current wall-clock time in milliseconds since UNIX_EPOCH.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Formats epoch milliseconds as RFC 3339 UTC timestamp (`...Z`).
pub fn ms_to_rfc3339(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let nanos = ((ms % 1000) * 1_000_000) as u32;
    DateTime::<Utc>::from_timestamp(secs, nanos)
        .unwrap_or_else(Utc::now)
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Current UTC timestamp as RFC 3339 string.
pub fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}

/// Today's UTC date formatted as `YYYY-MM-DD`.
pub fn today_utc_date() -> String {
    Utc::now().format("%Y-%m-%d").to_string()
}

/// Returns a file's mtime as RFC 3339 string (falling back to current time on error).
pub fn file_mtime_rfc3339(abs_path: &Path) -> String {
    fs::metadata(abs_path)
        .and_then(|m| m.modified())
        .map(|st| {
            let dt: DateTime<Utc> = st.into();
            dt.to_rfc3339_opts(SecondsFormat::Millis, true)
        })
        .unwrap_or_else(|_| now_rfc3339())
}

/// Creates directory and parents under `root`, refusing any symlink along the path.
pub fn ensure_dir_no_symlinks(
    root: &Path,
    rel_dir: &Path,
) -> Result<std::path::PathBuf, MemoryError> {
    let target = resolve_no_symlinks(root, rel_dir)?;
    let mut cur = root.to_path_buf();
    if !cur.exists() {
        fs::create_dir_all(&cur)?;
    }
    for comp in rel_dir.components() {
        if let std::path::Component::Normal(part) = comp {
            cur.push(part);
            match fs::symlink_metadata(&cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return Err(MemoryError::SymlinkRefused {
                            path: cur.display().to_string(),
                        });
                    }
                    if !meta.is_dir() {
                        return Err(MemoryError::InvalidPath {
                            path: cur.display().to_string(),
                            reason: "expected directory component".to_owned(),
                        });
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    fs::create_dir(&cur)?;
                }
                Err(e) => return Err(MemoryError::Io(e)),
            }
        }
    }
    Ok(target)
}

/// Atomically writes `bytes` to `root.join(rel_path)`:
/// temp file in same directory -> write_all -> sync_all -> rename -> parent dir sync_all.
pub fn atomic_write(root: &Path, rel_path: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    if let Some(parent) = rel_path.parent() {
        if !parent.as_os_str().is_empty() {
            ensure_dir_no_symlinks(root, parent)?;
        }
    } else if !root.exists() {
        fs::create_dir_all(root)?;
    }

    let abs_path = resolve_no_symlinks(root, rel_path)?;
    let parent_dir = abs_path.parent().ok_or_else(|| MemoryError::InvalidPath {
        path: rel_path.display().to_string(),
        reason: "missing parent directory".to_owned(),
    })?;

    let tmp_name = format!(".tmp.{}", Uuid::new_v4().simple());
    let tmp_path = parent_dir.join(tmp_name);

    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp_path, &abs_path)?;
        sync_dir(parent_dir);
        Ok(())
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(MemoryError::Io(err));
    }
    Ok(())
}

/// Safely removes `root.join(rel_path)` if it exists, refusing symlinks.
pub fn atomic_remove(root: &Path, rel_path: &Path) -> Result<bool, MemoryError> {
    let abs_path = resolve_no_symlinks(root, rel_path)?;
    match fs::remove_file(&abs_path) {
        Ok(()) => {
            if let Some(parent) = abs_path.parent() {
                sync_dir(parent);
            }
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(MemoryError::Io(e)),
    }
}

/// Safely reads UTF-8 text from `root.join(rel_path)`, refusing symlinks.
pub fn safe_read_to_string(root: &Path, rel_path: &Path) -> Result<Option<String>, MemoryError> {
    let abs_path = resolve_no_symlinks(root, rel_path)?;
    match fs::read_to_string(&abs_path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(MemoryError::Io(e)),
    }
}

fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

/// Parsed simple YAML frontmatter (`---\nkey: value\n---\n`).
#[derive(Debug, Clone, Default)]
pub struct Frontmatter {
    pub fields: BTreeMap<String, String>,
    pub body_start_offset: usize,
}

impl Frontmatter {
    pub fn provenance(&self) -> Option<&str> {
        self.fields.get("provenance").map(String::as_str)
    }

    pub fn is_unverified(&self) -> bool {
        self.provenance()
            .is_some_and(|p| p.trim().eq_ignore_ascii_case("unverified"))
    }
}

/// Parses optional leading YAML frontmatter block (`---\n...\n---`).
pub fn parse_frontmatter(content: &str) -> Frontmatter {
    let mut lines = content.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return Frontmatter::default();
    };
    if first.trim() != "---" {
        return Frontmatter::default();
    }

    let mut fields = BTreeMap::new();
    let mut offset = first.len();
    for line in lines {
        offset += line.len();
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            return Frontmatter {
                fields,
                body_start_offset: offset,
            };
        }
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().trim_matches('"').trim_matches('\'').to_owned();
            if !key.is_empty() {
                fields.insert(key, val);
            }
        }
    }
    // Unterminated frontmatter: treat entire document as body.
    Frontmatter::default()
}
