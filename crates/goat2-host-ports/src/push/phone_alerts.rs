//! Phone alerts on the live socket (capability [goat2_contracts::PHONE_ALERTS_CAPABILITY]). The doorbell publishes
//! every alert it lets through here the moment it admits it (under the lock a settle cancels through, so a dismissal
//! never precedes its alert), and the phone socket forwards each one as [goat2_contracts::HostFrame::PhoneAlert].
//! The host decides; the phone only shows.

use super::{content::ShownAlert, seal_store::SealStore, sign::PushKind};
use goat2_contracts::{HostFrame, PhoneAlertKind, RequestId, ThreadId};
use goat2_host_mesh::phones::Phones;
use std::{path::Path, sync::Arc};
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
    /// The words of the alert. Only on this socket, which reaches the paired phone alone; the push relay's doorbells
    /// stay content-free.
    pub shown: ShownAlert,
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
            title: self.shown.title.clone(),
            subtitle: self.shown.subtitle.clone(),
            preview: self.shown.body.clone(),
            detail: self.shown.detail.clone(),
            body_cut: self.shown.body_cut,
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
    seal: Option<Arc<SealStore>>,
}

impl Default for PhoneAlertHub {
    fn default() -> Self {
        Self {
            tx: broadcast::channel(CAPACITY).0,
            seal: None,
        }
    }
}

impl PhoneAlertHub {
    /// The feed of a host that also seals pushes for its paired phones (capability push_seal/1).
    pub fn sealed(data_dir: &Path, phones: Arc<Phones>) -> Self {
        Self::with_seal_store(Arc::new(SealStore::open(data_dir, phones)))
    }

    pub fn with_seal_store(store: Arc<SealStore>) -> Self {
        Self {
            seal: Some(store),
            ..Self::default()
        }
    }

    pub fn seal_store(&self) -> Option<&Arc<SealStore>> {
        self.seal.as_ref()
    }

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
