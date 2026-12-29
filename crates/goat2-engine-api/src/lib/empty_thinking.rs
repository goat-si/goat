//! A model stuck in thinking blocks that hold nothing.
//!
//! An engine feeds the thinking blocks of a turn to an [EmptyThinkingGuard] and stops the turn when
//! the guard says so. Only finished blocks count: an empty delta inside a block is how some providers
//! show that the model is still thinking.

use goat2_contracts::{ProviderFailure, ProviderFailureClass};

/// Finished empty thinking blocks in a row that end a turn.
pub const EMPTY_THINKING_LIMIT: u32 = 100;

/// The code of the failure that ends such a turn.
pub const EMPTY_THINKING_LOOP: &str = "empty_thinking_loop";

/// Counts the empty thinking blocks a turn finished in a row.
#[derive(Debug, Clone, Default)]
pub struct EmptyThinkingGuard {
    streak: u32,
    /// The open block showed text.
    visible: bool,
}

impl EmptyThinkingGuard {
    /// Text of the open thinking block. Blank text shows nothing.
    pub fn thinking_text(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.visible = true;
            self.streak = 0;
        }
    }

    /// A thinking block ended. True once per streak, for the block that reaches the limit.
    pub fn thinking_finished(&mut self) -> bool {
        if std::mem::take(&mut self.visible) {
            return false;
        }
        self.streak = self.streak.saturating_add(1);
        self.streak == EMPTY_THINKING_LIMIT
    }

    /// Output text. Blank text shows nothing.
    pub fn output_text(&mut self, text: &str) {
        if !text.trim().is_empty() {
            self.streak = 0;
        }
    }

    /// A tool call started.
    pub fn tool_started(&mut self) {
        self.streak = 0;
    }
}

/// The failure of a turn that ended this way. Fixed, value-free text.
pub fn empty_thinking_failure(engine: &str) -> ProviderFailure {
    ProviderFailure {
        class: ProviderFailureClass::ProviderError,
        message: format!(
            "{engine} stopped: the model sent {EMPTY_THINKING_LIMIT} empty thinking blocks in a row without an answer. Send the message again or choose another model."
        ),
        code: Some(EMPTY_THINKING_LOOP.to_owned()),
        retryable: Some(true),
        reset_at: None,
        log: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How many more empty blocks the guard takes until it reports the limit.
    fn left(guard: &mut EmptyThinkingGuard) -> u32 {
        (1..=EMPTY_THINKING_LIMIT * 2)
            .find(|_| guard.thinking_finished())
            .expect("the limit is reached")
    }

    fn almost() -> EmptyThinkingGuard {
        let mut guard = EmptyThinkingGuard::default();
        for _ in 1..EMPTY_THINKING_LIMIT {
            assert!(!guard.thinking_finished());
        }
        guard
    }

    #[test]
    fn the_hundredth_empty_block_reports_once() {
        let mut guard = almost();
        assert!(guard.thinking_finished());
        assert!(!guard.thinking_finished());
        assert_eq!(EMPTY_THINKING_LIMIT, 100);
    }

    #[test]
    fn visible_text_or_a_tool_starts_a_new_count_and_blank_text_does_not() {
        type Step = fn(&mut EmptyThinkingGuard);
        let resets: [Step; 3] = [
            |g| {
                g.thinking_text("hm");
                assert!(!g.thinking_finished());
            },
            |g| g.output_text("a"),
            |g| g.tool_started(),
        ];
        for step in resets {
            let mut guard = almost();
            step(&mut guard);
            assert_eq!(left(&mut guard), EMPTY_THINKING_LIMIT);
        }
        let blanks: [Step; 3] = [
            |g| g.thinking_text(""),
            |g| g.thinking_text(" \n"),
            |g| g.output_text(" \n"),
        ];
        for step in blanks {
            let mut guard = almost();
            step(&mut guard);
            assert_eq!(left(&mut guard), 1);
        }
    }
}
