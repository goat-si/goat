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

use std::fs::File;
use std::io::Read;
use std::path::{Component, Path};
use std::sync::LazyLock;

use regex::Regex;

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

/// Structured fail-closed refusal returned by `outbound_upload_guard`.
///
/// Security invariant: `message` never quotes matched secret bytes or raw file content.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboundUploadViolation {
    pub code: &'static str,
    pub kind: OutboundUploadFindingKind,
    pub message: String,
}

impl std::fmt::Display for OutboundUploadViolation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for OutboundUploadViolation {}

/// Raw ASCII byte markers identifying private key material even inside binary/mixed blobs.
const PRIVATE_KEY_MARKERS: &[&[u8]] = &[
    b"-----BEGIN RSA PRIVATE KEY-----",
    b"-----BEGIN OPENSSH PRIVATE KEY-----",
    b"-----BEGIN EC PRIVATE KEY-----",
    b"-----BEGIN DSA PRIVATE KEY-----",
    b"-----BEGIN PRIVATE KEY-----",
    b"-----BEGIN ENCRYPTED PRIVATE KEY-----",
    b"-----BEGIN PGP PRIVATE KEY BLOCK-----",
    b"PuTTY-User-Key-File-",
    b"AGE-SECRET-KEY-1",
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

fn normalized_segments(path: &Path) -> Vec<String> {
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

fn is_sensitive_segments(segments: &[String]) -> bool {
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
        // GOAT data folder secrets (`<dataDir>/secrets/*` or `.goat2*/host.json`).
        if matches!(pair[0].as_str(), ".goat2" | ".goat2-dev" | ".goat2-release")
            && matches!(
                pair[1].as_str(),
                "secrets" | "host.json" | "auth" | "tokens" | "keys"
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
            message:
                "Outbound upload blocked: file path matches a protected secret or credential location."
                    .to_owned(),
        });
    }
    if let Ok(canonical) = std::fs::canonicalize(path) {
        let canon_segments = normalized_segments(&canonical);
        if is_sensitive_segments(&canon_segments) {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::SensitivePath,
                message:
                    "Outbound upload blocked: resolved file target matches a protected secret or credential location."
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
            message:
                "Outbound upload blocked: filename matches a protected secret or credential file."
                    .to_owned(),
        });
    }
    Ok(())
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack.windows(needle.len()).any(|w| w == needle)
}

fn scan_chunk(chunk: &[u8]) -> Result<(), OutboundUploadViolation> {
    // 1. Raw byte scan for private key headers (evades binary-prefix tricks).
    for marker in PRIVATE_KEY_MARKERS {
        if contains_subslice(chunk, marker) {
            return Err(OutboundUploadViolation {
                code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                kind: OutboundUploadFindingKind::PrivateKeyMaterial,
                message: "Outbound upload blocked: private key material detected in payload."
                    .to_owned(),
            });
        }
    }

    // 2. UTF-8-lossy conversion so binary bytes never disable live-secret or credential scanning.
    let lossy = String::from_utf8_lossy(chunk);

    // 3. Registered live secrets (exact value match).
    if goat2_secret_redaction::live::redact_live_values(&lossy, "[REDACTED]") != lossy.as_ref() {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::LiveSecretDetected,
            message: "Outbound upload blocked: active host secret detected in payload.".to_owned(),
        });
    }

    // 4. Shared secret-redaction ruleset (base rules only — never `redact_diagnostic`, and
    //    neutralizing benign numeric JSON metadata counters like `{"tokenCount":42}`).
    let filtered = match BENIGN_NUMERIC_JSON_METADATA.as_ref() {
        Some(re) => re.replace_all(&lossy, r#""_metric":0"#),
        None => std::borrow::Cow::Borrowed(lossy.as_ref()),
    };
    if goat2_secret_redaction::redact_text(&filtered) != filtered.as_ref() {
        return Err(OutboundUploadViolation {
            code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
            kind: OutboundUploadFindingKind::CredentialPatternDetected,
            message: "Outbound upload blocked: credential or secret token detected in payload."
                .to_owned(),
        });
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
    if bytes.len() <= SCAN_CHUNK_BYTES {
        return scan_chunk(bytes);
    }

    let step = SCAN_CHUNK_BYTES - SCAN_OVERLAP_BYTES;
    let mut offset = 0;
    while offset < bytes.len() {
        let end = (offset + SCAN_CHUNK_BYTES).min(bytes.len());
        scan_chunk(&bytes[offset..end])?;
        if end == bytes.len() {
            break;
        }
        offset += step;
    }
    Ok(())
}

/// Inspect accompanying upload metadata text (`title`, `comment`, `caption`, `content`).
pub fn check_outbound_upload_text(text: &str) -> Result<(), OutboundUploadViolation> {
    if text.is_empty() {
        return Ok(());
    }
    check_outbound_upload_bytes(None, text.as_bytes())
}

/// Inspect an on-disk file (both its path/canonical target AND its full contents) before outbound upload.
pub fn check_outbound_upload_file(path: &Path) -> Result<(), OutboundUploadViolation> {
    check_outbound_upload_path(path)?;
    let Ok(mut file) = File::open(path) else {
        // Missing/unreadable files are handled by the caller's own validation path.
        return Ok(());
    };
    let mut overlap = Vec::new();
    let mut buf = vec![0u8; SCAN_CHUNK_BYTES];
    loop {
        let n = match file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(_) => {
                return Err(OutboundUploadViolation {
                    code: ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
                    kind: OutboundUploadFindingKind::SensitivePath,
                    message: "Outbound upload blocked: file could not be scanned safely."
                        .to_owned(),
                });
            }
        };
        let mut window = Vec::with_capacity(overlap.len() + n);
        window.extend_from_slice(&overlap);
        window.extend_from_slice(&buf[..n]);
        scan_chunk(&window)?;

        let keep = window.len().min(SCAN_OVERLAP_BYTES);
        overlap.clear();
        overlap.extend_from_slice(&window[window.len() - keep..]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_sensitive_paths_and_allows_env_templates_unless_content_has_secrets() {
        for bad in [
            "/home/alice/.ssh/id_rsa",
            "/home/alice/.aws/credentials",
            "/work/app/.env",
            "/work/app/.env.production",
            "/work/cert.pem",
            "/home/alice/.goat2/secrets/mcp-oauth.sealed",
            "/home/alice/.goat2/host.json",
            r"C:\Users\alice\.AWS\Credentials",
            r"C:\work\.env.local",
        ] {
            let err = check_outbound_upload_path(Path::new(bad))
                .expect_err("sensitive path must be blocked");
            assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
            assert_eq!(err.kind, OutboundUploadFindingKind::SensitivePath);
        }

        // Safe templates pass path check.
        for ok in [
            "/work/.env.example",
            "/work/.env.sample",
            "/work/.env.template",
            "/work/report.txt",
        ] {
            assert!(
                check_outbound_upload_path(Path::new(ok)).is_ok(),
                "{ok} should pass path check"
            );
        }

        // Template containing a real secret is still blocked by content scan.
        let secret_env = b"OPENAI_API_KEY=sk-proj-1234567890abcdefghij1234567890\n";
        let err = check_outbound_upload_bytes(Some(".env.example"), secret_env)
            .expect_err("secret inside template must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
    }

    #[test]
    fn blocks_binary_prefixed_private_key_late_offset_secret_and_live_secret() {
        // 0xFF binary prefix before PEM key must not bypass scanning.
        let mut binary_pem = vec![0xff, 0xfe, 0x00, 0x01];
        binary_pem.extend_from_slice(b"-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n");
        let err = check_outbound_upload_bytes(Some("blob.bin"), &binary_pem)
            .expect_err("binary-prefixed PEM must be blocked");
        assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);
        assert!(!err.message.contains("OPENSSH"));

        // Secret appended past the first 256 KiB chunk must still be caught.
        let mut large = vec![b'a'; 300 * 1024];
        large.extend_from_slice(
            b"\nAuthorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload1234567890.sig1234567890\n",
        );
        let err = check_outbound_upload_bytes(Some("log.txt"), &large)
            .expect_err("late-offset bearer token must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);

        // Registered live secret is blocked even if it has no standard token prefix.
        let canary = "goat2-upload-canary-live-secret-99887766";
        let _guard = goat2_secret_redaction::register_live_secret(canary);
        let err =
            check_outbound_upload_bytes(Some("notes.txt"), format!("hello {canary}").as_bytes())
                .expect_err("registered live secret must be blocked");
        assert_eq!(err.kind, OutboundUploadFindingKind::LiveSecretDetected);
        assert!(!err.message.contains(canary));
    }

    #[test]
    fn avoids_false_positives_on_git_shas_and_benign_numeric_json_metadata() {
        let benign = br#"{
            "commit": "f5ffafa725111d90cf33121ff4f067734c7c0f59",
            "tokenCount": 42,
            "maxTokens": 8192,
            "usedTokens": 1234,
            "sessionId": 99
        }"#;
        assert!(
            check_outbound_upload_bytes(Some("metrics.json"), benign).is_ok(),
            "benign stats JSON with git SHA and numeric tokenCount must pass"
        );
    }
}
