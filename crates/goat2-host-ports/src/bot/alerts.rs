//! The attention-events error, moved from goat2-host `bot/alerts.rs` (PART_HOT Wave 2 W2-ports): `McpHost`
//! names it. The page size too (W2-ws): the WebSocket tests' fake host pages its events by it.

pub const PAGE_SIZE: usize = 50;

/// Why the attention events cannot be served. Fixed texts: never a path, a value or an OS message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AlertsError {
    #[error("the attention events could not be read")]
    Read,
    #[error("the attention events file is damaged")]
    Corrupt,
    #[error("the attention sequence could not be reserved")]
    Reserve,
}
