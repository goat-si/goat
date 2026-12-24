//! The register, unregister and notify handlers (`push_http.go:181-484`).

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use goat2_pen_proto::identity::node_id;
use goat2_pen_proto::mesh::b64;
use goat2_pen_proto::strictjson::{self, Value};
use hyper::http::request::Parts;
use hyper::{Request, Response, StatusCode};

use super::messages::{
    PushNotifyRequest, RegisterBody, push_register_message, push_unregister_message,
};
use super::{
    MAX_PUSH_NOTIFY_BODY, MAX_PUSH_REGISTER_BODY, json, read_body, text, too_many_requests,
};
use crate::extensions::EntitlementGate;
use crate::extensions::EntitlementRefusal;
use crate::extensions::push::provider::{PUSH_KIND_DISMISS, PUSH_KIND_NEEDS_YOU, valid_push_kind};
use crate::extensions::push::sealed::{
    MAX_PUSH_ENVELOPES, MAX_PUSH_SEALED_TTL_SECS, MAX_PUSH_WITHHELD,
};
use crate::extensions::push::service::valid::{
    valid_account_id, valid_push_device_id, valid_push_env, valid_push_event_id,
    valid_push_opaque_id, valid_push_platform, valid_push_token,
};
use crate::extensions::push::service::{
    MAX_PUSH_BOT_REPLY_TTL, MAX_PUSH_NEEDS_YOU_TTL, MAX_PUSH_TARGETS, Notify, NotifyError,
    PUSH_BADGE_MAX, PUSH_SKEW, PushService, Registration, RegistryError,
};
use crate::service::{Body, Peer};

/// `pushFresh`: `ts_ms` is positive and within [`PUSH_SKEW`] of the service clock (Go compares at nanosecond
/// precision against `time.UnixMilli(ts_ms)`).
fn fresh(push: &PushService, ts_ms: i64) -> bool {
    let skew = i128::from(PUSH_SKEW.as_secs()) * 1_000_000_000;
    let d = push.now_ns() - i128::from(ts_ms) * 1_000_000;
    ts_ms > 0 && d <= skew && d >= -skew
}

/// `pushFenced`: without a store, a request signed before the service started is refused as a best effort (with
/// one, last timestamps, tombstones and dedupe entries are durable). `relay serve` refuses delivery without a store.
fn fenced(push: &PushService, ts_ms: i64) -> bool {
    !push.has_store() && ts_ms < push.start_ms()
}

/// `decodeKey`: a lenient base64url string (Go's `ident.B64`) of at most `2n+4` characters that decodes to exactly
/// `N` bytes.
fn decode_key<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() > 2 * N + 4 {
        return None;
    }
    b64::decode(s)?.try_into().ok()
}

/// Go's `ed25519.Verify`: cofactorless, canonical `S`, small-order keys allowed (as the proto crate's record check).
fn ed25519_verify(key: &[u8; 32], msg: &[u8], sig: &[u8; 64]) -> bool {
    let Ok(k) = VerifyingKey::from_bytes(key) else {
        return false;
    };
    k.verify(msg, &Signature::from_bytes(sig)).is_ok()
}

/// The first value of header `name` as bytes, empty when absent (Go's `Header.Get`).
fn header<'a>(parts: &'a Parts, name: &str) -> &'a [u8] {
    parts.headers.get(name).map_or(&[], |v| v.as_bytes())
}

/// `pushEntitlement` (`push_http.go:201-250`): checks the request's entitlement for `account_id`. Hosts (notify)
/// need an uplink or push:notify scope and an entitlement bound to the signing key's node id; phones need a client
/// or push:register scope, and a node id in their entitlement must be the signing key's. A refusal is Go's status
/// and message.
fn entitlement(
    gate: &dyn EntitlementGate,
    parts: &Parts,
    peer: Peer,
    account_id: &str,
    sign_pub: &[u8; 32],
    notify: bool,
) -> Result<(), (StatusCode, &'static str)> {
    let forbidden = |msg| Err((StatusCode::FORBIDDEN, msg));
    if !gate.configured() {
        return forbidden("relay entitlement verifier not configured");
    }
    let token = gate.token(parts);
    if token.is_empty() {
        return Err((StatusCode::UNAUTHORIZED, "relay entitlement required"));
    }
    let ent = match gate.verify(parts, peer, &token) {
        Ok(ent) => ent,
        Err(EntitlementRefusal::Revoked) => return forbidden("relay entitlement revoked"),
        Err(EntitlementRefusal::Invalid) => return forbidden("invalid relay entitlement"),
    };
    if !ent.can_relay() {
        return forbidden("relay disabled for entitlement");
    }
    if ent.account_id().is_empty() || ent.account_id() != account_id {
        return forbidden("entitlement account mismatch");
    }
    let node = node_id(sign_pub);
    let multi_tenant = gate.multi_tenant();
    if notify {
        let scoped = if multi_tenant {
            ent.has_uplink_scope() || ent.has_scope("push:notify")
        } else {
            ent.allows_scope(&["relay", "uplink", "relay:uplink", "push", "push:notify"])
        };
        if !scoped {
            return forbidden("entitlement scope denied");
        }
        if ent.node_id().is_empty() || ent.node_id() != node {
            return forbidden("entitlement node mismatch");
        }
        return Ok(());
    }
    let scoped = if multi_tenant {
        ent.has_client_scope() || ent.has_scope("push") || ent.has_scope("push:register")
    } else {
        ent.allows_scope(&[
            "relay",
            "client",
            "relay:client",
            "control",
            "relay:control",
            "push",
            "push:register",
        ])
    };
    if !scoped {
        return forbidden("entitlement scope denied");
    }
    if !ent.node_id().is_empty() && ent.node_id() != node {
        return forbidden("entitlement node mismatch");
    }
    Ok(())
}

/// `pushRegistryStatus`.
fn registry_status(err: RegistryError) -> Response<Body> {
    match err {
        RegistryError::Hijack => text(StatusCode::FORBIDDEN, "device registered to another key"),
        RegistryError::Stale => text(StatusCode::CONFLICT, "stale timestamp"),
        RegistryError::AccountFull => {
            text(StatusCode::CONFLICT, "too many devices for this account")
        }
        RegistryError::Full | RegistryError::Closed | RegistryError::Erased => {
            text(StatusCode::SERVICE_UNAVAILABLE, "push registry unavailable")
        }
        RegistryError::Store => text(StatusCode::SERVICE_UNAVAILABLE, "push store unavailable"),
        RegistryError::NotFound => text(StatusCode::NOT_FOUND, "device not registered"),
    }
}

/// Runs blocking store work on tokio's blocking pool; None when the task could not finish (it panicked or the
/// runtime is shutting down).
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.ok()
}

/// `handlePushRegister`.
pub(super) async fn register<B>(
    push: &Arc<PushService>,
    gate: &dyn EntitlementGate,
    req: Request<B>,
    peer: Peer,
    device_id: String,
) -> Response<Body>
where
    B: hyper::body::Body + Send,
    B::Data: Send,
{
    let (parts, body) = req.into_parts();
    if !push.allow_source(&gate.source_key(&parts, peer)) {
        return too_many_requests();
    }
    let raw = match read_body(body, MAX_PUSH_REGISTER_BODY).await {
        Ok(raw) => raw,
        Err(resp) => return resp,
    };
    let Ok(b) = RegisterBody::from_json(&raw) else {
        return text(StatusCode::BAD_REQUEST, "malformed body");
    };
    if b.device_id != device_id
        || !valid_account_id(&b.account_id)
        || !valid_push_platform(&b.platform)
        || !valid_push_env(&b.environment)
        || !valid_push_token(&b.push_token)
    {
        return text(StatusCode::BAD_REQUEST, "bad registration");
    }
    let (Some(sign_pub), Some(_noise_pub), Some(sig)) = (
        decode_key::<32>(&b.sign_pub),
        decode_key::<32>(&b.noise_pub),
        decode_key::<64>(&b.proof),
    ) else {
        return text(StatusCode::BAD_REQUEST, "bad key or proof");
    };
    // The client repeats the proof in headers; when present they must agree with the body.
    let ts = b.ts.to_string();
    let disagree = |name: &str, want: &str| {
        let h = header(&parts, name);
        !h.is_empty() && h != want.as_bytes()
    };
    if disagree("x-pen-timestamp", &ts)
        || disagree("x-pen-signature", &b.proof)
        || disagree("x-pen-sign-pub", &b.sign_pub)
    {
        return text(StatusCode::BAD_REQUEST, "header and body disagree");
    }
    if !fresh(push, b.ts) || fenced(push, b.ts) {
        return text(StatusCode::UNAUTHORIZED, "timestamp outside allowed skew");
    }
    let msg = push_register_message(
        &device_id,
        &b.account_id,
        &b.platform,
        &b.push_token,
        &b.environment,
        b.ts,
    );
    if !ed25519_verify(&sign_pub, &msg, &sig) {
        return text(StatusCode::UNAUTHORIZED, "bad signature");
    }
    let mut reg = Registration {
        account: b.account_id,
        device: device_id,
        platform: b.platform,
        env: b.environment,
        token: b.push_token,
        owner: sign_pub,
        ts_ms: b.ts,
        erasures: 0,
    };
    let registered = loop {
        // Read before the check: an account erased after it makes register refuse, and the entitlement is checked again.
        reg.erasures = push.erasures();
        if let Err((status, msg)) = entitlement(gate, &parts, peer, &reg.account, &reg.owner, false)
        {
            return text(status, msg);
        }
        let (p, r) = (Arc::clone(push), reg.clone());
        match blocking(move || p.register(r)).await {
            Some(Err(RegistryError::Erased)) => {}
            done => break done,
        }
    };
    match registered {
        Some(Ok(at)) => json(
            StatusCode::OK,
            strictjson::encode(&Value::Object(vec![
                ("registered".into(), Value::Bool(true)),
                ("registeredAtMs".into(), Value::int(at)),
            ])),
        ),
        Some(Err(e)) => registry_status(e),
        None => text(StatusCode::INTERNAL_SERVER_ERROR, "push error"),
    }
}

/// `handlePushUnregister`.
pub(super) async fn unregister<B>(
    push: &Arc<PushService>,
    gate: &dyn EntitlementGate,
    req: Request<B>,
    peer: Peer,
    device_id: String,
) -> Response<Body>
where
    B: hyper::body::Body + Send,
    B::Data: Send,
{
    let (parts, body) = req.into_parts();
    if !push.allow_source(&gate.source_key(&parts, peer)) {
        return too_many_requests();
    }
    if let Err(resp) = read_body(body, 0).await {
        return resp;
    }
    let account_id = std::str::from_utf8(header(&parts, "x-pen-account-id")).unwrap_or_default();
    // Go's strconv.ParseInt(s, 10, 64): an optional sign and decimal digits, in range.
    let ts_ms = std::str::from_utf8(header(&parts, "x-pen-timestamp"))
        .ok()
        .and_then(|s| s.parse::<i64>().ok());
    let sign_pub = std::str::from_utf8(header(&parts, "x-pen-sign-pub"))
        .ok()
        .and_then(decode_key::<32>);
    let sig = std::str::from_utf8(header(&parts, "x-pen-signature"))
        .ok()
        .and_then(decode_key::<64>);
    let (true, Some(ts_ms), Some(sign_pub), Some(sig)) =
        (valid_account_id(account_id), ts_ms, sign_pub, sig)
    else {
        return text(StatusCode::BAD_REQUEST, "bad unregister request");
    };
    if !fresh(push, ts_ms) || fenced(push, ts_ms) {
        return text(StatusCode::UNAUTHORIZED, "timestamp outside allowed skew");
    }
    if !ed25519_verify(
        &sign_pub,
        &push_unregister_message(&device_id, account_id, ts_ms),
        &sig,
    ) {
        return text(StatusCode::UNAUTHORIZED, "bad signature");
    }
    if let Err((status, msg)) = entitlement(gate, &parts, peer, account_id, &sign_pub, false) {
        return text(status, msg);
    }
    let (p, account) = (Arc::clone(push), account_id.to_string());
    match blocking(move || p.unregister(&account, &device_id, &sign_pub, ts_ms)).await {
        Some(Ok(())) => super::respond(StatusCode::NO_CONTENT, super::full(bytes::Bytes::new())),
        Some(Err(e)) => registry_status(e),
        None => text(StatusCode::INTERNAL_SERVER_ERROR, "push error"),
    }
}

/// `handlePushNotify`.
pub(super) async fn notify<B>(
    push: &Arc<PushService>,
    gate: &dyn EntitlementGate,
    req: Request<B>,
    peer: Peer,
) -> Response<Body>
where
    B: hyper::body::Body + Send,
    B::Data: Send,
{
    let (parts, body) = req.into_parts();
    if !push.allow_notify_source(&gate.source_key(&parts, peer)) {
        return too_many_requests();
    }
    let raw = match read_body(body, MAX_PUSH_NOTIFY_BODY).await {
        Ok(raw) => raw,
        Err(resp) => return resp,
    };
    let Ok(q) = PushNotifyRequest::from_json(&raw) else {
        return text(StatusCode::BAD_REQUEST, "malformed body");
    };
    if q.sealed_envelopes.is_some() || q.withheld_device_ids.is_some() {
        return sealed_notify(push, gate, &parts, peer, q).await;
    }
    if !valid_account_id(&q.account_id)
        || !valid_push_event_id(&q.event_id)
        || !valid_push_kind(&q.kind)
    {
        return text(StatusCode::BAD_REQUEST, "bad notify request");
    }
    if q.kind == PUSH_KIND_DISMISS && (q.thread_id.is_empty() || q.badge_hint.is_none()) {
        return text(
            StatusCode::BAD_REQUEST,
            "dismiss needs threadId and badgeHint",
        );
    }
    if let Some(targets) = &q.target_device_ids {
        let mut seen = HashSet::with_capacity(targets.len());
        if targets.is_empty()
            || targets.len() > MAX_PUSH_TARGETS
            || !targets
                .iter()
                .all(|id| valid_push_device_id(id) && seen.insert(id.as_str()))
        {
            return text(StatusCode::BAD_REQUEST, "bad targetDeviceIds");
        }
    }
    let (max_ttl, mut ttl) = if q.kind == PUSH_KIND_NEEDS_YOU {
        (MAX_PUSH_NEEDS_YOU_TTL, push.needs_you_ttl())
    } else {
        (MAX_PUSH_BOT_REPLY_TTL, push.bot_reply_ttl())
    };
    if let Some(t) = q.ttl_sec {
        // Go compares time.Duration(t)*time.Second, which wraps for t past about 9.2e9; any t above the cap is
        // refused here.
        match u64::try_from(t) {
            Ok(secs) if secs >= 1 && secs <= max_ttl.as_secs() => ttl = Duration::from_secs(secs),
            _ => return text(StatusCode::BAD_REQUEST, "bad ttlSec"),
        }
    }
    if q.badge_hint
        .is_some_and(|b| !(0..=PUSH_BADGE_MAX).contains(&b))
    {
        return text(StatusCode::BAD_REQUEST, "bad badgeHint");
    }
    for (value, refusal) in [
        (&q.thread_id, "bad threadId"),
        (&q.bot_id, "bad botId"),
        (&q.environment_id, "bad environmentId"),
    ] {
        if !value.is_empty() && !valid_push_opaque_id(value) {
            return text(StatusCode::BAD_REQUEST, refusal);
        }
    }
    let (Some(pub_key), Some(sig)) = (decode_key::<32>(&q.pub_key), decode_key::<64>(&q.signature))
    else {
        return text(StatusCode::BAD_REQUEST, "bad key or signature");
    };
    if !q.environment_id.is_empty() && q.environment_id != node_id(&pub_key) {
        return text(StatusCode::FORBIDDEN, "environmentId mismatch");
    }
    if !fresh(push, q.ts_ms) || fenced(push, q.ts_ms) {
        return text(StatusCode::UNAUTHORIZED, "timestamp outside allowed skew");
    }
    if !ed25519_verify(&pub_key, &q.signed_message(), &sig) {
        return text(StatusCode::UNAUTHORIZED, "bad signature");
    }
    if let Err((status, msg)) = entitlement(gate, &parts, peer, &q.account_id, &pub_key, true) {
        return text(status, msg);
    }
    let n = Notify {
        account: q.account_id,
        event_id: q.event_id,
        kind: q.kind,
        targets: q.target_device_ids,
        ttl,
        badge: q.badge_hint,
        thread_id: q.thread_id,
        bot_id: q.bot_id,
        environment_id: q.environment_id,
        host: pub_key,
        ..Notify::default()
    };
    let p = Arc::clone(push);
    match blocking(move || p.notify(n)).await {
        Some(Ok(res)) => json(StatusCode::ACCEPTED, res.to_json()),
        Some(Err(NotifyError::HostLimited)) => too_many_requests(),
        Some(Err(_)) | None => text(StatusCode::SERVICE_UNAVAILABLE, "push unavailable"),
    }
}

/// `handleSealedNotify` (pen-push/3): carries envelopes the relay cannot read. The request may not name a kind, a
/// target list or any routing id, so nothing about the alert is here in the clear. The answer also names the account's
/// registrations that no envelope covered.
async fn sealed_notify(
    push: &Arc<PushService>,
    gate: &dyn EntitlementGate,
    parts: &Parts,
    peer: Peer,
    q: PushNotifyRequest,
) -> Response<Body> {
    let bad = |msg| text(StatusCode::BAD_REQUEST, msg);
    if !valid_account_id(&q.account_id) || !valid_push_event_id(&q.event_id) {
        return bad("bad notify request");
    }
    let plain = [&q.kind, &q.thread_id, &q.bot_id, &q.environment_id];
    if q.target_device_ids.is_some() || plain.iter().any(|v| !v.is_empty()) {
        return bad("a sealed notify carries no kind, targets or routing ids");
    }
    let Some(envelopes) = &q.sealed_envelopes else {
        return bad("withheldDeviceIds needs sealedEnvelopes");
    };
    let mut seen = HashSet::with_capacity(envelopes.len());
    if envelopes.len() > MAX_PUSH_ENVELOPES
        || !envelopes
            .iter()
            .all(|e| e.is_valid() && seen.insert(e.device_id.as_str()))
    {
        return bad("bad sealedEnvelopes");
    }
    let withheld = q.withheld_device_ids.as_deref().unwrap_or_default();
    if withheld.len() > MAX_PUSH_WITHHELD || !withheld.iter().all(|id| valid_push_device_id(id)) {
        return bad("bad withheldDeviceIds");
    }
    let ttl = match q.ttl_sec {
        Some(t) if (1..=MAX_PUSH_SEALED_TTL_SECS).contains(&t) => {
            Duration::from_secs(t.unsigned_abs())
        }
        _ => return bad("bad ttlSec"),
    };
    // An alert's badge travels sealed; a clear's is for iOS, which sets it without waking the app.
    if q.badge_hint.is_some_and(|b| {
        !(0..=PUSH_BADGE_MAX).contains(&b) || !envelopes.iter().all(|e| e.is_clear())
    }) {
        return bad("bad badgeHint");
    }
    let (Some(pub_key), Some(sig)) = (decode_key::<32>(&q.pub_key), decode_key::<64>(&q.signature))
    else {
        return bad("bad key or signature");
    };
    if !fresh(push, q.ts_ms) || fenced(push, q.ts_ms) {
        return text(StatusCode::UNAUTHORIZED, "timestamp outside allowed skew");
    }
    if !ed25519_verify(&pub_key, &q.signed_message(), &sig) {
        return text(StatusCode::UNAUTHORIZED, "bad signature");
    }
    if let Err((status, msg)) = entitlement(gate, parts, peer, &q.account_id, &pub_key, true) {
        return text(status, msg);
    }
    let n = Notify {
        account: q.account_id,
        event_id: q.event_id,
        ttl,
        badge: q.badge_hint,
        host: pub_key,
        sealed: q.sealed_envelopes,
        withheld: q.withheld_device_ids.unwrap_or_default(),
        ..Notify::default()
    };
    let p = Arc::clone(push);
    match blocking(move || p.notify_sealed(n)).await {
        Some(Ok((res, roster))) => json(StatusCode::ACCEPTED, res.to_json_with(&roster)),
        Some(Err(NotifyError::HostLimited)) => too_many_requests(),
        Some(Err(_)) | None => text(StatusCode::SERVICE_UNAVAILABLE, "push unavailable"),
    }
}
