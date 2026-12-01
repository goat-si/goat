//! Port of v1 apps/server/src/cua/ComputerUseTerminal.ts @ 916b5ccc1b2

use serde_json::Value;

use super::action_outcome::{
    ActionOutcomeInput, ActionOutcomeSafety, EffectKind, OutcomeStatus, RetryClass,
    classify_action_outcome,
};
use super::driver_outcome::refusal_safety;
use super::lease_messages::{
    LEASE_END_STOPPED, MAY_HAVE_ACTED, PAUSE_MESSAGE_SCREEN_LOCKED, PAUSE_NEXT_SCREEN_LOCKED,
    PAUSE_STATE_SCREEN_LOCKED, is_read_only_call,
};
use super::screen_error::{ScreenRunError, fail};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TerminalReason {
    StoppedByPerson,
    ScreenLocked,
}

impl TerminalReason {
    pub fn code(self) -> &'static str {
        match self {
            Self::StoppedByPerson => "stopped_by_person",
            Self::ScreenLocked => "screen_locked",
        }
    }

    fn parse(value: &Value) -> Option<Self> {
        match value.as_str()? {
            "stopped_by_person" => Some(Self::StoppedByPerson),
            "screen_locked" => Some(Self::ScreenLocked),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TerminalState {
    pub reason: Option<TerminalReason>,
    pub possible_commit: bool,
}

impl TerminalState {
    fn merge(self, other: Self) -> Self {
        let reason = if self.reason == Some(TerminalReason::StoppedByPerson)
            || other.reason == Some(TerminalReason::StoppedByPerson)
        {
            Some(TerminalReason::StoppedByPerson)
        } else {
            self.reason.or(other.reason)
        };
        Self {
            reason,
            possible_commit: self.possible_commit || other.possible_commit,
        }
    }
}

pub fn replace_with_terminal(sources: &[Value]) -> TerminalState {
    sources
        .iter()
        .fold(TerminalState::default(), |state, source| {
            let next = if let Some(value) = source.as_bool() {
                TerminalState {
                    possible_commit: value,
                    ..Default::default()
                }
            } else if source.is_string() {
                TerminalState {
                    reason: TerminalReason::parse(source),
                    ..Default::default()
                }
            } else {
                let reason = source.get("reason").and_then(TerminalReason::parse);
                let code = source.get("code").and_then(TerminalReason::parse);
                TerminalState {
                    reason,
                    possible_commit: false,
                }
                .merge(TerminalState {
                    reason: code,
                    possible_commit: source.get("possibleCommit").and_then(Value::as_bool)
                        == Some(true)
                        || source.get("effectStarted").and_then(Value::as_bool) == Some(true)
                        || source
                            .pointer("/safety/possibleCommit")
                            .and_then(Value::as_bool)
                            == Some(true),
                })
            };
            state.merge(next)
        })
}

pub fn terminal_state(reason: &Value, possible_commit: bool) -> TerminalState {
    replace_with_terminal(&[reason.clone(), Value::Bool(possible_commit)])
}

/// A call ended by a person's Stop or a locked screen, as v1 terminalFailure words it.
pub fn terminal_failure(
    state: TerminalState,
    tool: &str,
    args: Option<&Value>,
    dispatched: bool,
) -> Option<ScreenRunError> {
    // replaceWithTerminal(state) of a state is the state itself.
    let reason = state.reason?;
    let may_have_input = state.possible_commit;
    let dispatched = dispatched || may_have_input;
    let read = !may_have_input && is_read_only_call(Some(tool), args);
    let safety = if dispatched {
        ActionOutcomeSafety {
            retry_class: RetryClass::Never,
            ..classify_action_outcome(
                ActionOutcomeInput::new(
                    if read {
                        EffectKind::Read
                    } else {
                        EffectKind::Write
                    },
                    OutcomeStatus::Indeterminate,
                )
                .dispatched(true),
            )
        }
    } else {
        refusal_safety(
            match reason {
                TerminalReason::ScreenLocked => "screen_locked",
                TerminalReason::StoppedByPerson => "stopped",
            },
            Some(tool),
            args,
        )
    };
    let next_step = if dispatched {
        let first = if read {
            "This read was interrupted before it answered."
        } else {
            MAY_HAVE_ACTED
        };
        let then = match reason {
            TerminalReason::ScreenLocked => {
                format!("{PAUSE_STATE_SCREEN_LOCKED}. {PAUSE_NEXT_SCREEN_LOCKED}")
            }
            TerminalReason::StoppedByPerson => LEASE_END_STOPPED.to_owned(),
        };
        format!("{first} {then}")
    } else {
        match reason {
            TerminalReason::ScreenLocked => PAUSE_MESSAGE_SCREEN_LOCKED.to_owned(),
            TerminalReason::StoppedByPerson => LEASE_END_STOPPED.to_owned(),
        }
    };
    Some(ScreenRunError {
        effect_started: safety.possible_commit,
        safety: Some(safety),
        ..fail(reason.code(), next_step)
    })
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TerminalReplyState {
    pub state: TerminalState,
    pub wire_reason: Option<TerminalReason>,
    pub terminal_safety: bool,
}

pub fn terminal_reply_state(value: &Value, status: Option<&str>) -> TerminalReplyState {
    let Some(content) = value.get("structuredContent").and_then(Value::as_object) else {
        return TerminalReplyState::default();
    };
    if !value.is_object() {
        return TerminalReplyState::default();
    }
    let safety = content.get("safety").filter(|v| v.is_object());
    let possible_commit = safety
        .and_then(|v| v.get("possibleCommit"))
        .and_then(Value::as_bool)
        == Some(true);
    if value.get("isError").and_then(Value::as_bool) != Some(true)
        && status != Some("not_started")
        && status != Some("unknown_outcome")
    {
        return TerminalReplyState {
            state: TerminalState {
                possible_commit,
                ..Default::default()
            },
            ..Default::default()
        };
    }
    let wire_reason = content.get("code").and_then(TerminalReason::parse);
    let refusal_reason = content
        .get("refusal")
        .filter(|v| v.is_object())
        .and_then(|v| v.get("code"))
        .and_then(TerminalReason::parse);
    let state = TerminalState {
        reason: wire_reason,
        possible_commit,
    }
    .merge(TerminalState {
        reason: refusal_reason,
        possible_commit: false,
    });
    TerminalReplyState {
        state,
        wire_reason,
        terminal_safety: safety
            .and_then(|v| v.get("retryClass"))
            .and_then(Value::as_str)
            == Some("never"),
    }
}

pub fn terminal_error_state(value: &Value) -> TerminalState {
    if !value.is_object() {
        return TerminalState::default();
    }
    let outer = serde_json::json!({"isError": true, "structuredContent": value});
    let inner = serde_json::json!({"isError": true, "structuredContent": value.get("data")});
    terminal_reply_state(&outer, None)
        .state
        .merge(terminal_reply_state(&inner, None).state)
}

pub fn terminal_reason(
    latched: Option<TerminalReason>,
    state: Option<&Value>,
) -> Option<TerminalReason> {
    let state = state.unwrap_or(&Value::Null);
    let next = match (
        state.get("_tag").and_then(Value::as_str),
        state.get("reason").and_then(Value::as_str),
    ) {
        (Some("paused"), Some("screen_locked")) => Some(TerminalReason::ScreenLocked),
        (Some("ended"), Some("stopped" | "stopped_all")) => Some(TerminalReason::StoppedByPerson),
        _ => None,
    };
    TerminalState {
        reason: latched,
        possible_commit: false,
    }
    .merge(TerminalState {
        reason: next,
        possible_commit: false,
    })
    .reason
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // v1 apps/server/src/cua/ComputerUseTerminal.test.ts:15
    #[test]
    fn merges_terminal_reasons_and_possible_input_monotonically() {
        assert_eq!(
            replace_with_terminal(&[json!("none"), json!("screen_locked")]),
            TerminalState {
                reason: Some(TerminalReason::ScreenLocked),
                possible_commit: false
            }
        );
        for reasons in [
            ["screen_locked", "stopped_by_person"],
            ["stopped_by_person", "screen_locked"],
        ] {
            assert_eq!(
                replace_with_terminal(&[json!(true), json!(reasons[0]), json!(reasons[1])]),
                TerminalState {
                    reason: Some(TerminalReason::StoppedByPerson),
                    possible_commit: true
                }
            );
        }
    }

    // v1 apps/server/src/cua/ComputerUseTerminal.test.ts:43
    #[test]
    fn successful_data_is_not_a_terminal_reply() {
        let state = terminal_reply_state(
            &json!({"structuredContent":{"code":"screen_locked", "safety":{"possibleCommit":true}}}),
            Some("settled"),
        );
        assert_eq!(state.state.reason, None);
        assert!(state.state.possible_commit);
    }

    // v1 apps/server/src/cua/ComputerUseTerminal.test.ts:52
    #[test]
    fn malformed_unrelated_fields_keep_terminal_code() {
        let state = terminal_reply_state(
            &json!({"isError":true,"structuredContent":{"code":"stopped_by_person","refusal":"bad","safety":null}}),
            None,
        );
        assert_eq!(state.state.reason, Some(TerminalReason::StoppedByPerson));
        assert!(!state.terminal_safety);
    }
}
