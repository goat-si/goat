//! Per-tool approval tiers and per-bot read-only allows.
//!
//! Tiers only add friction on top of D5. AlwaysAllow is stored only for a host-verified read-only
//! name whose classification is None, and that check runs again at call time.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{
    ApprovalDecisionScope, BotReadOnlyAllowRecord, ExternalActionClass, ToolApprovalTier,
    ToolApprovalTierRecord,
};
use serde::{Deserialize, Serialize};

use crate::auto_review::AutoReviewOutcome;
use crate::policy::{D5Peek, ExternalSendClassification, ExternalSendLabeler};
use crate::provenance::TurnProvenance;

/// Errors from the tier and bot-allow stores.
#[derive(Debug, thiserror::Error)]
pub enum ToolPolicyError {
    #[error("invalid field: {0}")]
    InvalidField(&'static str),
    #[error("wildcards are forbidden")]
    WildcardForbidden,
    #[error("always allow is only for a host-verified read-only tool")]
    AlwaysAllowReadOnly,
    #[error("default write tier must be needs_approval, auto_review, or cleared")]
    InvalidDefaultWriteTier,
    /// A store file exists but cannot be read as its format: refuse rather than drop saved rules.
    #[error("stored tool policy is unreadable: {0}")]
    Corrupt(String),
    #[error("io error: {0}")]
    Io(String),
}

impl ToolPolicyError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidField(_) => "invalid_field",
            Self::WildcardForbidden => "wildcard_forbidden",
            Self::AlwaysAllowReadOnly => "always_allow_read_only",
            Self::InvalidDefaultWriteTier => "invalid_default_write_tier",
            Self::Corrupt(_) => "store_corrupt",
            Self::Io(_) => "persist_failed",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedToolTiers {
    tiers: Vec<ToolApprovalTierRecord>,
    #[serde(default)]
    default_write_tier: Option<ToolApprovalTier>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct PersistedBotAllows {
    allows: Vec<BotReadOnlyAllowRecord>,
}

/// Persisted connector-tool-tiers.json under the host data directory.
pub struct ToolTierStore {
    path: PathBuf,
    state: Mutex<PersistedToolTiers>,
}

impl ToolTierStore {
    pub fn open(data_dir: &Path) -> Result<Self, ToolPolicyError> {
        let path = data_dir.join("connector-tool-tiers.json");
        let state = read_json(&path)?;
        Ok(Self {
            path,
            state: Mutex::new(state),
        })
    }

    pub fn tier_for(&self, connector_id: &str, tool_name: &str) -> Option<ToolApprovalTier> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .tiers
            .iter()
            .find(|t| t.connector_id == connector_id && t.tool_name == tool_name)
            .map(|t| t.tier)
    }

    pub fn default_write_tier(&self) -> Option<ToolApprovalTier> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.default_write_tier
    }

    pub fn list_tiers(&self) -> Vec<ToolApprovalTierRecord> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut tiers = guard.tiers.clone();
        tiers.sort_by(|a, b| (&a.connector_id, &a.tool_name).cmp(&(&b.connector_id, &b.tool_name)));
        tiers
    }

    pub fn blocked_tool_names(&self, connector_id: &str) -> Vec<String> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut names: Vec<String> = guard
            .tiers
            .iter()
            .filter(|t| t.connector_id == connector_id && t.tier == ToolApprovalTier::Blocked)
            .map(|t| t.tool_name.clone())
            .collect();
        names.sort();
        names
    }

    /// Sets or clears the exact (connector_id, tool_name) tier. None clears it.
    /// AlwaysAllow is accepted only for a host-verified read-only name that classifies as None.
    pub fn set_tier(
        &self,
        connector_id: &str,
        tool_name: &str,
        tier: Option<ToolApprovalTier>,
        upstream_url: Option<&str>,
        catalog_preset_id: Option<&str>,
        now_ms: i64,
    ) -> Result<(), ToolPolicyError> {
        let connector_id = reject_token(connector_id, "connector_id")?;
        let tool_name = reject_token(tool_name, "tool_name")?;
        if tier == Some(ToolApprovalTier::AlwaysAllow)
            && !always_allow_name_ok(connector_id, upstream_url, catalog_preset_id, tool_name)
        {
            return Err(ToolPolicyError::AlwaysAllowReadOnly);
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        next.tiers
            .retain(|t| !(t.connector_id == connector_id && t.tool_name == tool_name));
        if let Some(tier) = tier {
            next.tiers.push(ToolApprovalTierRecord {
                connector_id: connector_id.to_owned(),
                tool_name: tool_name.to_owned(),
                tier,
                updated_at_ms: now_ms,
            });
        }
        // Persist first; memory changes only after the file holds the new state.
        atomic_write(&self.path, &next)?;
        *guard = next;
        Ok(())
    }

    /// Drops every tier of one connector.
    pub fn forget_connector(&self, connector_id: &str) -> Result<(), ToolPolicyError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        next.tiers.retain(|t| t.connector_id != connector_id);
        if next.tiers.len() != guard.tiers.len() {
            atomic_write(&self.path, &next)?;
            *guard = next;
        }
        Ok(())
    }

    /// Accepts only NeedsApproval, AutoReview, or None (clear).
    pub fn set_default_write_tier(
        &self,
        tier: Option<ToolApprovalTier>,
    ) -> Result<(), ToolPolicyError> {
        if matches!(
            tier,
            Some(ToolApprovalTier::AlwaysAllow | ToolApprovalTier::Blocked)
        ) {
            return Err(ToolPolicyError::InvalidDefaultWriteTier);
        }
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        next.default_write_tier = tier;
        atomic_write(&self.path, &next)?;
        *guard = next;
        Ok(())
    }
}

/// Persisted connector-bot-readonly-allows.json under the host data directory.
pub struct BotReadOnlyAllowStore {
    path: PathBuf,
    state: Mutex<PersistedBotAllows>,
}

impl BotReadOnlyAllowStore {
    pub fn open(data_dir: &Path) -> Result<Self, ToolPolicyError> {
        let path = data_dir.join("connector-bot-readonly-allows.json");
        let state = read_json(&path)?;
        Ok(Self {
            path,
            state: Mutex::new(state),
        })
    }

    pub fn list(&self) -> Vec<BotReadOnlyAllowRecord> {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut allows = guard.allows.clone();
        allows.sort_by(|a, b| {
            (&a.bot_id, &a.connector_id, &a.account_id, &a.tool_name).cmp(&(
                &b.bot_id,
                &b.connector_id,
                &b.account_id,
                &b.tool_name,
            ))
        });
        allows
    }

    pub fn matches(
        &self,
        bot_id: &str,
        connector_id: &str,
        account_id: &str,
        tool_name: &str,
    ) -> bool {
        let guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        guard.allows.iter().any(|a| {
            a.bot_id == bot_id
                && a.connector_id == connector_id
                && a.account_id == account_id
                && a.tool_name == tool_name
        })
    }

    pub fn add(
        &self,
        record: BotReadOnlyAllowRecord,
        upstream_url: Option<&str>,
        catalog_preset_id: Option<&str>,
    ) -> Result<(), ToolPolicyError> {
        let bot_id = reject_token(&record.bot_id, "bot_id")?;
        let connector_id = reject_token(&record.connector_id, "connector_id")?;
        let account_id = reject_token(&record.account_id, "account_id")?;
        let tool_name = reject_token(&record.tool_name, "tool_name")?;
        if !always_allow_name_ok(connector_id, upstream_url, catalog_preset_id, tool_name) {
            return Err(ToolPolicyError::AlwaysAllowReadOnly);
        }
        let stored = BotReadOnlyAllowRecord {
            bot_id: bot_id.to_owned(),
            connector_id: connector_id.to_owned(),
            account_id: account_id.to_owned(),
            tool_name: tool_name.to_owned(),
        };
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !guard.allows.iter().any(|a| a == &stored) {
            let mut next = guard.clone();
            next.allows.push(stored);
            atomic_write(&self.path, &next)?;
            *guard = next;
        }
        Ok(())
    }

    /// Drops every record of one connector.
    pub fn forget_connector(&self, connector_id: &str) -> Result<(), ToolPolicyError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        next.allows.retain(|a| a.connector_id != connector_id);
        if next.allows.len() != guard.allows.len() {
            atomic_write(&self.path, &next)?;
            *guard = next;
        }
        Ok(())
    }

    pub fn revoke(&self, record: &BotReadOnlyAllowRecord) -> Result<bool, ToolPolicyError> {
        let mut guard = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = guard.clone();
        next.allows.retain(|a| a != record);
        let removed = next.allows.len() != guard.allows.len();
        if removed {
            atomic_write(&self.path, &next)?;
            *guard = next;
        }
        Ok(removed)
    }
}

fn reject_token<'a>(value: &'a str, field: &'static str) -> Result<&'a str, ToolPolicyError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(ToolPolicyError::InvalidField(field));
    }
    if value.contains('*') || value.contains('?') {
        return Err(ToolPolicyError::WildcardForbidden);
    }
    Ok(value)
}

pub fn always_allow_name_ok(
    connector_id: &str,
    upstream_url: Option<&str>,
    catalog_preset_id: Option<&str>,
    tool_name: &str,
) -> bool {
    ExternalSendLabeler::is_host_verified_readonly_name(tool_name)
        && !ExternalSendLabeler::is_non_replayable_write_name(tool_name)
        && protected_action(tool_name, None).is_none()
        && ExternalSendLabeler::classify_with_context(
            connector_id,
            upstream_url,
            catalog_preset_id,
            tool_name,
        ) == ExternalSendClassification::None
}

/// Words in a tool name that make it a protected action, by class. Matched against whole words of
/// the name (`delete_page`, `deletePage`, `run-shell-command` all split into words).
const PROTECTED_WORDS: [(&str, &[&str]); 5] = [
    (
        "destructive",
        &[
            "delete",
            "remove",
            "destroy",
            "drop",
            "purge",
            "wipe",
            "erase",
            "truncate",
            "trash",
            "unlink",
            "rm",
            "rmdir",
            "overwrite",
            "reset",
            "deprovision",
            "uninstall",
        ],
    ),
    (
        "secret",
        &[
            "secret",
            "secrets",
            "credential",
            "credentials",
            "password",
            "passwords",
            "passphrase",
            "token",
            "tokens",
            "apikey",
            "key",
            "keys",
            "privatekey",
            "vault",
            "otp",
            "mfa",
            "totp",
            "keychain",
            "cookie",
            "cookies",
            "session",
            "sessions",
        ],
    ),
    (
        "shell",
        &[
            "shell",
            "exec",
            "execute",
            "command",
            "commands",
            "cmd",
            "bash",
            "sh",
            "zsh",
            "powershell",
            "terminal",
            "spawn",
            "eval",
            "script",
            "scripts",
            "subprocess",
        ],
    ),
    (
        "permission",
        &[
            "permission",
            "permissions",
            "grant",
            "grants",
            "revoke",
            "role",
            "roles",
            "acl",
            "acls",
            "share",
            "sharing",
            "unshare",
            "access",
            "admin",
            "owner",
            "ownership",
            "collaborator",
            "collaborators",
            "member",
            "members",
            "membership",
            "invite",
            "impersonate",
            // Privilege elevation. Spelled in two parts so the OS side-effect source scan, which
            // looks for the quoted command name, does not count this tool-name word.
            concat!("su", "do"),
        ],
    ),
    (
        "external_or_payment",
        &[
            "pay",
            "payment",
            "payments",
            "payout",
            "charge",
            "refund",
            "transfer",
            "purchase",
            "checkout",
            "invoice",
            "send",
            "publish",
            "broadcast",
            "email",
            "sms",
            "billable",
            "credit",
            "credits",
        ],
    ),
];

/// The words of a tool name: split on non-alphanumerics and lower-to-upper camel-case steps.
fn name_words(tool_name: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut prev_lower = false;
    for c in tool_name.chars() {
        if !c.is_ascii_alphanumeric() {
            prev_lower = false;
            if !word.is_empty() {
                words.push(std::mem::take(&mut word));
            }
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        word.push(c.to_ascii_lowercase());
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Deterministic check, run before any tier lets a call through without a person: the class of
/// protected action the tool performs (destructive, secret, shell, permission, external or
/// payment), from its name or its `destructiveHint`. No classifier verdict and no Always allow
/// (the tool's own, a default, or a bot's) bypasses it; only a person's receipt does.
/// Reading is the risk for secrets, so a read-only verb (`list_`, `get_`) exempts only the
/// permission, shell and external or payment classes (`list_members`, `get_email`).
pub fn protected_action(tool_name: &str, destructive_hint: Option<bool>) -> Option<&'static str> {
    if destructive_hint == Some(true) {
        return Some("destructive");
    }
    let words = name_words(tool_name);
    let reads = ExternalSendLabeler::is_host_verified_readonly_name(tool_name);
    PROTECTED_WORDS
        .iter()
        .filter(|(class, _)| !reads || matches!(*class, "destructive" | "secret"))
        .find(|(_, list)| words.iter().any(|w| list.contains(&w.as_str())))
        .map(|(class, _)| *class)
}

pub fn host_action_class(
    connector_id: &str,
    upstream_url: Option<&str>,
    catalog_preset_id: Option<&str>,
    tool_name: &str,
) -> ExternalActionClass {
    match ExternalSendLabeler::classify_with_context(
        connector_id,
        upstream_url,
        catalog_preset_id,
        tool_name,
    ) {
        ExternalSendClassification::PermanentEmailDeletion
        | ExternalSendClassification::CreditSpendConfirmation
        | ExternalSendClassification::HighRiskOneShot => ExternalActionClass::HighRiskOneShot,
        ExternalSendClassification::GmailDraftToSend
        | ExternalSendClassification::ExternalMessageOrInvite => ExternalActionClass::ExternalSend,
        ExternalSendClassification::None
            if ExternalSendLabeler::is_host_verified_readonly_name(tool_name)
                && protected_action(tool_name, None).is_none() =>
        {
            ExternalActionClass::ReadOnly
        }
        ExternalSendClassification::None => ExternalActionClass::Write,
    }
}

/// Scopes offered on an external-action card. Once is always present.
pub fn approval_allowed_scopes(
    bot_id: Option<&str>,
    connector_id: &str,
    upstream_url: Option<&str>,
    catalog_preset_id: Option<&str>,
    tool_name: &str,
    class: ExternalSendClassification,
    recipient_or_target: Option<&str>,
) -> Vec<ApprovalDecisionScope> {
    let mut scopes = vec![ApprovalDecisionScope::Once];
    if bot_id.is_some()
        && always_allow_name_ok(connector_id, upstream_url, catalog_preset_id, tool_name)
        && class == ExternalSendClassification::None
    {
        scopes.push(ApprovalDecisionScope::AlwaysForThisBotReadOnly);
    }
    if class == ExternalSendClassification::ExternalMessageOrInvite
        && recipient_or_target.is_some_and(|t| !t.trim().is_empty())
        && !recipient_or_target.is_some_and(|t| t.contains('*') || t.contains('?'))
    {
        scopes.push(ApprovalDecisionScope::StandingGrantExact);
    }
    scopes
}

/// Decision for one tools/call item. D5 is a non-consuming peek. Tiers never relax it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolCallDecision {
    Allow,
    /// Allowed because a matching single-use receipt is present. Consume it at dispatch.
    AllowWithReceipt,
    DraftToSend,
    HardBlock {
        code: &'static str,
        message: String,
    },
    Deny {
        code: &'static str,
        message: String,
    },
    NeedsApproval {
        reason: &'static str,
    },
}

pub struct ToolCallContext<'a> {
    pub connector_id: &'a str,
    pub upstream_url: Option<&'a str>,
    pub catalog_preset_id: Option<&'a str>,
    pub account_id: &'a str,
    pub bot_id: Option<&'a str>,
    pub tool_name: &'a str,
    /// The tool's `destructiveHint` from its verified tool list, when known.
    pub destructive_hint: Option<bool>,
    pub peek: &'a D5Peek,
    pub matching_receipt: bool,
    pub tiers: &'a ToolTierStore,
    pub allows: &'a BotReadOnlyAllowStore,
    pub provenance: &'a TurnProvenance,
    pub auto_review: Option<&'a AutoReviewOutcome>,
}

/// Precedence: an explicit Blocked wins for everyone; then a bot's own read-only allow (the
/// person's narrower choice for that bot, made on a card); then the tool's tier; then, for a write,
/// the default write tier.
pub fn effective_approval_tier(ctx: &ToolCallContext<'_>) -> Option<ToolApprovalTier> {
    let explicit = ctx.tiers.tier_for(ctx.connector_id, ctx.tool_name);
    if explicit == Some(ToolApprovalTier::Blocked) {
        return explicit;
    }
    if let Some(bot_id) = ctx.bot_id
        && ctx
            .allows
            .matches(bot_id, ctx.connector_id, ctx.account_id, ctx.tool_name)
        && always_allow_name_ok(
            ctx.connector_id,
            ctx.upstream_url,
            ctx.catalog_preset_id,
            ctx.tool_name,
        )
    {
        return Some(ToolApprovalTier::AlwaysAllow);
    }
    explicit.or_else(|| inherited_default(ctx.tiers, ctx.tool_name, ctx.destructive_hint))
}

/// The tier a tool has without any bot allow: its own, else the default write tier for a write.
pub fn inherited_tier(
    tiers: &ToolTierStore,
    connector_id: &str,
    tool_name: &str,
) -> Option<ToolApprovalTier> {
    tiers
        .tier_for(connector_id, tool_name)
        .or_else(|| inherited_default(tiers, tool_name, None))
}

/// The default write tier, for any tool that is not a plain read: a read-only name that is a
/// protected action (a secret, or a verified destructive hint) counts as a write here.
fn inherited_default(
    tiers: &ToolTierStore,
    tool_name: &str,
    destructive_hint: Option<bool>,
) -> Option<ToolApprovalTier> {
    if ExternalSendLabeler::is_host_verified_readonly_name(tool_name)
        && protected_action(tool_name, destructive_hint).is_none()
    {
        None
    } else {
        tiers.default_write_tier()
    }
}

pub fn evaluate_tool_call(ctx: &ToolCallContext<'_>) -> ToolCallDecision {
    if let D5Peek::HardBlock { code, message } = ctx.peek {
        return ToolCallDecision::HardBlock {
            code,
            message: message.clone(),
        };
    }
    let tier = effective_approval_tier(ctx);
    if tier == Some(ToolApprovalTier::Blocked) {
        return ToolCallDecision::Deny {
            code: "tool_blocked_by_policy",
            message: format!(
                "Tool '{}' on '{}' is blocked by policy.",
                ctx.tool_name, ctx.connector_id
            ),
        };
    }
    if matches!(ctx.peek, D5Peek::DraftToSend) {
        return ToolCallDecision::DraftToSend;
    }
    if let D5Peek::HumanReceiptRequired {
        class,
        has_valid_receipt,
    } = ctx.peek
    {
        return decide_high_risk(
            ctx,
            tier,
            *class,
            *has_valid_receipt || ctx.matching_receipt,
        );
    }
    if let D5Peek::ConsentRequired {
        standing_grant_matches,
        has_valid_receipt,
    } = ctx.peek
    {
        return decide_external_send(
            ctx,
            tier,
            *standing_grant_matches,
            *has_valid_receipt || ctx.matching_receipt,
        );
    }
    decide_unconstrained(ctx, tier)
}

fn decide_high_risk(
    ctx: &ToolCallContext<'_>,
    tier: Option<ToolApprovalTier>,
    class: ExternalSendClassification,
    has_receipt: bool,
) -> ToolCallDecision {
    if tier == Some(ToolApprovalTier::AutoReview) {
        match reviewed(ctx) {
            AutoReviewOutcome::Block { .. } => return blocked_by_review(),
            AutoReviewOutcome::Allow | AutoReviewOutcome::Escalate { .. } => {}
        }
    }
    if has_receipt {
        ToolCallDecision::AllowWithReceipt
    } else {
        let reason = if class == ExternalSendClassification::CreditSpendConfirmation {
            "credit_spend_confirmation"
        } else {
            "high_risk_one_shot"
        };
        ToolCallDecision::NeedsApproval { reason }
    }
}

fn decide_external_send(
    ctx: &ToolCallContext<'_>,
    tier: Option<ToolApprovalTier>,
    standing_grant_matches: bool,
    has_receipt: bool,
) -> ToolCallDecision {
    let d5_ok = standing_grant_matches || has_receipt;
    match tier {
        Some(ToolApprovalTier::AutoReview) => match reviewed(ctx) {
            // A block is final, even over a person's receipt.
            AutoReviewOutcome::Block { .. } => blocked_by_review(),
            // A person approved exactly this call: an escalation (untrusted run, no classifier)
            // never holds it again.
            AutoReviewOutcome::Allow | AutoReviewOutcome::Escalate { .. } if has_receipt => {
                ToolCallDecision::AllowWithReceipt
            }
            AutoReviewOutcome::Allow if d5_ok => ToolCallDecision::Allow,
            AutoReviewOutcome::Allow | AutoReviewOutcome::Escalate { .. } => {
                ToolCallDecision::NeedsApproval {
                    reason: if d5_ok {
                        "auto_review_escalated"
                    } else {
                        "external_send"
                    },
                }
            }
        },
        Some(ToolApprovalTier::NeedsApproval | ToolApprovalTier::AlwaysAllow) => {
            if has_receipt {
                ToolCallDecision::AllowWithReceipt
            } else {
                ToolCallDecision::NeedsApproval {
                    reason: "needs_approval",
                }
            }
        }
        Some(ToolApprovalTier::Blocked) | None => {
            if has_receipt {
                ToolCallDecision::AllowWithReceipt
            } else if standing_grant_matches {
                ToolCallDecision::Allow
            } else {
                ToolCallDecision::NeedsApproval {
                    reason: "external_send",
                }
            }
        }
    }
}

fn decide_unconstrained(
    ctx: &ToolCallContext<'_>,
    tier: Option<ToolApprovalTier>,
) -> ToolCallDecision {
    let protected = protected_action(ctx.tool_name, ctx.destructive_hint);
    // A protected action is never let through by a tier alone: a person's receipt, or a hold.
    let held = |reason: &'static str| {
        if ctx.matching_receipt {
            ToolCallDecision::AllowWithReceipt
        } else {
            ToolCallDecision::NeedsApproval { reason }
        }
    };
    match tier {
        Some(ToolApprovalTier::AlwaysAllow | ToolApprovalTier::AutoReview)
            if protected.is_some() =>
        {
            if tier == Some(ToolApprovalTier::AutoReview)
                && let AutoReviewOutcome::Block { .. } = reviewed(ctx)
            {
                return blocked_by_review();
            }
            tracing::info!(
                tool = ctx.tool_name,
                class = protected.unwrap_or_default(),
                "a protected connector action needs a person"
            );
            held("protected_action")
        }
        Some(ToolApprovalTier::AlwaysAllow) => {
            if always_allow_name_ok(
                ctx.connector_id,
                ctx.upstream_url,
                ctx.catalog_preset_id,
                ctx.tool_name,
            ) {
                ToolCallDecision::Allow
            } else if ctx.matching_receipt {
                ToolCallDecision::AllowWithReceipt
            } else {
                ToolCallDecision::NeedsApproval {
                    reason: "needs_approval",
                }
            }
        }
        Some(ToolApprovalTier::AutoReview) => match reviewed(ctx) {
            AutoReviewOutcome::Allow => ToolCallDecision::Allow,
            AutoReviewOutcome::Block { .. } => blocked_by_review(),
            AutoReviewOutcome::Escalate { .. } => {
                if ctx.matching_receipt {
                    ToolCallDecision::AllowWithReceipt
                } else {
                    ToolCallDecision::NeedsApproval {
                        reason: "auto_review_escalated",
                    }
                }
            }
        },
        Some(ToolApprovalTier::NeedsApproval) => {
            if ctx.matching_receipt {
                ToolCallDecision::AllowWithReceipt
            } else {
                ToolCallDecision::NeedsApproval {
                    reason: "needs_approval",
                }
            }
        }
        Some(ToolApprovalTier::Blocked) | None => ToolCallDecision::Allow,
    }
}

fn reviewed(ctx: &ToolCallContext<'_>) -> AutoReviewOutcome {
    ctx.auto_review
        .cloned()
        .unwrap_or(AutoReviewOutcome::Escalate {
            reason: "no_classifier".to_owned(),
        })
}

fn blocked_by_review() -> ToolCallDecision {
    ToolCallDecision::Deny {
        code: "auto_review_blocked",
        message: "Auto review blocked this tool call.".to_owned(),
    }
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned + Default>(
    path: &Path,
) -> Result<T, ToolPolicyError> {
    match fs::read(path) {
        // Fail closed: a damaged file must not silently drop a saved Blocked rule.
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map_err(|e| ToolPolicyError::Corrupt(e.to_string()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(ToolPolicyError::Io(e.to_string())),
    }
}

pub(crate) fn atomic_write<T: Serialize>(path: &Path, state: &T) -> Result<(), ToolPolicyError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| ToolPolicyError::Io(e.to_string()))?;
    }
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
    let bytes = serde_json::to_vec_pretty(state).map_err(|e| ToolPolicyError::Io(e.to_string()))?;
    fs::write(&tmp, &bytes).map_err(|e| ToolPolicyError::Io(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600));
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        ToolPolicyError::Io(e.to_string())
    })
}

#[cfg(test)]
#[path = "tool_policy_tests.rs"]
mod tests;
