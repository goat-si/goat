//! What the windows on this computer hear about apps. These are no variants of `HostFrame`: phones and other
//! machines match that one exhaustively and have no apps.

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum GoatAppWindowEvent {
    /// An app was installed, changed or removed. Without an id any of them may have.
    #[serde(rename = "goat_apps.changed")]
    Changed {
        #[serde(skip_serializing_if = "Option::is_none")]
        app_id: Option<String>,
    },
    /// An agent needs the page of an app in its own thread, or wants it closed. The window that takes `request` opens
    /// it itself, so no address or handle of a frame passes through the agent. An older window does not know this
    /// name. It would open the app in front of the person.
    #[serde(rename = "goat_apps.page")]
    Page {
        request: String,
        app_id: String,
        /// None: the page belongs to no thread and is on the Apps page.
        #[serde(skip_serializing_if = "Option::is_none")]
        thread_id: Option<String>,
        open: bool,
        /// The thread shows the page. Without it the page is only there for a call.
        show: bool,
    },
}
