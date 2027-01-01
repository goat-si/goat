//! The answer while it is written, as a Telegram draft in a private chat. A draft is gone by itself seconds after its last
//! change and is never a message: the outbox alone delivers the answer, so every failure here only ends the drafts.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{ContentStreamKind, ThreadId};
use goat2_host_api::ThreadLive;
use goat2_host_kit::push::silence;
use serde_json::json;
use tokio::time::Instant;

use super::telegram::TelegramTarget;
use super::{CALL_MAX, HopError, LiveProgress, LiveTransport as _};
use crate::slack_agent::LiveText;
use crate::telegram::format::{chunk_telegram_html_safe, markdown_to_telegram_html};
use crate::unified_runtime::UnifiedChannelInboundSink;

/// How often a quiet task looks whether its conversation is still followed.
const LOOK_AGAIN: Duration = Duration::from_secs(5);

/// The drafts of one followed conversation.
pub(crate) struct Drafts {
    pub(crate) live: Arc<LiveProgress>,
    pub(crate) sink: Arc<dyn UnifiedChannelInboundSink>,
    /// The followed conversation ([LiveProgress::follow]): the drafts end with it.
    pub(crate) id: u64,
    pub(crate) thread: ThreadId,
    pub(crate) target: TelegramTarget,
}

/// One assistant message and its draft.
struct Draft {
    text: LiveText,
    id: u64,
    /// Where the visible answer starts, once some of it was shown.
    start: Option<usize>,
    shown: String,
}

impl Drafts {
    pub(crate) async fn run(self) {
        let Some((mut events, snapshot)) = self.sink.watch_thread_text(&self.thread).await else {
            return;
        };
        let mut draft: Option<Draft> = None;
        for item in snapshot {
            if item.stream_kind == ContentStreamKind::AssistantText {
                let mut text = LiveText::new(item.item_id, item.stream, item.base);
                text.push(item.base, &item.text);
                draft = Some(self.draft(text));
            }
        }
        let every = self.target.cadence().edit;
        let mut earliest = Instant::now();
        loop {
            let due = draft.as_ref().and_then(|draft| draft.text.due);
            let wake = due.map_or_else(|| Instant::now() + LOOK_AGAIN, |due| due.max(earliest));
            let event = tokio::select! {
                event = events.recv() => Some(event),
                () = tokio::time::sleep_until(wake) => None,
            };
            if self.live.current(&self.thread) != Some(self.id) {
                return;
            }
            match event {
                None => {
                    if let Some(draft) = &mut draft {
                        let Some(wait) = self.show(draft, every).await else {
                            return;
                        };
                        earliest = Instant::now() + wait;
                    }
                }
                Some(Ok(ThreadLive::Text {
                    item_id,
                    stream,
                    offset,
                    stream_kind: ContentStreamKind::AssistantText,
                    text,
                })) => {
                    if draft.as_ref().is_none_or(|old| old.text.item_id != item_id) {
                        draft = Some(self.draft(LiveText::new(item_id, stream, offset)));
                    }
                    if let Some(draft) = &mut draft {
                        draft.text.push(offset, &text);
                    }
                }
                // The outbox has it from here. A draft now could show beside the answer.
                Some(Ok(ThreadLive::TextDone { item_id })) => {
                    draft.take_if(|draft| draft.text.item_id == item_id);
                }
                Some(Ok(ThreadLive::Reset { .. })) => draft = None,
                Some(Ok(_)) => {}
                Some(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {
                    if let Some(draft) = &mut draft {
                        (draft.text.broken, draft.text.due) = (true, None);
                    }
                }
                Some(Err(tokio::sync::broadcast::error::RecvError::Closed)) => return,
            }
        }
    }

    fn draft(&self, text: LiveText) -> Draft {
        Draft {
            text,
            id: self.live.next_id(),
            start: None,
            shown: String::new(),
        }
    }

    /// Shows what the message has so far. Answers how long to wait before the next change, or None when this turn gets
    /// no more drafts.
    async fn show(&self, draft: &mut Draft, every: Duration) -> Option<Duration> {
        draft.text.due = None;
        draft.text.settle();
        let text = &draft.text.text;
        if draft.text.broken || silence::could_be_no_reply_placeholder_prefix(text) {
            return Some(Duration::ZERO);
        }
        if goat2_host_secrets::has_outbound_secret(text.as_bytes()) {
            return None;
        }
        // An echoed prompt before the answer never shows.
        let start = *draft
            .start
            .get_or_insert_with(|| silence::stream_visible_start(text));
        let visible_end = if draft.text.ended {
            text.len()
        } else {
            goat2_host_secrets::safe_stream_prefix_len(text)
        };
        if visible_end <= start {
            return Some(Duration::ZERO);
        }
        // A draft holds one message: a longer answer stays at its first part until it arrives.
        let part = chunk_telegram_html_safe(text.get(start..visible_end)?)
            .into_iter()
            .next();
        let html = markdown_to_telegram_html(&part.unwrap_or_default());
        if html.trim().is_empty() || html == draft.shown {
            return Some(Duration::ZERO);
        }
        if goat2_host_secrets::has_outbound_secret(html.as_bytes()) {
            return None;
        }
        if !self.sink.live_output_allowed(&self.thread) {
            return None;
        }
        let payload = self.target.with_topic(json!({
            "chat_id": self.target.chat,
            "draft_id": draft.id,
            "text": html,
            "parse_mode": "HTML",
        }));
        let call = self.target.call("sendMessageDraft", payload);
        let answer = tokio::time::timeout(CALL_MAX, call).await;
        let again = match answer.unwrap_or(Err(HopError::Unknown)) {
            Ok(_) => {
                draft.shown = html;
                return Some(every);
            }
            Err(HopError::NotSent(Some(wait))) => wait.max(every),
            Err(HopError::Unknown) => every,
            // Refused, or asked to slow down: what Telegram still takes is the answer's.
            Err(err) => {
                tracing::debug!(connection = %self.target.connection, ?err, "drafts ended");
                return None;
            }
        };
        draft.text.due = Some(Instant::now() + again);
        Some(again)
    }
}
