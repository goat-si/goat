//! Page text can quote unidentified chats, so its vendor must be allowed to receive every chat.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{GOOGLE_AI_TRANSFER_BLOCKED, LiveVoiceServerEvent};
use tokio::sync::{broadcast, watch};

use super::{LiveVoiceError, LiveVoiceManager, LiveVoiceSession};
use crate::speech::{SpeechService, live_action::LiveActionPort};

/// A page holds its own connection to OpenAI and answers the model's questions about chats on it.
pub(super) const OPENAI: &str = "live-voice:openai";
const LOOK_EVERY: Duration = Duration::from_secs(1);

pub(crate) fn live_targets(
    thread: Option<&str>,
    bot: Option<&str>,
) -> impl Iterator<Item = String> {
    let thread = thread.map(|id| format!("thread:{id}"));
    thread.into_iter().chain(bot.map(|id| format!("bot:{id}")))
}

pub(super) struct PageCall {
    port: Arc<dyn LiveActionPort>,
    receiver: &'static str,
    seen: (u64, usize),
    /// The page was told that it may quote chats of linked machines.
    linked: bool,
}

impl PageCall {
    /// Read counters first to catch concurrent changes. Only `tell` pages may learn about linked chats.
    pub(super) fn admit(
        port: Arc<dyn LiveActionPort>,
        receiver: &'static str,
        tell: bool,
    ) -> Option<Self> {
        let seen = port.transfer_changes();
        port.may_send_page_text(receiver, false).then(|| Self {
            linked: tell && port.may_quote_linked_chats(receiver),
            port,
            receiver,
            seen,
        })
    }

    pub(super) fn linked_chats_allowed(&self) -> bool {
        self.linked
    }

    fn allowed(&self) -> bool {
        self.port.may_send_page_text(self.receiver, false)
            && (!self.linked || self.port.may_quote_linked_chats(self.receiver))
    }

    async fn refused(mut self) {
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            let now = self.port.transfer_changes();
            if now != self.seen && !self.allowed() {
                return;
            }
            self.seen = now;
        }
    }

    /// Turns true when the call has to end. Dropping the receiver ends the watch.
    pub(super) fn watch(self) -> watch::Receiver<bool> {
        let (refused, seen) = watch::channel(false);
        tokio::spawn(async move {
            tokio::select! {
                () = self.refused() => {
                    refused.send_replace(true);
                }
                () = refused.closed() => {}
            }
        });
        seen
    }
}

impl SpeechService {
    /// Codex needs all apps allowed for remote chats because their marks are unknown here.
    pub(super) fn may_send_page_context(&self, thread: Option<&str>, bot: Option<&str>) -> bool {
        self.may_voice(thread, bot, "codex")
            && (self.live_action_port()).is_none_or(|port| port.may_send_page_text("codex", true))
    }

    /// Admits a call whose page talks to OpenAI itself. A service without a host knows no chats.
    pub(super) fn admit_page_call(&self) -> Result<Option<PageCall>, LiveVoiceError> {
        self.live_action_port()
            .map(|port| PageCall::admit(port, OPENAI, true).ok_or(LiveVoiceError::TransferBlocked))
            .transpose()
    }
}

impl LiveVoiceManager {
    /// The chats that have a live call now, as `thread:<id>` or `bot:<id>`.
    pub(crate) fn live_targets(&self) -> Vec<String> {
        let mut targets = self.v2.targets();
        let sessions = self.sessions.lock().unwrap_or_else(|p| p.into_inner());
        targets.extend(sessions.values().flat_map(|session| {
            live_targets(session.thread_id.as_deref(), session.bot_id.as_deref())
        }));
        targets
    }

    /// Ends the call once its vendor may no longer get every chat.
    pub(super) fn end_when_refused(&self, call: PageCall, session: &Arc<LiveVoiceSession>) {
        let sessions = self.sessions.clone();
        let mut events = session.subscribe();
        let id = session.session_id.clone();
        tokio::spawn(async move {
            let ended = async {
                loop {
                    match events.recv().await {
                        Ok(LiveVoiceServerEvent::Closed { .. })
                        | Err(broadcast::error::RecvError::Closed) => return,
                        _ => {}
                    }
                }
            };
            tokio::select! {
                () = ended => return,
                () = call.refused() => {}
            }
            let removed = (sessions.lock().unwrap_or_else(|p| p.into_inner())).remove(&id);
            if let Some(session) = removed {
                session.stop(GOOGLE_AI_TRANSFER_BLOCKED).await;
            }
        });
    }
}
