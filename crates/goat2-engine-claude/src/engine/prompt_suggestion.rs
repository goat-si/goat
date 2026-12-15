//! Which finished turn Claude's next `prompt_suggestion` belongs to. The line names no turn: Claude
//! sends it after a completed turn's result, and aborts any in-flight suggestion before starting a
//! newer turn. Only a turn that ended with `Done` is owed a suggestion; starting a newer turn, a
//! non-`Done` turn outcome, or an idle background wake clears the owed turn, and any suggestion
//! arriving while a turn or wake is active is dropped so a late frame never lands on a newer turn.
//!
//! Previously this struct kept a `stale` counter for every turn that started while `owed` was still
//! `Some`. Because Claude stays silent on early turns (`early_conversation`) and whenever no
//! obvious follow-up exists, `owed` remained `Some`, turning `stale` to 1 on the next turn; the
//! next turn's real suggestion then decremented `stale` while leaving `owed` set, causing a
//! permanent desynchronization that dropped every subsequent native suggestion for the session.

#[derive(Debug, Default)]
pub(super) struct SuggestionTurn {
    /// The completed turn whose suggestion may still arrive while idle.
    owed: Option<String>,
}

impl SuggestionTurn {
    /// Records a turn that finished cleanly (`TurnOutcome::Done`).
    pub(super) fn finished(&mut self, turn_id: &str) {
        self.owed = Some(turn_id.to_owned());
    }

    /// Clears the owed turn when a new turn starts, a turn fails/is interrupted, or a wake begins.
    pub(super) fn started(&mut self) {
        self.owed = None;
    }

    /// Alias for clearing any owed turn outside a normal `Done` completion (failed/interrupted/wake).
    pub(super) fn clear(&mut self) {
        self.owed = None;
    }

    /// The turn a suggestion that just arrived belongs to, or None to drop it.
    pub(super) fn arrived(&mut self, busy: bool) -> Option<String> {
        if busy {
            self.owed = None;
            return None;
        }
        self.owed.take()
    }
}

#[cfg(test)]
mod tests {
    use super::SuggestionTurn;

    #[test]
    fn a_suggestion_goes_to_the_turn_that_just_finished_once() {
        let mut s = SuggestionTurn::default();
        assert_eq!(s.arrived(false), None, "no turn finished yet");
        s.finished("a");
        assert_eq!(s.arrived(false).as_deref(), Some("a"));
        assert_eq!(s.arrived(false), None, "one suggestion per turn");
    }

    #[test]
    fn silent_early_turns_never_desynchronize_later_suggestions() {
        let mut s = SuggestionTurn::default();
        // Turn 1 finishes and Claude stays silent (e.g. early_conversation suppression).
        s.finished("a");
        // Turn 2 starts and finishes; its real suggestion must be accepted, not dropped as stale.
        s.started();
        s.finished("b");
        assert_eq!(s.arrived(false).as_deref(), Some("b"));
        // Turn 3 is also silent, then Turn 4 produces a suggestion: still accepted.
        s.started();
        s.finished("c");
        s.started();
        s.finished("d");
        assert_eq!(s.arrived(false).as_deref(), Some("d"));
    }

    #[test]
    fn a_suggestion_arriving_while_a_turn_or_wake_runs_is_dropped() {
        let mut s = SuggestionTurn::default();
        s.finished("a");
        s.started();
        // Late suggestion from turn a arriving during turn b is dropped.
        assert_eq!(s.arrived(true), None);
        s.finished("b");
        assert_eq!(s.arrived(false).as_deref(), Some("b"));
    }

    #[test]
    fn clearing_on_failure_interrupt_or_wake_prevents_stale_attribution() {
        let mut s = SuggestionTurn::default();
        s.finished("a");
        // Idle wake or non-Done outcome clears the previously owed turn.
        s.clear();
        assert_eq!(s.arrived(false), None);
        // Subsequent completed turn works normally.
        s.started();
        s.finished("b");
        assert_eq!(s.arrived(false).as_deref(), Some("b"));
    }
}
