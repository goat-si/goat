//! The live screen of a terminal, read so that it can be acted on.
//!
//! `terminal.read` with `lines = 0` returns the screen as it is. Asking for history would make the core scroll a
//! full-screen program, which changes what is on it. The reply carries no output position, so a read counts only when no
//! output, no resize and no new attach came between its request and its reply ([ScreenRevision]).

use std::sync::PoisonError;
use std::sync::atomic::Ordering;
use std::time::Duration;

use serde_json::{Value, json};

use super::super::client::HcError;
use super::{Attached, TerminalError, TerminalService};

const READ_TIMEOUT: Duration = Duration::from_secs(5);

/// Which screen something was decided on. Any output, resize or new attach gives another revision.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ScreenRevision {
    /// [`super::AttachHandle::id`].
    pub attach_id: u64,
    /// [`super::GridChange::seq`].
    pub grid_seq: u64,
    /// [`super::TerminalRead::seq`].
    pub output_seq: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StableScreen {
    pub revision: ScreenRevision,
    pub cols: u16,
    pub rows: u16,
    /// The rows of the screen, unredacted.
    pub text: String,
    /// False when the core says that part of the screen may be missing.
    pub complete: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScreenRead {
    Stable(StableScreen),
    /// The screen changed while it was read. Read again once it is quiet.
    Moved,
}

impl Attached {
    /// The revision of the screen with its grid. `None`: the attach ended, or something the core sent has reached this
    /// host but is not in the buffer yet, so the numbers are already behind.
    pub(super) fn revision(&self) -> Option<(ScreenRevision, (u16, u16))> {
        if self.revoked.load(Ordering::Acquire) {
            return None;
        }
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.exited.is_some() || self.client.delivered(self.channel) != Some(state.handled) {
            return None;
        }
        let revision = ScreenRevision {
            attach_id: self.id,
            grid_seq: state.size_seq,
            output_seq: state.output_seq,
        };
        Some((revision, state.size))
    }
}

impl TerminalService {
    /// Reads the live screen of an attached terminal, without its history.
    ///
    /// The core may have drawn output on the screen whose bytes it sends only after the reply. Such a screen is newer than
    /// its revision. The bytes then move the revision, so nothing decided on that screen can still be typed.
    pub async fn read_screen(&self, address: &str) -> Result<ScreenRead, TerminalError> {
        let attached = self.live(address)?;
        let Some(before) = attached.revision() else {
            return Ok(ScreenRead::Moved);
        };
        let reply = attached
            .client
            .call_within(
                "terminal.read",
                json!({"terminal": address, "lines": 0}),
                READ_TIMEOUT,
            )
            .await?;
        if attached.revision() != Some(before) {
            return Ok(ScreenRead::Moved);
        }
        let (Some("screen"), Some(text)) = (
            reply.get("how").and_then(Value::as_str),
            reply.get("text").and_then(Value::as_str),
        ) else {
            return Err(HcError::Protocol("terminal.read did not return the screen".into()).into());
        };
        let (revision, (cols, rows)) = before;
        Ok(ScreenRead::Stable(StableScreen {
            revision,
            cols,
            rows,
            text: text.to_owned(),
            complete: reply.get("complete").and_then(Value::as_bool) == Some(true),
        }))
    }
}
