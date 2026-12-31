//! Path normalization, GOAT data-folder classification, and uninspectable-archive extension
//! denylist for `outbound_upload_guard`.
//!
//! Security invariants:
//! - Resolves `..` segments lexically (in addition to `std::fs::canonicalize` on disk) so
//!   traversal segments inside paths or archive member names (`.goat2/x/../pen/identity.json`)
//!   cannot break parent-child adjacency checks.
//! - Strips Windows device prefixes (`\\?\`, `\\.\`) and path-leading drive prefixes (`C:`)
//!   before NTFS alternate-data-stream (`:stream`) normalization so drive-relative paths like
//!   `C:.env` fail closed without mangling interior colons on Unix.
//! - Protects GOAT data-folder secret stores (`pen/`, `mesh/`, `provider-homes/`, `claude-home/`,
//!   `forge-credentials/`, `mcp-keys/`, `owh-secrets/`, `client-tokens.json`, `cache/mcp-lazy/key`,
//!   etc.) across both default `.goat2*` roots and custom `--data-dir` / `GOAT2_DATA_DIR` roots
//!   while preserving managed worktrees (`<data_dir>/worktrees/**`) and benign user repositories
//!   containing `pen/` or `mesh/` folders.

use std::path::{Component, Path, PathBuf};

use crate::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, OutboundUploadViolation,
};

const SENSITIVE_DIRS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".docker",
    ".azure",
    ".password-store",
    ".1password",
    "keychains",
    "keyrings",
    ".vault-token",
];

/// Unambiguously GOAT-specific secret/auth directories blocked even under custom `<data_dir>`
/// names and partial archives (without requiring root marker files), while still allowing benign
/// repository files inside managed worktree checkouts (`<data_dir>/worktrees/<proj>/<wt>/...`).
const GOAT_SPECIFIC_DIRS: &[&str] = &[
    "pen",
    "mesh",
    "provider-homes",
    "claude-home",
    "forge-credentials",
    "mcp-keys",
    "owh-secrets",
    "secret-files",
    "mcp-lazy",
];

const SENSITIVE_CONFIG_SUBDIRS: &[&str] = &[
    "gh", "gcloud", "op", "stripe", "hub", "netlify", "vercel", "sops", "age",
];

const SENSITIVE_EXACT_FILENAMES: &[&str] = &[
    ".netrc",
    "_netrc",
    ".git-credentials",
    ".npmrc",
    ".pypirc",
    ".vault-token",
    "credentials",
    "credentials.toml",
    "mcp-oauth.sealed",
    "mcp-oauth-seal-key.bin",
    "mcp-oauth-index.bin",
    "cookies",
    "login data",
    "login data for account",
    "local state",
    "logins.json",
    "key4.db",
    "key3.db",
    "cookies.sqlite",
    // Unambiguously GOAT-specific auth/key files (blocked regardless of custom data_dir name).
    "client-tokens.json",
    "client-tokens.lock",
    "provider-secrets.json",
    "provider-secrets.json.wal",
    "secret-providers.json",
    "managed-secrets.json",
    "vault-audit.jsonl",
    "vault-audit.1.jsonl",
    "vault-state.json",
    "push-seal.json",
    "push-seal.used",
    "push-relay.json",
    "peer-request-key-salt",
    "secret-burn.current",
    "mcp-keys.sqlite",
    "mcp-keys.sqlite-wal",
    "mcp-keys.sqlite-shm",
    "mcp-keys.refused",
    "mcp-events.jsonl",
    "agent-surface-operation-key",
    "oauth_creds.json",
    ".credentials.json",
];

const SENSITIVE_EXTENSIONS: &[&str] = &[
    "pem",
    "key",
    "p12",
    "pfx",
    "jks",
    "keystore",
    "kdbx",
    "ppk",
    "keychain",
    "keychain-db",
    "agekey",
    "sealed",
];

/// Extensions of compressed/archive formats that `outbound_upload_guard` cannot safely decompress
/// and inspect; uploads carrying these extensions fail closed.
const UNINSPECTABLE_COMPRESSED_EXTENSIONS: &[&str] = &[
    "bz2", "tbz", "tbz2", "xz", "txz", "zst", "zstd", "tzst", "7z", "lz4", "rar", "lz", "lzma",
    "tlz", "br",
];

const SENSITIVE_PREFIXES: &[&str] = &[
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_xmss",
    "mcp-oauth-record-",
];

const ENV_TEMPLATE_ALLOWLIST: &[&str] = &[".env.example", ".env.sample", ".env.template"];

/// Known default GOAT data-folder basenames.
const GOAT_DATA_DIR_NAMES: &[&str] = &[".goat2", ".goat2-dev", ".goat2-release", ".goat"];

/// Immediate children of a GOAT data folder (`<data_dir>/<child>`) that hold secrets, keys,
/// tokens, or auth stores. Managed worktrees (`worktrees/`) and user artifacts are intentionally
/// omitted so normal agent workflows remain unblocked.
const GOAT_DATA_DIR_SENSITIVE_CHILDREN: &[&str] = &[
    "secrets",
    "secret-files",
    "auth",
    "tokens",
    "keys",
    "state",
    "providers",
    "audit",
    "pen",
    "mesh",
    "provider-homes",
    "claude-home",
    "forge-credentials",
    "mcp-keys",
    "owh-secrets",
    "chrome-bridge",
    "cloud",
    "run",
    "host.json",
    "client-tokens.json",
    "client-tokens.lock",
    "provider-secrets.json",
    "provider-secrets.json.wal",
    "bot-api.json",
    "managed-secrets.json",
    "vault-audit.jsonl",
    "vault-audit.1.jsonl",
    "secret-providers.json",
    "vault-state.json",
    "secret-burn.current",
    "push-seal.json",
    "push-seal.used",
    "push-relay.json",
    "peer-request-key-salt",
    "github-app.json",
    "service.env",
    "remote_mcp.json",
    "release-keyring.json",
    "mcp-keys.sqlite",
    "mcp-keys.sqlite-wal",
    "mcp-keys.sqlite-shm",
    "mcp-keys.refused",
    "phones.json",
    "gateway.sqlite",
    "gateway.sqlite-wal",
    "gateway.sqlite-shm",
    "statev2.sqlite",
    "statev2.sqlite-wal",
    "statev2.sqlite-shm",
];

fn normalize_segment_raw(raw: &str) -> String {
    raw.trim_end_matches(['.', ' ']).to_ascii_lowercase()
}

fn normalize_segment(raw: &str) -> String {
    let without_stream = raw.split(':').next().unwrap_or("");
    normalize_segment_raw(without_stream)
}

/// Strips a leading Windows device prefix (`\\?\`, `\\.\`) and/or a leading Windows drive prefix
/// (`C:`, including drive-relative forms like `C:.env`) only at the start of the raw path string.
fn strip_leading_windows_prefix(raw: &str) -> &str {
    let s = raw
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| raw.strip_prefix(r"\\?\"))
        .or_else(|| raw.strip_prefix(r"\\.\"))
        .unwrap_or(raw);
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        &s[2..]
    } else {
        s
    }
}

pub(crate) fn normalized_segments(path: &Path) -> Vec<String> {
    let raw_cow = path.to_string_lossy();
    let raw = strip_leading_windows_prefix(raw_cow.as_ref());
    let mut out = Vec::new();
    for part in raw.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            out.pop();
            continue;
        }
        let norm = normalize_segment(part);
        if !norm.is_empty() {
            out.push(norm);
        }
    }
    if out.is_empty() {
        for c in path.components() {
            match c {
                Component::ParentDir => {
                    out.pop();
                }
                Component::Normal(s) => {
                    let norm = normalize_segment(&s.to_string_lossy());
                    if !norm.is_empty() {
                        out.push(norm);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

fn filename_has_uninspectable_compressed_ext(filename: &str) -> bool {
    if let Some((_, ext)) = filename.rsplit_once('.')
        && UNINSPECTABLE_COMPRESSED_EXTENSIONS.contains(&ext)
    {
        return true;
    }
    false
}

/// Returns `true` when the normalized final segment carries an uninspectable compressed archive
/// extension (`.bz2`, `.xz`, `.zst`, `.7z`, `.lz4`, `.rar`, `.lz`, `.lzma`, `.br`, etc.).
pub(crate) fn is_uninspectable_compressed_segments(segments: &[String]) -> bool {
    segments
        .last()
        .is_some_and(|name| filename_has_uninspectable_compressed_ext(name))
}

fn is_sensitive_filename(filename: &str) -> bool {
    if ENV_TEMPLATE_ALLOWLIST.contains(&filename) {
        return false;
    }
    if filename == ".env" || filename.starts_with(".env.") {
        return true;
    }
    if SENSITIVE_EXACT_FILENAMES.contains(&filename) {
        return true;
    }
    if SENSITIVE_PREFIXES
        .iter()
        .any(|prefix| filename.starts_with(prefix))
    {
        return true;
    }
    if let Some((_, ext)) = filename.rsplit_once('.')
        && SENSITIVE_EXTENSIONS.contains(&ext)
    {
        return true;
    }
    false
}

pub(crate) fn is_sensitive_goat_relative(rel: &[String]) -> bool {
    let Some(first) = rel.first() else {
        return false;
    };
    if GOAT_DATA_DIR_SENSITIVE_CHILDREN.contains(&first.as_str()) {
        return true;
    }
    matches!(
        rel,
        [a, b, c, ..]
            if a == "cache"
                && b == "mcp-lazy"
                && matches!(c.as_str(), "key" | "mcp-events.jsonl")
    )
}

/// Returns the index where a GOAT-managed worktree checkout begins (`<data_dir>/worktrees/<proj>/<wt>/...`),
/// so benign repository files inside managed worktrees (e.g. `fixtures/pen/identity.json` or
/// `docs/provider-homes/readme.md`) are not falsely path-blocked by GOAT-data-dir-only subdir rules
/// while still undergoing universal secret-path checks and full content scanning.
fn managed_worktree_checkout_start(
    segments: &[String],
    custom_roots: &[Vec<String>],
) -> Option<usize> {
    for idx in 0..segments.len() {
        if segments[idx] == "worktrees" && idx + 3 < segments.len() {
            let under_known_root = idx == 0
                || GOAT_DATA_DIR_NAMES.contains(&segments[idx - 1].as_str())
                || custom_roots
                    .iter()
                    .any(|root| !root.is_empty() && segments[..idx] == root[..]);
            if under_known_root {
                return Some(idx + 3);
            }
        }
    }
    None
}

/// Indexed set of GOAT data-folder root prefixes detected inside an archive, supporting
/// O(distinct_root_lengths) lookups per member (bounded by `MAX_ARCHIVE_ROOT_MARKER_DEPTH`)
/// so many-marker archives never degrade to quadratic comparisons.
pub(crate) struct ArchiveGoatRoots {
    roots: std::collections::HashSet<Vec<String>>,
    lengths: Vec<usize>,
}

impl ArchiveGoatRoots {
    pub(crate) fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }
}

/// Checks whether normalized segments lie under a configured `GOAT2_DATA_DIR`/`GOAT2_HOME` root
/// (applies to both disk paths and archive member paths carrying an absolute or configured root).
fn is_under_configured_goat_data_dir_segments(
    segments: &[String],
    custom_roots: &[Vec<String>],
) -> bool {
    for root_segs in custom_roots {
        if !root_segs.is_empty()
            && segments.len() > root_segs.len()
            && segments[..root_segs.len()] == root_segs[..]
            && is_sensitive_goat_relative(&segments[root_segs.len()..])
        {
            return true;
        }
    }
    false
}

/// Maximum number of path segments considered per archive member when indexing GOAT data-root
/// markers (guards against pathological deeply nested ZIP/TAR member names).
const MAX_ARCHIVE_ROOT_MARKER_DEPTH: usize = 64;

/// Detects GOAT data-folder root prefixes present inside an archive member list in linear
/// O(M * depth_cap) time and O(M) memory using hash-indexed parent lookups:
/// never performs quadratic prefix cloning or quadratic `members x markers` loops.
pub(crate) fn detect_archive_goat_data_roots(member_segments: &[Vec<String>]) -> ArchiveGoatRoots {
    use std::collections::{BTreeSet, HashMap, HashSet};

    // Bitflags per candidate root prefix:
    // bit 0 = store.lock, bit 1 = generation, bit 2 = host.json, bit 3 = sensitive store child
    let mut flags_by_prefix: HashMap<&[String], u8> = HashMap::new();
    let mut host_prefix_lens: BTreeSet<usize> = BTreeSet::new();

    for segs in member_segments {
        if segs.is_empty() || segs.len() > MAX_ARCHIVE_ROOT_MARKER_DEPTH {
            continue;
        }
        let Some(last) = segs.last() else {
            continue;
        };
        let bit = match last.as_str() {
            "store.lock" => 0b0001,
            "generation" => 0b0010,
            "host.json" => 0b0100,
            _ => continue,
        };
        let parent = &segs[..segs.len() - 1];
        let entry = flags_by_prefix.entry(parent).or_insert(0);
        *entry |= bit;
        if bit == 0b0100 {
            host_prefix_lens.insert(parent.len());
        }
    }

    if flags_by_prefix.is_empty() {
        return ArchiveGoatRoots {
            roots: HashSet::new(),
            lengths: Vec::new(),
        };
    }

    if !host_prefix_lens.is_empty() {
        let lens: Vec<usize> = host_prefix_lens.into_iter().collect();
        for segs in member_segments {
            for &prefix_len in &lens {
                if segs.len() <= prefix_len {
                    break;
                }
                if matches!(
                    segs[prefix_len].as_str(),
                    "pen" | "mesh" | "secrets" | "client-tokens.json"
                ) && let Some(entry) = flags_by_prefix.get_mut(&segs[..prefix_len])
                    && (*entry & 0b0100) != 0
                {
                    *entry |= 0b1000;
                }
            }
        }
    }

    let mut roots = HashSet::new();
    let mut lengths_set = BTreeSet::new();
    for (prefix, flags) in flags_by_prefix {
        let has_store_markers = (flags & 0b0011) == 0b0011;
        let has_host_markers = (flags & 0b1100) == 0b1100;
        if has_store_markers || has_host_markers {
            lengths_set.insert(prefix.len());
            roots.insert(prefix.to_vec());
        }
    }
    ArchiveGoatRoots {
        roots,
        lengths: lengths_set.into_iter().collect(),
    }
}

pub(crate) fn is_sensitive_under_archive_roots(
    segments: &[String],
    archive_roots: &ArchiveGoatRoots,
) -> bool {
    for &root_len in &archive_roots.lengths {
        if segments.len() <= root_len {
            break;
        }
        if is_sensitive_goat_relative(&segments[root_len..])
            && archive_roots.roots.contains(&segments[..root_len])
        {
            return true;
        }
    }
    false
}

pub(crate) fn is_sensitive_segments(segments: &[String]) -> bool {
    is_sensitive_segments_with_roots(segments, &[])
}

fn is_sensitive_segments_with_roots(
    segments: &[String],
    extra_custom_roots: &[Vec<String>],
) -> bool {
    if segments.is_empty() {
        return false;
    }

    let mut custom_roots: Vec<Vec<String>> = configured_goat_data_dirs()
        .into_iter()
        .map(|p| normalized_segments(&p))
        .filter(|s| !s.is_empty())
        .collect();
    custom_roots.extend(extra_custom_roots.iter().cloned());

    let wt_start = managed_worktree_checkout_start(segments, &custom_roots);

    // Check global universal sensitive directory segments.
    for seg in segments {
        if SENSITIVE_DIRS.contains(&seg.as_str()) {
            return true;
        }
    }

    // Check GOAT-specific directory segments (exempted strictly inside managed worktree checkouts,
    // where real Pen/credential contents remain enforced by content scanning).
    for (idx, seg) in segments.iter().enumerate() {
        if wt_start.is_none_or(|start| idx < start) && GOAT_SPECIFIC_DIRS.contains(&seg.as_str()) {
            return true;
        }
    }

    // Check configured custom GOAT2_DATA_DIR / GOAT2_HOME roots.
    if is_under_configured_goat_data_dir_segments(segments, &custom_roots) {
        return true;
    }

    let Some(filename) = segments.last() else {
        return false;
    };

    // Check 2-segment anchored rules.
    for idx in 0..segments.len().saturating_sub(1) {
        let a = segments[idx].as_str();
        let b = segments[idx + 1].as_str();

        // `.config/<tool>` or `appdata/.../<tool>`
        if matches!(a, ".config" | "roaming" | "local") && SENSITIVE_CONFIG_SUBDIRS.contains(&b) {
            return true;
        }
        // GOAT data folder immediate children (`<dataDir>/pen/*`, `<dataDir>/mesh/*`,
        // `<dataDir>/secrets/*`, `<dataDir>/client-tokens.json`, `<dataDir>/cache/mcp-lazy/key`).
        if GOAT_DATA_DIR_NAMES.contains(&a) && is_sensitive_goat_relative(&segments[idx + 1..]) {
            return true;
        }
        // Coding CLI credential files.
        if (a == ".codex" && b == "auth.json")
            || (a == ".claude" && b == ".credentials.json")
            || (a == ".gemini" && b == "oauth_creds.json")
            || (a == "opencode" && b == "auth.json")
            || (a == "secrets" && b.ends_with(".bin"))
        {
            return true;
        }
    }

    is_sensitive_filename(filename)
}

/// Checks raw filename colon edge cases like `backup:prod.pem` where NTFS ADS stripping drops the
/// suffix after `:`.
fn has_sensitive_raw_colon_filename(path: &Path) -> bool {
    let raw_cow = path.to_string_lossy();
    let raw = strip_leading_windows_prefix(raw_cow.as_ref());
    let Some(last) = raw
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty() && *part != "." && *part != "..")
    else {
        return false;
    };
    if !last.contains(':') {
        return false;
    }
    let norm_full = normalize_segment_raw(last);
    is_sensitive_filename(&norm_full) || filename_has_uninspectable_compressed_ext(&norm_full)
}

fn dir_looks_like_goat_data_dir(dir: &Path) -> bool {
    let has_file =
        |name: &str| std::fs::symlink_metadata(dir.join(name)).is_ok_and(|meta| meta.is_file());
    let has_dir =
        |name: &str| std::fs::symlink_metadata(dir.join(name)).is_ok_and(|meta| meta.is_dir());
    if has_file("store.lock") && has_file("generation") {
        return true;
    }
    has_file("host.json") && (has_dir("pen") || has_dir("mesh") || has_dir("secrets"))
}

fn configured_goat_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for key in ["GOAT2_DATA_DIR", "GOAT2_HOME"] {
        if let Some(val) = std::env::var_os(key)
            && !val.is_empty()
        {
            let p = PathBuf::from(val);
            if let Ok(canon) = std::fs::canonicalize(&p) {
                dirs.push(canon);
            }
            dirs.push(p);
        }
    }
    dirs
}

/// Returns any on-disk ancestor directories of `candidate` that carry GOAT data-folder markers.
fn disk_goat_data_dir_ancestors(candidate: &Path) -> Vec<Vec<String>> {
    let mut roots = Vec::new();
    let mut ancestor = candidate.parent();
    while let Some(dir) = ancestor {
        if dir_looks_like_goat_data_dir(dir) {
            let segs = normalized_segments(dir);
            if !segs.is_empty() {
                roots.push(segs);
            }
        }
        ancestor = dir.parent();
    }
    roots
}

/// Checks whether `candidate` lies inside a custom GOAT data directory (configured via
/// `GOAT2_DATA_DIR`/`GOAT2_HOME` or identified on disk by GOAT data-folder markers) under a
/// sensitive immediate child (never blocking `worktrees/**`).
fn is_under_custom_goat_data_dir(candidate: &Path) -> bool {
    for root in configured_goat_data_dirs() {
        if let Ok(rel) = candidate.strip_prefix(&root) {
            let rel_segs = normalized_segments(rel);
            if is_sensitive_goat_relative(&rel_segs) {
                return true;
            }
        }
    }
    let mut ancestor = candidate.parent();
    while let Some(dir) = ancestor {
        if dir_looks_like_goat_data_dir(dir)
            && let Ok(rel) = candidate.strip_prefix(dir)
        {
            let rel_segs = normalized_segments(rel);
            if is_sensitive_goat_relative(&rel_segs) {
                return true;
            }
        }
        ancestor = dir.parent();
    }
    false
}

fn unsupported_compressed_extension_violation() -> OutboundUploadViolation {
    OutboundUploadViolation {
        code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
        kind: OutboundUploadFindingKind::SensitivePath,
        pattern: Some("unsupported_compressed_archive".to_owned()),
        location: None,
        message: "Outbound upload blocked: compressed archive format cannot be safely inspected (`unsupported_compressed_archive`)."
            .to_owned(),
    }
}

/// Check whether `path` (lexically and, when existing, after symlink canonicalization) names a
/// sensitive credential/key file, custom GOAT data-folder store, or uninspectable compressed archive.
pub fn check_outbound_upload_path(path: &Path) -> Result<(), OutboundUploadViolation> {
    let lex_segments = normalized_segments(path);
    let lex_disk_roots = disk_goat_data_dir_ancestors(path);
    if is_sensitive_segments_with_roots(&lex_segments, &lex_disk_roots)
        || is_under_custom_goat_data_dir(path)
    {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::SensitivePath,
            pattern: Some("sensitive_path".to_owned()),
            location: None,
            message:
                "Outbound upload blocked: file path matches a protected secret or credential location (`sensitive_path`)."
                    .to_owned(),
        });
    }
    if is_uninspectable_compressed_segments(&lex_segments) {
        return Err(unsupported_compressed_extension_violation());
    }
    if has_sensitive_raw_colon_filename(path) {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::SensitivePath,
            pattern: Some("sensitive_path".to_owned()),
            location: None,
            message:
                "Outbound upload blocked: file path matches a protected secret or credential location (`sensitive_path`)."
                    .to_owned(),
        });
    }
    if let Ok(canonical) = std::fs::canonicalize(path) {
        let canon_segments = normalized_segments(&canonical);
        let canon_disk_roots = disk_goat_data_dir_ancestors(&canonical);
        if is_sensitive_segments_with_roots(&canon_segments, &canon_disk_roots)
            || is_under_custom_goat_data_dir(&canonical)
        {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::SensitivePath,
                pattern: Some("sensitive_path".to_owned()),
                location: None,
                message:
                    "Outbound upload blocked: resolved file target matches a protected secret or credential location (`sensitive_path`)."
                        .to_owned(),
            });
        }
        if is_uninspectable_compressed_segments(&canon_segments) {
            return Err(unsupported_compressed_extension_violation());
        }
    }
    Ok(())
}

/// Check an outbound filename (without filesystem lookup) against the sensitive-path and
/// uninspectable-compressed-archive denylists.
pub fn check_outbound_upload_filename(filename: &str) -> Result<(), OutboundUploadViolation> {
    let path = Path::new(filename);
    let segments = normalized_segments(path);
    if is_sensitive_segments(&segments) {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::SensitivePath,
            pattern: Some("sensitive_path".to_owned()),
            location: None,
            message:
                "Outbound upload blocked: filename matches a protected secret or credential file (`sensitive_path`)."
                    .to_owned(),
        });
    }
    if is_uninspectable_compressed_segments(&segments) {
        return Err(unsupported_compressed_extension_violation());
    }
    if has_sensitive_raw_colon_filename(path) {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::SensitivePath,
            pattern: Some("sensitive_path".to_owned()),
            location: None,
            message:
                "Outbound upload blocked: filename matches a protected secret or credential file (`sensitive_path`)."
                    .to_owned(),
        });
    }
    Ok(())
}
