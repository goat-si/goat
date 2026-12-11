//! `notification_dismissed` (N-2): every dismissal goes to a connection once it sent
//! `set_client_presence` (the surfaces that show notifications); older clients never send that
//! frame, so they never meet the new frame type. A paired phone that may read orchestration also gets
//! `phone_alert` (capability phone_alerts/1) on the same forwarder.

use super::{Tx, send};
use crate::api::DismissReceiver;
use goat2_host_ports::push::phone_alerts::PhoneAlert;
use std::sync::Arc;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

/// Whether the connection may still get phone alerts (its pairing's live scopes), checked per alert.
pub(super) type AlertReader = Arc<dyn Fn() -> bool + Send + Sync>;

pub(super) async fn forward(rx: DismissReceiver, tx: Tx) {
    forward_all(Some(rx), None, tx).await;
}

async fn next<T: Clone>(rx: &mut Option<Receiver<T>>) -> Result<T, RecvError> {
    match rx {
        Some(rx) => rx.recv().await,
        None => std::future::pending().await,
    }
}

/// Dismissals for every presence connection, and phone alerts too for a paired phone that may read them. One task,
/// alerts first whenever both are waiting: the doorbell publishes an alert before the settle that answers it emits
/// its dismissal (doorbell.rs admit), so the phone never gets a dismissal ahead of its alert.
pub(super) async fn forward_all(
    mut dismissals: Option<DismissReceiver>,
    alerts: Option<(Receiver<PhoneAlert>, AlertReader)>,
    tx: Tx,
) {
    let (mut alert_rx, reader) = match alerts {
        Some((rx, reader)) => (Some(rx), Some(reader)),
        None => (None, None),
    };
    while alert_rx.is_some() || dismissals.is_some() {
        tokio::select! {
            biased;
            alert = next(&mut alert_rx) => match alert {
                Ok(alert) => {
                    if reader.as_ref().is_some_and(|may_read| may_read()) {
                        send(&tx, alert.frame());
                    }
                }
                // Alerts this connection fell behind on are skipped; the phone's inbox and badge still show them.
                Err(RecvError::Lagged(skipped)) => {
                    tracing::debug!(target: "goat2_host_ws::ws", skipped, "phone alerts lagged");
                }
                Err(RecvError::Closed) => alert_rx = None,
            },
            dismissal = next(&mut dismissals) => match dismissal {
                Ok(dismissal) => send(&tx, dismissal.frame()),
                // A connection too slow for 256 dismissals skips the oldest; the cards it still gets
                // close ask banners, and the next dismissal for a thread closes the rest.
                Err(RecvError::Lagged(skipped)) => {
                    tracing::debug!(target: "goat2_host_ws::ws", skipped, "notification dismissals lagged");
                }
                Err(RecvError::Closed) => dismissals = None,
            },
        }
    }
}
