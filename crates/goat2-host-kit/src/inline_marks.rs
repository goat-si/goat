//! Inline marks (`:mark[text]{rank=1 tone=good}`) on the host. Every text that leaves for a surface that does not draw
//! marks (messengers, push, email, memory) goes through [strip_inline_marks] before it is cut or formatted.
//!
//! The scanner lives in goat2-contracts, so the host and the phone core run the same code.

pub use goat2_contracts::inline_marks::{
    InlineMarkSpan, InlineMarkedText, inline_mark_safe_prefix_len, parse_inline_marks,
    parse_inline_marks_streaming, strip_inline_marks, strip_inline_marks_streaming,
};
