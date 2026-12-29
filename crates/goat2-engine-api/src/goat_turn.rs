//! The id that names one running turn to an agent whose GOAT MCP server does not know the thread (Aside).
//!
//! GOAT puts it into the messages of the turn and the agent sends it back as the `goatTurn` argument of each GOAT tool
//! call. It only says which turn calls. What the caller may do depends on its own token.

/// The tool argument, and the key in `_meta` of `session/prompt`.
pub const GOAT_TURN_KEY: &str = "goatTurn";
/// What every id starts with, so one can be found in text.
pub const GOAT_TURN_PREFIX: &str = "goat-turn-";
/// The hex digits after the prefix.
pub const GOAT_TURN_DIGITS: usize = 32;

pub fn new_goat_turn() -> String {
    format!("{GOAT_TURN_PREFIX}{}", uuid::Uuid::new_v4().simple())
}

pub fn is_goat_turn(text: &str) -> bool {
    text.strip_prefix(GOAT_TURN_PREFIX).is_some_and(|digits| {
        digits.len() == GOAT_TURN_DIGITS && digits.bytes().all(|b| b.is_ascii_hexdigit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_id_is_new_and_has_the_format() {
        let (one, two) = (new_goat_turn(), new_goat_turn());
        assert_ne!(one, two);
        assert!(is_goat_turn(&one) && is_goat_turn(&two));
        for wrong in ["", "goat-turn-", &one[1..], &one[..one.len() - 1]] {
            assert!(!is_goat_turn(wrong), "{wrong}");
        }
        assert!(!is_goat_turn(&format!("{one}0")));
    }
}
