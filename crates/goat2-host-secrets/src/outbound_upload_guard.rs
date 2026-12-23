//! Outbound upload secret/key exfiltration guard (PRD Part 9).
//!
//! Blocks accidental exfiltration of private keys, credential files, registered live secrets,
//! and secret tokens across outbound upload surfaces (Slack, Discord, Telegram, MCP attachments).
//!
//! Security invariants:
//! - Checks both lexical and canonicalized (`std::fs::canonicalize`) file paths so symlinks
//!   pointing to credential stores (`/tmp/report.txt -> ~/.ssh/id_rsa`) and Windows case/separator
//!   variants (`\.AWS\Credentials`, trailing dots/spaces, NTFS `:stream` suffixes) fail closed.
//! - Exempts template filenames (`.env.example`, `.env.sample`, `.env.template`) from path-only
//!   blocks while STILL scanning their contents for real secrets.
//! - Scans the entire payload in bounded overlapping chunks using UTF-8-lossy decoding + raw byte
//!   private-key markers so binary prefixes (`0xFF`) or secrets appended late in large files
//!   cannot evade detection.
//! - Never uses `redact_diagnostic` (so git SHAs / SHA-256 hashes never trigger false positives)
//!   and neutralizes benign numeric JSON counter keys (`tokenCount`, `maxTokens`, etc.).
//! - Never echoes matched secret values in error messages or logs.

use std::borrow::Cow;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path};
use std::sync::LazyLock;

use goat2_secret_redaction::SecretMatchScope;
use regex::Regex;

use crate::outbound_upload_archive::{
    MAX_ARCHIVE_MEMBER_BYTES, inspect_payload_bytes, try_inspect_zip,
};
use crate::outbound_upload_binary::{has_compiled_binary_magic, has_zip_magic};
use crate::outbound_upload_zip_meta::tail_has_eocd;

/// Stable non-retryable error code emitted when an outbound upload is blocked for secret content.
pub const ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED: &str = "outbound_upload_secret_blocked";

/// Chunk size for streaming/chunked inspection (256 KiB).
const SCAN_CHUNK_BYTES: usize = 256 * 1024;
/// Overlap between consecutive chunks so secrets straddling chunk boundaries are still caught.
const SCAN_OVERLAP_BYTES: usize = 1024;

/// Classification of the secret/exfiltration finding (safe for logs; never contains secret bytes).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboundUploadFindingKind {
    SensitivePath,
    PrivateKeyMaterial,
    LiveSecretDetected,
    CredentialPatternDetected,
}

impl OutboundUploadFindingKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SensitivePath => "sensitive_path",
            Self::PrivateKeyMaterial => "private_key_material",
            Self::LiveSecretDetected => "live_secret_detected",
            Self::CredentialPatternDetected => "credential_pattern_detected",
        }
    }
}

/// Safe, value-free location where an outbound upload secret finding matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundUploadLocation {
    /// Archive member path when matched inside an archive (e.g. `assets/config.txt` or
    /// `libs/inner.jar!config.properties`).
    pub archive_member: Option<String>,
    /// 0-based byte offset in the payload (or archive member).
    pub byte_offset: Option<u64>,
    /// 1-based line number for text payloads.
    pub line: Option<u64>,
}

/// Structured fail-closed refusal returned by `outbound_upload_guard`.
///
/// Security invariant: `message`, `pattern`, and `location` never quote matched secret bytes or
/// raw file content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundUploadViolation {
    pub code: &'static str,
    pub kind: OutboundUploadFindingKind,
    /// Stable name of the rule or pattern that triggered the refusal (never the matched value).
    pub pattern: Option<String>,
    /// Where in the payload or archive the match occurred.
    pub location: Option<Box<OutboundUploadLocation>>,
    pub message: String,
}

impl std::fmt::Display for OutboundUploadViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for OutboundUploadViolation {}

/// Raw ASCII byte markers identifying private key material even inside binary/mixed blobs, paired
/// with safe pattern labels that never echo raw header strings.
const PRIVATE_KEY_MARKERS: &[(&str, &[u8])] = &[
    ("pem_private_key", b"-----BEGIN RSA PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN OPENSSH PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN EC PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN DSA PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN ENCRYPTED PRIVATE KEY-----"),
    ("pem_private_key", b"-----BEGIN PGP PRIVATE KEY BLOCK-----"),
    ("putty_private_key", b"PuTTY-User-Key-File-"),
    ("age_secret_key", b"AGE-SECRET-KEY-1"),
];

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

const SENSITIVE_PREFIXES: &[&str] = &[
    "id_rsa",
    "id_dsa",
    "id_ecdsa",
    "id_ed25519",
    "id_xmss",
    "mcp-oauth-record-",
];

const ENV_TEMPLATE_ALLOWLIST: &[&str] = &[".env.example", ".env.sample", ".env.template"];

/// Benign numeric-only JSON metadata fields whose keys contain `token`/`auth`/`session`/`cookie`
/// (e.g. `{"tokenCount": 42, "maxTokens": 8192, "usedTokens": 1234, "sessionId": 99}`) that would
/// otherwise trip `json-secret-pair`. String values and `otp`/`cvc`/`cvv`/`secret` keys are never
/// exempted.
static BENIGN_NUMERIC_JSON_METADATA: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)"(?:(?:[A-Za-z0-9_-]*(?:max|min|used|input|output|prompt|completion|cached|total|remaining|context|budget)[-_]?tokens?)|(?:[A-Za-z0-9_-]*(?:token|auth|session|cookie)[A-Za-z0-9_-]*(?:count|counts|limit|budget|usage|size|bytes|index|version|ms|at|ttl|window|len|length|id)))"\s*:\s*-?[0-9]+(?:\.[0-9]+)?"#,
    )
    .ok()
});

fn normalize_segment(raw: &str) -> String {
    let without_stream = raw.split(':').next().unwrap_or("");
    without_stream
        .trim_end_matches(['.', ' '])
        .to_ascii_lowercase()
}

pub(crate) fn normalized_segments(path: &Path) -> Vec<String> {
    let raw = path.to_string_lossy();
    let mut out = Vec::new();
    for part in raw.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." {
            continue;
        }
        // Skip Windows drive prefix like `C:`.
        let bytes = part.as_bytes();
        if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
            continue;
        }
        let norm = normalize_segment(part);
        if !norm.is_empty() {
            out.push(norm);
        }
    }
    if out.is_empty() {
        for c in path.components() {
            if let Component::Normal(s) = c {
                let norm = normalize_segment(&s.to_string_lossy());
                if !norm.is_empty() {
                    out.push(norm);
                }
            }
        }
    }
    out
}

pub(crate) fn is_sensitive_segments(segments: &[String]) -> bool {
    if segments.is_empty() {
        return false;
    }

    // Check directory segments.
    for seg in segments {
        if SENSITIVE_DIRS.contains(&seg.as_str()) {
            return true;
        }
    }

    // `.config/<tool>` or `appdata/.../<tool>`
    for pair in segments.windows(2) {
        if matches!(pair[0].as_str(), ".config" | "roaming" | "local")
            && SENSITIVE_CONFIG_SUBDIRS.contains(&pair[1].as_str())
        {
            return true;
        }
        // GOAT data folder secrets (`<dataDir>/secrets/*`, `secret-files/*` or `.goat2*/host.json`).
        if matches!(pair[0].as_str(), ".goat2" | ".goat2-dev" | ".goat2-release")
            && matches!(
                pair[1].as_str(),
                "secrets" | "secret-files" | "host.json" | "auth" | "tokens" | "keys"
            )
        {
            return true;
        }
        // Coding CLI credential files.
        if (pair[0] == ".codex" && pair[1] == "auth.json")
            || (pair[0] == ".claude" && pair[1] == ".credentials.json")
            || (pair[0] == ".gemini" && pair[1] == "oauth_creds.json")
            || (pair[0] == "opencode" && pair[1] == "auth.json")
            || (pair[0] == "secrets" && pair[1].ends_with(".bin"))
        {
            return true;
        }
    }

    let Some(filename) = segments.last() else {
        return false;
    };

    if ENV_TEMPLATE_ALLOWLIST.contains(&filename.as_str()) {
        return false;
    }
    if filename == ".env" || filename.starts_with(".env.") {
        return true;
    }
    if SENSITIVE_EXACT_FILENAMES.contains(&filename.as_str()) {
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

/// Check whether `path` (lexically and, when existing, after symlink canonicalization) names a
/// sensitive credential or key file that must never be uploaded outbound.
pub fn check_outbound_upload_path(path: &Path) -> Result<(), OutboundUploadViolation> {
    let lex_segments = normalized_segments(path);
    if is_sensitive_segments(&lex_segments) {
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
        if is_sensitive_segments(&canon_segments) {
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
    }
    Ok(())
}

/// Check an outbound filename (without filesystem lookup) against the sensitive-path denylist.
pub fn check_outbound_upload_filename(filename: &str) -> Result<(), OutboundUploadViolation> {
    let segments = normalized_segments(Path::new(filename));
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
    Ok(())
}

fn find_subslice_offset(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn count_newlines(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|&&b| b == b'\n').count() as u64
}

/// Maps a byte offset inside `String::from_utf8_lossy(raw)` back to the corresponding byte offset
/// in `raw`. Called only on the violation error path.
fn lossy_offset_to_raw_offset(raw: &[u8], lossy_offset: usize) -> usize {
    let mut raw_pos = 0usize;
    let mut lossy_pos = 0usize;
    for chunk in raw.utf8_chunks() {
        let valid_len = chunk.valid().len();
        if lossy_offset <= lossy_pos + valid_len {
            return raw_pos + (lossy_offset - lossy_pos);
        }
        raw_pos += valid_len;
        lossy_pos += valid_len;
        let invalid_len = chunk.invalid().len();
        if invalid_len > 0 {
            // `String::from_utf8_lossy` replaces each invalid sequence with 3-byte U+FFFD.
            if lossy_offset < lossy_pos + 3 {
                return raw_pos;
            }
            raw_pos += invalid_len;
            lossy_pos += 3;
        }
    }
    raw.len()
}

/// Replaces benign numeric JSON metadata pairs (`"tokenCount": 42`) with equal-length ASCII
/// spaces (preserving `\r`/`\n`) so byte offsets and line numbers remain exact.
fn mask_benign_numeric_json_same_len(text: &str) -> Cow<'_, str> {
    let Some(re) = BENIGN_NUMERIC_JSON_METADATA.as_ref() else {
        return Cow::Borrowed(text);
    };
    if !re.is_match(text) {
        return Cow::Borrowed(text);
    }
    let mut out = text.as_bytes().to_vec();
    for m in re.find_iter(text) {
        for b in &mut out[m.start()..m.end()] {
            if !matches!(*b, b'\n' | b'\r') {
                *b = b' ';
            }
        }
    }
    Cow::Owned(String::from_utf8(out).unwrap_or_else(|_| text.to_owned()))
}

fn build_content_violation(
    kind: OutboundUploadFindingKind,
    pattern: &str,
    archive_member: Option<&str>,
    byte_offset: u64,
    line: Option<u64>,
) -> OutboundUploadViolation {
    let kind_label = match kind {
        OutboundUploadFindingKind::PrivateKeyMaterial => "private key material",
        OutboundUploadFindingKind::LiveSecretDetected => "active host secret",
        OutboundUploadFindingKind::CredentialPatternDetected => "credential pattern",
        OutboundUploadFindingKind::SensitivePath => "protected path",
    };
    let safe_member = archive_member.map(goat2_secret_redaction::redact_text);
    let member_part = match &safe_member {
        Some(member) => format!(" in archive member `{member}`"),
        None => String::new(),
    };
    let pos_part = match line {
        Some(line_no) => format!(" at line {line_no} (byte offset {byte_offset})"),
        None => format!(" at byte offset {byte_offset}"),
    };
    OutboundUploadViolation {
        code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
        kind,
        pattern: Some(pattern.to_owned()),
        location: Some(Box::new(OutboundUploadLocation {
            archive_member: safe_member,
            byte_offset: Some(byte_offset),
            line,
        })),
        message: format!(
            "Outbound upload blocked: {kind_label} (`{pattern}`) matched{member_part}{pos_part}."
        ),
    }
}

fn scan_chunk_in_scope(
    chunk: &[u8],
    scope: SecretMatchScope,
    archive_member: Option<&str>,
    chunk_base_offset: u64,
    newlines_before_chunk: u64,
    report_line: bool,
) -> Result<(), OutboundUploadViolation> {
    let make_line = |raw_off: usize| -> Option<u64> {
        report_line.then(|| 1 + newlines_before_chunk + count_newlines(&chunk[..raw_off]))
    };

    // 1. Raw byte scan for private key headers (evades binary-prefix tricks and works inside
    //    compiled binaries as well as text).
    for &(pattern, marker) in PRIVATE_KEY_MARKERS {
        if let Some(off) = find_subslice_offset(chunk, marker) {
            return Err(build_content_violation(
                OutboundUploadFindingKind::PrivateKeyMaterial,
                pattern,
                archive_member,
                chunk_base_offset + off as u64,
                make_line(off),
            ));
        }
    }

    // 2. Registered live secrets (exact raw-byte match, always enforced even inside binaries).
    if let Some(off) = goat2_secret_redaction::find_first_live_secret_offset(chunk) {
        return Err(build_content_violation(
            OutboundUploadFindingKind::LiveSecretDetected,
            "live_secret",
            archive_member,
            chunk_base_offset + off as u64,
            make_line(off),
        ));
    }

    // 3. UTF-8-lossy conversion so binary bytes never disable credential scanning, while mapping
    //    any match offset back to the exact raw byte offset.
    let lossy = String::from_utf8_lossy(chunk);

    // 4. Shared secret-redaction ruleset (base rules only — never `redact_diagnostic`, and
    //    neutralizing benign numeric JSON metadata counters like `{"tokenCount":42}` without
    //    shifting byte offsets or line numbers).
    let filtered = match scope {
        SecretMatchScope::AllText => mask_benign_numeric_json_same_len(&lossy),
        SecretMatchScope::HighConfidenceOnly => Cow::Borrowed(lossy.as_ref()),
    };
    if let Some(hit) = goat2_secret_redaction::find_first_secret_match(&filtered, scope) {
        let raw_off = lossy_offset_to_raw_offset(chunk, hit.start);
        return Err(build_content_violation(
            OutboundUploadFindingKind::CredentialPatternDetected,
            hit.rule_id,
            archive_member,
            chunk_base_offset + raw_off as u64,
            make_line(raw_off),
        ));
    }

    Ok(())
}

pub(crate) fn scan_bytes_in_scope(
    bytes: &[u8],
    scope: SecretMatchScope,
    archive_member: Option<&str>,
    base_offset: u64,
    report_line: bool,
) -> Result<(), OutboundUploadViolation> {
    if bytes.is_empty() {
        return Ok(());
    }
    if bytes.len() <= SCAN_CHUNK_BYTES {
        return scan_chunk_in_scope(bytes, scope, archive_member, base_offset, 0, report_line);
    }

    let step = SCAN_CHUNK_BYTES - SCAN_OVERLAP_BYTES;
    let mut offset = 0usize;
    let mut newlines_before = 0u64;
    while offset < bytes.len() {
        let end = (offset + SCAN_CHUNK_BYTES).min(bytes.len());
        scan_chunk_in_scope(
            &bytes[offset..end],
            scope,
            archive_member,
            base_offset + offset as u64,
            newlines_before,
            report_line,
        )?;
        if end == bytes.len() {
            break;
        }
        let next_offset = offset + step;
        if report_line {
            newlines_before += count_newlines(&bytes[offset..next_offset]);
        }
        offset = next_offset;
    }
    Ok(())
}

/// Inspect an outbound upload payload (`filename` + full `bytes`) for secrets or private keys.
pub fn check_outbound_upload_bytes(
    filename: Option<&str>,
    bytes: &[u8],
) -> Result<(), OutboundUploadViolation> {
    if let Some(name) = filename {
        check_outbound_upload_filename(name)?;
    }
    if bytes.is_empty() {
        return Ok(());
    }
    let mut total_decompressed = 0u64;
    inspect_payload_bytes(bytes, None, 0, &mut total_decompressed)
}

/// Inspect accompanying upload metadata text (`title`, `comment`, `caption`, `content`).
pub fn check_outbound_upload_text(text: &str) -> Result<(), OutboundUploadViolation> {
    if text.is_empty() {
        return Ok(());
    }
    scan_bytes_in_scope(text.as_bytes(), SecretMatchScope::AllText, None, 0, true)
}

/// Inspect an on-disk file (both its path/canonical target AND its full contents) before outbound upload.
pub fn check_outbound_upload_file(path: &Path) -> Result<(), OutboundUploadViolation> {
    check_outbound_upload_path(path)?;
    let Ok(mut file) = File::open(path) else {
        // Missing/unreadable files are handled by the caller's own validation path.
        return Ok(());
    };
    let file_len = match file.metadata() {
        Ok(meta) => meta.len(),
        Err(_) => {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::SensitivePath,
                pattern: Some("unreadable_file".to_owned()),
                location: None,
                message: "Outbound upload blocked: file metadata could not be read safely."
                    .to_owned(),
            });
        }
    };
    if file_len == 0 {
        return Ok(());
    }

    let mut prefix = [0u8; 8];
    let prefix_len = match file.read(&mut prefix) {
        Ok(n) => n,
        Err(_) => {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::SensitivePath,
                pattern: Some("unreadable_file".to_owned()),
                location: None,
                message: "Outbound upload blocked: file could not be scanned safely.".to_owned(),
            });
        }
    };
    let head = &prefix[..prefix_len];

    // 1. Valid ZIP containers (APK, JAR, AAB, IPA, ZIP) — including prepended-prefix or
    //    binary+ZIP polyglots detected by tail EOCD — are inspected member-by-member.
    if has_zip_magic(head) || tail_has_eocd(&mut file, file_len) {
        let mut total_decompressed = 0u64;
        if try_inspect_zip(&mut file, file_len, None, 0, &mut total_decompressed)? {
            return Ok(());
        }
    }

    // 2. Standalone compiled binaries (ELF, DEX, Mach-O, PE, Wasm, Android AXML/ARSC) within safe
    //    in-memory bounds are structurally validated so trailing bytes still get full-text scanned.
    if has_compiled_binary_magic(head) && file_len <= MAX_ARCHIVE_MEMBER_BYTES {
        if file.seek(SeekFrom::Start(0)).is_err() {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::SensitivePath,
                pattern: Some("unreadable_file".to_owned()),
                location: None,
                message: "Outbound upload blocked: file could not be scanned safely.".to_owned(),
            });
        }
        let mut bytes = Vec::with_capacity(file_len as usize);
        if file.read_to_end(&mut bytes).is_err() {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::SensitivePath,
                pattern: Some("unreadable_file".to_owned()),
                location: None,
                message: "Outbound upload blocked: file could not be scanned safely.".to_owned(),
            });
        }
        let mut total_decompressed = 0u64;
        return inspect_payload_bytes(&bytes, None, 0, &mut total_decompressed);
    }

    // 3. Stream all other files in bounded overlapping chunks with full text rules.
    if file.seek(SeekFrom::Start(0)).is_err() {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::SensitivePath,
            pattern: Some("unreadable_file".to_owned()),
            location: None,
            message: "Outbound upload blocked: file could not be scanned safely.".to_owned(),
        });
    }
    let mut overlap = Vec::new();
    let mut buf = vec![0u8; SCAN_CHUNK_BYTES];
    let mut total_read = 0u64;
    let mut newlines_before_window = 0u64;
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                return Err(OutboundUploadViolation {
                    code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                    kind: OutboundUploadFindingKind::SensitivePath,
                    pattern: Some("unreadable_file".to_owned()),
                    location: None,
                    message: "Outbound upload blocked: file could not be scanned safely."
                        .to_owned(),
                });
            }
        };
        let window_base = total_read.saturating_sub(overlap.len() as u64);
        let mut window = Vec::with_capacity(overlap.len() + n);
        window.extend_from_slice(&overlap);
        window.extend_from_slice(&buf[..n]);
        scan_chunk_in_scope(
            &window,
            SecretMatchScope::AllText,
            None,
            window_base,
            newlines_before_window,
            true,
        )?;
        total_read += n as u64;

        let keep = window.len().min(SCAN_OVERLAP_BYTES);
        let dropped = window.len() - keep;
        newlines_before_window += count_newlines(&window[..dropped]);
        overlap.clear();
        overlap.extend_from_slice(&window[dropped..]);
    }
    Ok(())
}

#[cfg(test)]
#[path = "outbound_upload_guard_tests.rs"]
mod tests;
