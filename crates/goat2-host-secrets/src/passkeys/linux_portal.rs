//! Linux XDG Desktop Portal Credentials D-Bus client (`org.freedesktop.portal.Desktop` /
//! `org.freedesktop.portal.experimental.Credential` + `org.freedesktop.portal.Request`).
//!
//! All D-Bus probing and invocation is strictly asynchronous (`zbus::Connection::session`);
//! synchronous status reads observe cached atomic state so calling `PasskeyBackend::status()`
//! inside a Tokio runtime never blocks or panics.

use super::linux::{
    build_linux_portal_assertion_request_json, build_linux_portal_registration_request_json,
    map_linux_portal_response_code, parse_linux_portal_assertion_json,
    parse_linux_portal_registration_json,
};
use super::*;
use futures_util::StreamExt;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

const XDG_PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_OBJ_PATH: &str = "/org/freedesktop/portal/desktop";
const XDG_PORTAL_CREDENTIAL_IFACE: &str = "org.freedesktop.portal.experimental.Credential";
const XDG_PORTAL_REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
const PORTAL_REQUEST_PATH_PREFIX: &str = "/org/freedesktop/portal/desktop/request";

pub(super) const PORTAL_CACHE_UNKNOWN: u8 = 0;
pub(super) const PORTAL_CACHE_UNAVAILABLE: u8 = 1;
pub(super) const PORTAL_CACHE_AVAILABLE: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortalOp {
    Get,
    Create,
}

impl PortalOp {
    fn method(self) -> &'static str {
        match self {
            Self::Get => "GetCredential",
            Self::Create => "CreateCredential",
        }
    }

    fn response_json_key(self) -> &'static str {
        match self {
            Self::Get => "authentication_response_json",
            Self::Create => "registration_response_json",
        }
    }
}

pub(super) fn has_graphical_desktop_session() -> bool {
    let has_display = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    let has_dbus = std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some_and(|v| !v.is_empty());
    has_display && has_dbus
}

async fn name_has_owner(conn: &zbus::Connection, bus_name: &str) -> bool {
    let Ok(Ok(reply)) = tokio::time::timeout(
        Duration::from_millis(250),
        conn.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "NameHasOwner",
            &(bus_name,),
        ),
    )
    .await
    else {
        return false;
    };
    reply.body().deserialize::<bool>().unwrap_or(false)
}

async fn xdg_portal_exposes_credential_iface(conn: &zbus::Connection) -> bool {
    if !name_has_owner(conn, XDG_PORTAL_BUS_NAME).await {
        return false;
    }
    let Ok(Ok(reply)) = tokio::time::timeout(
        Duration::from_millis(250),
        conn.call_method(
            Some(XDG_PORTAL_BUS_NAME),
            PORTAL_OBJ_PATH,
            Some("org.freedesktop.DBus.Introspectable"),
            "Introspect",
            &(),
        ),
    )
    .await
    else {
        return false;
    };
    reply
        .body()
        .deserialize::<String>()
        .is_ok_and(|xml| xml.contains(XDG_PORTAL_CREDENTIAL_IFACE))
}

/// Probe the XDG Desktop Portal Credentials frontend asynchronously and refresh `cache`.
/// Direct backend handlers (such as `credentialsd`'s internal portal handler) reject non-portal
/// callers, so only `org.freedesktop.portal.Desktop` exposing
/// `org.freedesktop.portal.experimental.Credential` is selected.
pub(super) async fn probe_xdg_credential_portal(cache: &AtomicU8) -> Option<zbus::Connection> {
    if !has_graphical_desktop_session() {
        cache.store(PORTAL_CACHE_UNAVAILABLE, Ordering::Release);
        return None;
    }
    let Ok(Ok(conn)) =
        tokio::time::timeout(Duration::from_millis(250), zbus::Connection::session()).await
    else {
        cache.store(PORTAL_CACHE_UNAVAILABLE, Ordering::Release);
        return None;
    };
    if xdg_portal_exposes_credential_iface(&conn).await {
        cache.store(PORTAL_CACHE_AVAILABLE, Ordering::Release);
        return Some(conn);
    }
    cache.store(PORTAL_CACHE_UNAVAILABLE, Ordering::Release);
    None
}

fn map_dbus_portal_error(err: &zbus::Error) -> PasskeyError {
    let lowered = err.to_string().to_ascii_lowercase();
    if lowered.contains("cancel") || lowered.contains("abort") || lowered.contains("notallowed") {
        PasskeyError::UserCancelled
    } else if lowered.contains("timeout") || lowered.contains("noreply") {
        PasskeyError::TimedOut
    } else if lowered.contains("security") {
        PasskeyError::OriginRpIdMismatch
    } else if lowered.contains("notfound") || lowered.contains("no credential") {
        PasskeyError::CredentialNotFound
    } else if lowered.contains("accessdenied")
        || lowered.contains("permission")
        || lowered.contains("constraint")
    {
        PasskeyError::HumanPresenceRequired
    } else {
        PasskeyError::BridgeUnavailable {
            detail: "Linux Desktop Credentials Portal request failed".to_owned(),
        }
    }
}

fn unwrap_value_str<'a>(mut val: &'a Value<'a>) -> Option<&'a str> {
    while let Value::Value(inner) = val {
        val = inner.as_ref();
    }
    match val {
        Value::Str(s) if !s.is_empty() => Some(s.as_str()),
        _ => None,
    }
}

fn dict_str_field<'a>(dict: &'a zbus::zvariant::Dict<'_, '_>, key: &str) -> Option<&'a str> {
    for (k, v) in dict.iter() {
        if let Value::Str(ks) = k
            && ks.as_str() == key
            && let Some(vs) = unwrap_value_str(v)
        {
            return Some(vs);
        }
    }
    None
}

// discipline-allow: suppression-reason PasskeyError is the shared passkey error type across this module.
#[allow(clippy::result_large_err)]
fn extract_portal_response_json(
    response_code: u32,
    results: &HashMap<String, OwnedValue>,
    json_key: &str,
) -> Result<String, PasskeyError> {
    let error_name = results.get("error").and_then(|v| match &**v {
        Value::Str(s) => Some(s.as_str()),
        _ => None,
    });
    map_linux_portal_response_code(response_code, error_name)?;
    if let Some(cred_type) = results.get("type").and_then(|v| match &**v {
        Value::Str(s) => Some(s.as_str()),
        _ => None,
    }) && cred_type != "public-key"
        && cred_type != "publicKey"
    {
        return Err(PasskeyError::Internal {
            code: "bridge_invalid_response",
        });
    }
    if let Some(public_key_val) = results.get("public_key")
        && let Value::Dict(dict) = &**public_key_val
        && let Some(json) = dict_str_field(dict, json_key)
    {
        return Ok(json.to_owned());
    }
    if let Some(flat_val) = results.get(json_key)
        && let Value::Str(s) = &**flat_val
        && !s.is_empty()
    {
        return Ok(s.to_string());
    }
    Err(PasskeyError::Internal {
        code: "bridge_invalid_response",
    })
}

/// Closes the active XDG Desktop Portal `Request` object if the ceremony future is dropped or
/// times out, armed before method dispatch using the predicted `handle_token` request path.
struct PortalCloseGuard {
    conn: zbus::Connection,
    dest: Option<String>,
    request_path: Option<OwnedObjectPath>,
    completed: bool,
}

impl PortalCloseGuard {
    fn new(conn: &zbus::Connection, dest: Option<&str>, predicted_path: OwnedObjectPath) -> Self {
        Self {
            conn: conn.clone(),
            dest: dest.map(str::to_owned),
            request_path: Some(predicted_path),
            completed: false,
        }
    }

    fn update_path(&mut self, path: OwnedObjectPath) {
        self.request_path = Some(path);
    }

    fn disarm(&mut self) {
        self.completed = true;
    }
}

impl Drop for PortalCloseGuard {
    fn drop(&mut self) {
        if self.completed {
            return;
        }
        let Some(path) = self.request_path.take() else {
            return;
        };
        let conn = self.conn.clone();
        let dest = self.dest.take();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(250),
                    conn.call_method(
                        dest.as_deref(),
                        path.as_str(),
                        Some(XDG_PORTAL_REQUEST_IFACE),
                        "Close",
                        &(),
                    ),
                )
                .await;
            });
        }
    }
}

async fn subscribe_request_response(
    conn: &zbus::Connection,
    bus: &str,
    path: &str,
) -> Result<zbus::proxy::SignalStream<'static>, PasskeyError> {
    let proxy: zbus::Proxy<'_> = zbus::proxy::Builder::<zbus::Proxy<'_>>::new(conn)
        .destination(bus)
        .and_then(|b| b.path(path))
        .and_then(|b| b.interface(XDG_PORTAL_REQUEST_IFACE))
        .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
        .map_err(|err| map_dbus_portal_error(&err))?
        .build()
        .await
        .map_err(|err| map_dbus_portal_error(&err))?;
    proxy
        .receive_signal("Response")
        .await
        .map_err(|err| map_dbus_portal_error(&err))
}

async fn invoke_xdg_portal_on(
    conn: &zbus::Connection,
    dest: Option<&str>,
    path: &str,
    op: PortalOp,
    origin: &str,
    request_json: String,
    timeout_ms: u32,
) -> Result<String, PasskeyError> {
    let token = format!("goat_passkey_{}", uuid::Uuid::new_v4().simple());
    let sender_clean = conn
        .unique_name()
        .map(|u| u.as_str().trim_start_matches(':').replace('.', "_"))
        .unwrap_or_else(|| "client".to_owned());
    let expected_path_str = format!("{PORTAL_REQUEST_PATH_PREFIX}/{sender_clean}/{token}");
    let expected_path = OwnedObjectPath::try_from(expected_path_str.clone()).map_err(|_| {
        PasskeyError::Internal {
            code: "portal_invalid_handle",
        }
    })?;

    let mut bus_signals = match dest {
        Some(bus) => Some(subscribe_request_response(conn, bus, expected_path.as_str()).await?),
        None => None,
    };
    let mut p2p_stream = dest.is_none().then(|| zbus::MessageStream::from(conn));

    let mut close_guard = PortalCloseGuard::new(conn, dest, expected_path.clone());

    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("public_key", Value::from(request_json.as_str()));

    let deadline = tokio::time::Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    let reply = tokio::time::timeout_at(deadline, async {
        match op {
            PortalOp::Get => {
                conn.call_method(
                    dest,
                    path,
                    Some(XDG_PORTAL_CREDENTIAL_IFACE),
                    op.method(),
                    &("", origin, opts),
                )
                .await
            }
            PortalOp::Create => {
                conn.call_method(
                    dest,
                    path,
                    Some(XDG_PORTAL_CREDENTIAL_IFACE),
                    op.method(),
                    &("", origin, "publicKey", opts),
                )
                .await
            }
        }
    })
    .await
    .map_err(|_| PasskeyError::TimedOut)?
    .map_err(|err| map_dbus_portal_error(&err))?;

    let handle: OwnedObjectPath =
        reply
            .body()
            .deserialize()
            .map_err(|_| PasskeyError::Internal {
                code: "bridge_invalid_response",
            })?;
    if handle != expected_path {
        close_guard.update_path(handle.clone());
        if let Some(bus) = dest {
            bus_signals = Some(subscribe_request_response(conn, bus, handle.as_str()).await?);
        }
    }

    let signal = if let Some(mut signals) = bus_signals {
        tokio::time::timeout_at(deadline, signals.next())
            .await
            .map_err(|_| PasskeyError::TimedOut)?
            .ok_or(PasskeyError::BridgeUnavailable {
                detail: "Linux Desktop Credentials Portal closed before returning a response"
                    .to_owned(),
            })?
    } else if let Some(mut stream) = p2p_stream.take() {
        tokio::time::timeout_at(deadline, async {
            while let Some(msg_res) = stream.next().await {
                let Ok(msg) = msg_res else {
                    continue;
                };
                let hdr = msg.header();
                if hdr.message_type() == zbus::message::Type::Signal
                    && hdr.interface().map(|i| i.as_str()) == Some(XDG_PORTAL_REQUEST_IFACE)
                    && hdr.member().map(|m| m.as_str()) == Some("Response")
                    && hdr.path().map(|p| p.as_str()) == Some(handle.as_str())
                {
                    return Ok(msg);
                }
            }
            Err(PasskeyError::BridgeUnavailable {
                detail: "Linux Desktop Credentials Portal closed before returning a response"
                    .to_owned(),
            })
        })
        .await
        .map_err(|_| PasskeyError::TimedOut)??
    } else {
        return Err(PasskeyError::Internal {
            code: "portal_missing_signal_stream",
        });
    };

    close_guard.disarm();
    let (response_code, results): (u32, HashMap<String, OwnedValue>) = signal
        .body()
        .deserialize()
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    extract_portal_response_json(response_code, &results, op.response_json_key())
}

pub(super) async fn assert_via_portal(
    conn: &zbus::Connection,
    request: &PasskeyAssertionRequest,
) -> Result<PasskeyAssertionResponse, PasskeyError> {
    let req_json = build_linux_portal_assertion_request_json(request);
    let resp_json = invoke_xdg_portal_on(
        conn,
        Some(XDG_PORTAL_BUS_NAME),
        PORTAL_OBJ_PATH,
        PortalOp::Get,
        &request.origin,
        req_json,
        request.timeout_ms,
    )
    .await?;
    parse_linux_portal_assertion_json(&resp_json)
}

pub(super) async fn register_via_portal(
    conn: &zbus::Connection,
    request: &PasskeyRegistrationRequest,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    let req_json = build_linux_portal_registration_request_json(request);
    let resp_json = invoke_xdg_portal_on(
        conn,
        Some(XDG_PORTAL_BUS_NAME),
        PORTAL_OBJ_PATH,
        PortalOp::Create,
        &request.origin,
        req_json,
        request.timeout_ms,
    )
    .await?;
    parse_linux_portal_registration_json(&resp_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};

    enum MockPortalMode {
        Success,
        CancelledResponse,
        HangUntilClosed,
    }

    struct MockRequestHandle {
        closed: Arc<AtomicBool>,
        closed_notify: Arc<tokio::sync::Notify>,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Request")]
    impl MockRequestHandle {
        async fn close(&self) {
            self.closed.store(true, AtomicOrdering::SeqCst);
            self.closed_notify.notify_waiters();
        }
    }

    struct MockXdgCredentialPortal {
        mode: MockPortalMode,
        closed: Arc<AtomicBool>,
        closed_notify: Arc<tokio::sync::Notify>,
    }

    fn auth_data_for(rp_id: &str, flags: u8, attested: bool) -> Vec<u8> {
        let mut out = Sha256::digest(rp_id.as_bytes()).to_vec();
        out.push(flags);
        out.extend_from_slice(&1u32.to_be_bytes());
        if attested {
            out.extend_from_slice(&[0u8; 16]);
            out.extend_from_slice(&16u16.to_be_bytes());
            out.extend_from_slice(&[0x51; 16]);
        }
        out
    }

    fn public_key_results(field: &str, json: String) -> HashMap<String, OwnedValue> {
        let mut inner: HashMap<String, Value<'_>> = HashMap::new();
        inner.insert(field.to_owned(), Value::from(json));
        let mut out: HashMap<String, OwnedValue> = HashMap::new();
        out.insert(
            "type".to_owned(),
            Value::from("public-key").try_into().unwrap(),
        );
        out.insert(
            "public_key".to_owned(),
            Value::from(inner).try_into().unwrap(),
        );
        out
    }

    fn handle_path_from_opts(options: &HashMap<String, OwnedValue>) -> OwnedObjectPath {
        let token = match &**options.get("handle_token").unwrap() {
            Value::Str(s) => s.as_str(),
            other => panic!("expected handle_token string, got {other:?}"),
        };
        OwnedObjectPath::try_from(format!("{PORTAL_REQUEST_PATH_PREFIX}/client/{token}")).unwrap()
    }

    #[zbus::interface(name = "org.freedesktop.portal.experimental.Credential")]
    impl MockXdgCredentialPortal {
        async fn get_credential(
            &self,
            #[zbus(connection)] conn: &zbus::Connection,
            _parent_window: String,
            origin: String,
            options: HashMap<String, OwnedValue>,
        ) -> OwnedObjectPath {
            let handle = handle_path_from_opts(&options);
            let _ = conn
                .object_server()
                .at(
                    handle.as_str(),
                    MockRequestHandle {
                        closed: Arc::clone(&self.closed),
                        closed_notify: Arc::clone(&self.closed_notify),
                    },
                )
                .await;
            match self.mode {
                MockPortalMode::HangUntilClosed => return handle,
                MockPortalMode::CancelledResponse => {
                    let c = conn.clone();
                    let h = handle.clone();
                    tokio::spawn(async move {
                        let empty: HashMap<String, OwnedValue> = HashMap::new();
                        let _ = c
                            .emit_signal(
                                None::<&str>,
                                h.as_str(),
                                XDG_PORTAL_REQUEST_IFACE,
                                "Response",
                                &(1u32, empty),
                            )
                            .await;
                    });
                    return handle;
                }
                MockPortalMode::Success => {}
            }
            let req_str = match &**options.get("public_key").unwrap() {
                Value::Str(s) => s.as_str(),
                other => panic!("expected string public_key, got {other:?}"),
            };
            let req: serde_json::Value = serde_json::from_str(req_str).unwrap();
            let challenge = req["challenge"].as_str().unwrap();
            let rp_id = req["rpId"].as_str().unwrap();
            let cd = build_client_data_json("webauthn.get", challenge, &origin).unwrap();
            let resp_json = serde_json::json!({
                "rawId": URL_SAFE_NO_PAD.encode([0x11u8; 16]),
                "response": {
                    "clientDataJSON": URL_SAFE_NO_PAD.encode(&cd),
                    "authenticatorData": URL_SAFE_NO_PAD.encode(auth_data_for(rp_id, 0x05, false)),
                    "signature": URL_SAFE_NO_PAD.encode([0x30u8; 64]),
                    "userHandle": URL_SAFE_NO_PAD.encode([0x41u8; 16]),
                }
            })
            .to_string();
            let c = conn.clone();
            let h = handle.clone();
            tokio::spawn(async move {
                let results = public_key_results("authentication_response_json", resp_json);
                let _ = c
                    .emit_signal(
                        None::<&str>,
                        h.as_str(),
                        XDG_PORTAL_REQUEST_IFACE,
                        "Response",
                        &(0u32, results),
                    )
                    .await;
            });
            handle
        }

        async fn create_credential(
            &self,
            #[zbus(connection)] conn: &zbus::Connection,
            _parent_window: String,
            origin: String,
            cred_type: String,
            options: HashMap<String, OwnedValue>,
        ) -> OwnedObjectPath {
            assert_eq!(cred_type, "publicKey");
            let handle = handle_path_from_opts(&options);
            let req_str = match &**options.get("public_key").unwrap() {
                Value::Str(s) => s.as_str(),
                other => panic!("expected string public_key, got {other:?}"),
            };
            let req: serde_json::Value = serde_json::from_str(req_str).unwrap();
            let challenge = req["challenge"].as_str().unwrap();
            let rp_id = req["rp"]["id"].as_str().unwrap();
            let cd = build_client_data_json("webauthn.create", challenge, &origin).unwrap();
            let ad = auth_data_for(rp_id, 0x45, true);
            let att_obj =
                apply_attestation_conveyance(AttestationConveyance::None, "none", &[], &ad);
            let resp_json = serde_json::json!({
                "rawId": URL_SAFE_NO_PAD.encode([0x51u8; 16]),
                "response": {
                    "clientDataJSON": URL_SAFE_NO_PAD.encode(&cd),
                    "attestationObject": URL_SAFE_NO_PAD.encode(&att_obj),
                    "transports": ["internal", "hybrid"],
                }
            })
            .to_string();
            let c = conn.clone();
            let h = handle.clone();
            tokio::spawn(async move {
                let results = public_key_results("registration_response_json", resp_json);
                let _ = c
                    .emit_signal(
                        None::<&str>,
                        h.as_str(),
                        XDG_PORTAL_REQUEST_IFACE,
                        "Response",
                        &(0u32, results),
                    )
                    .await;
            });
            handle
        }
    }

    async fn connect_p2p(service: MockXdgCredentialPortal) -> (zbus::Connection, zbus::Connection) {
        let (s0, s1) = tokio::net::UnixStream::pair().unwrap();
        let guid = zbus::Guid::generate();
        tokio::try_join!(
            zbus::connection::Builder::unix_stream(s0)
                .server(guid)
                .unwrap()
                .p2p()
                .serve_at(PORTAL_OBJ_PATH, service)
                .unwrap()
                .build(),
            zbus::connection::Builder::unix_stream(s1).p2p().build(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn xdg_portal_dbus_roundtrip_close_on_timeout_and_async_status_do_not_panic() {
        // Calling synchronous `status()` inside a Tokio runtime must never panic (no `block_on`).
        let sys_status = PasskeyBackendLinux::system().status();
        assert_eq!(sys_status.platform, PasskeyPlatform::Linux);
        assert!(sys_status.requires_user_presence);

        let (_server, client) = connect_p2p(MockXdgCredentialPortal {
            mode: MockPortalMode::Success,
            closed: Arc::new(AtomicBool::new(false)),
            closed_notify: Arc::new(tokio::sync::Notify::new()),
        })
        .await;

        let assert_req = PasskeyAssertionRequest {
            rp_id: "example.com".to_owned(),
            origin: "https://app.example.com".to_owned(),
            challenge_b64url: URL_SAFE_NO_PAD.encode([0x42u8; 32]),
            allow_credential_ids_b64url: vec![URL_SAFE_NO_PAD.encode([0x11u8; 16])],
            user_verification: UserVerificationRequirement::Required,
            timeout_ms: 10_000,
        };
        let assert_json = invoke_xdg_portal_on(
            &client,
            None,
            PORTAL_OBJ_PATH,
            PortalOp::Get,
            &assert_req.origin,
            build_linux_portal_assertion_request_json(&assert_req),
            assert_req.timeout_ms,
        )
        .await
        .unwrap();
        let assert_resp = parse_linux_portal_assertion_json(&assert_json).unwrap();
        validate_assertion_response(&assert_resp).unwrap();
        verify_client_data_json_b64url(
            &assert_resp.client_data_json_b64url,
            "webauthn.get",
            &assert_req.challenge_b64url,
            &assert_req.origin,
        )
        .unwrap();
        verify_assertion_authenticator_data(
            &assert_resp.authenticator_data_b64url,
            &assert_req.rp_id,
            assert_req.user_verification,
        )
        .unwrap();

        let reg_req = PasskeyRegistrationRequest {
            rp_id: "example.com".to_owned(),
            rp_name: "Example".to_owned(),
            origin: "https://app.example.com".to_owned(),
            challenge_b64url: URL_SAFE_NO_PAD.encode([0x43u8; 32]),
            user_id_b64url: URL_SAFE_NO_PAD.encode([0x77u8; 16]),
            user_name: "alice@example.com".to_owned(),
            user_display_name: "Alice".to_owned(),
            resident_key: ResidentKeyRequirement::Preferred,
            user_verification: UserVerificationRequirement::Required,
            attestation: AttestationConveyance::None,
            timeout_ms: 10_000,
        };
        let reg_json = invoke_xdg_portal_on(
            &client,
            None,
            PORTAL_OBJ_PATH,
            PortalOp::Create,
            &reg_req.origin,
            build_linux_portal_registration_request_json(&reg_req),
            reg_req.timeout_ms,
        )
        .await
        .unwrap();
        let reg_resp = parse_linux_portal_registration_json(&reg_json).unwrap();
        validate_registration_response(&reg_resp).unwrap();
        verify_client_data_json_b64url(
            &reg_resp.client_data_json_b64url,
            "webauthn.create",
            &reg_req.challenge_b64url,
            &reg_req.origin,
        )
        .unwrap();
        verify_registration_attestation_object(
            &reg_resp.attestation_object_b64url,
            &reg_req.rp_id,
            reg_req.user_verification,
        )
        .unwrap();

        let (_cancel_server, cancel_client) = connect_p2p(MockXdgCredentialPortal {
            mode: MockPortalMode::CancelledResponse,
            closed: Arc::new(AtomicBool::new(false)),
            closed_notify: Arc::new(tokio::sync::Notify::new()),
        })
        .await;
        let cancelled = invoke_xdg_portal_on(
            &cancel_client,
            None,
            PORTAL_OBJ_PATH,
            PortalOp::Get,
            &assert_req.origin,
            build_linux_portal_assertion_request_json(&assert_req),
            assert_req.timeout_ms,
        )
        .await
        .unwrap_err();
        assert_eq!(cancelled, PasskeyError::UserCancelled);

        // Dropping/timing out an active XDG portal request must invoke `Request.Close()`.
        let closed = Arc::new(AtomicBool::new(false));
        let closed_notify = Arc::new(tokio::sync::Notify::new());
        let (_hang_server, hang_client) = connect_p2p(MockXdgCredentialPortal {
            mode: MockPortalMode::HangUntilClosed,
            closed: Arc::clone(&closed),
            closed_notify: Arc::clone(&closed_notify),
        })
        .await;
        let timed_out = invoke_xdg_portal_on(
            &hang_client,
            None,
            PORTAL_OBJ_PATH,
            PortalOp::Get,
            &assert_req.origin,
            build_linux_portal_assertion_request_json(&assert_req),
            50,
        )
        .await
        .unwrap_err();
        assert_eq!(timed_out, PasskeyError::TimedOut);
        if !closed.load(AtomicOrdering::SeqCst) {
            tokio::time::timeout(Duration::from_secs(2), closed_notify.notified())
                .await
                .expect("Request.Close() should be sent after timeout");
        }
        assert!(closed.load(AtomicOrdering::SeqCst));
    }
}
