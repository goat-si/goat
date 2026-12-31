//! What the windows of this computer hear about GOAT apps.

use goat2_contracts::goat_app::GoatAppWindowEvent;
use tokio::sync::broadcast::{Receiver, error::RecvError};

use super::WsHost;

pub(super) type AppEvents = Option<Receiver<GoatAppWindowEvent>>;

pub(super) fn subscribe(host: &dyn WsHost, local_window: bool) -> AppEvents {
    let apps = host.apps().filter(|_| local_window);
    apps.map(|apps| apps.window_events())
}

/// The next event. A window that fell behind hears that any app may have changed. None empties `events`: apps are gone.
pub(super) async fn next(events: &mut AppEvents) -> Option<GoatAppWindowEvent> {
    match events.as_mut()?.recv().await {
        Ok(event) => Some(event),
        Err(RecvError::Lagged(_)) => Some(GoatAppWindowEvent::Changed { app_id: None }),
        Err(RecvError::Closed) => {
            *events = None;
            None
        }
    }
}
