//! `notification_dismissed` (N-2): every dismissal goes to a connection once it sent
//! `set_client_presence` (the surfaces that show notifications); older clients never send that
//! frame, so they never meet the new frame type.

use super::{Tx, send};
use crate::api::DismissReceiver;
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
