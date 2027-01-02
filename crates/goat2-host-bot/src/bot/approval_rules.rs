//! Versioned exact-match per-bot approval card rules (L1-P1-12).
//!
//! Rules fingerprint exact identifying fields (never wildcards, multiline/control values, or
//! generic/sensitive cards). Every pre-dispatch check re-reads live host settings and bot/thread
//! policy; switching to Always-Ask immediately auto-pauses active rules and logs masked targets.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use goat2_contracts::{BotId, RuntimeMode, ThreadId};
use goat2_host_core::core::Host;

use crate::bot::HostBots as _;

pub mod audit;
pub mod store;
pub mod validate;

#[cfg(test)]
#[path = "approval_rules_tests.rs"]
mod tests;

pub use audit::{
    AUDIT_SCHEMA_VERSION, RuleAuditEntry, RuleAuditOutcome, mask_target_for_audit,
    read_audit_entries,
};
pub use store::{
    BotApprovalRule, BotApprovalRulesFile, MAX_RULES_PER_BOT, PauseReason, RULES_SCHEMA_VERSION,
    RuleStatus,
};
pub use validate::{
    ApprovalCardIdentity, RuleValidationError, compute_fingerprint, fingerprint_prefix,
    validate_identity,
};

/// Per-bot synchronization locks and policy-watcher task stored inside `BotState`.
#[derive(Debug, Default)]
pub struct ApprovalRulesState {
    locks: Mutex<HashMap<BotId, Arc<Mutex<()>>>>,
    watcher_shutdown: Arc<AtomicBool>,
    watcher_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    watcher_reconciled: Arc<tokio::sync::Notify>,
}

impl ApprovalRulesState {
    fn lock_for(&self, bot_id: &BotId) -> Arc<Mutex<()>> {
        let mut guard = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Arc::clone(
            guard
                .entry(bot_id.clone())
                .or_insert_with(|| Arc::new(Mutex::new(()))),
        )
    }
}

/// Starts the live settings and bot/thread card watcher that durably auto-pauses active bot
/// approval rules immediately when live policy switches to Always-Ask, even before any card
/// is evaluated.
pub fn start(host: &Host) {
    let state = &host.bot_services().approval_rules;
    state.watcher_shutdown.store(false, Ordering::Release);
    let mut guard = state
        .watcher_task
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard.is_some() {
        return;
    }
    let host_clone = host.clone();
    let shutdown = Arc::clone(&state.watcher_shutdown);
    let reconciled = Arc::clone(&state.watcher_reconciled);
    let handle = tokio::spawn(async move {
        let mut settings_rx = host_clone.settings_store().watch();
        let mut cards_rx = host_clone.subscribe_card_updates();
        let _ = reconcile_all_bots_policy(&host_clone, goat2_host_kit::primitives::now_ms_i64());
        reconciled.notify_waiters();
        while !shutdown.load(Ordering::Acquire) {
            tokio::select! {
                res = settings_rx.changed() => {
                    if res.is_err() || shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    let _ = reconcile_all_bots_policy(
                        &host_clone,
                        goat2_host_kit::primitives::now_ms_i64(),
                    );
                    reconciled.notify_waiters();
                }
                update = cards_rx.recv() => {
                    if shutdown.load(Ordering::Acquire) {
                        break;
                    }
                    match update {
                        Ok(crate::api::CardUpdate::BotChanged(bot)) => {
                            let _ = reconcile_policy_for_bot(
                                &host_clone,
                                &bot.bot_id,
                                Some(&bot.session_thread_id),
                                goat2_host_kit::primitives::now_ms_i64(),
                            );
                            reconciled.notify_waiters();
                        }
                        Ok(crate::api::CardUpdate::Changed(card)) => {
                            if let Some(bot_id) = card.bot_id.as_ref() {
                                let _ = reconcile_policy_for_bot(
                                    &host_clone,
                                    bot_id,
                                    Some(&card.id),
                                    goat2_host_kit::primitives::now_ms_i64(),
                                );
                                reconciled.notify_waiters();
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            let _ = reconcile_all_bots_policy(
                                &host_clone,
                                goat2_host_kit::primitives::now_ms_i64(),
                            );
                            reconciled.notify_waiters();
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => {}
                    }
                }
            }
        }
    });
    *guard = Some(handle);
}

/// Stops the live settings watcher on host shutdown.
pub fn shutdown(host: &Host) {
    let state = &host.bot_services().approval_rules;
    state.watcher_shutdown.store(true, Ordering::Release);
    if let Some(handle) = state
        .watcher_task
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    {
        handle.abort();
    }
}

/// Reconciles live policy for all bots (registered and persisted rule dirs), immediately
/// auto-pausing active rules for any bot whose live policy is Always-Ask.
pub fn reconcile_all_bots_policy(host: &Host, now_ms: i64) -> Result<usize, String> {
    let mut bot_ids: HashSet<BotId> = crate::api::WsHost::bots(host)
        .into_iter()
        .map(|b| b.bot_id)
        .collect();
    let bots_dir = host.options().data_dir.join("bots");
    if let Ok(entries) = std::fs::read_dir(&bots_dir) {
        for entry in entries.flatten() {
            if entry.path().join("approval-rules.json").is_file()
                && let Some(name) = entry.file_name().to_str()
            {
                let id = BotId::from(name);
                if validate::is_safe_bot_segment(&id) {
                    bot_ids.insert(id);
                }
            }
        }
    }
    let mut total = 0usize;
    for bot_id in bot_ids {
        total += reconcile_policy_for_bot(host, &bot_id, None, now_ms)?;
    }
    Ok(total)
}

/// Re-reads live policy for `bot_id` and durably pauses all active rules if Always-Ask is active.
pub fn reconcile_policy_for_bot(
    host: &Host,
    bot_id: &BotId,
    thread_id: Option<&ThreadId>,
    now_ms: i64,
) -> Result<usize, String> {
    let lock = host.bot_services().approval_rules.lock_for(bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let policy = read_live_policy(host, bot_id, thread_id);
    if !policy.always_ask {
        return Ok(0);
    }
    auto_pause_active_rules_at(&host.options().data_dir, bot_id, now_ms)
}

/// Live policy read immediately before evaluating a card for auto-approval.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveApprovalPolicy {
    pub settings_authoritative: bool,
    pub always_ask: bool,
    pub plan_mode: bool,
    pub bot_archived: bool,
    pub bot_exists: bool,
}

/// Why pre-dispatch evaluation did not auto-approve a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AskReason {
    InvalidCard(RuleValidationError),
    SettingsNotAuthoritative,
    BotUnavailable,
    PlanMode,
    PolicyAlwaysAskRulesPaused { paused_count: usize },
    StoreUnreadable(String),
    AuditWriteFailed(String),
    NoActiveMatch,
}

/// Outcome of evaluating a live approval card against a bot's exact-match rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreDispatchDecision {
    AutoApprove {
        rule_id: String,
        rule_version: u32,
        fingerprint: String,
        masked_target: String,
    },
    Ask(AskReason),
}

fn is_always_ask_mode(mode: &RuntimeMode) -> bool {
    matches!(
        mode,
        RuntimeMode::ApprovalRequired | RuntimeMode::Unknown(_)
    )
}

/// Re-reads live host settings, live `BotProfile`, and optional live `ThreadCard` right before
/// dispatch (never trusts cached policy).
pub fn read_live_policy(
    host: &Host,
    bot_id: &BotId,
    thread_id: Option<&ThreadId>,
) -> LiveApprovalPolicy {
    let settings_store = host.settings_store();
    let settings_authoritative = settings_store.is_authoritative();
    let settings = settings_store.get();
    let bot = host.bot(bot_id);
    let bot_exists = bot.is_some();
    let bot_archived = bot.as_ref().is_some_and(|b| b.archived_at.is_some());
    let bot_always_ask = bot.as_ref().is_some_and(|b| {
        b.final_confirm || b.runtime_mode.as_ref().is_some_and(is_always_ask_mode)
    });
    let thread_card = thread_id.and_then(|tid| host.store().card(tid));
    let thread_always_ask = thread_card
        .as_ref()
        .is_some_and(|card| is_always_ask_mode(&card.engine.runtime_mode));
    let plan_mode = thread_id.is_some_and(|tid| host.is_thread_in_plan_mode(tid));
    LiveApprovalPolicy {
        settings_authoritative,
        always_ask: settings.final_confirm || bot_always_ask || thread_always_ask,
        plan_mode,
        bot_archived,
        bot_exists,
    }
}

/// Creates a new active exact-match approval rule for `identity.bot_id`.
pub fn create_rule(
    host: &Host,
    identity: ApprovalCardIdentity,
    now_ms: i64,
) -> Result<BotApprovalRule, String> {
    let lock = host
        .bot_services()
        .approval_rules
        .lock_for(&identity.bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let redact = |s: &str| host.approval_values().redact(s);
    create_rule_at(&host.options().data_dir, identity, now_ms, Some(&redact))
}

/// Path-backed rule creation helper (used by both host API and focused tests).
pub fn create_rule_at(
    data_dir: &Path,
    identity: ApprovalCardIdentity,
    now_ms: i64,
    host_redactor: Option<&dyn Fn(&str) -> String>,
) -> Result<BotApprovalRule, String> {
    let fingerprint = compute_fingerprint(&identity).map_err(|e| e.to_string())?;
    let mut file = store::load_rules_file(data_dir, &identity.bot_id)?;
    if file.rules.iter().any(|r| r.fingerprint == fingerprint) {
        return Err("an approval rule with this exact fingerprint already exists".into());
    }
    if file.rules.len() >= MAX_RULES_PER_BOT {
        return Err(format!(
            "bot already has the maximum of {MAX_RULES_PER_BOT} approval rules"
        ));
    }
    let rule = BotApprovalRule {
        id: format!("arule_{}", uuid::Uuid::new_v4().simple()),
        version: 1,
        identity: identity.clone(),
        fingerprint: fingerprint.clone(),
        status: RuleStatus::Active,
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        last_matched_at_ms: None,
    };
    file.rules.push(rule.clone());
    store::save_rules_file(data_dir, &file)?;
    let masked = mask_target_for_audit(&identity.target, host_redactor);
    let _ = audit::append_audit_entry(
        data_dir,
        &audit::make_audit_entry(audit::NewRuleAudit {
            bot_id: &identity.bot_id,
            rule_id: Some(rule.id.clone()),
            fingerprint: Some(&fingerprint),
            request_kind: Some(identity.request_kind),
            action: Some(identity.action),
            masked_target: masked,
            outcome: RuleAuditOutcome::RuleCreated,
            detail: None,
            at_ms: now_ms,
        }),
    );
    Ok(rule)
}

/// Lists all persisted exact-match approval rules for `bot_id`.
pub fn list_rules(host: &Host, bot_id: &BotId) -> Result<Vec<BotApprovalRule>, String> {
    let lock = host.bot_services().approval_rules.lock_for(bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(store::load_rules_file(&host.options().data_dir, bot_id)?.rules)
}

/// Explicitly pauses one rule by id.
pub fn pause_rule(
    host: &Host,
    bot_id: &BotId,
    rule_id: &str,
    now_ms: i64,
) -> Result<BotApprovalRule, String> {
    let lock = host.bot_services().approval_rules.lock_for(bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let redact = |s: &str| host.approval_values().redact(s);
    set_rule_paused_at(
        &host.options().data_dir,
        bot_id,
        rule_id,
        true,
        now_ms,
        Some(&redact),
    )
}

/// Explicitly resumes a paused rule (never triggered automatically after Always-Ask).
pub fn resume_rule(
    host: &Host,
    bot_id: &BotId,
    rule_id: &str,
    now_ms: i64,
) -> Result<BotApprovalRule, String> {
    let lock = host.bot_services().approval_rules.lock_for(bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let redact = |s: &str| host.approval_values().redact(s);
    set_rule_paused_at(
        &host.options().data_dir,
        bot_id,
        rule_id,
        false,
        now_ms,
        Some(&redact),
    )
}

pub fn set_rule_paused_at(
    data_dir: &Path,
    bot_id: &BotId,
    rule_id: &str,
    paused: bool,
    now_ms: i64,
    host_redactor: Option<&dyn Fn(&str) -> String>,
) -> Result<BotApprovalRule, String> {
    let mut file = store::load_rules_file(data_dir, bot_id)?;
    let rule = file
        .rules
        .iter_mut()
        .find(|r| r.id == rule_id)
        .ok_or_else(|| format!("approval rule '{rule_id}' not found"))?;
    rule.status = if paused {
        RuleStatus::Paused {
            reason: PauseReason::UserPaused,
            paused_at_ms: now_ms,
        }
    } else {
        RuleStatus::Active
    };
    rule.version = rule.version.saturating_add(1);
    rule.updated_at_ms = now_ms;
    let updated = rule.clone();
    store::save_rules_file(data_dir, &file)?;
    let masked = mask_target_for_audit(&updated.identity.target, host_redactor);
    let _ = audit::append_audit_entry(
        data_dir,
        &audit::make_audit_entry(audit::NewRuleAudit {
            bot_id,
            rule_id: Some(updated.id.clone()),
            fingerprint: Some(&updated.fingerprint),
            request_kind: Some(updated.identity.request_kind.clone()),
            action: Some(updated.identity.action.clone()),
            masked_target: masked,
            outcome: if paused {
                RuleAuditOutcome::RulePaused
            } else {
                RuleAuditOutcome::RuleResumed
            },
            detail: None,
            at_ms: now_ms,
        }),
    );
    Ok(updated)
}

/// Removes an approval rule by id.
pub fn remove_rule(
    host: &Host,
    bot_id: &BotId,
    rule_id: &str,
    now_ms: i64,
) -> Result<bool, String> {
    let lock = host.bot_services().approval_rules.lock_for(bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let redact = |s: &str| host.approval_values().redact(s);
    remove_rule_at(
        &host.options().data_dir,
        bot_id,
        rule_id,
        now_ms,
        Some(&redact),
    )
}

pub fn remove_rule_at(
    data_dir: &Path,
    bot_id: &BotId,
    rule_id: &str,
    now_ms: i64,
    host_redactor: Option<&dyn Fn(&str) -> String>,
) -> Result<bool, String> {
    let mut file = store::load_rules_file(data_dir, bot_id)?;
    let Some(pos) = file.rules.iter().position(|r| r.id == rule_id) else {
        return Ok(false);
    };
    let removed = file.rules.remove(pos);
    store::save_rules_file(data_dir, &file)?;
    let masked = mask_target_for_audit(&removed.identity.target, host_redactor);
    let _ = audit::append_audit_entry(
        data_dir,
        &audit::make_audit_entry(audit::NewRuleAudit {
            bot_id,
            rule_id: Some(removed.id),
            fingerprint: Some(&removed.fingerprint),
            request_kind: Some(removed.identity.request_kind),
            action: Some(removed.identity.action),
            masked_target: masked,
            outcome: RuleAuditOutcome::RuleRemoved,
            detail: None,
            at_ms: now_ms,
        }),
    );
    Ok(true)
}

/// Auto-pauses every `Active` rule for `bot_id` when policy switches to Always-Ask.
/// Returns the number of rules transitioned from Active -> Paused.
pub fn auto_pause_active_rules_at(
    data_dir: &Path,
    bot_id: &BotId,
    now_ms: i64,
) -> Result<usize, String> {
    let mut file = store::load_rules_file(data_dir, bot_id)?;
    let mut paused_count = 0usize;
    for rule in &mut file.rules {
        if rule.status == RuleStatus::Active {
            rule.status = RuleStatus::Paused {
                reason: PauseReason::PolicySwitchedToAlwaysAsk,
                paused_at_ms: now_ms,
            };
            rule.version = rule.version.saturating_add(1);
            rule.updated_at_ms = now_ms;
            paused_count += 1;
        }
    }
    if paused_count > 0 {
        store::save_rules_file(data_dir, &file)?;
        let _ = audit::append_audit_entry(
            data_dir,
            &audit::make_audit_entry(audit::NewRuleAudit {
                bot_id,
                rule_id: None,
                fingerprint: None,
                request_kind: None,
                action: None,
                masked_target: "***[policy_switch]".to_owned(),
                outcome: RuleAuditOutcome::AutoPausedPolicyAlwaysAsk,
                detail: Some(format!("paused {paused_count} active rule(s)")),
                at_ms: now_ms,
            }),
        );
    }
    Ok(paused_count)
}

/// Re-reads live host settings + bot/thread policy and evaluates `card` pre-dispatch.
pub fn evaluate_pre_dispatch(
    host: &Host,
    thread_id: Option<&ThreadId>,
    card: &ApprovalCardIdentity,
    now_ms: i64,
) -> PreDispatchDecision {
    let lock = host.bot_services().approval_rules.lock_for(&card.bot_id);
    let _guard = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let policy = read_live_policy(host, &card.bot_id, thread_id);
    let redact = |s: &str| host.approval_values().redact(s);
    evaluate_pre_dispatch_with_policy(
        &host.options().data_dir,
        policy,
        card,
        now_ms,
        Some(&redact),
    )
}

/// Core pre-dispatch evaluator taking a freshly-read [LiveApprovalPolicy].
pub fn evaluate_pre_dispatch_with_policy(
    data_dir: &Path,
    policy: LiveApprovalPolicy,
    card: &ApprovalCardIdentity,
    now_ms: i64,
    host_redactor: Option<&dyn Fn(&str) -> String>,
) -> PreDispatchDecision {
    if !validate::is_safe_bot_segment(&card.bot_id) {
        return PreDispatchDecision::Ask(AskReason::InvalidCard(RuleValidationError::InvalidBotId));
    }
    if policy.always_ask {
        return match auto_pause_active_rules_at(data_dir, &card.bot_id, now_ms) {
            Ok(paused_count) => {
                PreDispatchDecision::Ask(AskReason::PolicyAlwaysAskRulesPaused { paused_count })
            }
            Err(err) => PreDispatchDecision::Ask(AskReason::StoreUnreadable(err)),
        };
    }
    let fingerprint = match compute_fingerprint(card) {
        Ok(fp) => fp,
        Err(err) => return PreDispatchDecision::Ask(AskReason::InvalidCard(err)),
    };
    if !policy.settings_authoritative {
        return PreDispatchDecision::Ask(AskReason::SettingsNotAuthoritative);
    }
    if !policy.bot_exists || policy.bot_archived {
        return PreDispatchDecision::Ask(AskReason::BotUnavailable);
    }
    if policy.plan_mode {
        return PreDispatchDecision::Ask(AskReason::PlanMode);
    }
    let mut file = match store::load_rules_file(data_dir, &card.bot_id) {
        Ok(f) => f,
        Err(err) => return PreDispatchDecision::Ask(AskReason::StoreUnreadable(err)),
    };
    let Some(rule) = file
        .rules
        .iter_mut()
        .find(|r| r.status == RuleStatus::Active && r.fingerprint == fingerprint)
    else {
        return PreDispatchDecision::Ask(AskReason::NoActiveMatch);
    };
    rule.last_matched_at_ms = Some(now_ms);
    let matched_id = rule.id.clone();
    let matched_version = rule.version;
    if let Err(err) = store::save_rules_file(data_dir, &file) {
        return PreDispatchDecision::Ask(AskReason::StoreUnreadable(err));
    }

    let masked_target = mask_target_for_audit(&card.target, host_redactor);
    if let Err(err) = audit::append_audit_entry(
        data_dir,
        &audit::make_audit_entry(audit::NewRuleAudit {
            bot_id: &card.bot_id,
            rule_id: Some(matched_id.clone()),
            fingerprint: Some(&fingerprint),
            request_kind: Some(card.request_kind.clone()),
            action: Some(card.action.clone()),
            masked_target: masked_target.clone(),
            outcome: RuleAuditOutcome::AutoApproved,
            detail: None,
            at_ms: now_ms,
        }),
    ) {
        return PreDispatchDecision::Ask(AskReason::AuditWriteFailed(err));
    }
    PreDispatchDecision::AutoApprove {
        rule_id: matched_id,
        rule_version: matched_version,
        fingerprint,
        masked_target,
    }
}
