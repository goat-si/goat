//! Goal mapping and the redaction and turn retargeting of engine events before publication.

use super::*;

/// Map Codex's goal; objective redaction and bounding happen together before publication.
pub(super) fn provider_goal(value: &Value) -> Option<Option<goat2_contracts::ProviderGoal>> {
    use goat2_contracts::{ProviderGoal, ProviderGoalStatus};
    if value.is_null() {
        return Some(None);
    }
    let objective = value.get("objective")?.as_str()?.trim();
    if objective.is_empty() {
        return Some(None);
    }
    let objective = objective.to_owned();
    let status = match value.get("status")?.as_str()? {
        "active" => ProviderGoalStatus::Active,
        "paused" => ProviderGoalStatus::Paused,
        "blocked" => ProviderGoalStatus::Blocked,
        "usageLimited" => ProviderGoalStatus::UsageLimited,
        "budgetLimited" => ProviderGoalStatus::BudgetLimited,
        "complete" => ProviderGoalStatus::Complete,
        _ => return None,
    };
    let count = |key| {
        value
            .get(key)?
            .as_i64()
            .map(|n| (n.max(0) as u64).min(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER))
    };
    let token_budget = match value.get("tokenBudget") {
        None => Some(None),
        Some(Value::Null) => Some(None),
        Some(_) => Some(Some(count("tokenBudget")?)),
    };
    Some(Some(ProviderGoal {
        objective,
        status,
        tokens_used: Some(count("tokensUsed")?),
        token_budget,
        time_used_seconds: Some(count("timeUsedSeconds")?),
        checks: None,
        last_check: None,
    }))
}

pub(super) fn bound_goal_objective(objective: &str) -> String {
    if objective.chars().count() > 4_000 {
        let mut bounded = goat2_contracts::text::clamp_chars(objective, 3_999);
        bounded.push('…');
        bounded
    } else {
        objective.to_owned()
    }
}

pub(super) fn redact_goal(
    redact: &Redactor,
    goal: Option<goat2_contracts::ProviderGoal>,
) -> Option<goat2_contracts::ProviderGoal> {
    goal.map(|goal| {
        let mut goal = redact.value(goal);
        goal.objective = bound_goal_objective(&goal.objective);
        goal
    })
}

#[derive(Default)]
pub(super) struct GoalDelivery {
    last: Option<Option<goat2_contracts::ProviderGoal>>,
}

impl GoalDelivery {
    pub(super) fn should_publish(&mut self, goal: &Option<goat2_contracts::ProviderGoal>) -> bool {
        if self.last.as_ref() == Some(goal) {
            return false;
        }
        self.last = Some(goal.clone());
        true
    }

    pub(super) fn recorded(
        &mut self,
        goal: &Option<goat2_contracts::ProviderGoal>,
        recorded: bool,
    ) {
        if !recorded && self.last.as_ref() == Some(goal) {
            self.last = None;
        }
    }
}

/// The turn an item, request or delta belongs to: such an event of the turn GOAT started is
/// preceded by its TurnStarted. Exhaustive, so a new event kind needs a decision here.
pub(super) fn turn_scoped(event: &EngineEvent) -> Option<&str> {
    match event {
        EngineEvent::TextDelta { turn_id, .. }
        | EngineEvent::ContentDelta { turn_id, .. }
        | EngineEvent::ItemStarted { turn_id, .. }
        | EngineEvent::ItemCompleted { turn_id, .. }
        | EngineEvent::RequestOpened { turn_id, .. }
        | EngineEvent::ProviderRetry { turn_id, .. }
        | EngineEvent::ToolWait { turn_id, .. } => Some(turn_id),
        EngineEvent::SubagentUpdate { turn_id, .. } => turn_id.as_deref(),
        // Not proof the turn ran (a turn that failed before it started also finishes), or not
        // turn content.
        EngineEvent::TurnStarted { .. }
        | EngineEvent::TurnFinished { .. }
        | EngineEvent::TokenUsage { .. }
        | EngineEvent::ProviderUsage { .. }
        | EngineEvent::ProviderUsageRouted { .. }
        | EngineEvent::AccountSignal { .. }
        | EngineEvent::ProviderCatalog { .. }
        | EngineEvent::GoalUpdated { .. }
        | EngineEvent::AuthRequired { .. }
        | EngineEvent::UsageLimited { .. }
        | EngineEvent::SessionRequestOpened { .. }
        // Sent after its turn finished; never proof a turn ran.
        | EngineEvent::PromptSuggestion { .. }
        | EngineEvent::RequestClosed { .. }
        | EngineEvent::ContinuationWithdrawn { .. }
        | EngineEvent::ContinuationRequested { .. }
        | EngineEvent::SteerUpdated { .. }
        | EngineEvent::NativeCodeModeDetected { .. }
        | EngineEvent::StartHoldChanged { .. }
        | EngineEvent::Exited { .. } => None,
    }
}

/// The turn Codex names as running when it refuses a steer for another one ("expected active
/// turn id <a> but found <b>", codex 0.167.2).
pub(super) fn active_turn_in_mismatch(message: &str) -> Option<String> {
    let (_, rest) = message.split_once("but found ")?;
    let turn = rest
        .split_whitespace()
        .next()?
        .trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
    (!turn.is_empty()).then(|| turn.to_string())
}

/// Names the run's turn in an event of one of its later Codex turns (a goal continuation), also
/// for one that arrives after that turn or the whole run ended (a native subagent the turn
/// spawned): the host matches every event, steer and stop to the run by that one turn id. The
/// item's own `providerTurnId` and its locator keep the Codex turn, so a later read finds it.
/// Exhaustive, so a new event kind needs a decision here.
pub(super) fn retarget_turn(event: &mut EngineEvent, host_turn: &dyn Fn(&str) -> Option<String>) {
    let fix = |turn: &mut String| {
        if let Some(to) = host_turn(turn) {
            *turn = to;
        }
    };
    match event {
        EngineEvent::TextDelta { turn_id, .. }
        | EngineEvent::ContentDelta { turn_id, .. }
        | EngineEvent::ItemStarted { turn_id, .. }
        | EngineEvent::ItemCompleted { turn_id, .. }
        | EngineEvent::RequestOpened { turn_id, .. }
        | EngineEvent::SteerUpdated { turn_id, .. }
        | EngineEvent::ProviderRetry { turn_id, .. }
        | EngineEvent::ToolWait { turn_id, .. }
        | EngineEvent::TurnFinished { turn_id, .. } => fix(turn_id),
        EngineEvent::PromptSuggestion { turn_id, .. } => fix(turn_id),
        EngineEvent::AuthRequired { turn_id, .. }
        | EngineEvent::UsageLimited { turn_id, .. }
        | EngineEvent::TokenUsage { turn_id, .. }
        | EngineEvent::SubagentUpdate { turn_id, .. } => {
            if let Some(turn) = turn_id {
                fix(turn);
            }
        }
        EngineEvent::TurnStarted { turn, .. } => fix(&mut turn.id),
        EngineEvent::ProviderUsage { .. }
        | EngineEvent::ProviderUsageRouted { .. }
        | EngineEvent::AccountSignal { .. }
        | EngineEvent::ProviderCatalog { .. }
        | EngineEvent::GoalUpdated { .. }
        | EngineEvent::SessionRequestOpened { .. }
        | EngineEvent::RequestClosed { .. }
        | EngineEvent::ContinuationRequested { .. }
        | EngineEvent::ContinuationWithdrawn { .. }
        | EngineEvent::NativeCodeModeDetected { .. }
        | EngineEvent::StartHoldChanged { .. }
        | EngineEvent::Exited { .. } => {}
    }
}

/// [EngineEvent] with an instance's private home replaced in every text and item. Exhaustive,
/// so a new event kind needs a decision here.
pub(super) fn redact_event(redact: &Redactor, event: EngineEvent) -> EngineEvent {
    let text = |t: String| redact.apply(&t);
    let diagnostic = |t: String| redact.diagnostic(&t);
    let item = |i: Box<goat2_contracts::TurnItem>| Box::new(redact.value(*i));
    match event {
        EngineEvent::ProviderCatalog {
            instance_id,
            session_id,
            config_epoch,
            slash_commands,
            skills,
        } => EngineEvent::ProviderCatalog {
            instance_id,
            session_id: text(session_id),
            config_epoch,
            slash_commands: redact.value(slash_commands),
            skills: redact.value(skills),
        },
        EngineEvent::TextDelta {
            turn_id,
            item_id,
            text: t,
        } => EngineEvent::TextDelta {
            turn_id,
            item_id,
            text: text(t),
        },
        EngineEvent::ContentDelta {
            turn_id,
            item_id,
            stream_kind,
            text: t,
        } => EngineEvent::ContentDelta {
            turn_id,
            item_id,
            stream_kind,
            text: text(t),
        },
        // A running item's input (a command line, a path) can name the private home as a
        // finished one can.
        EngineEvent::ItemStarted { turn_id, item: i } => EngineEvent::ItemStarted {
            turn_id,
            item: item(i),
        },
        EngineEvent::ItemCompleted {
            turn_id,
            item: i,
            locator,
        } => EngineEvent::ItemCompleted {
            turn_id,
            item: item(i),
            locator,
        },
        EngineEvent::RequestOpened {
            turn_id,
            key,
            item_id,
            kind,
            summary,
            item: i,
        } => EngineEvent::RequestOpened {
            turn_id,
            key,
            item_id,
            kind,
            summary: text(summary),
            item: i.map(item),
        },
        EngineEvent::SessionRequestOpened {
            key,
            item_id,
            kind,
            summary,
            item: i,
        } => EngineEvent::SessionRequestOpened {
            key,
            item_id,
            kind,
            summary: text(summary),
            item: i.map(item),
        },
        EngineEvent::RequestClosed { key } => EngineEvent::RequestClosed { key },
        EngineEvent::ContinuationWithdrawn { key } => EngineEvent::ContinuationWithdrawn { key },
        EngineEvent::AuthRequired {
            key,
            turn_id,
            url,
            message,
        } => EngineEvent::AuthRequired {
            key,
            turn_id,
            url: url.map(text),
            message: diagnostic(message),
        },
        EngineEvent::UsageLimited {
            turn_id,
            message,
            reset_at,
        } => EngineEvent::UsageLimited {
            turn_id,
            message: diagnostic(message),
            reset_at,
        },
        EngineEvent::TokenUsage { turn_id, usage } => EngineEvent::TokenUsage { turn_id, usage },
        EngineEvent::ProviderRetry {
            turn_id,
            mut failure,
            retry,
        } => {
            failure.message = diagnostic(failure.message);
            failure.code = failure.code.map(diagnostic);
            EngineEvent::ProviderRetry {
                turn_id,
                failure,
                retry,
            }
        }
        // Numbers, labels and times from the rate-limit payload: nothing from the home.
        EngineEvent::ProviderUsage { usage } => EngineEvent::ProviderUsage { usage },
        // An origin (no path, query or credentials) and fixed words.
        EngineEvent::ProviderUsageRouted { usage } => EngineEvent::ProviderUsageRouted { usage },
        // Holds no provider text.
        EngineEvent::AccountSignal { signal } => EngineEvent::AccountSignal { signal },
        EngineEvent::GoalUpdated { goal } => EngineEvent::GoalUpdated {
            goal: redact_goal(redact, goal),
        },
        EngineEvent::PromptSuggestion {
            turn_id,
            text: suggestion,
        } => EngineEvent::PromptSuggestion {
            turn_id,
            text: text(suggestion),
        },
        EngineEvent::SubagentUpdate {
            turn_id,
            subagent_id,
            status,
            title,
            progress,
            ..
        } => EngineEvent::SubagentUpdate {
            turn_id,
            subagent_id,
            status,
            title: title.map(text),
            progress: progress.map(text),
            // Codex reports none, so none passes here unredacted.
            detail: None,
        },
        EngineEvent::SteerUpdated {
            turn_id,
            input_ids,
            status,
        } => EngineEvent::SteerUpdated {
            turn_id,
            input_ids,
            status,
        },
        // Ids only: the run and the native turn id, nothing to redact.
        EngineEvent::TurnStarted { run_id, turn } => EngineEvent::TurnStarted { run_id, turn },
        EngineEvent::TurnFinished { turn_id, outcome } => EngineEvent::TurnFinished {
            turn_id,
            outcome: match outcome {
                TurnOutcome::Failed { reason } => TurnOutcome::Failed {
                    reason: diagnostic(reason),
                },
                other => other,
            },
        },
        EngineEvent::ContinuationRequested { key, text: t, .. } => {
            EngineEvent::ContinuationRequested {
                key,
                text: text(t),
                trigger: None,
            }
        }
        // Fixed capability label + bool: no private home or secret material.
        EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source,
        } => EngineEvent::NativeCodeModeDetected {
            has_native_code_mode,
            source,
        },
        EngineEvent::StartHoldChanged { run_id, hold } => {
            EngineEvent::StartHoldChanged { run_id, hold }
        }
        // Ids and a flag: no text to redact.
        EngineEvent::ToolWait {
            turn_id,
            item_id,
            waiting,
        } => EngineEvent::ToolWait {
            turn_id,
            item_id,
            waiting,
        },
        EngineEvent::Exited { reason } => EngineEvent::Exited {
            reason: diagnostic(reason),
        },
    }
}

/// [EngineError] with an instance's private home replaced and credentials removed.
pub(super) fn redact_error(redact: &Redactor, error: EngineError) -> EngineError {
    match error {
        EngineError::Unavailable(m) => EngineError::Unavailable(redact.diagnostic(&m)),
        EngineError::StartFailed(m) => EngineError::StartFailed(redact.diagnostic(&m)),
        EngineError::Transport(m) => EngineError::Transport(redact.diagnostic(&m)),
        EngineError::Unsupported(m) => EngineError::Unsupported(redact.diagnostic(&m)),
        EngineError::Refused { reason, message } => EngineError::Refused {
            reason,
            message: redact.diagnostic(&message),
        },
        // A variant added later is passed on as it is; its text is fixed by the contract.
        other => other,
    }
}
