//! Support Share: redacted, integrity-manifested diagnostic bundle (JSON + `.zip`).
//!
//! Builds on [`crate::problem_report::ProblemReportBundle`] and enforces:
//! 1. Double-scrubbing across static secret patterns (`goat2_secret_redaction::redact_diagnostic`),
//!    dynamic/vault secret redaction (`redact_dynamic` closure backed by host `ApprovalValues`),
//!    caller-supplied secret needles (`ui_token`, etc.), case-insensitive OS home paths
//!    (`/Users/`, `/home/`, `/root/`, `C:\Users\`, percent-encoded `%2FUsers%2F` / `%2Fhome%2F`),
//!    device, network, chat and person ids (numbered markers that go on from those of the report),
//!    and non-HTTP credential URLs (`ws://`, `wss://`, `postgres://`, `redis://`, `amqp://`,
//!    `mongodb://`).
//! 2. An autonomy diagnostic summary (`BotAutonomyDiagnostics`: Pool graduation/concurrency
//!    limits, channel health counts without secrets, scheduler/gate-script/team-routine summary).
//! 3. A fail-closed post-redaction verification scan (`verify_no_residual_leaks`) over the
//!    **final serialized UTF-8 bytes of every archive entry** (`README.md`, `support-share.json`,
//!    `report.json`, `autonomy.json`, and optional `diagnostics.json`, `thread-outline.json`,
//!    `transcript.json`). Any residual leak aborts the entire bundle with a generic non-leaking
//!    error (`SupportShareError::RedactionVerificationFailed`).
//! 4. Deterministic deflated `.zip` packaging with per-entry SHA-256 checksums and a hard
//!    archive byte ceiling (`MAX_SUPPORT_SHARE_ZIP_BYTES`).

use std::cell::RefCell;
use std::io::Write as _;

use goat2_secret_redaction::identifiers::singular;
use goat2_secret_redaction::{
    Pseudonyms, redact_exact_needles, redact_live_values, redact_text, replacement,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::problem_report::{
    ProblemReportBundle, ProblemReportRequest, ProblemReportValidationError,
};

/// Schema version for `support-share.json` manifest.
pub const SUPPORT_SHARE_SCHEMA_VERSION: u32 = 1;
/// Hard upper bound on a generated Support Share `.zip` archive (2 MiB).
pub const MAX_SUPPORT_SHARE_ZIP_BYTES: usize = 2 * 1024 * 1024;
/// Content-Type for Support Share `.zip` downloads.
pub const SUPPORT_SHARE_ZIP_CONTENT_TYPE: &str = "application/zip";
const MAX_FILE_NAME_ID_CHARS: usize = 64;

/// Request payload for `POST /diagnostics/support-share` and `/diagnostics/support-share.zip`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportShareRequest {
    #[serde(flatten)]
    pub report: ProblemReportRequest,
    #[serde(default = "default_true")]
    pub include_autonomy_summary: bool,
}

fn default_true() -> bool {
    true
}

impl SupportShareRequest {
    pub fn validate(&self) -> Result<(), ProblemReportValidationError> {
        self.report.validate()
    }
}

/// Redaction-safe summary of bot autonomy subsystems included in Support Share bundles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BotAutonomyDiagnostics {
    pub pool_default_on: bool,
    pub pool_max_concurrent_pushes: usize,
    pub pool_max_inflight_receives: usize,
    pub gate_script_supported: bool,
    pub declarative_team_routines_supported: bool,
    pub email_trigger_adapter_supported: bool,
    pub silent_worker_recap_supported: bool,
}

impl Default for BotAutonomyDiagnostics {
    fn default() -> Self {
        Self {
            pool_default_on: true,
            pool_max_concurrent_pushes: 4,
            pool_max_inflight_receives: 8,
            gate_script_supported: true,
            declarative_team_routines_supported: true,
            email_trigger_adapter_supported: true,
            silent_worker_recap_supported: true,
        }
    }
}

/// Integrity digest for one file inside the Support Share archive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportShareEntryDigest {
    pub path: String,
    pub bytes: usize,
    pub sha256: String,
}

/// Proof metadata asserting that every serialized archive entry passed the fail-closed leak scan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportShareRedactionProof {
    pub verified: bool,
    pub entries_scanned: usize,
    pub total_redactions_reported: usize,
}

/// Manifest stored in `support-share.json` and returned by `POST /diagnostics/support-share`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportShareManifest {
    pub schema_version: u32,
    pub report_id: String,
    pub created_at: String,
    pub entries: Vec<SupportShareEntryDigest>,
    pub redaction_proof: SupportShareRedactionProof,
}

/// Verified, double-scrubbed Support Share bundle ready for JSON preview or `.zip` export.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupportShareBundle {
    pub manifest: SupportShareManifest,
    pub report: ProblemReportBundle,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub autonomy: Option<BotAutonomyDiagnostics>,
}

/// Non-leaking error returned when Support Share construction, verification, or zipping fails.
#[derive(Debug, PartialEq, Eq)]
pub enum SupportShareError {
    /// Fail-closed leak verification caught residual sensitive data; NEVER echoes matched content.
    RedactionVerificationFailed,
    /// Archive exceeded `MAX_SUPPORT_SHARE_ZIP_BYTES`.
    ArchiveTooLarge,
    /// Serialization or zip I/O failure.
    ArchiveWriteFailed(String),
}

impl std::fmt::Display for SupportShareError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::RedactionVerificationFailed => {
                write!(
                    f,
                    "support share refused: post-redaction verification failed"
                )
            }
            Self::ArchiveTooLarge => {
                write!(
                    f,
                    "support share refused: diagnostic archive exceeds size limit"
                )
            }
            Self::ArchiveWriteFailed(msg) => write!(f, "support share archive error: {msg}"),
        }
    }
}

impl std::error::Error for SupportShareError {}

/// Safe download filename: `goat-support-share-<reportId>.zip`.
pub fn support_share_zip_file_name(report_id: &str) -> String {
    let id: String = report_id
        .chars()
        .take(MAX_FILE_NAME_ID_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id = if id.is_empty() {
        "bundle".to_owned()
    } else {
        id
    };
    format!("goat-support-share-{id}.zip")
}

/// Cleans the texts of one share and checks them at the end.
struct ShareScrubber<'a, F: Fn(&str) -> String> {
    needles: Vec<&'a str>,
    redact_dynamic: &'a F,
    /// One numbering for the share, which goes on where the report stopped.
    identifiers: RefCell<Pseudonyms>,
}

impl<'a, F: Fn(&str) -> String> ShareScrubber<'a, F> {
    fn new(forbidden_needles: &'a [String], redact_dynamic: &'a F) -> Self {
        let needles = forbidden_needles.iter().map(String::as_str);
        Self {
            needles: needles.filter(|n| !n.is_empty()).collect(),
            redact_dynamic,
            identifiers: RefCell::default(),
        }
    }

    /// Reads the whole report first, so an id has one marker in it and no new id gets a number that is taken.
    fn learn(&self, report: &ProblemReportBundle) -> Result<(), SupportShareError> {
        let report = serde_json::to_value(report)
            .map_err(|e| SupportShareError::ArchiveWriteFailed(e.to_string()))?;
        let mut identifiers = self.identifiers.borrow_mut();
        identifiers.reserve(&report.to_string());
        identifiers.learn_json(&report);
        Ok(())
    }

    /// What this host knows to be secret or private: dynamic secrets, credentials in URLs, home paths and exact needles.
    fn scrub_known(&self, input: &str) -> String {
        let mut text = (self.redact_dynamic)(input);
        text = scrub_non_http_cred_urls(&text);
        text = scrub_extended_home_paths(&text);
        text = redact_exact_needles(&text, &self.needles, replacement());
        redact_live_values(&text, replacement())
    }

    /// Twice for idempotence, then the ids. The secret rules go first, because an id can be a part of a key.
    fn scrub_text(&self, input: &str) -> String {
        let mut identifiers = self.identifiers.borrow_mut();
        let once = identifiers.redact_diagnostic(&self.scrub_known(input));
        let twice = identifiers.redact_diagnostic(&self.scrub_known(&once));
        identifiers.scrub(&twice)
    }

    /// Whether a field holds a commit id or a version in which nothing known to be private is left.
    fn keeps(&self, name: &str, text: &str) -> bool {
        self.scrub_known(text) == text && self.identifiers.borrow_mut().keeps(name, text)
    }

    /// The value of a field of this name. The name is empty where there is none.
    fn scrub_json(&self, name: &str, value: Value) -> Value {
        match value {
            Value::Array(items) => Value::Array(
                items
                    .into_iter()
                    .map(|item| self.scrub_json(singular(name), item))
                    .collect(),
            ),
            Value::Object(map) => Value::Object(
                map.into_iter()
                    .map(|(key, value)| (self.scrub_text(&key), self.scrub_json(&key, value)))
                    .collect(),
            ),
            Value::String(text) if self.keeps(name, &text) => Value::String(text),
            value => {
                let marker = self.identifiers.borrow_mut().scrub_field(name, &value);
                match (marker, value) {
                    (Some(marker), _) => Value::String(marker),
                    (None, Value::String(text)) => Value::String(self.scrub_text(&text)),
                    (None, other) => other,
                }
            }
        }
    }

    /// Whether nothing known to be secret or private is left. A commit id and a version have to pass this too.
    fn is_clear_of_known(&self, text: &str) -> bool {
        if redact_text(text) != text || (self.redact_dynamic)(text) != text {
            return false;
        }
        if self.needles.iter().any(|needle| text.contains(needle)) {
            return false;
        }
        let lower = text.to_ascii_lowercase();
        const FORBIDDEN_SIGNATURES: &[&str] = &[
            "-----begin rsa private key-----",
            "-----begin openssh private key-----",
            "-----begin ec private key-----",
            "-----begin private key-----",
            "bearer eyj",
            "/users/",
            "/home/",
            "/root/",
            "c:\\users\\",
            "c:\\\\users\\\\",
            "%2fusers%2f",
            "%2fhome%2f",
            "%2froot%2f",
        ];
        !FORBIDDEN_SIGNATURES.iter().any(|sig| lower.contains(sig))
            && !contains_non_http_cred_url(&lower)
    }

    fn is_clean_text(&self, text: &str, strict_diagnostic: bool) -> bool {
        let mut identifiers = self.identifiers.borrow_mut();
        (!strict_diagnostic || identifiers.redact_diagnostic(text) == text)
            && identifiers.scrub(text) == text
            && self.is_clear_of_known(text)
    }

    fn is_clean_json(&self, name: &str, value: &Value, is_manifest: bool) -> bool {
        match value {
            Value::Array(items) => items
                .iter()
                .all(|item| self.is_clean_json(singular(name), item, is_manifest)),
            Value::Object(map) => map.iter().all(|(key, value)| {
                self.is_clean_text(key, false) && self.is_clean_json(key, value, is_manifest)
            }),
            _ if self
                .identifiers
                .borrow_mut()
                .scrub_field(name, value)
                .is_some() =>
            {
                false
            }
            Value::String(text) if self.keeps(name, text) => self.is_clear_of_known(text),
            Value::String(text) => {
                // The header line of the Markdown ("(secrets: N, ...)") and the digests of the archive's own files would
                // trip the rules for bare hex and free text.
                let own = matches!(name, "markdownSummary" | "sha256");
                self.is_clean_text(text, !is_manifest && !own)
            }
            _ => true,
        }
    }
}

/// Builds a double-scrubbed, leak-verified [`SupportShareBundle`] and its deterministic `.zip` bytes.
pub fn build_support_share(
    mut report: ProblemReportBundle,
    autonomy: Option<BotAutonomyDiagnostics>,
    forbidden_needles: &[String],
    redact_dynamic: impl Fn(&str) -> String,
) -> Result<(SupportShareBundle, Vec<u8>), SupportShareError> {
    // Re-scrub every field of the report with dynamic secrets, ui_token, the extended rules and the ids.
    let scrubber = ShareScrubber::new(forbidden_needles, &redact_dynamic);
    scrubber.learn(&report)?;
    report.summary = scrubber.scrub_text(&report.summary);
    report.markdown_summary = scrubber.scrub_text(&report.markdown_summary);
    if let Some(diag) = report.diagnostics.take() {
        report.diagnostics = Some(scrubber.scrub_json("", diag));
    }
    if let Some(outline) = &mut report.thread_outline {
        outline.thread_kind = scrubber.scrub_text(&outline.thread_kind);
        for t in &mut outline.tool_outcomes {
            t.tool = scrubber.scrub_text(&t.tool);
        }
        for r in &mut outline.recent_stop_reasons {
            *r = scrubber.scrub_text(r);
        }
    }
    if let Some(transcript) = &mut report.transcript {
        for turn in &mut transcript.turns {
            turn.text = scrubber.scrub_text(&turn.text);
        }
        transcript.total_bytes = transcript.turns.iter().map(|t| t.text.len()).sum();
    }
    report.redaction_summary.private_context += scrubber.identifiers.borrow().replaced();
    report.redaction_summary.recompute_total();

    // Serialize all payload entries deterministically first so we can verify + digest every byte.
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    files.push((
        "README.md".to_owned(),
        report.markdown_summary.as_bytes().to_vec(),
    ));
    files.push(("report.json".to_owned(), serialize_pretty(&report)?));
    if let Some(ref auto) = autonomy {
        files.push(("autonomy.json".to_owned(), serialize_pretty(auto)?));
    }
    if let Some(ref diag) = report.diagnostics {
        files.push(("diagnostics.json".to_owned(), serialize_pretty(diag)?));
    }
    if let Some(ref outline) = report.thread_outline {
        files.push(("thread-outline.json".to_owned(), serialize_pretty(outline)?));
    }
    if let Some(ref transcript) = report.transcript {
        files.push(("transcript.json".to_owned(), serialize_pretty(transcript)?));
    }

    let entries: Vec<SupportShareEntryDigest> = files
        .iter()
        .map(|(path, bytes)| SupportShareEntryDigest {
            path: path.clone(),
            bytes: bytes.len(),
            sha256: hex_sha256(bytes),
        })
        .collect();

    let manifest = SupportShareManifest {
        schema_version: SUPPORT_SHARE_SCHEMA_VERSION,
        report_id: report.report_id.clone(),
        created_at: report.created_at.clone(),
        entries,
        redaction_proof: SupportShareRedactionProof {
            verified: true,
            entries_scanned: files.len() + 1,
            total_redactions_reported: report.redaction_summary.total_redactions,
        },
    };
    let manifest_bytes = serialize_pretty(&manifest)?;
    files.insert(0, ("support-share.json".to_owned(), manifest_bytes));

    // Fail-closed post-redaction leak scan across EVERY final serialized archive entry.
    for (name, bytes) in &files {
        let Ok(text) = std::str::from_utf8(bytes) else {
            return Err(SupportShareError::RedactionVerificationFailed);
        };
        let check_ok = if name.ends_with(".json") {
            let Ok(parsed) = serde_json::from_str::<serde_json::Value>(text) else {
                return Err(SupportShareError::RedactionVerificationFailed);
            };
            scrubber.is_clean_json("", &parsed, name == "support-share.json")
        } else {
            scrubber.is_clean_text(text, false)
        };
        if !check_ok {
            return Err(SupportShareError::RedactionVerificationFailed);
        }
    }

    let zip_bytes = write_support_share_zip(&files)?;
    if zip_bytes.len() > MAX_SUPPORT_SHARE_ZIP_BYTES {
        return Err(SupportShareError::ArchiveTooLarge);
    }

    Ok((
        SupportShareBundle {
            manifest,
            report,
            autonomy,
        },
        zip_bytes,
    ))
}

/// Fail-closed leak verifier run on final serialized UTF-8 text.
/// Returns `true` ONLY when zero residual secret patterns, forbidden needles, credential URLs,
/// OS home path prefixes, or device, network, chat and person ids remain.
pub fn verify_no_residual_leaks(
    text: &str,
    forbidden_needles: &[String],
    redact_dynamic: &impl Fn(&str) -> String,
) -> bool {
    ShareScrubber::new(forbidden_needles, redact_dynamic).is_clean_text(text, true)
}

fn scrub_non_http_cred_urls(input: &str) -> String {
    const SCHEMES: &[&str] = &[
        "ws://",
        "wss://",
        "postgres://",
        "postgresql://",
        "redis://",
        "rediss://",
        "amqp://",
        "amqps://",
        "mongodb://",
        "mongodb+srv://",
    ];
    let mut out = input.to_owned();
    for scheme in SCHEMES {
        let mut cursor = 0usize;
        while let Some(rel) = out[cursor..].to_ascii_lowercase().find(scheme) {
            let start = cursor + rel;
            let after = start + scheme.len();
            let end = out[after..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ']'))
                .map_or(out.len(), |idx| after + idx);
            let authority = &out[after..end];
            if let Some(at_rel) = authority.find('@') {
                let slash_rel = authority.find('/');
                if slash_rel.is_none_or(|s| at_rel < s) {
                    let replacement = format!("{scheme}[REDACTED]@{}", &authority[at_rel + 1..]);
                    out.replace_range(start..end, &replacement);
                    cursor = start + replacement.len();
                    continue;
                }
            }
            cursor = end;
        }
    }
    out
}

fn contains_non_http_cred_url(lower: &str) -> bool {
    const SCHEMES: &[&str] = &[
        "ws://",
        "wss://",
        "postgres://",
        "postgresql://",
        "redis://",
        "rediss://",
        "amqp://",
        "amqps://",
        "mongodb://",
        "mongodb+srv://",
    ];
    for scheme in SCHEMES {
        let mut cursor = 0usize;
        while let Some(rel) = lower[cursor..].find(scheme) {
            let after = cursor + rel + scheme.len();
            let end = lower[after..]
                .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ']'))
                .map_or(lower.len(), |idx| after + idx);
            let authority = &lower[after..end];
            if let Some(at_rel) = authority.find('@') {
                let slash_rel = authority.find('/');
                if slash_rel.is_none_or(|s| at_rel < s) && !authority[..at_rel].contains("redacted")
                {
                    return true;
                }
            }
            cursor = end;
        }
    }
    false
}

fn scrub_extended_home_paths(input: &str) -> String {
    const PREFIXES: &[&str] = &[
        "/Users/",
        "/home/",
        "/root/",
        "C:\\Users\\",
        "c:\\users\\",
        "%2FUsers%2F",
        "%2fusers%2f",
        "%2Fhome%2F",
        "%2fhome%2f",
        "%2Froot%2F",
        "%2froot%2f",
    ];
    let mut out = input.to_owned();
    for prefix in PREFIXES {
        let mut cursor = 0usize;
        while let Some(rel) = out[cursor..].find(prefix) {
            let start = cursor + rel;
            let after = start + prefix.len();
            let end = out[after..]
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '>' | ']' | ',')
                })
                .map_or(out.len(), |idx| after + idx);
            out.replace_range(start..end, "[REDACTED_PATH]");
            cursor = start + "[REDACTED_PATH]".len();
        }
    }
    out
}

fn serialize_pretty(value: &impl Serialize) -> Result<Vec<u8>, SupportShareError> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| SupportShareError::ArchiveWriteFailed(e.to_string()))?;
    bytes.push(b'\n');
    Ok(bytes)
}

fn hex_sha256(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

fn write_support_share_zip(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, SupportShareError> {
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .unix_permissions(0o644);
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(name, options)
            .map_err(|e| SupportShareError::ArchiveWriteFailed(e.to_string()))?;
        zip.write_all(bytes)
            .map_err(|e| SupportShareError::ArchiveWriteFailed(e.to_string()))?;
    }
    let cursor = zip
        .finish()
        .map_err(|e| SupportShareError::ArchiveWriteFailed(e.to_string()))?;
    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::problem_report::{
        PrivateLiterals, ProblemReportCategory, ProblemReportInput, build_problem_report,
    };

    #[test]
    fn support_share_double_scrubs_dynamic_secrets_paths_and_builds_verified_zip() {
        let base = build_problem_report(ProblemReportInput {
            request: ProblemReportRequest {
                category: ProblemReportCategory::Broken,
                summary: "Failed connecting to postgres://admin:s3cr3t@db.internal:5432/app from c:\\users\\alice\\proj with ui_tok_xyz123 and VAULT_LIVE_SECRET"
                    .into(),
                thread_id: None,
                include_diagnostics: true,
                include_thread_outline: false,
                include_redacted_transcript: false,
            },
            diagnostics: Some(serde_json::json!({
                "path": "/root/.ssh/id_rsa",
                "encoded": "file://%2FUsers%2Falice%2Fsecret.txt",
                "ws": "wss://user:pass@relay.example.com/live"
            })),
            thread_outline: None,
            transcript_turns: Vec::new(),
            private_literals: PrivateLiterals::default(),
        });

        let needles = vec!["ui_tok_xyz123".to_owned()];
        let (bundle, zip_bytes) = build_support_share(
            base,
            Some(BotAutonomyDiagnostics::default()),
            &needles,
            |s| s.replace("VAULT_LIVE_SECRET", "[REDACTED_VAULT]"),
        )
        .expect("verified support share bundle");

        assert!(bundle.manifest.redaction_proof.verified);
        assert!(
            bundle
                .manifest
                .entries
                .iter()
                .any(|e| e.path == "autonomy.json")
        );
        assert!(
            bundle
                .manifest
                .entries
                .iter()
                .any(|e| e.path == "report.json")
        );
        assert!(!bundle.report.summary.contains("s3cr3t"));
        assert!(!bundle.report.summary.contains("ui_tok_xyz123"));
        assert!(!bundle.report.summary.contains("VAULT_LIVE_SECRET"));
        assert!(
            !bundle
                .report
                .summary
                .to_ascii_lowercase()
                .contains("c:\\users\\")
        );

        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(zip_bytes)).unwrap();
        let mut manifest_text = String::new();
        std::io::Read::read_to_string(
            &mut archive.by_name("support-share.json").unwrap(),
            &mut manifest_text,
        )
        .unwrap();
        assert!(manifest_text.contains("\"verified\": true"));
    }

    #[test]
    fn leak_verifier_fails_closed_on_residual_token_or_home_path() {
        let needles = vec!["live_ui_token_999".to_owned()];
        assert!(!verify_no_residual_leaks(
            "leaked live_ui_token_999 here",
            &needles,
            &str::to_owned
        ));
        assert!(!verify_no_residual_leaks(
            "path /Users/bob/docs",
            &[],
            &str::to_owned
        ));
        assert!(!verify_no_residual_leaks(
            "redis://default:pw123@cache.local:6379",
            &[],
            &str::to_owned
        ));
        assert!(verify_no_residual_leaks(
            "clean redacted diagnostics summary [REDACTED_PATH]",
            &needles,
            &str::to_owned
        ));
    }
}
