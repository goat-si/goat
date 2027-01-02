//! The page of a GOAT App as a tab: an agent of its thread looks at it and uses the mouse and the keyboard in it, as in a
//! browser tab. Whether it may is asked before every single request, so that a right taken away counts at once.

use async_trait::async_trait;
use goat2_contracts::screen_relay::{ScreenTabRefusalReason, ScreenTabRequest};
use goat2_contracts::{BrowserEngine, ThreadId};
use tokio::time::{Instant, timeout_at};

use super::RoutingTabPort;

/// How an agent names the page of an app, in its own thread: "app:goat-canvas".
const PREFIX: &str = "app:";

/// What an agent may do in the page of an app. Nothing here leaves the page, reads its requests or runs code in it. The
/// desktop checks the same list (apps/desktop/src/appPages/appPageRelay.ts).
const ALLOWED: [&str; 18] = [
    "claim_external_tab",
    "receipt",
    "status",
    "observe",
    "read_page",
    "screenshot",
    "verify_state",
    "wait_for",
    "click",
    "hover",
    "drag",
    "scroll",
    "type_text",
    "paste",
    "press_key",
    "set_value",
    "select",
    "select_text",
];

/// Who may use the page of an app. A refusal is its reason.
#[async_trait]
pub trait AppPageAuthorizer: Send + Sync {
    /// Checks the thread and has the page of the app opened in it, unless it is open.
    async fn open(&self, thread: &ThreadId, app_id: &str) -> Result<(), String>;
    /// Whether the run of the thread may use the app now.
    async fn check(&self, thread: &ThreadId, app_id: &str) -> Result<(), String>;
}

/// The app whose page a request is about, by the id of the tab that it names.
fn app_of(request: &ScreenTabRequest) -> Option<String> {
    let owned = crate::screen::headless_browser::request_tab_owned(request);
    let id = match request {
        ScreenTabRequest::ClaimExternalTab { engine, tab_id, .. } => {
            (*engine == BrowserEngine::Builtin).then(|| tab_id.as_str())?
        }
        ScreenTabRequest::SelectTab { tab_id, .. } => tab_id.as_ref()?.as_str(),
        _ => owned.as_ref()?.tab_id.as_str(),
    };
    app_named(id)
}

/// The app that the id of a tab names, if it is the page of one.
pub(crate) fn app_named(tab_id: &str) -> Option<String> {
    // The desktop names a tab by its place as well: [environment, thread, null, id].
    let parts = serde_json::from_str::<[Option<String>; 4]>(tab_id).ok();
    let id = parts
        .and_then(|[.., id]| id)
        .unwrap_or_else(|| tab_id.to_owned());
    id.strip_prefix(PREFIX).map(str::to_owned)
}

impl RoutingTabPort {
    /// Passes every request that is not about the page of an app.
    pub(super) async fn admit_to_app_page(
        &self,
        thread: &ThreadId,
        request: &ScreenTabRequest,
        deadline: Instant,
    ) -> Result<(), ScreenTabRefusalReason> {
        let Some(app_id) = app_of(request) else {
            return Ok(());
        };
        let sent = serde_json::to_value(request).unwrap_or_default();
        if !sent["op"].as_str().is_some_and(|op| ALLOWED.contains(&op)) {
            return Err(ScreenTabRefusalReason::UnsupportedOp);
        }
        let authorizer = self.app_pages.get().cloned();
        let authorizer = authorizer
            .ok_or_else(|| ScreenTabRefusalReason::Unknown("app_not_available".to_owned()))?;
        let asked = async {
            if matches!(request, ScreenTabRequest::ClaimExternalTab { .. }) {
                authorizer.open(thread, &app_id).await?;
            }
            // The wait for the page took time in which the owner can have closed the app to agents.
            authorizer.check(thread, &app_id).await
        };
        match timeout_at(deadline, asked).await {
            Ok(answer) => answer.map_err(ScreenTabRefusalReason::Unknown),
            Err(_) => Err(ScreenTabRefusalReason::Expired),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn about(request: serde_json::Value) -> Option<String> {
        app_of(&serde_json::from_value(request).unwrap())
    }

    #[test]
    fn only_the_page_of_an_app_is_named_by_its_prefix() {
        let claim =
            |id: &str| json!({"op": "claim_external_tab", "engine": "builtin", "tabId": id});
        assert_eq!(
            about(claim("app:goat-canvas")).as_deref(),
            Some("goat-canvas")
        );
        assert_eq!(about(claim("tab-app:1")), None);
        let observe = |id: &str| {
            let tab = json!({"threadId": "env:thr_1", "tabId": id, "generation": 1});
            json!({"op": "observe", "tabRef": tab})
        };
        let of = |id: &str| json!(["env", "thr_1", null, id]).to_string();
        assert_eq!(
            about(observe(&of("app:goat-canvas"))).as_deref(),
            Some("goat-canvas")
        );
        assert_eq!(about(observe(&of("tab-1"))), None);
        // An address that looks like one is no app.
        assert_eq!(about(observe("https://app:x/")), None);
    }
}
