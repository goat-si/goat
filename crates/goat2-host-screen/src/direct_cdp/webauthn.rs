//! Headless virtual WebAuthn authenticator setup and `needsHuman` ceremony detection.
//!
//! Installs a CTAP2 internal virtual authenticator with `isUserVerified: false` and
//! `automaticPresenceSimulation: true` before headless session navigation so WebAuthn / passkey
//! sheets fail fast (~20 ms `NotAllowedError`) instead of hanging indefinitely.
//!
//! Alongside the non-hanging virtual authenticator, managed tabs detect triggered WebAuthn
//! assertion and registration ceremonies via both a sealed main-world -> isolated-world observer
//! and CDP `WebAuthn.credentialAsserted`/`WebAuthn.credentialAdded` events. Only sanitized
//! operation/origin/rpId metadata is recorded—challenges, credential identifiers, user handles,
//! signatures, and attestation bytes are never captured or surfaced.

use super::browser::{Browser, SessionRole};
use super::outcome::refused;
use super::tab::TabHandle;
use super::transport::{CdpError, CdpTarget, CdpTransport};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use tokio::time::Instant;
use url::{Host, Url};

/// Stable refusal/handoff code emitted when a managed tab triggers a WebAuthn ceremony.
pub(crate) const WEBAUTHN_REQUIRED_CODE: &str = "webauthn_required";

const WEBAUTHN_WIRE_PREFIX: &str = "webauthn_required:v1:";

/// Main-world document preload hook that observes `navigator.credentials.get/create({ publicKey })`
/// calls without reading or forwarding any credential, challenge, or user-identifying material,
/// then immediately delegates to the native method so headless virtual authenticators fast-abort.
pub(crate) const WEBAUTHN_OBSERVER_MAIN_SCRIPT: &str = r#"(function(){
if (globalThis.__goat2_webauthn_hooked__) return;
Object.defineProperty(globalThis, "__goat2_webauthn_hooked__", { value: true });
var proto = typeof CredentialsContainer === "function" ? CredentialsContainer.prototype : null;
if (!proto) return;
var origGet = proto.get;
var origCreate = proto.create;
var CustomEventCtor = globalThis.CustomEvent;
var dispatch = Document.prototype.dispatchEvent;
function emit(op, opts) {
  try {
    if (!opts || typeof opts !== "object" || !opts.publicKey || typeof opts.publicKey !== "object") return;
    if (opts.mediation === "conditional") return;
    var pk = opts.publicKey;
    var rpId = null;
    if (typeof pk.rpId === "string" && pk.rpId.length > 0 && pk.rpId.length <= 253) {
      rpId = pk.rpId;
    } else if (pk.rp && typeof pk.rp.id === "string" && pk.rp.id.length > 0 && pk.rp.id.length <= 253) {
      rpId = pk.rp.id;
    }
    if (typeof CustomEventCtor === "function" && typeof dispatch === "function" && document) {
      dispatch.call(document, new CustomEventCtor("__goat2_webauthn_ceremony__", {
        bubbles: false,
        cancelable: false,
        detail: { operation: op, rpId: rpId }
      }));
    }
  } catch (_) {}
}
if (typeof origGet === "function") {
  proto.get = function(options) {
    emit("assertion", options);
    return origGet.apply(this, arguments);
  };
}
if (typeof origCreate === "function") {
  proto.create = function(options) {
    emit("registration", options);
    return origCreate.apply(this, arguments);
  };
}
})();"#;

/// Isolated-world listener that captures sanitized ceremony metadata from the main-world hook,
/// sourcing `origin` directly from the isolated world's own `location.origin`.
pub(crate) const WEBAUTHN_OBSERVER_ISOLATED_SCRIPT: &str = r#"(function(){
if (globalThis.__goat2_webauthn_iso_hooked__) return;
globalThis.__goat2_webauthn_iso_hooked__ = true;
globalThis.__goat2_webauthn_ceremony__ = null;
document.addEventListener("__goat2_webauthn_ceremony__", function(ev) {
  try {
    var d = ev && ev.detail;
    if (!d || (d.operation !== "assertion" && d.operation !== "registration")) return;
    var rpId = typeof d.rpId === "string" && d.rpId.length > 0 && d.rpId.length <= 253 ? d.rpId : null;
    globalThis.__goat2_webauthn_ceremony__ = {
      operation: d.operation,
      origin: String(location.origin || ""),
      rpId: rpId
    };
  } catch (_) {}
}, true);
})();"#;

/// Isolated-world probe returning the latest sanitized ceremony record on the current document,
/// or `false` when none has fired.
pub(crate) const WEBAUTHN_PROBE_FN: &str =
    "(function () { return globalThis.__goat2_webauthn_ceremony__ || false; })";

/// Isolated-world reset invoked on trusted human handoff completion (`human_release_control` /
/// agent `claim`) so same-document SPA sign-in can resume cleanly.
pub(crate) const WEBAUTHN_CLEAR_FN: &str =
    "(function () { globalThis.__goat2_webauthn_ceremony__ = null; return true; })";

/// WebAuthn ceremony kind triggered by a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WebAuthnOperation {
    Assertion,
    Registration,
}

impl WebAuthnOperation {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Assertion => "assertion",
            Self::Registration => "registration",
        }
    }

    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw {
            "assertion" => Some(Self::Assertion),
            "registration" => Some(Self::Registration),
            _ => None,
        }
    }
}

/// Credential-free WebAuthn ceremony metadata safe to expose in `needsHuman` handoff envelopes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WebAuthnCeremonySignal {
    pub(crate) operation: WebAuthnOperation,
    pub(crate) origin: String,
    pub(crate) rp_id: Option<String>,
}

/// Extract canonical `scheme://host[:port]` origin from an HTTP(S) URL or origin string,
/// stripping paths, query strings, fragments, and userinfo.
pub(crate) fn canonical_http_origin(raw: &str) -> Option<String> {
    let parsed = Url::parse(raw.trim()).ok()?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let host_str = match parsed.host()? {
        Host::Domain(domain) => {
            let lowered = domain.trim_end_matches('.').to_ascii_lowercase();
            if lowered.is_empty() {
                return None;
            }
            lowered
        }
        Host::Ipv4(ip) => ip.to_string(),
        Host::Ipv6(ip) => format!("[{ip}]"),
    };
    let default_port = if scheme == "https" { 443 } else { 80 };
    match parsed.port().filter(|p| *p != default_port) {
        Some(port) => Some(format!("{scheme}://{host_str}:{port}")),
        None => Some(format!("{scheme}://{host_str}")),
    }
}

/// Validate a candidate RP ID against the shared WebAuthn RP-ID policy (hostname labels, IP,
/// localhost, and Mozilla PSL) and the canonical origin host so arbitrary or public-suffix
/// strings supplied by an untrusted page can never leak into handoff metadata.
fn sanitize_rp_id_for_origin(raw_rp_id: Option<&str>, canonical_origin: &str) -> Option<String> {
    let rp = raw_rp_id?.trim().to_ascii_lowercase();
    if crate::secrets::passkeys::validate_rp_id(&rp).is_err() {
        return None;
    }
    let parsed = Url::parse(canonical_origin).ok()?;
    let Host::Domain(domain) = parsed.host()? else {
        return None;
    };
    let origin_host = domain.to_ascii_lowercase();
    let matches = origin_host == rp
        || (rp != "localhost"
            && origin_host.len() > rp.len()
            && origin_host.ends_with(&rp)
            && origin_host.as_bytes()[origin_host.len() - rp.len() - 1] == b'.');
    matches.then_some(rp)
}

impl WebAuthnCeremonySignal {
    /// Construct a strictly sanitized ceremony signal using the tab's real URL as the origin
    /// authority when available (preventing page-spoofed cross-origin values).
    pub(crate) fn sanitized(
        operation: WebAuthnOperation,
        reported_origin: Option<&str>,
        tab_url: Option<&str>,
        raw_rp_id: Option<&str>,
    ) -> Option<Self> {
        let origin = tab_url
            .and_then(canonical_http_origin)
            .or_else(|| reported_origin.and_then(canonical_http_origin))?;
        let rp_id = sanitize_rp_id_for_origin(raw_rp_id, &origin);
        Some(Self {
            operation,
            origin,
            rp_id,
        })
    }

    /// Parse a JSON ceremony object (`{operation, origin, rpId?}`), discarding any extra keys.
    pub(crate) fn from_json(value: &Value, tab_url: Option<&str>) -> Option<Self> {
        let obj = value.as_object()?;
        let op = obj
            .get("operation")
            .and_then(Value::as_str)
            .and_then(WebAuthnOperation::parse)?;
        let reported_origin = obj.get("origin").and_then(Value::as_str);
        let raw_rp_id = obj.get("rpId").and_then(Value::as_str);
        Self::sanitized(op, reported_origin, tab_url, raw_rp_id)
    }

    /// Serialize into a credential-free metadata JSON object.
    pub(crate) fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("operation".into(), json!(self.operation.as_str()));
        map.insert("origin".into(), json!(self.origin));
        if let Some(rp_id) = &self.rp_id {
            map.insert("rpId".into(), json!(rp_id));
        }
        Value::Object(map)
    }
}

/// Encode a wire-compatible `ScreenTabRefusalReason` string carrying only operation, canonical
/// origin, and optional validated RP ID (without breaking `ScreenTabOutcome`'s strict schema).
pub(crate) fn encode_refusal_reason(signal: &WebAuthnCeremonySignal) -> String {
    match &signal.rp_id {
        Some(rp_id) => format!(
            "{WEBAUTHN_WIRE_PREFIX}{}:{}|{}",
            signal.operation.as_str(),
            signal.origin,
            rp_id
        ),
        None => format!(
            "{WEBAUTHN_WIRE_PREFIX}{}:{}",
            signal.operation.as_str(),
            signal.origin
        ),
    }
}

/// Decode a `ScreenTabRefusalReason` string emitted for a WebAuthn handoff.
///
/// Returns:
/// - `None` when `raw` is not a WebAuthn refusal reason,
/// - `Some(None)` for bare `"webauthn_required"` or unparseable metadata,
/// - `Some(Some(signal))` when valid sanitized metadata was decoded.
pub(crate) fn decode_refusal_reason(raw: &str) -> Option<Option<WebAuthnCeremonySignal>> {
    if raw == WEBAUTHN_REQUIRED_CODE {
        return Some(None);
    }
    let rest = raw.strip_prefix(WEBAUTHN_WIRE_PREFIX)?;
    let (op_raw, origin_and_rp) = rest.split_once(':')?;
    let Some(op) = WebAuthnOperation::parse(op_raw) else {
        return Some(None);
    };
    let (origin_raw, rp_raw) = match origin_and_rp.split_once('|') {
        Some((o, r)) => (o, Some(r)),
        None => (origin_and_rp, None),
    };
    Some(WebAuthnCeremonySignal::sanitized(
        op,
        Some(origin_raw),
        None,
        rp_raw,
    ))
}

/// Per-tab, per-document tracker of triggered WebAuthn ceremonies held in `Browser`'s `State`.
#[derive(Default)]
pub(crate) struct WebAuthnTracker {
    by_tab: HashMap<String, (u64, WebAuthnCeremonySignal)>,
}

impl WebAuthnTracker {
    pub(crate) fn record(
        &mut self,
        tab_id: &str,
        doc_generation: u64,
        signal: WebAuthnCeremonySignal,
    ) {
        self.by_tab
            .insert(tab_id.to_owned(), (doc_generation, signal));
    }

    pub(crate) fn current(
        &self,
        tab_id: &str,
        doc_generation: u64,
    ) -> Option<WebAuthnCeremonySignal> {
        let (recorded_doc, signal) = self.by_tab.get(tab_id)?;
        (*recorded_doc == doc_generation).then(|| signal.clone())
    }

    pub(crate) fn forget(&mut self, tab_id: &str) {
        self.by_tab.remove(tab_id);
    }
}

/// Parameters for `WebAuthn.addVirtualAuthenticator` on headless sessions.
pub(crate) fn virtual_authenticator_params() -> Value {
    json!({
        "options": {
            "protocol": "ctap2",
            "transport": "internal",
            "hasResidentKey": true,
            "hasUserVerification": true,
            "isUserVerified": false,
            "automaticPresenceSimulation": true,
        }
    })
}

/// Enables `WebAuthn` with UI disabled and adds a non-verified virtual authenticator so passkey
/// prompts reject immediately instead of blocking headless runs.
///
/// Protocol-level unsupported errors (`CdpError::Protocol`) return `Ok(None)` so older shells or
/// minimal test transports keep working; transport/timeout failures propagate.
pub(crate) async fn install_headless_virtual_authenticator(
    transport: &dyn CdpTransport,
    target: &CdpTarget,
    deadline: Instant,
) -> Result<Option<String>, CdpError> {
    match transport
        .call(
            target,
            "WebAuthn.enable",
            json!({"enableUI": false}),
            deadline,
        )
        .await
    {
        Ok(_) => {}
        Err(CdpError::Protocol { .. }) => return Ok(None),
        Err(err) => return Err(err),
    }

    match transport
        .call(
            target,
            "WebAuthn.addVirtualAuthenticator",
            virtual_authenticator_params(),
            deadline,
        )
        .await
    {
        Ok(res) => Ok(res
            .get("authenticatorId")
            .and_then(Value::as_str)
            .map(str::to_owned)),
        Err(CdpError::Protocol { .. }) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Handle CDP `WebAuthn.credentialAsserted` and `WebAuthn.credentialAdded` events without
/// retaining any credential identifier, private key, signature, or user handle.
pub(crate) fn on_cdp_event(browser: &Browser, session: Option<&str>, method: &str, params: &Value) {
    let op = match method {
        "WebAuthn.credentialAsserted" => WebAuthnOperation::Assertion,
        "WebAuthn.credentialAdded" => WebAuthnOperation::Registration,
        _ => return,
    };
    let Some(session) = session else {
        return;
    };
    let raw_rp_id = params.pointer("/credential/rpId").and_then(Value::as_str);
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let tab_id = match state.sessions.get(session) {
        Some(SessionRole::Tab(tab)) => tab.clone(),
        Some(SessionRole::Child { tab: Some(tab), .. }) => tab.clone(),
        _ => return,
    };
    let Some((doc_generation, tab_url, changed)) = state
        .tabs
        .get(&tab_id)
        .map(|t| (t.doc_generation, t.url.clone(), t.changed.clone()))
    else {
        return;
    };
    if let Some(signal) = WebAuthnCeremonySignal::sanitized(op, None, Some(&tab_url), raw_rp_id) {
        state.webauthn.record(&tab_id, doc_generation, signal);
        changed.notify_waiters();
    }
}

/// Return any WebAuthn ceremony triggered on the tab's current document (from CDP events or the
/// isolated-world observer). Never fails an unrelated op when the observer is absent.
pub(crate) async fn detect_ceremony(handle: &TabHandle) -> Option<WebAuthnCeremonySignal> {
    let (doc_generation, tab_url) = handle.with_tab(|t| (t.doc_generation, t.url.clone()))?;
    {
        let state = handle
            .browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = state.webauthn.current(&handle.tab_id, doc_generation) {
            return Some(existing);
        }
    }
    if handle.external_tab_id.is_some() {
        return None;
    }
    let probed = super::ops::race_with_dialog(handle, handle.call_world(WEBAUTHN_PROBE_FN, &[]))
        .await
        .ok()
        .flatten()?;
    let signal = WebAuthnCeremonySignal::from_json(&probed, Some(&tab_url))?;
    let mut state = handle
        .browser
        .state
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if state
        .tabs
        .get(&handle.tab_id)
        .is_none_or(|t| t.doc_generation != doc_generation)
    {
        return None;
    }
    state
        .webauthn
        .record(&handle.tab_id, doc_generation, signal.clone());
    Some(signal)
}

/// Clear any latched WebAuthn ceremony state for this tab (both host tracker and isolated-world
/// observer) when a human releases control or the agent reclaims control after same-document sign-in.
pub(crate) async fn clear_ceremony(handle: &TabHandle) {
    {
        let mut state = handle
            .browser
            .state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.webauthn.forget(&handle.tab_id);
    }
    if handle.external_tab_id.is_none() {
        let _ =
            super::ops::race_with_dialog(handle, handle.call_world(WEBAUTHN_CLEAR_FN, &[])).await;
    }
}

/// Attach sanitized WebAuthn ceremony metadata to an effecting op's `ok` outcome when the op
/// triggered a ceremony on the current document (for example clicking a Passkey sign-in button).
pub(crate) async fn annotate_effecting_outcome(handle: &TabHandle, op: &str, outcome: &mut Value) {
    if outcome.get("kind").and_then(Value::as_str) != Some("ok")
        || !matches!(
            op,
            "click" | "press_key" | "type_text" | "set_value" | "evaluate"
        )
    {
        return;
    }
    let Some(signal) = detect_ceremony(handle).await else {
        return;
    };
    match outcome.get_mut("value") {
        Some(Value::Object(obj)) => {
            obj.insert("webauthn".into(), signal.to_json());
        }
        None | Some(Value::Null) => {
            outcome["value"] = json!({"sent": true, "webauthn": signal.to_json()});
        }
        _ => {}
    }
}

/// Ops that act on or mutate page state and must yield to a human handoff once WebAuthn fired.
fn blocks_on_webauthn(op: &str) -> bool {
    matches!(
        op,
        "click"
            | "hover"
            | "scroll"
            | "select_text"
            | "emulate"
            | "type_text"
            | "press_key"
            | "paste"
            | "set_value"
            | "select"
            | "drag"
            | "upload"
            | "evaluate"
            | "wait_for_function"
            | "route"
            | "clear_storage"
    )
}

/// Refuse acting ops with a structured `webauthn_required` wire reason once a WebAuthn ceremony
/// has fired on the current document.
pub(crate) async fn refusal(
    handle: &TabHandle,
    op: &str,
    request: &Map<String, Value>,
) -> Option<Value> {
    let resets = op == "emulate" && request.get("emulation") == Some(&json!({"reset": true}));
    if !blocks_on_webauthn(op) || resets {
        return None;
    }
    let signal = detect_ceremony(handle).await?;
    Some(refused(&encode_refusal_reason(&signal)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::direct_cdp::events::handle_transport_event;
    use crate::direct_cdp::security_fetch_webauthn_tests::{
        RecordingTransport, insert_tab, make_test_browser,
    };
    use crate::direct_cdp::tab::TabHandle;
    use crate::direct_cdp::transport::TransportEvent;
    use async_trait::async_trait;
    use std::sync::Arc;
    use std::time::Duration;

    #[tokio::test]
    async fn webauthn_cdp_events_and_observer_emit_needs_human_refusal_with_zero_credential_leakage()
     {
        let setup_transport = Arc::new(RecordingTransport::new());
        let (setup_browser, setup_ctx, _tx) =
            make_test_browser(setup_transport.clone(), vec![]).await;
        let deadline = Instant::now() + Duration::from_secs(5);
        setup_browser
            .setup_session(
                "thread-1",
                &setup_ctx,
                "tgt-1",
                "sess-1",
                "tab-1".to_owned(),
                None,
                deadline,
            )
            .await
            .unwrap();
        let session_calls: Vec<(String, Value)> = setup_transport
            .recorded()
            .into_iter()
            .filter(|(t, _, _)| t.session_id.as_deref() == Some("sess-1"))
            .map(|(_, m, p)| (m, p))
            .collect();
        let main_idx = session_calls
            .iter()
            .position(|(m, p)| {
                m == "Page.addScriptToEvaluateOnNewDocument"
                    && p["source"] == WEBAUTHN_OBSERVER_MAIN_SCRIPT
                    && p.get("worldName").is_none()
            })
            .expect("main-world WebAuthn observer must be installed");
        let iso_idx = session_calls
            .iter()
            .position(|(m, p)| {
                m == "Page.addScriptToEvaluateOnNewDocument"
                    && p["source"] == WEBAUTHN_OBSERVER_ISOLATED_SCRIPT
                    && p["worldName"] == super::super::tab::WORLD_NAME
            })
            .expect("isolated-world WebAuthn observer must be installed");
        let run_idx = session_calls
            .iter()
            .position(|(m, _)| m == "Runtime.runIfWaitingForDebugger")
            .expect("Runtime.runIfWaitingForDebugger must run");
        assert!(main_idx < run_idx && iso_idx < run_idx);
        assert!(session_calls.iter().all(|(m, _)| m != "Runtime.enable"));

        let transport = Arc::new(RecordingTransport::new());
        let (browser, ctx, _tx) = make_test_browser(transport.clone(), vec![]).await;
        insert_tab(
            &browser,
            &ctx,
            "https://app.example.com/login?token=CANARY_URL_TOKEN#frag",
        );
        handle_transport_event(
            &browser,
            TransportEvent::Cdp {
                target: CdpTarget::session("sess-1"),
                method: "WebAuthn.credentialAsserted".to_owned(),
                params: json!({
                    "authenticatorId": "va-1",
                    "credential": {
                        "credentialId": "CANARY_CRED_ID",
                        "rpId": "example.com",
                        "privateKey": "CANARY_PRIVATE_KEY",
                        "userHandle": "CANARY_USER_HANDLE"
                    }
                }),
            },
        );

        let handle = TabHandle {
            browser: browser.clone(),
            tab_id: "tab-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            request_id: "req-1".to_owned(),
            deadline: Instant::now() + Duration::from_secs(5),
            frame: None,
        };
        let refusal_val = refusal(&handle, "click", &Map::new())
            .await
            .expect("acting op must be refused once WebAuthn fired");
        let reason = refusal_val["reason"].as_str().unwrap();
        assert!(!reason.contains("CANARY"), "secret leaked: {reason}");
        let decoded = decode_refusal_reason(reason).unwrap().unwrap();
        assert_eq!(decoded.operation, WebAuthnOperation::Assertion);
        assert_eq!(decoded.origin, "https://app.example.com");
        assert_eq!(decoded.rp_id.as_deref(), Some("example.com"));
        assert!(refusal(&handle, "observe", &Map::new()).await.is_none());
        assert!(refusal(&handle, "navigate", &Map::new()).await.is_none());

        browser
            .state
            .lock()
            .unwrap()
            .tabs
            .get_mut("tab-1")
            .unwrap()
            .invalidate_document();
        assert!(refusal(&handle, "click", &Map::new()).await.is_none());

        handle_transport_event(
            &browser,
            TransportEvent::Cdp {
                target: CdpTarget::session("sess-1"),
                method: "WebAuthn.credentialAdded".to_owned(),
                params: json!({
                    "authenticatorId": "va-1",
                    "credential": {
                        "credentialId": "CANARY_REG_CRED",
                        "rpId": "attacker-CANARY.invalid",
                        "privateKey": "CANARY_REG_KEY"
                    }
                }),
            },
        );
        let reg_reason = refusal(&handle, "evaluate", &Map::new()).await.unwrap()["reason"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(!reg_reason.contains("CANARY"));
        let reg_sig = decode_refusal_reason(&reg_reason).unwrap().unwrap();
        assert_eq!(reg_sig.operation, WebAuthnOperation::Registration);
        assert_eq!(reg_sig.origin, "https://app.example.com");
        assert_eq!(reg_sig.rp_id, None);

        struct ProbingTransport {
            probe_reply: Value,
        }
        #[async_trait]
        impl CdpTransport for ProbingTransport {
            async fn call(
                &self,
                _target: &CdpTarget,
                method: &str,
                params: Value,
                _deadline: Instant,
            ) -> Result<Value, CdpError> {
                match method {
                    "Page.createIsolatedWorld" => Ok(json!({"executionContextId": 42})),
                    "Runtime.callFunctionOn"
                        if params["functionDeclaration"] == WEBAUTHN_PROBE_FN =>
                    {
                        Ok(json!({"result": {"value": self.probe_reply}}))
                    }
                    _ => Ok(json!({})),
                }
            }
            fn is_closed(&self) -> bool {
                false
            }
            async fn close(&self) {}
        }

        let (probe_browser, probe_ctx, _tx) = make_test_browser(
            Arc::new(ProbingTransport {
                probe_reply: json!({
                    "operation": "assertion",
                    "origin": "https://spoofed.invalid",
                    "rpId": "example.com",
                    "challenge": "CANARY_CHALLENGE",
                    "signature": "CANARY_SIG"
                }),
            }),
            vec![],
        )
        .await;
        insert_tab(
            &probe_browser,
            &probe_ctx,
            "https://app.example.com/auth?secret=CANARY_QS",
        );
        let probe_handle = TabHandle {
            browser: probe_browser,
            tab_id: "tab-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            request_id: "req-2".to_owned(),
            deadline: Instant::now() + Duration::from_secs(5),
            frame: None,
        };
        let probed = detect_ceremony(&probe_handle)
            .await
            .expect("probe must detect fast-aborted WebAuthn ceremony");
        assert_eq!(probed.operation, WebAuthnOperation::Assertion);
        assert_eq!(probed.origin, "https://app.example.com");
        assert_eq!(probed.rp_id.as_deref(), Some("example.com"));
        let wire = encode_refusal_reason(&probed);
        assert_eq!(decode_refusal_reason(&wire), Some(Some(probed)));
        assert!(!wire.contains("CANARY"));
        assert_eq!(decode_refusal_reason("webauthn_required"), Some(None));
        assert_eq!(decode_refusal_reason("bot_challenge"), None);

        assert!(WEBAUTHN_OBSERVER_MAIN_SCRIPT.contains(r#"opts.mediation === "conditional""#));
        let psl_sig = WebAuthnCeremonySignal::sanitized(
            WebAuthnOperation::Assertion,
            None,
            Some("https://app.co.uk/login"),
            Some("co.uk"),
        )
        .unwrap();
        assert_eq!(psl_sig.rp_id, None);

        clear_ceremony(&handle).await;
        assert!(refusal(&handle, "click", &Map::new()).await.is_none());
    }
}
