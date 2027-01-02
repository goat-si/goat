//! Opt-in staged recovery for mid-session `policy_refusal` failures.
//!
//! When a provider refuses a single turn mid-session (`POLICY_REFUSAL`), the raw refused prompt
//! delivery remains in the conversation history and can cause subsequent turns on the same thread
//! to re-refuse. Because policy refusals are non-retryable by default, recovery is strictly
//! **opt-in** ([PolicyRefusalRecoveryConfig::enabled] defaults to `false`) and **staged**:
//!
//! 1. Callers stage a recovery plan via [PolicyRefusalRecoverySession::stage_recovery] without
//!    mutating live session history.
//! 2. The staged plan strips **only** the refused turn's prompt/delivery, refused/partial
//!    assistant output, and any unexecuted tool calls, while preserving:
//!    - Every prior and unrelated turn verbatim.
//!    - Every executed or dispatched tool receipt as an immutable [ExecutedToolReceipt] (so
//!      side-effecting tools that already ran before a mid-turn refusal are never re-executed and
//!      no unpaired `tool_use` entry is left behind).
//! 3. Callers explicitly [PolicyRefusalRecoverySession::commit] (recording non-rerun call ids) or
//!    [PolicyRefusalRecoverySession::rollback] to leave live state untouched.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::ProviderFailure;

/// Default maximum number of staged policy-refusal recoveries allowed per session once opted in.
pub const DEFAULT_MAX_REFUSAL_RECOVERIES: u32 = 3;

/// Opt-in configuration governing mid-session `policy_refusal` staged recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PolicyRefusalRecoveryConfig {
    /// Must be explicitly enabled (`true`) to allow staging recovery; defaults to `false`.
    pub enabled: bool,
    /// Upper bound on committed recoveries within one session.
    pub max_recoveries_per_session: u32,
}

impl Default for PolicyRefusalRecoveryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_recoveries_per_session: DEFAULT_MAX_REFUSAL_RECOVERIES,
        }
    }
}

impl PolicyRefusalRecoveryConfig {
    /// Returns an opt-in configuration with [DEFAULT_MAX_REFUSAL_RECOVERIES].
    pub fn opt_in() -> Self {
        Self {
            enabled: true,
            max_recoveries_per_session: DEFAULT_MAX_REFUSAL_RECOVERIES,
        }
    }
}

/// Side-effect disposition of a tool call recorded in session context.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolExecutionDisposition {
    /// Dispatched and finished with a receipt; side effects may have occurred — never re-run.
    Executed,
    /// Dispatched or execution state cannot be disproved; side effects cannot be ruled out —
    /// never re-run automatically.
    DispatchedUnknown,
    /// Proven never dispatched (aborted prior to execution); safe to strip with a refused turn.
    NotExecuted,
}

impl ToolExecutionDisposition {
    /// Returns `true` when this tool call must be preserved as a receipt and forbidden from
    /// automatic re-execution.
    pub const fn must_retain_receipt(self) -> bool {
        matches!(self, Self::Executed | Self::DispatchedUnknown)
    }
}

/// Immutable factual receipt of a tool call that already ran (or was dispatched) before a
/// mid-session refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutedToolReceipt {
    pub call_id: String,
    pub tool_name: String,
    pub turn_id: String,
    pub disposition: ToolExecutionDisposition,
    pub succeeded: bool,
    pub summary: String,
}

/// Engine-neutral conversation context entry evaluated by [PolicyRefusalRecoverySession].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextEntryKind {
    /// User prompt or delivered input for a turn.
    UserPrompt { input_id: String, text: String },
    /// Assistant output (normal or refused/partial).
    AssistantReply { text: String, refused: bool },
    /// Tool call issued during a turn.
    ToolCall {
        call_id: String,
        tool_name: String,
        disposition: ToolExecutionDisposition,
    },
    /// Completed tool execution result paired with a prior [Self::ToolCall].
    ToolResult {
        call_id: String,
        tool_name: String,
        succeeded: bool,
        summary: String,
    },
    /// Immutable receipt retained in context after a refused turn was stripped so the model knows
    /// this side-effecting tool already executed and must not be re-run.
    ExecutedToolReceiptNote(ExecutedToolReceipt),
    /// System/session notice preserved across turns.
    SystemNotice { text: String },
}

/// One ordered entry in the session context handed to staged refusal recovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextEntry {
    pub entry_id: String,
    pub turn_id: String,
    pub kind: ContextEntryKind,
}

/// Candidate recovery produced during staging before any live context mutation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedRefusalPlan {
    /// The refused turn whose prompt/delivery and refused output are stripped.
    pub refused_turn_id: String,
    /// Rebuilt context entries ready to replace live history upon commit.
    pub recovered_entries: Vec<ContextEntry>,
    /// Entry ids removed from the refused turn (prompt/delivery, refused reply, unexecuted tools).
    pub stripped_entry_ids: Vec<String>,
    /// All executed/dispatched tool receipts preserved across the recovered session (both earlier
    /// turns and any tools that already executed before the mid-turn refusal).
    pub preserved_tool_receipts: Vec<ExecutedToolReceipt>,
    /// Tool call ids that executed or were dispatched and MUST NEVER be re-executed.
    pub non_rerun_call_ids: BTreeSet<String>,
}

/// Finalized result returned by [PolicyRefusalRecoverySession::commit].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedRefusalRecovery {
    pub refused_turn_id: String,
    pub recoveries_used: u32,
    pub recovered_entries: Vec<ContextEntry>,
    pub stripped_entry_ids: Vec<String>,
    pub preserved_tool_receipts: Vec<ExecutedToolReceipt>,
    pub non_rerun_call_ids: BTreeSet<String>,
}

/// Observable lifecycle stage of [PolicyRefusalRecoverySession].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefusalRecoveryStage {
    Idle,
    Staged(StagedRefusalPlan),
    Committed {
        recovered_turn_id: String,
        recoveries_used: u32,
    },
    RolledBack {
        turn_id: String,
    },
}

/// Why a staged recovery request was refused or could not transition.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RefusalRecoveryError {
    #[error("policy-refusal session recovery is opt-in and disabled for this session")]
    OptInRequired,
    #[error("recovery applies only to policy_refusal failures")]
    NotPolicyRefusal,
    #[error("policy-refusal recovery budget exhausted for this session")]
    BudgetExhausted,
    #[error("a staged recovery plan is already pending; commit or rollback first")]
    AlreadyStaged,
    #[error("no staged recovery plan is pending")]
    NothingStaged,
    #[error("refused turn `{turn_id}` has no removable entries in session context")]
    TurnNotFound { turn_id: String },
}

/// Stateful, opt-in staged recovery coordinator for mid-session `policy_refusal` failures.
#[derive(Debug, Clone)]
pub struct PolicyRefusalRecoverySession {
    config: PolicyRefusalRecoveryConfig,
    stage: RefusalRecoveryStage,
    recoveries_used: u32,
    executed_call_ids: BTreeSet<String>,
}

impl Default for PolicyRefusalRecoverySession {
    fn default() -> Self {
        Self::new(PolicyRefusalRecoveryConfig::default())
    }
}

impl PolicyRefusalRecoverySession {
    /// Creates a new recovery session coordinator with the given opt-in policy.
    pub fn new(config: PolicyRefusalRecoveryConfig) -> Self {
        Self {
            config,
            stage: RefusalRecoveryStage::Idle,
            recoveries_used: 0,
            executed_call_ids: BTreeSet::new(),
        }
    }

    /// Returns the active configuration.
    pub fn config(&self) -> PolicyRefusalRecoveryConfig {
        self.config
    }

    /// Returns the current recovery lifecycle stage.
    pub fn stage(&self) -> &RefusalRecoveryStage {
        &self.stage
    }

    /// Number of recoveries already committed in this session.
    pub fn recoveries_used(&self) -> u32 {
        self.recoveries_used
    }

    /// Returns `false` when `call_id` already executed or was dispatched in a recovered session
    /// and must never be re-run.
    pub fn may_execute_tool_call(&self, call_id: &str) -> bool {
        !self.executed_call_ids.contains(call_id)
    }

    /// Returns all tool call ids guarded against re-execution across committed recoveries.
    pub fn non_rerun_call_ids(&self) -> &BTreeSet<String> {
        &self.executed_call_ids
    }

    /// Computes and stages a recovery plan for `refused_turn_id` without mutating caller history.
    pub fn stage_recovery(
        &mut self,
        entries: &[ContextEntry],
        refused_turn_id: &str,
        failure: &ProviderFailure,
    ) -> Result<&StagedRefusalPlan, RefusalRecoveryError> {
        if !self.config.enabled {
            return Err(RefusalRecoveryError::OptInRequired);
        }
        if failure.code.as_deref() != Some(crate::POLICY_REFUSAL) {
            return Err(RefusalRecoveryError::NotPolicyRefusal);
        }
        if self.recoveries_used >= self.config.max_recoveries_per_session {
            return Err(RefusalRecoveryError::BudgetExhausted);
        }
        if matches!(self.stage, RefusalRecoveryStage::Staged(_)) {
            return Err(RefusalRecoveryError::AlreadyStaged);
        }

        let plan = build_staged_plan(entries, refused_turn_id)?;
        self.stage = RefusalRecoveryStage::Staged(plan);
        match &self.stage {
            RefusalRecoveryStage::Staged(staged) => Ok(staged),
            _ => Err(RefusalRecoveryError::NothingStaged),
        }
    }

    /// Commits the currently staged plan, advancing the recovery budget and locking in all
    /// executed/dispatched tool call ids so they can never be re-run.
    pub fn commit(&mut self) -> Result<CommittedRefusalRecovery, RefusalRecoveryError> {
        let stage = std::mem::replace(&mut self.stage, RefusalRecoveryStage::Idle);
        let RefusalRecoveryStage::Staged(plan) = stage else {
            self.stage = stage;
            return Err(RefusalRecoveryError::NothingStaged);
        };
        self.recoveries_used = self.recoveries_used.saturating_add(1);
        self.executed_call_ids
            .extend(plan.non_rerun_call_ids.iter().cloned());
        self.stage = RefusalRecoveryStage::Committed {
            recovered_turn_id: plan.refused_turn_id.clone(),
            recoveries_used: self.recoveries_used,
        };
        Ok(CommittedRefusalRecovery {
            refused_turn_id: plan.refused_turn_id,
            recoveries_used: self.recoveries_used,
            recovered_entries: plan.recovered_entries,
            stripped_entry_ids: plan.stripped_entry_ids,
            preserved_tool_receipts: plan.preserved_tool_receipts,
            non_rerun_call_ids: plan.non_rerun_call_ids,
        })
    }

    /// Discards the currently staged plan without consuming recovery budget or mutating live
    /// non-rerun guards.
    pub fn rollback(&mut self) -> Result<(), RefusalRecoveryError> {
        let stage = std::mem::replace(&mut self.stage, RefusalRecoveryStage::Idle);
        let RefusalRecoveryStage::Staged(plan) = stage else {
            self.stage = stage;
            return Err(RefusalRecoveryError::NothingStaged);
        };
        self.stage = RefusalRecoveryStage::RolledBack {
            turn_id: plan.refused_turn_id,
        };
        Ok(())
    }
}

/// Renders retained executed tool receipts as a concise factual context note for session
/// continuation after a refused turn is stripped. Returns `None` when `receipts` is empty.
pub fn render_preserved_tool_receipts_note(receipts: &[ExecutedToolReceipt]) -> Option<String> {
    if receipts.is_empty() {
        return None;
    }
    let mut lines = Vec::with_capacity(receipts.len() + 1);
    lines.push(
        "Previously executed tool receipts preserved from recovered session (do not re-run):"
            .to_owned(),
    );
    for receipt in receipts {
        let status = match receipt.disposition {
            ToolExecutionDisposition::Executed if receipt.succeeded => "completed",
            ToolExecutionDisposition::Executed => "failed",
            ToolExecutionDisposition::DispatchedUnknown => "dispatched_unknown_state",
            ToolExecutionDisposition::NotExecuted => "not_executed",
        };
        let summary = receipt.summary.trim();
        if summary.is_empty() {
            lines.push(format!(
                "- {} [call_id={}, turn={}, status={}]",
                receipt.tool_name, receipt.call_id, receipt.turn_id, status
            ));
        } else {
            lines.push(format!(
                "- {} [call_id={}, turn={}, status={}]: {}",
                receipt.tool_name, receipt.call_id, receipt.turn_id, status, summary
            ));
        }
    }
    Some(lines.join("\n"))
}

struct ToolRecord {
    tool_name: String,
    turn_id: String,
    disposition: ToolExecutionDisposition,
    succeeded: bool,
    summary: String,
    has_result: bool,
}

fn build_staged_plan(
    entries: &[ContextEntry],
    refused_turn_id: &str,
) -> Result<StagedRefusalPlan, RefusalRecoveryError> {
    if !entries.iter().any(|entry| entry.turn_id == refused_turn_id) {
        return Err(RefusalRecoveryError::TurnNotFound {
            turn_id: refused_turn_id.to_owned(),
        });
    }

    // Collect tool call/result facts across the refused turn first so executed and dispatched
    // calls become immutable receipts while unexecuted calls are stripped cleanly.
    let mut refused_turn_tools: BTreeMap<String, ToolRecord> = BTreeMap::new();
    let mut refused_turn_tool_order: Vec<String> = Vec::new();
    for entry in entries.iter().filter(|e| e.turn_id == refused_turn_id) {
        match &entry.kind {
            ContextEntryKind::ToolCall {
                call_id,
                tool_name,
                disposition,
            } => {
                if !refused_turn_tools.contains_key(call_id) {
                    refused_turn_tool_order.push(call_id.clone());
                }
                refused_turn_tools
                    .entry(call_id.clone())
                    .and_modify(|record| {
                        if disposition.must_retain_receipt() {
                            record.disposition = *disposition;
                        }
                    })
                    .or_insert_with(|| ToolRecord {
                        tool_name: tool_name.clone(),
                        turn_id: entry.turn_id.clone(),
                        disposition: *disposition,
                        succeeded: false,
                        summary: String::new(),
                        has_result: false,
                    });
            }
            ContextEntryKind::ToolResult {
                call_id,
                tool_name,
                succeeded,
                summary,
            } => {
                if !refused_turn_tools.contains_key(call_id) {
                    refused_turn_tool_order.push(call_id.clone());
                }
                refused_turn_tools
                    .entry(call_id.clone())
                    .and_modify(|record| {
                        record.disposition = ToolExecutionDisposition::Executed;
                        record.succeeded = *succeeded;
                        record.summary = summary.clone();
                        record.has_result = true;
                    })
                    .or_insert_with(|| ToolRecord {
                        tool_name: tool_name.clone(),
                        turn_id: entry.turn_id.clone(),
                        disposition: ToolExecutionDisposition::Executed,
                        succeeded: *succeeded,
                        summary: summary.clone(),
                        has_result: true,
                    });
            }
            _ => {}
        }
    }

    let mut recovered_entries = Vec::with_capacity(entries.len());
    let mut stripped_entry_ids = Vec::new();
    let mut preserved_tool_receipts = Vec::new();
    let mut non_rerun_call_ids = BTreeSet::new();
    let mut emitted_refused_receipts = BTreeSet::new();

    // Track prior-turn tool outcomes so `preserved_tool_receipts` reflects every executed tool
    // surviving in the recovered session.
    let mut prior_results: BTreeMap<String, (bool, String)> = BTreeMap::new();
    for entry in entries.iter().filter(|e| e.turn_id != refused_turn_id) {
        if let ContextEntryKind::ToolResult {
            call_id,
            succeeded,
            summary,
            ..
        } = &entry.kind
        {
            prior_results.insert(call_id.clone(), (*succeeded, summary.clone()));
        }
    }

    for entry in entries {
        if entry.turn_id != refused_turn_id {
            match &entry.kind {
                ContextEntryKind::ToolCall {
                    call_id,
                    tool_name,
                    disposition,
                } => {
                    let result = prior_results.get(call_id);
                    if disposition.must_retain_receipt() || result.is_some() {
                        let effective = if result.is_some() {
                            ToolExecutionDisposition::Executed
                        } else {
                            *disposition
                        };
                        let (succeeded, summary) =
                            result.cloned().unwrap_or_else(|| (false, String::new()));
                        non_rerun_call_ids.insert(call_id.clone());
                        preserved_tool_receipts.push(ExecutedToolReceipt {
                            call_id: call_id.clone(),
                            tool_name: tool_name.clone(),
                            turn_id: entry.turn_id.clone(),
                            disposition: effective,
                            succeeded,
                            summary,
                        });
                    }
                }
                ContextEntryKind::ExecutedToolReceiptNote(receipt) => {
                    if receipt.disposition.must_retain_receipt() {
                        non_rerun_call_ids.insert(receipt.call_id.clone());
                    }
                    preserved_tool_receipts.push(receipt.clone());
                }
                _ => {}
            }
            recovered_entries.push(entry.clone());
            continue;
        }

        // Entries belonging to the refused turn.
        match &entry.kind {
            ContextEntryKind::UserPrompt { .. } | ContextEntryKind::AssistantReply { .. } => {
                stripped_entry_ids.push(entry.entry_id.clone());
            }
            ContextEntryKind::ToolCall { call_id, .. }
            | ContextEntryKind::ToolResult { call_id, .. } => {
                let retain = refused_turn_tools
                    .get(call_id)
                    .is_some_and(|rec| rec.disposition.must_retain_receipt() || rec.has_result);
                if !retain {
                    stripped_entry_ids.push(entry.entry_id.clone());
                    continue;
                }
                // Replace the refused turn's tool call/result pair with a single immutable receipt
                // note so no unpaired tool_use remains after stripping the refused prompt.
                if emitted_refused_receipts.insert(call_id.clone())
                    && let Some(rec) = refused_turn_tools.get(call_id)
                {
                    let receipt = ExecutedToolReceipt {
                        call_id: call_id.clone(),
                        tool_name: rec.tool_name.clone(),
                        turn_id: rec.turn_id.clone(),
                        disposition: if rec.has_result {
                            ToolExecutionDisposition::Executed
                        } else {
                            rec.disposition
                        },
                        succeeded: rec.succeeded,
                        summary: rec.summary.clone(),
                    };
                    non_rerun_call_ids.insert(call_id.clone());
                    preserved_tool_receipts.push(receipt.clone());
                    recovered_entries.push(ContextEntry {
                        entry_id: format!("receipt:{refused_turn_id}:{call_id}"),
                        turn_id: refused_turn_id.to_owned(),
                        kind: ContextEntryKind::ExecutedToolReceiptNote(receipt),
                    });
                }
            }
            ContextEntryKind::ExecutedToolReceiptNote(receipt) => {
                if receipt.disposition.must_retain_receipt() {
                    non_rerun_call_ids.insert(receipt.call_id.clone());
                }
                preserved_tool_receipts.push(receipt.clone());
                recovered_entries.push(entry.clone());
            }
            ContextEntryKind::SystemNotice { .. } => {
                recovered_entries.push(entry.clone());
            }
        }
    }

    // Preserve deterministic order of receipt discovery if any tool appeared without a matching
    // entry pass above (defensive no-op in normal traces).
    let _ = refused_turn_tool_order;

    if stripped_entry_ids.is_empty() {
        return Err(RefusalRecoveryError::TurnNotFound {
            turn_id: refused_turn_id.to_owned(),
        });
    }

    Ok(StagedRefusalPlan {
        refused_turn_id: refused_turn_id.to_owned(),
        recovered_entries,
        stripped_entry_ids,
        preserved_tool_receipts,
        non_rerun_call_ids,
    })
}

#[cfg(test)]
#[path = "refusal_recovery_tests.rs"]
mod tests;
