//! Which finished turn Claude's next `prompt_suggestion` belongs to. The line names no turn: Claude
//! sends it after a turn's result, in turn order. Every turn that started while an older turn's
//! suggestion was still owed leaves one more older suggestion that may still come; those are
//! dropped first, and so is any suggestion that arrives while a turn runs, so a late one never lands
//! on a newer turn. When an older one never comes, a newer turn's suggestion is dropped in its place
//! (silence: the host's fallback still runs for that run).

#[derive(Debug, Default)]
pub(super) struct SuggestionTurn {
    /// The finished turn whose suggestion may still come.
    owed: Option<String>,
    /// Older turns' suggestions that may still come (one per turn that started while one was owed).
    stale: u32,
}

impl SuggestionTurn {
    pub(super) fn finished(&mut self, turn_id: &str) {
        self.owed = Some(turn_id.to_owned());
    }

    pub(super) fn started(&mut self) {
        if self.owed.take().is_some() {
            self.stale = self.stale.saturating_add(1);
        }
    }

    /// The turn a suggestion that just arrived belongs to, or None to drop it.
    pub(super) fn arrived(&mut self, turn_running: bool) -> Option<String> {
        if self.stale > 0 {
            self.stale -= 1;
            return None;
        }
        if turn_running {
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
    fn a_late_suggestion_for_an_older_turn_never_lands_on_the_newer_one() {
        let mut s = SuggestionTurn::default();
        s.finished("a");
        s.started();
        s.finished("b");
        // a's suggestion arrives after b finished: dropped; b's own then counts.
        assert_eq!(s.arrived(false), None);
        assert_eq!(s.arrived(false).as_deref(), Some("b"));

        s.started();
        // Nothing owed; c runs and a stray line arrives mid-turn: dropped.
        assert_eq!(s.arrived(true), None);
        s.finished("c");
        assert_eq!(s.arrived(false).as_deref(), Some("c"));
    }

    #[test]
    fn two_late_suggestions_in_a_row_are_both_dropped() {
        let mut s = SuggestionTurn::default();
        s.finished("a");
        s.started();
        s.finished("b");
        s.started();
        s.finished("c");
        // a's and b's arrive late, in order, after c finished: neither lands on c.
        assert_eq!(s.arrived(false), None);
        assert_eq!(s.arrived(false), None);
        assert_eq!(s.arrived(false).as_deref(), Some("c"));
    }

    #[test]
    fn an_older_suggestion_arriving_while_the_newer_turn_runs_is_used_up_there() {
        let mut s = SuggestionTurn::default();
        s.finished("a");
        s.started();
        assert_eq!(s.arrived(true), None, "a's arrives during b");
        s.finished("b");
        assert_eq!(s.arrived(false).as_deref(), Some("b"));
    }
}
