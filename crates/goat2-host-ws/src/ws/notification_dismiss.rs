//! `notification_dismissed` (N-2): every dismissal goes to a connection once it sent
//! `set_client_presence` (the surfaces that show notifications); older clients never send that
//! frame, so they never meet the new frame type. A paired phone's connection also gets `phone_alert`
//! (capability phone_alerts/1) on the same forwarder.

use super::{Tx, send};
use crate::api::DismissReceiver;
use goat2_host_ports::push::phone_alerts::PhoneAlert;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

pub(super) async fn forward(mut rx: DismissReceiver, tx: Tx) {
    loop {
        match rx.recv().await {
            Ok(dismissal) => send(&tx, dismissal.frame()),
            // A connection too slow for 256 dismissals skips the oldest; the cards it still gets
            // close ask banners, and the next dismissal for a thread closes the rest.
            Err(RecvError::Lagged(skipped)) => {
                tracing::debug!(target: "goat2_host_ws::ws", skipped, "notification dismissals lagged");
            }
            Err(RecvError::Closed) => return,
        }
    }
}

/// The phone alert feed of a paired phone's connection.
pub(super) async fn forward_alerts(mut rx: Receiver<PhoneAlert>, tx: Tx) {
    loop {
        match rx.recv().await {
            Ok(alert) => send(&tx, alert.frame()),
            // Alerts this connection fell behind on are skipped; the phone's inbox and badge still show them.
            Err(RecvError::Lagged(skipped)) => {
                tracing::debug!(target: "goat2_host_ws::ws", skipped, "phone alerts lagged");
            }
            Err(RecvError::Closed) => return,
        }
    }
}

/// Dismissals for every presence connection, and phone alerts too for a paired phone.
pub(super) async fn forward_all(
    dismissals: Option<DismissReceiver>,
    alerts: Option<Receiver<PhoneAlert>>,
    tx: Tx,
) {
    let dismissals = async {
        if let Some(rx) = dismissals {
            forward(rx, tx.clone()).await;
        }
    };
    let alerts = async {
        if let Some(rx) = alerts {
            forward_alerts(rx, tx.clone()).await;
        }
    };
    tokio::join!(dismissals, alerts);
}
