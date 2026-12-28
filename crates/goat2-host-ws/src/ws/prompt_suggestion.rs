//! The next-prompt suggestion on a thread subscription: sent to the person's own UI, and to another
//! machine's viewer that asked for it (#7088).
//!
//! A viewer from before this ends its relay on a frame it does not know, so a peer stream carries the
//! suggestion only when both sides agree: the owner lists [MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS] in the
//! thread stream's `mesh_hello`, and only a viewer that finds it sends [opt_in_message] before it
//! subscribes. The owner's setting decides whether suggestions are made, the viewer's whether they show.

use super::{Tx, WsHost, send};
use goat2_contracts::{
    ClientFrame, HostFrame, HostSettings, MachineRef, MeshHello, PromptSuggestion, ThreadId,
};
use tokio::sync::watch;

/// Peer thread-stream capability: the owner sends `prompt_suggestion` once asked ([opt_in_message]).
pub const MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS: &str = "ui_thread_prompt_suggestions/1";

pub(super) fn offered(hello: &MeshHello) -> bool {
    hello
        .capabilities
        .iter()
        .any(|c| c == MESH_CAP_UI_THREAD_PROMPT_SUGGESTIONS)
}

/// What a viewer sends (as text, before its subscription) to get the suggestions of this stream's threads.
pub(super) fn opt_in_message() -> String {
    serde_json::json!({ "type": "peer_prompt_suggestions" }).to_string()
}

pub(super) fn is_opt_in(text: &str) -> bool {
    text == opt_in_message()
}

/// Who reads a thread subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reader {
    /// The person's own UI or phone, on this host's client socket.
    Client,
    /// Another machine's viewer; `suggestions` once it asked for them.
    Peer { suggestions: bool },
}

impl Reader {
    fn takes_suggestions(self) -> bool {
        matches!(self, Self::Client | Self::Peer { suggestions: true })
    }
}

/// The suggestion side of one subscription on the host that owns the thread.
pub(super) struct Feed {
    wanted: bool,
    /// The reader may show a suggestion, so a replay must say when there is none any more.
    may_show: bool,
}

impl Feed {
    /// `resumed`: the reader subscribed after a cursor and may still show what it had then.
    pub(super) fn new(reader: Reader, resumed: bool) -> Self {
        Self {
            wanted: reader.takes_suggestions(),
            may_show: resumed,
        }
    }

    /// The suggestion as it is now, after a replay. Nothing is sent when there is none and the reader shows none.
    pub(super) fn replay(&mut self, host: &dyn WsHost, tx: &Tx, sub: &str, thread: &ThreadId) {
        if !self.wanted {
            return;
        }
        let current = host.prompt_suggestion(thread);
        if current.is_some() || std::mem::replace(&mut self.may_show, false) {
            self.send(tx, sub, thread, current);
        }
    }

    /// A live change (None: it is gone). The frame can be dropped over the queue cap, so what was shown is
    /// forgotten only by the next replay.
    pub(super) fn changed(
        &mut self,
        tx: &Tx,
        sub: &str,
        thread: &ThreadId,
        suggestion: Option<PromptSuggestion>,
    ) {
        if self.wanted {
            self.send(tx, sub, thread, suggestion);
        }
    }

    fn send(
        &mut self,
        tx: &Tx,
        sub: &str,
        thread: &ThreadId,
        suggestion: Option<PromptSuggestion>,
    ) {
        self.may_show |= suggestion.is_some();
        send(
            tx,
            HostFrame::PromptSuggestion {
                machine: None,
                sub_id: sub.to_owned(),
                thread_id: thread.clone(),
                suggestion,
            },
        );
    }
}

/// Tells the viewer of `machine`'s thread that there is no suggestion.
pub(super) fn withdrawal(machine: &MachineRef, sub: &str, thread: &str) -> HostFrame {
    HostFrame::PromptSuggestion {
        machine: Some(machine.clone()),
        sub_id: sub.to_owned(),
        thread_id: thread.into(),
        suggestion: None,
    }
}

/// The suggestion side of one subscription relayed from another machine, kept across its streams.
pub(super) struct Relayed {
    settings: watch::Receiver<HostSettings>,
    /// The viewer may show a suggestion.
    may_show: bool,
}

impl Relayed {
    pub(super) fn new(settings: watch::Receiver<HostSettings>, frame: &ClientFrame) -> Self {
        Self {
            settings,
            may_show: matches!(frame, ClientFrame::SubscribeThread { after: Some(_), .. }),
        }
    }

    /// Turns the owner's `prompt_suggestion` frame into the viewer's; false when nothing changes for the viewer.
    /// With this machine's setting off, or for a text outside the contract's bounds, there is no suggestion.
    pub(super) fn admit(&mut self, frame: &mut serde_json::Value) -> bool {
        let on = self.settings.borrow().prompt_suggestions;
        let suggestion = serde_json::from_value::<PromptSuggestion>(frame["suggestion"].take())
            .ok()
            .filter(|_| on);
        let shown = std::mem::replace(&mut self.may_show, suggestion.is_some());
        frame["suggestion"] = serde_json::json!(suggestion);
        shown || self.may_show
    }

    /// The machine stays away, so nothing would withdraw what the viewer shows. True when it may show one and must be
    /// told ([withdrawal]).
    pub(super) fn give_up(&mut self) -> bool {
        std::mem::replace(&mut self.may_show, false)
    }

    /// Resolves once the viewer must drop what it may show: this machine's setting went off, or the owner's stream
    /// carries no suggestions (`carried`). Cancel safe.
    pub(super) async fn withdrawn(&mut self, carried: bool) {
        if self.may_show {
            while carried && self.settings.borrow_and_update().prompt_suggestions {
                if self.settings.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
            self.may_show = false;
            return;
        }
        std::future::pending().await
    }
}

#[cfg(test)]
#[path = "prompt_suggestion_tests.rs"]
mod tests;
