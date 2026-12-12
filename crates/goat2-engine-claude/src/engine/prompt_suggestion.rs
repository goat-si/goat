//! Which finished turn Claude's next `prompt_suggestion` belongs to. The line names no turn: Claude
//! sends it after a turn's result. A suggestion that arrives while a turn runs, or after a newer
//! turn started while the older turn's suggestion was still owed, is the older turn's and is
//! dropped, so a late one never lands on the newer turn. When the older one never comes, the newer
//! turn's first suggestion is dropped instead (the host's fallback still runs for it).

#[derive(Debug, Default)]
pub(super) struct SuggestionTurn {
    /// The finished turn whose suggestion may still come.
    owed: Option<String>,
    /// A turn started while `owed` was set: the next suggestion is that older turn's.
    stale: bool,
}

impl SuggestionTurn {
    pub(super) fn finished(&mut self, turn_id: &str) {
        self.owed = Some(turn_id.to_owned());
    }

    pub(super) fn started(&mut self) {
        if self.owed.take().is_some() {
            self.stale = true;
        }
    }

    /// The turn a suggestion that just arrived belongs to, or None to drop it.
    pub(super) fn arrived(&mut self, turn_running: bool) -> Option<String> {
        if std::mem::take(&mut self.stale) || turn_running {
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
        // b's (already used) nothing owed; c runs and a stray line arrives mid-turn: dropped.
        assert_eq!(s.arrived(true), None);
        s.finished("c");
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
