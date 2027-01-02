//! Target masking and bounded private JSONL audit logging for per-bot approval rule matches and
//! policy-triggered pauses. Raw targets and qualifier values never appear verbatim in audit logs.

use std::io::Write;
use std::path::{Path, PathBuf};

use goat2_contracts::BotId;
use goat2_host_kit::durable_fs::write_file_atomic_private;
use goat2_host_kit::util::redact_url_credentials;
use goat2_secret_redaction::redact_diagnostic;
use serde::{Deserialize, Serialize};

use super::validate::{fingerprint_prefix, is_safe_bot_segment};

pub const AUDIT_SCHEMA_VERSION: u32 = 1;
const MAX_AUDIT_LINES: usize = 256;

/// Outcome recorded in the per-bot approval rules audit log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuleAuditOutcome {
    AutoApproved,
    AutoPausedPolicyAlwaysAsk,
    RuleCreated,
    RulePaused,
    RuleResumed,
    RuleRemoved,
}

/// One masked audit record written to `<dataDir>/bots/<botId>/approval-rules-audit.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuleAuditEntry {
    pub schema_version: u32,
    pub at_ms: i64,
    pub bot_id: BotId,
    pub rule_id: Option<String>,
    pub fingerprint_prefix: Option<String>,
    pub request_kind: Option<String>,
    pub action: Option<String>,
    pub masked_target: String,
    pub outcome: RuleAuditOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Masks a target for audit logging: applies secret redaction + URL credential redaction, then
/// structurally replaces the payload so unrecognised paths/emails/IDs never appear verbatim.
pub fn mask_target_for_audit(
    raw_target: &str,
    host_redactor: Option<&dyn Fn(&str) -> String>,
) -> String {
    let step1 = match host_redactor {
        Some(f) => f(raw_target),
        None => raw_target.to_owned(),
    };
    let step2 = redact_diagnostic(&step1);
    let step3 = redact_url_credentials(&step2);
    let byte_len = raw_target.len();
    let safe_prefix = step3
        .split_once("://")
        .map(|(scheme, _)| scheme)
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 16
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-')
        });
    match safe_prefix {
        Some(scheme) => format!("{scheme}://***[masked:{byte_len}B]"),
        None => format!("***[masked:{byte_len}B]"),
    }
}

pub fn audit_log_path(data_dir: &Path, bot_id: &BotId) -> Result<PathBuf, String> {
    if !is_safe_bot_segment(bot_id) {
        return Err("invalid bot_id for audit log path".into());
    }
    Ok(data_dir
        .join("bots")
        .join(bot_id.as_str())
        .join("approval-rules-audit.jsonl"))
}

pub fn append_audit_entry(data_dir: &Path, entry: &RuleAuditEntry) -> Result<(), String> {
    let path = audit_log_path(data_dir, &entry.bot_id)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create audit dir failed: {e}"))?;
    }
    let mut lines: Vec<String> = match std::fs::read_to_string(&path) {
        Ok(content) => content
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("read audit log failed: {e}")),
    };
    let encoded = serde_json::to_string(entry).map_err(|e| format!("encode audit entry: {e}"))?;
    lines.push(encoded);
    if lines.len() > MAX_AUDIT_LINES {
        let drop_count = lines.len() - MAX_AUDIT_LINES;
        lines.drain(..drop_count);
    }
    let mut buf = Vec::new();
    for line in &lines {
        let _ = writeln!(&mut buf, "{line}");
    }
    write_file_atomic_private(&path, &buf)
        .map_err(|e| format!("write approval rule audit log failed: {e}"))?;
    tracing::info!(
        target: "goat2_host_bot::approval_rules",
        bot_id = %entry.bot_id,
        rule_id = entry.rule_id.as_deref().unwrap_or("-"),
        fp = entry.fingerprint_prefix.as_deref().unwrap_or("-"),
        outcome = ?entry.outcome,
        masked_target = %entry.masked_target,
        "bot approval rule audit"
    );
    Ok(())
}

pub fn read_audit_entries(data_dir: &Path, bot_id: &BotId) -> Result<Vec<RuleAuditEntry>, String> {
    let path = audit_log_path(data_dir, bot_id)?;
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("read audit log failed: {e}")),
    };
    let mut out = Vec::new();
    for line in content.lines().filter(|l| !l.trim().is_empty()) {
        if let Ok(entry) = serde_json::from_str::<RuleAuditEntry>(line) {
            out.push(entry);
        }
    }
    Ok(out)
}

pub struct NewRuleAudit<'a> {
    pub bot_id: &'a BotId,
    pub rule_id: Option<String>,
    pub fingerprint: Option<&'a str>,
    pub request_kind: Option<String>,
    pub action: Option<String>,
    pub masked_target: String,
    pub outcome: RuleAuditOutcome,
    pub detail: Option<String>,
    pub at_ms: i64,
}

pub fn make_audit_entry(input: NewRuleAudit<'_>) -> RuleAuditEntry {
    RuleAuditEntry {
        schema_version: AUDIT_SCHEMA_VERSION,
        at_ms: input.at_ms,
        bot_id: input.bot_id.clone(),
        rule_id: input.rule_id,
        fingerprint_prefix: input.fingerprint.map(fingerprint_prefix),
        request_kind: input.request_kind,
        action: input.action,
        masked_target: input.masked_target,
        outcome: input.outcome,
        detail: input.detail,
    }
}
