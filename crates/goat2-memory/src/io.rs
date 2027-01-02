//! Atomic filesystem I/O, SHA-256 revisions, timestamps, ULIDs, and frontmatter helpers.

use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs::File;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use chrono::{DateTime, SecondsFormat, Utc};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::MemoryError;
use crate::paths::{is_symlink_or_reparse_point, is_windows_reserved_stem, resolve_no_symlinks};

#[cfg(test)]
type BeforePublishHook = Box<dyn FnOnce(&Path)>;

#[cfg(test)]
thread_local! {
    static BEFORE_PUBLISH: std::cell::RefCell<Option<BeforePublishHook>> =
        std::cell::RefCell::new(None);
}

#[cfg(test)]
pub(crate) fn before_publish(f: impl FnOnce(&Path) + 'static) {
    BEFORE_PUBLISH.with(|hook| *hook.borrow_mut() = Some(Box::new(f)));
}

const CROCKFORD_B32: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Normalizes CRLF (`\r\n`) and lone CR (`\r`) line endings to LF (`\n`).
pub fn normalize_lf(input: &str) -> String {
    if !input.contains('\r') {
        return input.to_owned();
    }
    input.replace("\r\n", "\n").replace('\r', "\n")
}

/// Longest run of digits a generated id may hold. Generated ids are written into memory files and
/// scanned with the person's text: the payment-card rules need 13 or more digits in a row (or
/// digit groups split by spaces or dashes, which generated ids never have), so an id within this
/// limit is never refused as a card number.
const MAX_GENERATED_DIGIT_RUN: usize = 12;

fn has_long_digit_run(id: &str) -> bool {
    id.as_bytes()
        .split(|b| !b.is_ascii_digit())
        .any(|run| run.len() > MAX_GENERATED_DIGIT_RUN)
}

/// A random id: `prefix` followed by 32 hex digits, never with a card-like digit run.
pub fn generated_hex_id(prefix: &str) -> String {
    generated_hex_id_from(prefix, || Uuid::new_v4().simple().to_string())
}

/// [generated_hex_id] with the random part drawn from `next` (tests script it). A candidate
/// with a run of more than 12 digits is drawn again (under 2% of 32-hex-digit candidates).
pub fn generated_hex_id_from(prefix: &str, mut next: impl FnMut() -> String) -> String {
    loop {
        let id = format!("{prefix}{}", next());
        if !has_long_digit_run(&id) {
            return id;
        }
    }
}

/// Generates a 26-character Crockford Base32 ULID combining 48-bit `now_ms()`
/// with 80 bits of randomness from `Uuid::new_v4()`.
pub fn generate_ulid() -> String {
    loop {
        let ulid = draw_ulid();
        // Written into frontmatter and scanned like the text: no card-like digit run.
        if !has_long_digit_run(&ulid) {
            return ulid;
        }
    }
}

fn draw_ulid() -> String {
    let ts = now_ms() & 0x0000_FFFF_FFFF_FFFF;
    let u = *Uuid::new_v4().as_bytes();
    // Pick 10 purely random bytes from UUIDv4 (skipping version byte 6 and variant byte 8).
    let rand_bytes: [u8; 10] = [u[0], u[1], u[2], u[3], u[4], u[5], u[7], u[9], u[10], u[11]];
    let mut rand80: u128 = 0;
    for b in rand_bytes {
        rand80 = (rand80 << 8) | u128::from(b);
    }

    let mut out = [0u8; 26];
    for (i, slot) in out.iter_mut().take(10).enumerate() {
        let shift = (9 - i) * 5;
        *slot = CROCKFORD_B32[((ts >> shift) & 0x1F) as usize];
    }
    for (i, slot) in out.iter_mut().skip(10).enumerate() {
        let shift = (15 - i) * 5;
        *slot = CROCKFORD_B32[((rand80 >> shift) & 0x1F) as usize];
    }
    out.into_iter().map(char::from).collect()
}

/// Validates whether `s` is a 26-character Crockford Base32 ULID (first char `'0'..='7'`).
pub fn is_valid_ulid(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() != 26 {
        return false;
    }
    if !(b'0'..=b'7').contains(&bytes[0]) {
        return false;
    }
    bytes.iter().all(|b| {
        let u = b.to_ascii_uppercase();
        CROCKFORD_B32.contains(&u)
    })
}

/// Returns `true` if `root/.git` exists (directory or gitdir file).
pub fn has_git_dir(root: &Path) -> bool {
    root.join(".git").exists()
}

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
                    if is_symlink_or_reparse_point(&meta) {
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

/// Atomically renames `src` over `dst`, retrying bounded transient Windows sharing violations
/// (`ERROR_ACCESS_DENIED` / `ERROR_SHARING_VIOLATION`) caused by concurrent readers or AV scanners.
pub fn rename_atomic(src: &Path, dst: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        const RETRY_DELAYS_MS: [u64; 4] = [10, 20, 40, 80];
        for delay_ms in RETRY_DELAYS_MS {
            match fs::rename(src, dst) {
                Ok(()) => return Ok(()),
                Err(err)
                    if err.kind() == std::io::ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(5 | 32)) =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                Err(err) => return Err(err),
            }
        }
        fs::rename(src, dst)
    }
    #[cfg(not(windows))]
    {
        fs::rename(src, dst)
    }
}

/// Atomically writes `bytes` to a pre-validated absolute path `abs`, refusing a symlink/reparse
/// point at `abs` (callers must resolve parent components with [`resolve_no_symlinks`] first).
pub fn atomic_write_abs_no_symlinks(abs: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    if let Ok(meta) = fs::symlink_metadata(abs)
        && is_symlink_or_reparse_point(&meta)
    {
        return Err(MemoryError::SymlinkRefused {
            path: abs.display().to_string(),
        });
    }
    let parent_dir = abs.parent().ok_or_else(|| MemoryError::InvalidPath {
        path: abs.display().to_string(),
        reason: "missing parent directory".to_owned(),
    })?;
    let tmp_path = parent_dir.join(format!(".tmp.{}", Uuid::new_v4().simple()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        rename_atomic(&tmp_path, abs)?;
        sync_dir(parent_dir);
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(MemoryError::Io(err));
    }
    Ok(())
}

/// Atomically writes `bytes` to `root.join(rel_path)`:
/// temp file in same directory -> write_all -> sync_all -> rename -> parent dir sync_all.
pub fn atomic_write(root: &Path, rel_path: &Path, bytes: &[u8]) -> Result<(), MemoryError> {
    atomic_write_inner(root, rel_path, bytes, false)
}

/// Publishes a new file only if the destination does not exist, including a dangling symlink.
pub(crate) fn atomic_write_new(
    root: &Path,
    rel_path: &Path,
    bytes: &[u8],
) -> Result<(), MemoryError> {
    atomic_write_inner(root, rel_path, bytes, true)
}

fn atomic_write_inner(
    root: &Path,
    rel_path: &Path,
    bytes: &[u8],
    create_only: bool,
) -> Result<(), MemoryError> {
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
        #[cfg(test)]
        BEFORE_PUBLISH.with(|hook| {
            if let Some(f) = hook.borrow_mut().take() {
                f(&abs_path);
            }
        });
        if create_only {
            fs::hard_link(&tmp_path, &abs_path)?;
            let unlink_result = fs::remove_file(&tmp_path);
            sync_dir(parent_dir);
            unlink_result?;
        } else {
            rename_atomic(&tmp_path, &abs_path)?;
        }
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

/// Safely reads the bytes of `root.join(rel_path)`, refusing symlinks; text or not.
pub fn safe_read_bytes(root: &Path, rel_path: &Path) -> Result<Option<Vec<u8>>, MemoryError> {
    let abs_path = resolve_no_symlinks(root, rel_path)?;
    match fs::read(&abs_path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(MemoryError::Io(e)),
    }
}

#[cfg(unix)]
fn sync_dir(dir: &Path) {
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_dir(_dir: &Path) {}

/// Parsed simple YAML frontmatter (`---\nkey: value\n---\n`).
#[derive(Debug, Clone, Default)]
pub struct Frontmatter {
    pub fields: BTreeMap<String, String>,
    pub body_start_offset: usize,
}

impl Frontmatter {
    pub fn id(&self) -> Option<&str> {
        self.fields
            .get("id")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn kind(&self) -> Option<&str> {
        self.fields
            .get("kind")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn title(&self) -> Option<&str> {
        self.fields
            .get("title")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn updated(&self) -> Option<&str> {
        self.fields
            .get("updated")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    pub fn observed(&self) -> Option<&str> {
        self.fields
            .get("observed")
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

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

/// Normalizes line endings to LF and ensures the document has a valid ULID `id` in YAML frontmatter.
///
/// Preserves any existing valid frontmatter ULID `id`. Otherwise inserts a newly generated ULID
/// into existing frontmatter (filling missing optional `kind`/`title`/`updated`) or prepends a new
/// frontmatter block.
///
/// Returns `(normalized_content, ulid)`.
pub fn ensure_frontmatter_ulid(
    content: &str,
    kind: Option<&str>,
    title: Option<&str>,
    updated: Option<&str>,
) -> (String, String) {
    let norm = normalize_lf(content);
    let fm = parse_frontmatter(&norm);

    if fm.body_start_offset > 0
        && let Some(existing_id) = fm.id()
        && is_valid_ulid(existing_id)
    {
        return (norm, existing_id.to_owned());
    }

    let ulid = generate_ulid();
    let sanitize_val = |v: &str| v.replace(['\r', '\n'], " ").trim().to_owned();

    if fm.body_start_offset > 0 {
        let fm_block = &norm[..fm.body_start_offset];
        let body = &norm[fm.body_start_offset..];
        let fm_lines: Vec<&str> = fm_block.lines().collect();
        let close_delim = fm_lines.last().copied().unwrap_or("---");

        let mut out = String::with_capacity(norm.len() + 96);
        out.push_str("---\n");
        out.push_str(&format!("id: {ulid}\n"));
        if let Some(k) = kind.map(sanitize_val).filter(|s| !s.is_empty())
            && fm.kind().is_none()
        {
            out.push_str(&format!("kind: {k}\n"));
        }
        if let Some(t) = title.map(sanitize_val).filter(|s| !s.is_empty())
            && fm.title().is_none()
        {
            out.push_str(&format!("title: {t}\n"));
        }
        if let Some(u) = updated.map(sanitize_val).filter(|s| !s.is_empty())
            && fm.updated().is_none()
        {
            out.push_str(&format!("updated: {u}\n"));
        }
        if fm_lines.len() >= 2 {
            for &line in &fm_lines[1..fm_lines.len() - 1] {
                let is_id_line = line
                    .trim()
                    .split_once(':')
                    .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("id"));
                if is_id_line {
                    continue;
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        out.push_str(close_delim);
        out.push('\n');
        out.push_str(body);
        return (out, ulid);
    }

    let mut header = String::with_capacity(128);
    header.push_str("---\n");
    header.push_str(&format!("id: {ulid}\n"));
    if let Some(k) = kind.map(sanitize_val).filter(|s| !s.is_empty()) {
        header.push_str(&format!("kind: {k}\n"));
    }
    if let Some(t) = title.map(sanitize_val).filter(|s| !s.is_empty()) {
        header.push_str(&format!("title: {t}\n"));
    }
    if let Some(u) = updated.map(sanitize_val).filter(|s| !s.is_empty()) {
        header.push_str(&format!("updated: {u}\n"));
    }
    header.push_str("---\n");

    let out = if norm.is_empty() {
        header
    } else if norm.starts_with('\n') {
        format!("{header}{norm}")
    } else {
        format!("{header}\n{norm}")
    };
    (out, ulid)
}

/// Returns the stable page ID for a document: its frontmatter `id` if present and safe
/// (1..=64 ASCII alphanumeric / `-` / `_` characters and not a Windows-reserved name),
/// otherwise falls back to `crate::paths::path_to_slug(logical_path)`.
pub fn page_id_for_doc(logical_path: &str, content: &str) -> String {
    let fm = parse_frontmatter(content);
    if let Some(id) = fm.id() {
        let trimmed = id.trim();
        let safe = (1..=64).contains(&trimmed.len())
            && trimmed
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            && !is_windows_reserved_stem(trimmed);
        if safe {
            return trimmed.to_owned();
        }
    }
    crate::paths::path_to_slug(logical_path)
}

/// Resolves the stable page ID a write of `new_content` to `logical_path` is recorded under:
/// the new content's frontmatter `id` when present, else the existing content's `id`, else the
/// deterministic NFC path slug. Shared by `MemoryStore::write_file_v2` and host-side run ledgers
/// so `.history/<pageId>.jsonl` and `.history/runs.jsonl` always agree on the key.
pub fn resolve_page_id(logical_path: &str, new_content: &str, existing: Option<&str>) -> String {
    if parse_frontmatter(new_content).id().is_some() {
        page_id_for_doc(logical_path, new_content)
    } else if let Some(prev) = existing {
        page_id_for_doc(logical_path, prev)
    } else {
        page_id_for_doc(logical_path, new_content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn normalize_lf_converts_crlf_and_cr() {
        assert_eq!(normalize_lf("a\r\nb\rc\n"), "a\nb\nc\n");
        assert_eq!(normalize_lf("plain\n"), "plain\n");
    }

    #[test]
    fn ulid_generation_and_validation() {
        let u1 = generate_ulid();
        let u2 = generate_ulid();
        assert_eq!(u1.len(), 26);
        assert!(is_valid_ulid(&u1));
        assert!(is_valid_ulid(&u2));
        assert_ne!(u1, u2);
        assert!(is_valid_ulid("01JE9X2K8M4P7Q9R1S3T5V7W9Y"));
        assert!(!is_valid_ulid("short"));
        assert!(!is_valid_ulid("81JE9X2K8M4P7Q9R1S3T5V7W9Y")); // > '7'
        assert!(!is_valid_ulid("01IE9X2K8M4P7Q9R1S3T5V7W9Y")); // 'I' invalid in Crockford
    }

    #[test]
    fn frontmatter_getters_and_ensure_ulid() {
        let raw = "# Body\r\n- item\r\n";
        let (with_fm, id) = ensure_frontmatter_ulid(
            raw,
            Some("project"),
            Some("GOAT 2"),
            Some("2026-12-02T08:00:00Z"),
        );
        assert!(is_valid_ulid(&id));
        assert!(!with_fm.contains('\r'));
        let fm = parse_frontmatter(&with_fm);
        assert_eq!(fm.id(), Some(id.as_str()));
        assert_eq!(fm.kind(), Some("project"));
        assert_eq!(fm.title(), Some("GOAT 2"));
        assert_eq!(fm.updated(), Some("2026-12-02T08:00:00Z"));
        assert_eq!(page_id_for_doc("projects/goat2.md", &with_fm), id);

        // Idempotent when valid ULID already exists
        let (again, id2) = ensure_frontmatter_ulid(&with_fm, Some("other"), None, None);
        assert_eq!(id2, id);
        assert_eq!(again, with_fm);

        // Inserts ULID into existing frontmatter missing `id`
        let existing_fm = "---\nprovenance: user\nobserved: 2026-12-01\n---\n# Title\n";
        let (patched, new_id) = ensure_frontmatter_ulid(existing_fm, Some("concept"), None, None);
        let pfm = parse_frontmatter(&patched);
        assert_eq!(pfm.id(), Some(new_id.as_str()));
        assert_eq!(pfm.provenance(), Some("user"));
        assert_eq!(pfm.observed(), Some("2026-12-01"));
        assert_eq!(pfm.kind(), Some("concept"));
        assert!(patched.contains("# Title\n"));

        // Fallback to path_to_slug when frontmatter id is missing or unsafe
        assert_eq!(
            page_id_for_doc("concepts/big-hist.md", "# No frontmatter\n"),
            "concepts__big-hist.md"
        );
        assert_eq!(
            page_id_for_doc("concepts/big-hist.md", "---\nid: bad/id\n---\nbody\n"),
            "concepts__big-hist.md"
        );
    }

    #[test]
    fn has_git_dir_detects_directory_or_file() {
        let dir = TempDir::new().unwrap();
        assert!(!has_git_dir(dir.path()));
        fs::create_dir(dir.path().join(".git")).unwrap();
        assert!(has_git_dir(dir.path()));
    }
}
