//! Linux Desktop Credentials Portal D-Bus client (`org.freedesktop.portal.experimental.Credential`
//! and `xyz.iinuwa.credentialsd.Credentials` / `org.freedesktop.handler.portal.experimental.Credential`).
//!
//! All D-Bus probing and invocation is strictly asynchronous (`zbus::Connection::session`);
//! synchronous status reads observe the cached atomic state so calling `PasskeyBackend::status()`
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
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

const XDG_PORTAL_BUS_NAME: &str = "org.freedesktop.portal.Desktop";
const PORTAL_OBJ_PATH: &str = "/org/freedesktop/portal/desktop";
const XDG_PORTAL_CREDENTIAL_IFACE: &str = "org.freedesktop.portal.experimental.Credential";
const XDG_PORTAL_REQUEST_IFACE: &str = "org.freedesktop.portal.Request";

const CREDENTIALSD_BUS_NAME: &str = "xyz.iinuwa.credentialsd.Credentials";
const CREDENTIALSD_HANDLER_IFACE: &str = "org.freedesktop.handler.portal.experimental.Credential";
const CREDENTIALSD_HANDLER_REQUEST_IFACE: &str =
    "org.freedesktop.handler.portal.experimental.Request";
const PORTAL_REQUEST_PATH_PREFIX: &str = "/org/freedesktop/portal/desktop/request";
const GOAT_PORTAL_APP_ID: &str = "ai.goat.desktop";

pub(super) const PORTAL_CACHE_UNKNOWN: u8 = 0;
pub(super) const PORTAL_CACHE_UNAVAILABLE: u8 = 1;
pub(super) const PORTAL_CACHE_AVAILABLE: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum LinuxPortalEndpoint {
    XdgPortal,
    CredentialsdHandler,
}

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

pub(super) async fn probe_credentialsd_portal(
    cache: &AtomicU8,
) -> Option<(zbus::Connection, LinuxPortalEndpoint)> {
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
        return Some((conn, LinuxPortalEndpoint::XdgPortal));
    }
    if name_has_owner(&conn, CREDENTIALSD_BUS_NAME).await {
        cache.store(PORTAL_CACHE_AVAILABLE, Ordering::Release);
        return Some((conn, LinuxPortalEndpoint::CredentialsdHandler));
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

/// Closes an active portal Request object if the ceremony future is dropped or times out.
struct PortalCloseGuard {
    conn: zbus::Connection,
    dest: Option<String>,
    request_path: Option<OwnedObjectPath>,
    request_iface: &'static str,
    completed: bool,
}

impl PortalCloseGuard {
    fn new(
        conn: &zbus::Connection,
        dest: Option<&str>,
        request_path: Option<OwnedObjectPath>,
        request_iface: &'static str,
    ) -> Self {
        Self {
            conn: conn.clone(),
            dest: dest.map(str::to_owned),
            request_path,
            request_iface,
            completed: false,
        }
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
        let iface = self.request_iface;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = tokio::time::timeout(
                    Duration::from_millis(250),
                    conn.call_method(dest.as_deref(), path.as_str(), Some(iface), "Close", &()),
                )
                .await;
            });
        }
    }
}

async fn invoke_xdg_portal(
    conn: &zbus::Connection,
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
    let expected_path = format!("{PORTAL_REQUEST_PATH_PREFIX}/{sender_clean}/{token}");

    let req_proxy: zbus::Proxy<'_> = zbus::Proxy::builder(conn)
        .destination(XDG_PORTAL_BUS_NAME)
        .and_then(|b| b.path(expected_path.as_str()))
        .and_then(|b| b.interface(XDG_PORTAL_REQUEST_IFACE))
        .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
        .map_err(|err| map_dbus_portal_error(&err))?
        .build()
        .await
        .map_err(|err| map_dbus_portal_error(&err))?;
    let mut responses = req_proxy
        .receive_signal("Response")
        .await
        .map_err(|err| map_dbus_portal_error(&err))?;

    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
    opts.insert("handle_token", Value::from(token.as_str()));
    opts.insert("public_key", Value::from(request_json.as_str()));

    let deadline = tokio::time::Instant::now() + Duration::from_millis(u64::from(timeout_ms));
    let call_fut = match op {
        PortalOp::Get => conn.call_method(
            Some(XDG_PORTAL_BUS_NAME),
            PORTAL_OBJ_PATH,
            Some(XDG_PORTAL_CREDENTIAL_IFACE),
            op.method(),
            &("", origin, opts),
        ),
        PortalOp::Create => conn.call_method(
            Some(XDG_PORTAL_BUS_NAME),
            PORTAL_OBJ_PATH,
            Some(XDG_PORTAL_CREDENTIAL_IFACE),
            op.method(),
            &("", origin, "publicKey", opts),
        ),
    };
    let reply = tokio::time::timeout_at(deadline, call_fut)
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
    let mut close_guard = PortalCloseGuard::new(
        conn,
        Some(XDG_PORTAL_BUS_NAME),
        Some(handle.clone()),
        XDG_PORTAL_REQUEST_IFACE,
    );

    if handle.as_str() != expected_path {
        let actual_proxy: zbus::Proxy<'_> = zbus::Proxy::builder(conn)
            .destination(XDG_PORTAL_BUS_NAME)
            .and_then(|b| b.path(handle.as_str()))
            .and_then(|b| b.interface(XDG_PORTAL_REQUEST_IFACE))
            .map(|b| b.cache_properties(zbus::proxy::CacheProperties::No))
            .map_err(|err| map_dbus_portal_error(&err))?
            .build()
            .await
            .map_err(|err| map_dbus_portal_error(&err))?;
        responses = actual_proxy
            .receive_signal("Response")
            .await
            .map_err(|err| map_dbus_portal_error(&err))?;
    }

    let signal = tokio::time::timeout_at(deadline, responses.next())
        .await
        .map_err(|_| PasskeyError::TimedOut)?
        .ok_or(PasskeyError::BridgeUnavailable {
            detail: "Linux Desktop Credentials Portal closed before returning a response"
                .to_owned(),
        })?;
    close_guard.disarm();
    let (response_code, results): (u32, HashMap<String, OwnedValue>) = signal
        .body()
        .deserialize()
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    extract_portal_response_json(response_code, &results, op.response_json_key())
}

async fn invoke_credentialsd_handler_on(
    conn: &zbus::Connection,
    dest: Option<&str>,
    path: &str,
    op: PortalOp,
    origin: &str,
    request_json: String,
    timeout_ms: u32,
) -> Result<String, PasskeyError> {
    let token = format!("goat_{}", uuid::Uuid::new_v4().simple());
    let req_handle_str = format!("{PORTAL_REQUEST_PATH_PREFIX}/goat/{token}");
    let req_handle =
        ObjectPath::try_from(req_handle_str.as_str()).map_err(|_| PasskeyError::Internal {
            code: "portal_invalid_handle",
        })?;
    let mut opts: HashMap<&str, Value<'_>> = HashMap::new();
    opts.insert("public_key", Value::from(request_json.as_str()));
    opts.insert("request_handle", Value::from(req_handle.clone()));

    let mut close_guard = PortalCloseGuard::new(
        conn,
        dest,
        Some(OwnedObjectPath::from(req_handle)),
        CREDENTIALSD_HANDLER_REQUEST_IFACE,
    );

    let timeout = Duration::from_millis(u64::from(timeout_ms));
    let call_fut = match op {
        PortalOp::Get => conn.call_method(
            dest,
            path,
            Some(CREDENTIALSD_HANDLER_IFACE),
            op.method(),
            &("", origin, opts, GOAT_PORTAL_APP_ID),
        ),
        PortalOp::Create => conn.call_method(
            dest,
            path,
            Some(CREDENTIALSD_HANDLER_IFACE),
            op.method(),
            &("", origin, "publicKey", opts, GOAT_PORTAL_APP_ID),
        ),
    };
    let msg = tokio::time::timeout(timeout, call_fut)
        .await
        .map_err(|_| PasskeyError::TimedOut)?
        .map_err(|err| map_dbus_portal_error(&err))?;
    close_guard.disarm();
    let (response_code, results): (u32, HashMap<String, OwnedValue>) = msg
        .body()
        .deserialize()
        .map_err(|_| PasskeyError::Internal {
            code: "bridge_invalid_response",
        })?;
    extract_portal_response_json(response_code, &results, op.response_json_key())
}

pub(super) async fn assert_via_portal(
    conn: &zbus::Connection,
    endpoint: LinuxPortalEndpoint,
    request: &PasskeyAssertionRequest,
) -> Result<PasskeyAssertionResponse, PasskeyError> {
    let req_json = build_linux_portal_assertion_request_json(request);
    let resp_json = match endpoint {
        LinuxPortalEndpoint::XdgPortal => {
            invoke_xdg_portal(
                conn,
                PortalOp::Get,
                &request.origin,
                req_json,
                request.timeout_ms,
            )
            .await?
        }
        LinuxPortalEndpoint::CredentialsdHandler => {
            invoke_credentialsd_handler_on(
                conn,
                Some(CREDENTIALSD_BUS_NAME),
                PORTAL_OBJ_PATH,
                PortalOp::Get,
                &request.origin,
                req_json,
                request.timeout_ms,
            )
            .await?
        }
    };
    parse_linux_portal_assertion_json(&resp_json)
}

pub(super) async fn register_via_portal(
    conn: &zbus::Connection,
    endpoint: LinuxPortalEndpoint,
    request: &PasskeyRegistrationRequest,
) -> Result<PasskeyRegistrationResponse, PasskeyError> {
    let req_json = build_linux_portal_registration_request_json(request);
    let resp_json = match endpoint {
        LinuxPortalEndpoint::XdgPortal => {
            invoke_xdg_portal(
                conn,
                PortalOp::Create,
                &request.origin,
                req_json,
                request.timeout_ms,
            )
            .await?
        }
        LinuxPortalEndpoint::CredentialsdHandler => {
            invoke_credentialsd_handler_on(
                conn,
                Some(CREDENTIALSD_BUS_NAME),
                PORTAL_OBJ_PATH,
                PortalOp::Create,
                &request.origin,
                req_json,
                request.timeout_ms,
            )
            .await?
        }
    };
    parse_linux_portal_registration_json(&resp_json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    struct MockCredentialsdGateway {
        response_code: u32,
        error_name: Option<String>,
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

    #[zbus::interface(name = "org.freedesktop.handler.portal.experimental.Credential")]
    impl MockCredentialsdGateway {
        async fn get_credential(
            &self,
            _parent_window: String,
            origin: String,
            options: HashMap<String, OwnedValue>,
            claimed_app_id: String,
        ) -> (u32, HashMap<String, OwnedValue>) {
            assert_eq!(claimed_app_id, GOAT_PORTAL_APP_ID);
            if self.response_code != 0 {
                let mut err_map = HashMap::new();
                if let Some(err) = &self.error_name {
                    err_map.insert(
                        "error".to_owned(),
                        Value::from(err.as_str()).try_into().unwrap(),
                    );
                }
                return (self.response_code, err_map);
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
            (
                0,
                public_key_results("authentication_response_json", resp_json),
            )
        }

        async fn create_credential(
            &self,
            _parent_window: String,
            origin: String,
            cred_type: String,
            options: HashMap<String, OwnedValue>,
            claimed_app_id: String,
        ) -> (u32, HashMap<String, OwnedValue>) {
            assert_eq!(cred_type, "publicKey");
            assert_eq!(claimed_app_id, GOAT_PORTAL_APP_ID);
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
            (
                0,
                public_key_results("registration_response_json", resp_json),
            )
        }
    }

    async fn connect_p2p(service: MockCredentialsdGateway) -> (zbus::Connection, zbus::Connection) {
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
    async fn credentialsd_dbus_roundtrip_and_async_status_do_not_panic() {
        // Calling synchronous `status()` inside a Tokio runtime must never panic (no `block_on`).
        let sys_status = PasskeyBackendLinux::system().status();
        assert_eq!(sys_status.platform, PasskeyPlatform::Linux);
        assert!(sys_status.requires_user_presence);

        let (_server, client) = connect_p2p(MockCredentialsdGateway {
            response_code: 0,
            error_name: None,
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
        let assert_json = invoke_credentialsd_handler_on(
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
        let reg_json = invoke_credentialsd_handler_on(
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

        let (_err_server, err_client) = connect_p2p(MockCredentialsdGateway {
            response_code: 1,
            error_name: None,
        })
        .await;
        let cancelled = invoke_credentialsd_handler_on(
            &err_client,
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
    }
}
