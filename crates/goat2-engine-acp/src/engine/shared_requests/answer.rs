use super::super::*;
use crate::computer_use::{self, ComputerUseArbitration};

/// Borrowed fields of `Pending::Permission` checked by [Shared::resolve_permission_answer].
pub(in crate::engine) struct PendingPermissionRef<'a> {
    pub(in crate::engine) options: &'a [Value],
    pub(in crate::engine) identity: Option<&'a PermissionIdentity>,
    pub(in crate::engine) shown_command: Option<&'a PendingCommand>,
    pub(in crate::engine) suppress_session: bool,
    pub(in crate::engine) computer: Option<bool>,
}

/// [Shared::resolve_permission_answer]: the choice the person made, the agent's option for it,
/// and the reason GOAT refused it instead (the agent then gets a decline).
#[derive(Default)]
pub(in crate::engine) struct PermissionAnswer {
    pub(in crate::engine) choice: Option<PermissionChoice>,
    pub(in crate::engine) option: Option<String>,
    pub(in crate::engine) refusal: Option<&'static str>,
}

/// Records GOAT's refusal of a permission on the turn in `state`, inside the critical section
/// that decided it: the notice, and the decline that taints the turn's steers (STEER-01), so no
/// reply or prompt settle can see the request handled before the refusal is recorded. Returns
/// the events to emit once the lock drops.
pub(super) fn record_refusal_locked(state: &mut State, reason: &str) -> Vec<EngineEvent> {
    state
        .turn
        .as_mut()
        .map(|turn| record_refusal_on(turn, reason))
        .unwrap_or_default()
}

/// [record_refusal_locked] for a turn already borrowed from the locked state.
pub(super) fn record_refusal_on(turn: &mut ActiveTurn, reason: &str) -> Vec<EngineEvent> {
    let mut out = Vec::new();
    push_identity_notice(turn, reason, &mut out);
    turn.record_permission_decline(Some(reason.to_owned()));
    out
}

fn push_identity_notice(turn: &mut ActiveTurn, reason: &str, out: &mut Vec<EngineEvent>) {
    let message = if reason == computer_use::DESKTOP_BUSY_REASON {
        format!("GOAT refused the agent's own computer use: {reason}.")
    } else {
        format!(
            "GOAT refused a tool approval because it could not confirm which tool it was for: {reason}."
        )
    };
    turn.projector.notice(message, true, out);
}

impl Shared {
    /// What the person's answer to an open permission does, decided and applied to the turn in
    /// `state`, the same critical section that took the request out of `pending`: a decline,
    /// cancel or refusal taints the turn's steers there (STEER-01), so no root update or prompt
    /// settle can see the request gone before the decline is recorded. An accept clears the
    /// turn's decline. A refusal (the tool changed after it was shown, or no allow-once option
    /// for a tool that cannot be allowed for the session) also shows its notice.
    pub(in crate::engine) fn resolve_permission_answer(
        &self,
        state: &mut State,
        outcome: &RequestOutcome,
        pending: PendingPermissionRef<'_>,
        out: &mut Vec<EngineEvent>,
    ) -> PermissionAnswer {
        let PendingPermissionRef {
            options,
            identity,
            shown_command,
            suppress_session,
            computer,
        } = pending;
        let choice = match outcome {
            RequestOutcome::Accept => Some(PermissionChoice::Accept),
            RequestOutcome::AcceptForSession | RequestOutcome::AcceptAlways => {
                if suppress_session {
                    Some(PermissionChoice::Accept)
                } else {
                    Some(PermissionChoice::AcceptForSession)
                }
            }
            RequestOutcome::Decline => Some(PermissionChoice::Decline),
            _ => None,
        };
        // P2-B: updates that arrived while the approval waited may name another tool; the
        // person approved the tool shown, so an accept then becomes a refusal.
        // A record that existed when the approval was raised and is gone now cannot be
        // checked, so it counts as changed (review P3).
        let changed = identity.is_some_and(|shown| {
            match state
                .call_records
                .view(&shown.session, &shown.identity.call_id)
            {
                Some(record) => record.contradicts(&shown.identity),
                None => shown.recorded,
            }
        });
        let command_changed = shown_command.is_some_and(|shown| {
            state.call_records.command_contradicts(
                &shown.session,
                &shown.call_id,
                shown.expected_digest,
                shown.recorded,
                shown.was_dropped_for_size,
                shown.opened_mutation_seq,
            )
        });
        let option = choice.and_then(|c| self.flavor.permission_option_id(options, c));
        // GOAT may have taken the desktop while the approval waited.
        let conflict = computer
            .filter(|_| {
                matches!(
                    choice,
                    Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
                )
            })
            .and_then(|warned| Some((self.desktop_conflict()?, warned)));
        let refusal = if changed
            && matches!(
                choice,
                Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
            ) {
            Some("the tool call changed after the approval was shown")
        } else if command_changed
            && matches!(
                choice,
                Some(PermissionChoice::Accept | PermissionChoice::AcceptForSession)
            )
        {
            Some("the command changed after the approval was shown")
        } else if matches!(conflict, Some((ComputerUseArbitration::Deny, _))) {
            Some(computer_use::DESKTOP_BUSY_REASON)
        } else if suppress_session && choice == Some(PermissionChoice::Accept) && option.is_none() {
            Some(
                "this tool cannot be allowed for the session and the agent offered no allow-once option",
            )
        } else {
            None
        };
        // A subagent of an earlier turn asked: its answer says nothing about the turn running now.
        let of_earlier_turn = shown_command.is_some_and(|shown| shown.call_id.is_empty())
            || identity
                .map(|shown| shown.session.as_str())
                .or(shown_command.map(|shown| shown.session.as_str()))
                .and_then(|session| self.running_subagent_turn(state, session))
                .is_some_and(|owner| state.turn.as_ref().is_some_and(|t| t.turn_id != owner));
        if let Some(turn) = state.turn.as_mut() {
            if of_earlier_turn {
                if let Some(reason) = refusal {
                    push_identity_notice(turn, reason, out);
                }
            } else if let Some(reason) = refusal {
                out.extend(record_refusal_on(turn, reason));
            } else if matches!(outcome, RequestOutcome::Decline | RequestOutcome::Cancel) {
                turn.record_permission_decline(None);
            } else if matches!(
                outcome,
                RequestOutcome::Accept
                    | RequestOutcome::AcceptForSession
                    | RequestOutcome::AcceptAlways
            ) {
                if matches!(conflict, Some((ComputerUseArbitration::Warn, false))) {
                    let notice = computer_use::DESKTOP_SHARED_NOTICE.to_owned();
                    turn.projector.notice(notice, true, out);
                }
                turn.permission_decline = None;
            }
        }
        PermissionAnswer {
            choice,
            option,
            refusal,
        }
    }
}
