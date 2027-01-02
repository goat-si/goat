//! The stream holds of [super]: a bot reply's opening is held while it may still be a no-reply
//! placeholder ([BotNoReplyStreamHold]), a scheduled run's while it may still be a silent marker
//! ([SilenceMarkerStreamHold]). Split out of silence.rs.

use super::{
    SILENT_PREFIX, STREAM_HOLD_MAX_BYTES, could_be_no_reply_placeholder_prefix,
    could_be_silent_prefix, is_no_reply_placeholder, is_silent_reply, starts_with_confirmed_silent,
};

/// Holds the opening prefix of a streamed bot reply while it still matches any no-reply
/// placeholder prefix ([could_be_no_reply_placeholder_prefix]), releasing immediately on
/// divergence with zero data loss and suppressing confirmed placeholders on completion.
#[derive(Debug, Default)]
pub struct BotNoReplyStreamHold {
    pub(super) buffer: String,
    passed_through: bool,
    pub(super) confirmed_silent: bool,
}

impl BotNoReplyStreamHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_holding(&self) -> bool {
        !self.passed_through
    }

    pub fn push(&mut self, chunk: &str) -> StreamHoldAction {
        if self.passed_through {
            return StreamHoldAction::Emit(chunk.to_owned());
        }
        if self.confirmed_silent {
            return StreamHoldAction::Holding;
        }
        self.buffer.push_str(chunk);
        if starts_with_confirmed_silent(&self.buffer) {
            self.confirmed_silent = true;
            self.buffer = String::new();
            return StreamHoldAction::Holding;
        }
        if could_be_no_reply_placeholder_prefix(&self.buffer) {
            return StreamHoldAction::Holding;
        }
        self.passed_through = true;
        StreamHoldAction::Emit(std::mem::take(&mut self.buffer))
    }

    /// Finalizes the stream: returns `None` when the complete reply is a no-reply placeholder
    /// (suppressed), `Some("")` when already passed through, or `Some(remaining)` when a genuine
    /// short reply (e.g. `"No"`) must still be flushed.
    pub fn finish(mut self) -> Option<String> {
        if self.confirmed_silent {
            return None;
        }
        if self.passed_through {
            return Some(String::new());
        }
        if is_no_reply_placeholder(&self.buffer) {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}

/// State of a [`SilenceMarkerStreamHold`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamHoldAction {
    /// Still holding buffered prefix; do not emit to chat yet.
    Holding,
    /// Prefix diverged from every silent marker; emit the buffered + new text immediately.
    Emit(String),
}

/// Holds the opening prefix of a streamed scheduled-run reply while it still matches a silent
/// marker, releasing immediately on any non-matching character and deciding on completion.
#[derive(Debug, Default)]
pub struct SilenceMarkerStreamHold {
    buffer: String,
    passed_through: bool,
}

impl SilenceMarkerStreamHold {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, chunk: &str) -> StreamHoldAction {
        if self.passed_through {
            return StreamHoldAction::Emit(chunk.to_owned());
        }
        self.buffer.push_str(chunk);
        if could_be_silent_prefix(&self.buffer)
            && (self.buffer.len() <= STREAM_HOLD_MAX_BYTES
                || self.buffer.trim_start().starts_with(SILENT_PREFIX))
        {
            return StreamHoldAction::Holding;
        }
        self.passed_through = true;
        StreamHoldAction::Emit(std::mem::take(&mut self.buffer))
    }

    /// Finalizes the stream: returns `None` when the complete reply is silent (suppressed),
    /// or `Some(remaining)` when buffered text must still be emitted.
    pub fn finish(mut self) -> Option<String> {
        if self.passed_through {
            return Some(String::new());
        }
        if is_silent_reply(&self.buffer) {
            None
        } else {
            Some(std::mem::take(&mut self.buffer))
        }
    }
}
