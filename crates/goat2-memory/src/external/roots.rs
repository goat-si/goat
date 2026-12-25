//! The registry of external folders, the checks on a folder root, and the verified read of one file.

use super::*;

/// One registered folder (canonical absolute path).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalSource {
    pub id: String,
    pub path: String,
    pub label: String,
    pub added_at: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct RegistryFile {
    version: u32,
    #[serde(default)]
    sources: Vec<ExternalSource>,
}

/// Reads the registry; a missing file is empty, a corrupt one is an error (never silently empty).
pub fn load_registry(memory_root: &Path) -> Result<Vec<ExternalSource>, ExternalError> {
    let Some(raw) = safe_read_to_string(memory_root, Path::new(REGISTRY_REL_PATH))? else {
        return Ok(Vec::new());
    };
    let parsed: RegistryFile = serde_json::from_str(&raw)
        .map_err(|e| ExternalError::new("external_registry_corrupt", e.to_string()))?;
    Ok(parsed.sources)
}

/// Writes the registry atomically.
pub fn save_registry(memory_root: &Path, sources: &[ExternalSource]) -> Result<(), ExternalError> {
    let body = serde_json::to_vec_pretty(&RegistryFile {
        version: 1,
        sources: sources.to_vec(),
    })
    .map_err(|e| ExternalError::new("external_index_error", e.to_string()))?;
    atomic_write(memory_root, Path::new(REGISTRY_REL_PATH), &body)?;
    Ok(())
}

/// Machine facts root validation needs.
#[derive(Debug, Clone, Default)]
pub struct RootPolicy {
    /// The person's home folder (refused as a root itself).
    pub home: Option<PathBuf>,
    /// GOAT data folders (refused when equal, an ancestor or a descendant).
    pub data_dirs: Vec<PathBuf>,
}

#[cfg(target_os = "macos")]
const SYSTEM_PREFIXES: &[&str] = &[
    "/System",
    "/Library",
    "/usr",
    "/bin",
    "/sbin",
    "/etc",
    "/dev",
    "/cores",
    "/private/etc",
    "/private/var",
    "/var",
    "/opt/homebrew",
];
#[cfg(target_os = "macos")]
const SYSTEM_EXCEPTIONS: &[&str] = &["/private/var/folders", "/private/tmp"];
#[cfg(not(target_os = "macos"))]
const SYSTEM_PREFIXES: &[&str] = &[
    "/etc", "/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/libx32", "/boot", "/dev",
    "/proc", "/sys", "/run", "/root", "/var", "/snap", "/srv", "/private", "/System", "/Library",
];
#[cfg(not(target_os = "macos"))]
const SYSTEM_EXCEPTIONS: &[&str] = &[];

/// Component sequences refused anywhere in a path (credential stores, app data, mail).
const DENIED_SEQUENCES: &[&[&str]] = &[
    &["Library", "Keychains"],
    &["Library", "Application Support"],
    &["Library", "Containers"],
    &["Library", "Group Containers"],
    &["Library", "Cookies"],
    &["Library", "Mail"],
    &["Library", "Messages"],
    &["Library", "Accounts"],
    &["AppData"],
];

/// Why a canonical path is refused, or `None` when allowed. Applied to the root and to every
/// folder and file during the walk.
pub fn denied_reason(canonical: &Path) -> Option<&'static str> {
    let in_exception = SYSTEM_EXCEPTIONS.iter().any(|e| canonical.starts_with(e));
    if !in_exception && SYSTEM_PREFIXES.iter().any(|p| canonical.starts_with(p)) {
        return Some("system folder");
    }
    let parts: Vec<String> = canonical
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.iter().any(|p| p.starts_with('.')) {
        return Some("hidden folder");
    }
    for seq in DENIED_SEQUENCES {
        if parts
            .windows(seq.len())
            .any(|w| w.iter().zip(seq.iter()).all(|(a, b)| a == b))
        {
            return Some("credential or app data folder");
        }
    }
    None
}

fn canonical_or_self(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

/// Validates a person-chosen folder and returns its canonical path. Fail-closed.
pub fn validate_root(
    raw: &str,
    policy: &RootPolicy,
    existing: &[ExternalSource],
) -> Result<PathBuf, ExternalError> {
    if !external_sources_supported() {
        return Err(unsupported());
    }
    let given = Path::new(raw.trim());
    if raw.trim().is_empty() || !given.is_absolute() {
        return Err(ExternalError::new(
            "external_source_not_absolute",
            "choose an absolute folder path",
        ));
    }
    let meta = fs::symlink_metadata(given).map_err(|_| {
        ExternalError::new("external_source_not_found", "the folder does not exist")
    })?;
    if meta.file_type().is_symlink() {
        return Err(ExternalError::new(
            "external_source_symlink",
            "the folder is a symlink; choose the real folder",
        ));
    }
    if !meta.is_dir() {
        return Err(ExternalError::new(
            "external_source_not_directory",
            "the path is not a folder",
        ));
    }
    let canonical = fs::canonicalize(given)?;
    if canonical.parent().is_none() {
        return Err(ExternalError::new(
            "external_source_denied",
            "the filesystem root cannot be a source",
        ));
    }
    if let Some(home) = policy.home.as_deref()
        && canonical == canonical_or_self(home)
    {
        return Err(ExternalError::new(
            "external_source_home",
            "the home folder itself cannot be a source; choose a folder inside it",
        ));
    }
    if let Some(reason) = denied_reason(&canonical) {
        return Err(ExternalError::new(
            "external_source_denied",
            format!("refused: {reason}"),
        ));
    }
    for data in &policy.data_dirs {
        let data = canonical_or_self(data);
        if canonical.starts_with(&data) || data.starts_with(&canonical) {
            return Err(ExternalError::new(
                "external_source_overlaps_data",
                "the folder overlaps GOAT's own data folder",
            ));
        }
    }
    for src in existing {
        let other = Path::new(&src.path);
        if canonical.starts_with(other) || other.starts_with(&canonical) {
            return Err(ExternalError::new(
                "external_source_duplicate",
                "the folder is already a source or overlaps one",
            ));
        }
    }
    if existing.len() >= EXTERNAL_MAX_SOURCES {
        return Err(ExternalError::new(
            "external_source_limit",
            format!("at most {EXTERNAL_MAX_SOURCES} external folders"),
        ));
    }
    Ok(canonical)
}

/// Label for a folder: the given one, else the folder name; control characters and markup removed.
pub fn clean_label(label: Option<&str>, canonical: &Path) -> String {
    let fallback = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Folder".to_owned());
    let raw = label
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .unwrap_or(&fallback);
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '<' | '>' | '[' | ']' | '`'))
        .take(LABEL_MAX_CHARS)
        .collect();
    let cleaned = cleaned.trim().to_owned();
    if cleaned.is_empty() {
        "Folder".to_owned()
    } else {
        cleaned
    }
}

/// New source id `src-<12 hex>`.
pub fn new_source_id() -> String {
    let hex = uuid::Uuid::new_v4().simple().to_string();
    format!("src-{}", &hex[..12])
}

/// Splits `external/<sourceId>/<relPath>`; refuses traversal, hidden and empty segments.
pub fn parse_external_path(path: &str) -> Option<(String, String)> {
    let rest = path.strip_prefix(EXTERNAL_PATH_PREFIX)?;
    let (id, rel) = rest.split_once('/')?;
    if validate_slug(id, path).is_err()
        || rel.is_empty()
        || rel.contains('\\')
        || rel.contains('\0')
    {
        return None;
    }
    if rel
        .split('/')
        .any(|seg| seg.is_empty() || seg == "." || seg == ".." || seg.starts_with('.'))
    {
        return None;
    }
    Some((id.to_owned(), rel.to_owned()))
}

/// Logical path of an external file.
pub fn external_logical_path(source_id: &str, rel: &str) -> String {
    format!("{EXTERNAL_PATH_PREFIX}{source_id}/{rel}")
}

/// Reads one file only if the open handle passes the identity check: a regular file within
/// `max_bytes`, whose path re-resolves under `root` and passes [denied_reason], and (Unix) is the very
/// file the handle refers to. `Ok(None)` means "skip this file".
pub fn read_verified_file(
    root: &Path,
    abs: &Path,
    max_bytes: u64,
) -> Result<Option<Vec<u8>>, ExternalError> {
    read_verified_file_with_hook(root, abs, max_bytes, || {})
}

pub(crate) fn read_verified_file_with_hook(
    root: &Path,
    abs: &Path,
    max_bytes: u64,
    after_open: impl FnOnce(),
) -> Result<Option<Vec<u8>>, ExternalError> {
    if !external_sources_supported() {
        return Err(unsupported());
    }
    let Ok(file) = fs::File::open(abs) else {
        return Ok(None);
    };
    after_open();
    let handle_meta = file.metadata()?;
    if !handle_meta.is_file() || handle_meta.len() > max_bytes {
        return Ok(None);
    }
    let Ok(resolved) = fs::canonicalize(abs) else {
        return Ok(None);
    };
    if !resolved.starts_with(root) || denied_reason(&resolved).is_some() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(path_meta) = fs::metadata(&resolved) else {
            return Ok(None);
        };
        if path_meta.dev() != handle_meta.dev() || path_meta.ino() != handle_meta.ino() {
            return Ok(None);
        }
    }
    let mut buf = Vec::with_capacity(handle_meta.len() as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf)?;
    if buf.len() as u64 > max_bytes {
        return Ok(None);
    }
    Ok(Some(buf))
}
