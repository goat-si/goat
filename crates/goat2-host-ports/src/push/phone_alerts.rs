//! Phone alerts on the live socket (capability [goat2_contracts::PHONE_ALERTS_CAPABILITY]). The doorbell publishes
//! every alert it lets through here the moment it admits it (under the lock a settle cancels through, so a dismissal
//! never precedes its alert), and the phone socket forwards each one as [goat2_contracts::HostFrame::PhoneAlert].
//! The host decides; the phone only shows.

use super::sign::PushKind;
use goat2_contracts::{HostFrame, PhoneAlertKind, RequestId, ThreadId};
use tokio::sync::broadcast;

/// Alerts a slow phone socket may fall behind by before it skips the oldest.
const CAPACITY: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PhoneAlert {
    pub event_id: String,
    pub kind: PhoneAlertKind,
    pub thread_id: ThreadId,
    pub bot_id: Option<String>,
    pub request_id: Option<String>,
    /// The first line of the reply, answer or ask, at most [super::preview::PREVIEW_MAX_CHARS] characters. Only on
    /// this socket, which reaches the paired phone alone; the push relay's doorbells stay content-free.
    pub preview: Option<String>,
    /// The host also sends it to its push relay (same event id).
    pub via_push: bool,
}

impl PhoneAlert {
    pub fn frame(&self) -> HostFrame {
        HostFrame::PhoneAlert {
            event_id: self.event_id.clone(),
            kind: self.kind,
            thread_id: self.thread_id.clone(),
            bot_id: self.bot_id.clone(),
            request_id: self.request_id.clone().map(RequestId::from),
            preview: self.preview.clone(),
            via_push: self.via_push,
        }
    }
}

/// The alert kind of a push kind; a silent dismiss is never an alert.
pub fn phone_alert_kind(kind: PushKind) -> Option<PhoneAlertKind> {
    match kind {
        PushKind::NeedsYou => Some(PhoneAlertKind::NeedsYou),
        PushKind::BotReply => Some(PhoneAlertKind::BotReply),
        PushKind::TurnCompleted => Some(PhoneAlertKind::TurnCompleted),
        PushKind::TurnFailed => Some(PhoneAlertKind::TurnFailed),
        PushKind::Dismiss => None,
    }
}

/// One host's phone alert feed: the doorbell publishes, each phone socket subscribes.
#[derive(Clone)]
pub struct PhoneAlertHub {
    tx: broadcast::Sender<PhoneAlert>,
}

impl Default for PhoneAlertHub {
    fn default() -> Self {
        Self {
            tx: broadcast::channel(CAPACITY).0,
        }
    }
}

impl PhoneAlertHub {
    pub fn subscribe(&self) -> broadcast::Receiver<PhoneAlert> {
        self.tx.subscribe()
    }

    /// How many phone sockets are reading the feed now.
    pub fn receiver_count(&self) -> usize {
        self.tx.receiver_count()
    }

    /// No phone listening is not an error: the alert simply reaches no socket.
    pub fn publish(&self, alert: PhoneAlert) {
        let _ = self.tx.send(alert);
    }
}
