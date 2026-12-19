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

    fn build_valid_dex(payload: &[u8]) -> Vec<u8> {
        let header_size: u32 = 0x70;
        let file_size = header_size as usize + payload.len();
        let mut dex = vec![0u8; file_size];
        dex[0..8].copy_from_slice(b"dex\n035\0");
        dex[32..36].copy_from_slice(&(file_size as u32).to_le_bytes());
        dex[36..40].copy_from_slice(&header_size.to_le_bytes());
        dex[40..44].copy_from_slice(&0x1234_5678u32.to_le_bytes());
        dex[header_size as usize..].copy_from_slice(payload);
        dex
    }

    fn build_valid_elf64(payload: &[u8]) -> Vec<u8> {
        let ehdr_size: usize = 64;
        let shdr_size: usize = 64;
        let payload_off = ehdr_size;
        let shoff = payload_off + payload.len();
        let total = shoff + shdr_size;
        let mut elf = vec![0u8; total];
        elf[0..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2; // ELFCLASS64
        elf[5] = 1; // ELFDATA2LSB
        elf[6] = 1; // EV_CURRENT
        elf[16..18].copy_from_slice(&3u16.to_le_bytes()); // ET_DYN (.so)
        elf[18..20].copy_from_slice(&183u16.to_le_bytes()); // EM_AARCH64
        elf[20..24].copy_from_slice(&1u32.to_le_bytes()); // EV_CURRENT
        elf[40..48].copy_from_slice(&(shoff as u64).to_le_bytes()); // e_shoff
        elf[52..54].copy_from_slice(&(ehdr_size as u16).to_le_bytes()); // e_ehsize
        elf[58..60].copy_from_slice(&(shdr_size as u16).to_le_bytes()); // e_shentsize
        elf[60..62].copy_from_slice(&1u16.to_le_bytes()); // e_shnum
        elf[payload_off..payload_off + payload.len()].copy_from_slice(payload);
        // Section 0 (PROGBITS covering payload)
        elf[shoff + 4..shoff + 8].copy_from_slice(&1u32.to_le_bytes()); // SHT_PROGBITS
        elf[shoff + 24..shoff + 32].copy_from_slice(&(payload_off as u64).to_le_bytes());
        elf[shoff + 32..shoff + 40].copy_from_slice(&(payload.len() as u64).to_le_bytes());
        elf
    }

    fn build_zip(entries: &[(&str, &[u8], zip::CompressionMethod)]) -> Vec<u8> {
        use std::io::Write as _;
        let mut cursor = std::io::Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut cursor);
            for (name, data, method) in entries {
                let opts = zip::write::SimpleFileOptions::default().compression_method(*method);
                writer.start_file(*name, opts).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        cursor.into_inner()
    }

    #[test]
    fn fixture_apk_with_public_constants_and_binary_string_tables_passes() {
        let dex_payload = concat!(
            "NIST_P256_P=ffffffff00000001000000000000000000000000ffffffffffffffffffffffff\0",
            "NIST_P256_B=5ac635d8aa3a93e7b3ebbd55769886bc651d06b0cc53b0f63bce3c3e27d2604b\0",
            "Authorization:\0Bearer \0token=\0nextString\0password=\0inputField\0",
            "Basic Constraints\0",
            "4532015112830366\0"
        )
        .as_bytes();
        let so_payload = concat!(
            "GNU\0build-id:f5ffafa725111d90cf33121ff4f067734c7c0f59\0",
            "--password\0usage\0secret=\0field\0"
        )
        .as_bytes();
        let dex = build_valid_dex(dex_payload);
        let so = build_valid_elf64(so_payload);
        let manifest = b"Manifest-Version: 1.0\nCreated-By: Android Gradle\n";
        let apk = build_zip(&[
            ("classes15.dex", &dex, zip::CompressionMethod::Stored),
            (
                "lib/arm64-v8a/libnative.so",
                &so,
                zip::CompressionMethod::Stored,
            ),
            (
                "META-INF/MANIFEST.MF",
                manifest,
                zip::CompressionMethod::Deflated,
            ),
        ]);

        check_outbound_upload_bytes(Some("app-previewDebug.apk"), &apk)
            .expect("clean APK with NIST P-256 constants, build IDs, and binary string tables must pass");

        let dir = tempfile::tempdir().unwrap();
        let apk_path = dir.path().join("app-previewDebug.apk");
        std::fs::write(&apk_path, &apk).unwrap();
        check_outbound_upload_file(&apk_path)
            .expect("on-disk clean APK with compiled binaries must pass");
    }

    #[test]
    fn blocks_text_secret_with_pattern_and_location_without_echoing_value() {
        let secret = "sk-proj-99887766554433221100aabbccddeeff";
        let payload = format!("line one\nline two\nOPENAI_API_KEY={secret}\n");
        let err = check_outbound_upload_bytes(Some("notes.txt"), payload.as_bytes())
            .expect_err("text secret must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert_eq!(err.kind, OutboundUploadFindingKind::CredentialPatternDetected);
        assert!(
            err.message.contains("line 3"),
            "refusal should report line number: {}",
            err.message
        );
        assert!(
            err.message.contains("openai-style-key") || err.message.contains("secret-assignment"),
            "refusal should name matched pattern: {}",
            err.message
        );
        assert!(
            !err.message.contains(secret),
            "refusal must never echo secret value: {}",
            err.message
        );
    }

    #[test]
    fn blocks_renamed_text_secret_disguised_as_binary_or_apk() {
        let secret_val = "plain_env_secret_value_991122";
        let text = format!("header\nAPI_SECRET={secret_val}\n");
        let dir = tempfile::tempdir().unwrap();
        for fake_name in ["fake-release.apk", "libfake.so", "classes.dex"] {
            let err = check_outbound_upload_bytes(Some(fake_name), text.as_bytes())
                .expect_err("renamed text secret must be blocked by content");
            assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
            assert!(
                err.message.contains("secret-assignment") && err.message.contains("line 2"),
                "refusal for {fake_name} should name pattern and line: {}",
                err.message
            );
            assert!(!err.message.contains(secret_val));

            let path = dir.path().join(fake_name);
            std::fs::write(&path, text.as_bytes()).unwrap();
            let file_err = check_outbound_upload_file(&path)
                .expect_err("on-disk renamed text secret must be blocked");
            assert_eq!(file_err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
            assert!(!file_err.message.contains(secret_val));
        }
    }

    #[test]
    fn blocks_real_key_embedded_in_archive_member_and_reports_member_and_offset() {
        // 1. Real PEM private key embedded in a valid DEX member inside an APK.
        let dex_with_pem = build_valid_dex(
            b"prefix\0-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n-----END RSA PRIVATE KEY-----\0",
        );
        let apk_pem = build_zip(&[(
            "classes.dex",
            &dex_with_pem,
            zip::CompressionMethod::Deflated,
        )]);
        let err = check_outbound_upload_bytes(Some("app.apk"), &apk_pem)
            .expect_err("PEM key inside APK DEX member must be blocked");
        assert_eq!(err.kind, OutboundUploadFindingKind::PrivateKeyMaterial);
        assert!(
            err.message.contains("classes.dex"),
            "refusal must name archive member: {}",
            err.message
        );
        assert!(
            err.message.contains("offset"),
            "refusal must name byte offset: {}",
            err.message
        );
        assert!(!err.message.contains("MIIEowIBAAKCAQEA"));

        // 2. Real GitHub token embedded in a valid ELF member inside an APK.
        let gh_token = "ghp_1234567890abcdefghijklmnopQRSTUV";
        let so_with_token = build_valid_elf64(format!("const\0{gh_token}\0").as_bytes());
        let apk_token = build_zip(&[(
            "lib/arm64-v8a/libapp.so",
            &so_with_token,
            zip::CompressionMethod::Stored,
        )]);
        let err = check_outbound_upload_bytes(Some("app.apk"), &apk_token)
            .expect_err("GitHub token inside APK ELF member must be blocked");
        assert_eq!(err.kind, OutboundUploadFindingKind::CredentialPatternDetected);
        assert!(
            err.message.contains("lib/arm64-v8a/libapp.so")
                && err.message.contains("github-token")
                && err.message.contains("offset"),
            "refusal must name member, pattern, and offset: {}",
            err.message
        );
        assert!(!err.message.contains(gh_token));

        // 3. Text secret embedded in a non-binary archive member.
        let secret_val = "archive_member_plain_secret_5544";
        let apk_text = build_zip(&[(
            "assets/config.txt",
            format!("ok=1\nAPI_SECRET={secret_val}\n").as_bytes(),
            zip::CompressionMethod::Deflated,
        )]);
        let err = check_outbound_upload_bytes(Some("app.apk"), &apk_text)
            .expect_err("text secret in APK asset member must be blocked");
        assert_eq!(err.kind, OutboundUploadFindingKind::CredentialPatternDetected);
        assert!(
            err.message.contains("assets/config.txt")
                && err.message.contains("secret-assignment")
                && err.message.contains("line 2"),
            "refusal must name member, pattern, and line: {}",
            err.message
        );
        assert!(!err.message.contains(secret_val));
    }

    #[test]
    fn blocks_magic_prefix_smuggle_and_trailing_polyglot_secrets() {
        let secret_val = "smuggled_secret_value_7788";
        let mut fake_elf = b"\x7fELF\x02\x01\x01\x00".to_vec();
        fake_elf.extend_from_slice(format!("\nAPI_SECRET={secret_val}\n").as_bytes());
        let err = check_outbound_upload_bytes(Some("libsmuggle.so"), &fake_elf)
            .expect_err("magic-prefixed text secret must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert!(!err.message.contains(secret_val));

        let mut trailing_elf = build_valid_elf64(b"clean\0");
        trailing_elf.extend_from_slice(format!("\nAPI_SECRET={secret_val}\n").as_bytes());
        let err = check_outbound_upload_bytes(Some("libtail.so"), &trailing_elf)
            .expect_err("secret appended after ELF sections must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert!(!err.message.contains(secret_val));

        let mut trailing_apk = build_zip(&[(
            "META-INF/MANIFEST.MF",
            b"Manifest-Version: 1.0\n",
            zip::CompressionMethod::Stored,
        )]);
        trailing_apk.extend_from_slice(format!("\nAPI_SECRET={secret_val}\n").as_bytes());
        let err = check_outbound_upload_bytes(Some("polyglot.apk"), &trailing_apk)
            .expect_err("secret appended after ZIP EOCD must be blocked");
        assert_eq!(err.code, ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED);
        assert!(!err.message.contains(secret_val));
    }
}
