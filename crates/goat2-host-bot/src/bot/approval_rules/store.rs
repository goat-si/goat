//! Versioned atomic persistence for per-bot exact-match approval rules at
//! `<dataDir>/bots/<botId>/approval-rules.json`. Fails closed on unknown schema versions,
//! tampered fingerprints, or invalid rule fields without overwriting unrecognized files.

use std::path::{Path, PathBuf};

use goat2_contracts::BotId;
use goat2_host_kit::durable_fs::write_json_atomic_private;
use serde::{Deserialize, Serialize};

use super::validate::{ApprovalCardIdentity, compute_fingerprint, is_safe_bot_segment};

pub const RULES_SCHEMA_VERSION: u32 = 1;
pub const MAX_RULES_PER_BOT: usize = 256;

/// Why a rule is currently paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PauseReason {
    UserPaused,
    PolicySwitchedToAlwaysAsk,
}

/// Lifecycle state of one persisted approval rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum RuleStatus {
    Active,
    Paused {
        reason: PauseReason,
        #[serde(rename = "pausedAtMs")]
        paused_at_ms: i64,
    },
}

/// One persisted versioned exact-match approval rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotApprovalRule {
    pub id: String,
    pub version: u32,
    pub identity: ApprovalCardIdentity,
    pub fingerprint: String,
    pub status: RuleStatus,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_matched_at_ms: Option<i64>,
}

/// On-disk versioned envelope for one bot's approval rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BotApprovalRulesFile {
    pub schema_version: u32,
    pub bot_id: BotId,
    pub rules: Vec<BotApprovalRule>,
}

impl BotApprovalRulesFile {
    pub fn empty(bot_id: BotId) -> Self {
        Self {
            schema_version: RULES_SCHEMA_VERSION,
            bot_id,
            rules: Vec::new(),
        }
    }
}

pub fn store_path(data_dir: &Path, bot_id: &BotId) -> Result<PathBuf, String> {
    if !is_safe_bot_segment(bot_id) {
        return Err("invalid bot_id for approval rules store".into());
    }
    Ok(data_dir
        .join("bots")
        .join(bot_id.as_str())
        .join("approval-rules.json"))
}

/// Loads and validates a bot's rules store fail-closed. Missing file yields an empty v1 store.
pub fn load_rules_file(data_dir: &Path, bot_id: &BotId) -> Result<BotApprovalRulesFile, String> {
    let path = store_path(data_dir, bot_id)?;
    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(BotApprovalRulesFile::empty(bot_id.clone()));
        }
        Err(e) => return Err(format!("read approval rules failed: {e}")),
    };
    let file: BotApprovalRulesFile =
        serde_json::from_slice(&bytes).map_err(|e| format!("parse approval rules failed: {e}"))?;
    if file.schema_version != RULES_SCHEMA_VERSION {
        return Err(format!(
            "unsupported approval rules schema version {}",
            file.schema_version
        ));
    }
    if &file.bot_id != bot_id {
        return Err("approval rules file bot_id mismatch".into());
    }
    if file.rules.len() > MAX_RULES_PER_BOT {
        return Err(format!(
            "approval rules count {} exceeds cap {MAX_RULES_PER_BOT}",
            file.rules.len()
        ));
    }
    for rule in &file.rules {
        if &rule.identity.bot_id != bot_id {
            return Err("rule identity bot_id mismatch".into());
        }
        let expected_fp =
            compute_fingerprint(&rule.identity).map_err(|e| format!("invalid stored rule: {e}"))?;
        if rule.fingerprint != expected_fp {
            return Err(format!("tampered fingerprint on rule {}", rule.id));
        }
    }
    Ok(file)
}

/// Atomically writes the bot's rules store with private (`0o600` / owner-only) permissions.
pub fn save_rules_file(data_dir: &Path, file: &BotApprovalRulesFile) -> Result<(), String> {
    if file.schema_version != RULES_SCHEMA_VERSION {
        return Err("refusing to write non-current approval rules schema version".into());
    }
    let path = store_path(data_dir, &file.bot_id)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("create bot dir failed: {e}"))?;
    }
    write_json_atomic_private(&path, file, true)
        .map_err(|e| format!("write approval rules failed: {e}"))
}
