//! What the broker lets through to an attached Chrome tab: methods by name, page scripts by reference, and events of
//! origins the person still grants. The extension checks the same names again, and the parameters besides
//! (apps/chrome-extension/src/cdpAllowlist.ts).

use std::collections::HashSet;
use std::sync::LazyLock;

use sha2::{Digest as _, Sha256};

use super::*;
use crate::direct_cdp::scripts;

/// Negotiated when the extension holds its own copies of the page scripts.
const SCRIPT_CATALOG: &str = "script_catalog";
/// The extension has no copy with that id and hash. Nothing was sent.
const NO_SCRIPT: &str = "NO_SCRIPT";

static METHODS: LazyLock<HashSet<String>> = LazyLock::new(|| {
    serde_json::from_str(include_str!(
        "../../../../packages/browser-core/src/shared/attachedCdpMethods.json"
    ))
    .unwrap_or_default()
});

/// Ids of packages/browser-core/src/scriptCatalog.ts for the scripts the host calls.
const SCRIPTS: &[(&str, &str)] = &[
    ("center_by_id", scripts::CENTER_BY_ID_FN),
    ("challenge_probe", scripts::CHALLENGE_PROBE_FN),
    ("clear_session_storage", scripts::CLEAR_SESSION_FN),
    ("collect_redaction", scripts::COLLECT_REDACTION_FN),
    ("dom_settle", scripts::DOM_SETTLE_FN),
    ("file_input_by_id", scripts::FILE_INPUT_BY_ID_FN),
    ("fill_fields", scripts::FILL_FIELDS_FN),
    ("filled_input_watcher", scripts::FILLED_INPUT_WATCHER_FN),
    ("match_value_by_id", scripts::MATCH_VALUE_BY_ID_FN),
    ("observe", scripts::OBSERVE_FN),
    ("page_wait", scripts::PAGE_WAIT_FN),
    ("page_witness", scripts::PAGE_WITNESS_FN),
    ("paste_virtual", scripts::PASTE_VIRTUAL_FN),
    ("print_text", scripts::PRINT_TEXT_FN),
    ("query_selector", scripts::QUERY_SELECTOR_FN),
    ("replace_field", scripts::REPLACE_FIELD_FN),
    ("select_option_by_id", scripts::SELECT_OPTION_BY_ID_FN),
    ("select_text_by_id", scripts::SELECT_TEXT_BY_ID_FN),
    ("sensitive_history", scripts::HISTORY_FN),
    ("sensitive_history_read", scripts::HISTORY_READ_FN),
    ("sensitive_values", scripts::SENSITIVE_VALUES_FN),
    ("set_value_by_id", scripts::SET_VALUE_BY_ID_FN),
    ("site_probe", scripts::SITE_PROBE_FN),
    ("tab_fetch", scripts::TAB_FETCH_FN),
];

static HASHES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let hash = |(_, text): &(&str, &str)| format!("{:x}", Sha256::digest(text));
    SCRIPTS.iter().map(hash).collect()
});

/// Refuses a method that is not on the shared list, before anything is sent.
pub(super) fn check_method(method: &str) -> Result<(), ChromeBridgeError> {
    if METHODS.contains(method) {
        return Ok(());
    }
    Err(ChromeBridgeError::Remote {
        code: "restricted_cdp_method".to_owned(),
        cdp_code: None,
        message: format!(
            "CDP method \"{method}\" is blocked by the host's list for attached tabs."
        ),
        nothing_sent: true,
        next_step: None,
    })
}

/// The id and hash of a catalogued page script this command runs.
fn named_script(method: &str, params: &Value) -> Option<(&'static str, &'static str)> {
    if method != "Runtime.callFunctionOn" {
        return None;
    }
    let text = params.get("functionDeclaration")?.as_str()?;
    let at = SCRIPTS.iter().position(|(_, script)| *script == text)?;
    Some((SCRIPTS[at].0, HASHES[at].as_str()))
}

/// Names the script in a cdp.call frame and leaves its text out.
pub(super) fn name_script(frame: &mut Value, method: &str) {
    if let Some((id, sha256)) = named_script(method, &frame["params"]) {
        if let Some(params) = frame["params"].as_object_mut() {
            params.remove("functionDeclaration");
        }
        frame["scriptId"] = json!(id);
        frame["scriptSha256"] = json!(sha256);
    }
}

/// The document each tab of a connection shows, by the loader id of its main frame.
pub(super) type TabDocuments = Arc<StdMutex<HashMap<i64, String>>>;

/// Takes the tab's document and origin from its main frame's navigation. tab.updated comes later, and live frames do
/// not wait for it. A page without an origin a grant can name (plain http, about:blank) leaves the origin unknown.
pub(super) fn follow_navigation(
    inner: &BrokerInner,
    documents: &TabDocuments,
    profile_key: &str,
    tab_id: i64,
    msg: &Value,
) {
    let frame = &msg["params"]["frame"];
    if msg["method"] != "Page.frameNavigated"
        || !msg["sessionId"].is_null()
        || !frame["parentId"].is_null()
    {
        return;
    }
    if let Ok(mut documents) = documents.lock() {
        match frame["loaderId"].as_str() {
            Some(loader) => documents.insert(tab_id, loader.to_owned()),
            None => documents.remove(&tab_id),
        };
    }
    if let Ok(mut map) = inner.tab_origins.lock() {
        let tab = (profile_key.to_owned(), tab_id);
        match frame["url"]
            .as_str()
            .and_then(crate::secrets::normalize_secret_origin)
        {
            Some(origin) => map.insert(tab, origin),
            None => map.remove(&tab),
        };
    }
}

/// Names the page an input is meant for, so the extension can refuse it when another one has come up on the way.
pub(super) fn name_document(
    inner: &BrokerInner,
    profile_key: &str,
    tab_id: i64,
    frame: &mut Value,
) {
    let method = frame["method"].as_str().unwrap_or_default();
    if !(method.starts_with("Input.") || method == "DOM.setFileInputFiles")
        || !frame["sessionId"].is_null()
    {
        return;
    }
    let loader = inner.sessions.lock().ok().and_then(|sessions| {
        let documents = sessions.get(profile_key)?.documents.lock().ok()?;
        documents.get(&tab_id).cloned()
    });
    if let Some(loader) = loader {
        frame["loaderId"] = json!(loader);
    }
}

/// A live frame goes to the host only from an origin that is known and still granted.
pub(super) fn may_emit(inner: &BrokerInner, profile_key: &str, tab_id: i64, method: &str) -> bool {
    if method != "Page.screencastFrame" || !inner.origin_grants.has_restrictions(profile_key) {
        return true;
    }
    let tab = (profile_key.to_owned(), tab_id);
    let origin = inner
        .tab_origins
        .lock()
        .ok()
        .and_then(|map| map.get(&tab).cloned());
    origin.is_some_and(|origin| {
        inner
            .origin_grants
            .check_origin(profile_key, &origin)
            .is_ok()
    })
}

impl ChromeBridgeBrokerHandle {
    /// Send a cdp.call frame to the specified profile/tab/(optional child sessionId) and await cdp.res. A page script
    /// the extension holds too goes by name, and its text follows only when that copy is another version.
    pub async fn send_cdp_call(
        &self,
        profile_key: &str,
        tab_id: i64,
        session_id: Option<&str>,
        method: &str,
        params: Value,
        deadline: Instant,
    ) -> Result<Value, ChromeBridgeError> {
        let has_catalog = named_script(method, &params).is_some()
            && self.inner.sessions.lock().is_ok_and(|sessions| {
                sessions.get(profile_key).is_some_and(|session| {
                    let negotiated = &session.info.negotiated_capabilities;
                    negotiated.iter().any(|cap| cap == SCRIPT_CATALOG)
                })
            });
        if has_catalog {
            let call = (tab_id, session_id, method);
            let answer = self
                .dispatch_cdp_call(profile_key, call, params.clone(), true, deadline)
                .await;
            match answer {
                Err(ChromeBridgeError::Remote {
                    code,
                    nothing_sent: true,
                    ..
                }) if code == NO_SCRIPT => {
                    tracing::debug!("the extension holds another version of a page script");
                }
                answer => return answer,
            }
        }
        self.dispatch_cdp_call(
            profile_key,
            (tab_id, session_id, method),
            params,
            false,
            deadline,
        )
        .await
    }
}
