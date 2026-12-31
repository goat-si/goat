//! What the windows on this computer hear about apps. These are no variants of `HostFrame`: phones and other
//! machines match that one exhaustively and have no apps.

use serde::Serialize;

use super::GoatAppSlot;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum GoatAppWindowEvent {
    /// An app was installed, changed or removed. Without an id any of them may have.
    #[serde(rename = "goat_apps.changed")]
    Changed {
        #[serde(skip_serializing_if = "Option::is_none")]
        app_id: Option<String>,
    },
    /// An agent asks for an app to be shown or closed. The window opens it itself, so no address or handle of a
    /// frame passes through the agent.
    #[serde(rename = "goat_apps.window")]
    Window {
        app_id: String,
        open: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        slot: Option<GoatAppSlot>,
    },
}
