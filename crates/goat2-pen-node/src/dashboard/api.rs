//! The page's API: `POST /api/session` (the one-time token for a bearer), `GET /api/state`, and the actions, each the
//! same daemon op the CLI sends (`approve`, `deny`, `revoke`, `lock`, `relays`, `invite`; see [`super::loopback`]),
//! answered with the op's result or `409` with its error. Bodies are `application/json` of at most 16 KiB, read within
//! 10 s, with exactly the member names Go's handler struct has (`strictjson`) and Go's type errors.
//!
//! Owner: lane P2-I (dashboard). Ports `pen/internal/daemon/dashboard.go` (`decodeBody`, `run`, `handleSession`,
//! `isHex`, `handleApprove`, `handleDeny`, `handleRevoke`, `handleLock`, `handleRelays`, `handleInvite`,
//! `handleState`, the logout route) and `shared.go` (`NormalizeFingerprint`).

use std::time::Duration;

use goat2_pen_proto::control::goencode::marshal;
use goat2_pen_proto::strictjson::{self, Fields, Value};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use hyper::body::Incoming;
use hyper::header;
use hyper::{Request, Response, StatusCode};
use serde_json::json;

use super::loopback;
use super::server::{Body, Server, first, json, json_body, json_error};
use super::state::dash_state;
use crate::membership::commands::compromised_next_steps;
use crate::runtime::SOCKET_FILE;

/// `dashMaxBody`.
pub const MAX_BODY: usize = 16 << 10;
/// `ReadTimeout` (the body's share of it).
const READ_TIMEOUT: Duration = Duration::from_secs(10);
/// `dashMinInvite` and `dashMaxInvite`, in milliseconds.
const MIN_INVITE_MS: i64 = 60_000;
const MAX_INVITE_MS: i64 = 24 * 60 * 60_000;

/// `NormalizeFingerprint`.
pub fn normalize_fingerprint(s: &str) -> String {
    s.trim().replace(' ', "").to_uppercase()
}

/// `isHex`: digits and upper-case A to F only.
fn is_hex(s: &str) -> bool {
    s.chars()
        .all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c))
}

/// The type a handler field has in Go, for its decode errors.
#[derive(Clone, Copy)]
enum Kind {
    Str,
    Bool,
    /// `*bool`: Go names the element type.
    OptBool,
    I64,
    Strings,
}

fn json_kind(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(_) => "bool".into(),
        Value::Number(_) => "number".into(),
        Value::String(_) => "string".into(),
        Value::Array(_) => "array".into(),
        Value::Object(_) => "object".into(),
    }
}

fn type_error(what: &str, field: &str, ty: &str) -> String {
    format!("json: cannot unmarshal {what} into Go struct field .{field} of type {ty}")
}

/// Go's first decode error for a body whose names already passed `ExactKeys`, members in order.
fn check_types(v: &Value, spec: &[(&str, Kind)]) -> Result<(), String> {
    let Value::Object(members) = v else {
        return Err("not an object".into());
    };
    for (k, val) in members {
        let Some((_, kind)) = spec.iter().find(|(n, _)| n == k) else {
            continue;
        };
        if *val == Value::Null {
            continue;
        }
        let ok = match (kind, val) {
            (Kind::Str, Value::String(_)) | (Kind::Bool | Kind::OptBool, Value::Bool(_)) => true,
            (Kind::I64, Value::Number(n)) => {
                if val.as_i64().is_none() {
                    return Err(type_error(&format!("number {n}"), k, "int64"));
                }
                true
            }
            (Kind::Strings, Value::Array(items)) => {
                if let Some(bad) = items
                    .iter()
                    .find(|i| !matches!(i, Value::String(_) | Value::Null))
                {
                    return Err(type_error(&json_kind(bad), k, "string"));
                }
                true
            }
            _ => false,
        };
        if !ok {
            let ty = match kind {
                Kind::Str => "string",
                Kind::Bool | Kind::OptBool => "bool",
                Kind::I64 => "int64",
                Kind::Strings => "[]string",
            };
            return Err(type_error(&json_kind(val), k, ty));
        }
    }
    Ok(())
}

/// `decodeBody`: the request's JSON object with exactly `spec`'s member names, or the answer that refuses it.
async fn decode_body(
    req: Request<Incoming>,
    spec: &[(&str, Kind)],
) -> Result<Value, Response<Body>> {
    let ct = first(req.headers(), header::CONTENT_TYPE);
    let mt = ct
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if mt != "application/json" {
        return Err(json_error(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "send application/json",
        ));
    }
    let limited = Limited::new(req.into_body(), MAX_BODY);
    let b = match tokio::time::timeout(READ_TIMEOUT, limited.collect()).await {
        Ok(Ok(c)) => c.to_bytes(),
        Ok(Err(e)) if e.downcast_ref::<LengthLimitError>().is_some() => {
            return Err(json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "request body over 16 KiB",
            ));
        }
        _ => {
            return Err(json_error(
                StatusCode::BAD_REQUEST,
                "unreadable request body",
            ));
        }
    };
    let bad = |e: String| json_error(StatusCode::BAD_REQUEST, &format!("bad request: {e}"));
    // Go's decoder reads its first token and finds the input's end.
    if b.iter().all(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')) {
        return Err(bad("EOF".into()));
    }
    let names: Vec<&str> = spec.iter().map(|(n, _)| *n).collect();
    let v = strictjson::unmarshal_exact(&b, &names).map_err(|e| bad(e.0))?;
    check_types(&v, spec).map_err(bad)?;
    Ok(v)
}

/// `run`: the op on this node's control socket; its answer, or 409 with its error.
async fn run(srv: &Server, req: serde_json::Value) -> Result<Vec<u8>, Response<Body>> {
    let mut line = req.to_string().into_bytes();
    line.push(b'\n');
    loopback::call(srv.core.home().path(SOCKET_FILE), line)
        .await
        .map_err(|e| json_error(StatusCode::CONFLICT, &e))
}

/// An op request with Go's `omitempty`: empty members left out.
fn op(name: &str, members: &[(&str, serde_json::Value)]) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    m.insert("op".into(), json!(name));
    for (k, v) in members {
        let empty = match v {
            serde_json::Value::String(s) => s.is_empty(),
            serde_json::Value::Bool(b) => !b,
            serde_json::Value::Number(n) => n.as_i64() == Some(0),
            serde_json::Value::Array(a) => a.is_empty(),
            serde_json::Value::Null => true,
            serde_json::Value::Object(_) => false,
        };
        if !empty {
            m.insert((*k).into(), v.clone());
        }
    }
    serde_json::Value::Object(m)
}

/// `handleSession`.
pub(crate) async fn session(srv: &Server, req: Request<Incoming>) -> Response<Body> {
    const SPEC: &[(&str, Kind)] = &[("token", Kind::Str)];
    let v = match decode_body(req, SPEC).await {
        Ok(v) => v,
        Err(res) => return res,
    };
    let names = ["token"];
    let tok = Fields::of(&v, &names)
        .and_then(|f| f.string("token"))
        .unwrap_or_default();
    let bearer = srv.sess.lock().unwrap_or_else(|e| e.into_inner()).exchange(
        &tok,
        srv.core.now_ms(),
        srv.core.home(),
    );
    let Some(bearer) = bearer else {
        return json_error(
            StatusCode::UNAUTHORIZED,
            "this link was already used or has expired; run goat2-pen dashboard for a new one",
        );
    };
    let server = super::session::server_id(srv.key(), &bearer);
    json(StatusCode::OK, &json!({"bearer": bearer, "server": server}))
}

/// `handleState`: starts a presence sync (at most one at a time, P2-B's rule) and answers what the page shows.
pub(crate) fn state(srv: &Server) -> Response<Body> {
    if let Some(p) = &srv.hooks.presence {
        p();
    }
    let pending = srv.hooks.pending.as_ref().map(|p| p()).unwrap_or_default();
    json(StatusCode::OK, &dash_state(&srv.core, pending))
}

/// The authenticated actions.
pub(crate) async fn action(
    srv: &Server,
    path: &str,
    bearer: &str,
    req: Request<Incoming>,
) -> Response<Body> {
    let res = match path {
        "/api/logout" => {
            srv.sess
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .logout(bearer);
            Ok(json(StatusCode::OK, &json!({"ok": true})))
        }
        "/api/approve" => approve(srv, req).await,
        "/api/deny" => deny(srv, req).await,
        "/api/revoke" => revoke(srv, req).await,
        "/api/lock" => lock(srv, req).await,
        "/api/relays" => relays(srv, req).await,
        _ => invite(srv, req).await,
    };
    res.unwrap_or_else(|r| r)
}

fn string_of(v: &Value, name: &str) -> String {
    let names = [name];
    Fields::of(v, &names)
        .and_then(|f| f.string(name))
        .unwrap_or_default()
}

async fn approve(srv: &Server, req: Request<Incoming>) -> Result<Response<Body>, Response<Body>> {
    let v = decode_body(req, &[("fingerprint", Kind::Str)]).await?;
    let fp = string_of(&v, "fingerprint");
    let n = normalize_fingerprint(&fp);
    if n.len() != 40 || !is_hex(&n) {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "paste the whole fingerprint (10 groups of 4) as the new machine's terminal shows it; the request id is not enough here",
        ));
    }
    let a = run(srv, op("approve", &[("subject", json!(fp))])).await?;
    Ok(json_body(StatusCode::OK, a))
}

async fn deny(srv: &Server, req: Request<Incoming>) -> Result<Response<Body>, Response<Body>> {
    let v = decode_body(req, &[("fingerprint", Kind::Str)]).await?;
    let fp = string_of(&v, "fingerprint");
    let a = run(srv, op("deny", &[("subject", json!(fp))])).await?;
    Ok(json_body(StatusCode::OK, a))
}

async fn revoke(srv: &Server, req: Request<Incoming>) -> Result<Response<Body>, Response<Body>> {
    const SPEC: &[(&str, Kind)] = &[
        ("nodeId", Kind::Str),
        ("compromised", Kind::Bool),
        ("confirmName", Kind::Str),
    ];
    let v = decode_body(req, SPEC).await?;
    let names = ["nodeId", "compromised", "confirmName"];
    let f = Fields::of(&v, &names).map_err(|e| json_error(StatusCode::BAD_REQUEST, &e.0))?;
    let node = f.string("nodeId").unwrap_or_default();
    let compromised = f.bool("compromised").unwrap_or_default();
    let confirm = f.string("confirmName").unwrap_or_default();
    let view = srv.core.view();
    let m = view
        .member_by_node_id(&node)
        .or_else(|| {
            compromised
                .then(|| view.revoked_by_node_id(&node))
                .flatten()
        })
        .cloned();
    let Some(m) = m else {
        return Err(json_error(StatusCode::CONFLICT, "not a current member"));
    };
    if confirm != m.name {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "type the member's name exactly to confirm",
        ));
    }
    let a = run(
        srv,
        op(
            "revoke",
            &[
                ("subject", json!(m.sign_pub)),
                ("compromised", json!(compromised)),
            ],
        ),
    )
    .await?;
    if !compromised {
        return Ok(json_body(StatusCode::OK, results_only(&a)));
    }
    let next = compromised_next_steps(&m.name, view.account.as_ref());
    let mut out = b"{\"next\":".to_vec();
    out.extend(marshal(&next).unwrap_or_else(|_| b"\"\"".to_vec()));
    out.extend_from_slice(b",\"results\":");
    out.extend_from_slice(results_of(&a));
    out.extend_from_slice(b"}\n");
    Ok(json_body(StatusCode::OK, out))
}

/// The `results` value of a `{"results":...}` answer line, as encoded (`null` when it is not one).
fn results_of(line: &[u8]) -> &[u8] {
    line.strip_prefix(b"{\"results\":")
        .and_then(|r| r.strip_suffix(b"}\n"))
        .unwrap_or(b"null")
}

/// `{"results": res["results"]}`.
fn results_only(line: &[u8]) -> Vec<u8> {
    let mut out = b"{\"results\":".to_vec();
    out.extend_from_slice(results_of(line));
    out.extend_from_slice(b"}\n");
    out
}

async fn lock(srv: &Server, req: Request<Incoming>) -> Result<Response<Body>, Response<Body>> {
    let v = decode_body(req, &[("on", Kind::OptBool)]).await?;
    let names = ["on"];
    let on = Fields::of(&v, &names)
        .and_then(|f| f.opt_bool("on"))
        .unwrap_or_default();
    let Some(on) = on else {
        return Err(json_error(StatusCode::BAD_REQUEST, "say on true or false"));
    };
    let a = run(srv, op("lock", &[("on", json!(on))])).await?;
    Ok(json_body(StatusCode::OK, a))
}

async fn relays(srv: &Server, req: Request<Incoming>) -> Result<Response<Body>, Response<Body>> {
    let v = decode_body(req, &[("relays", Kind::Strings)]).await?;
    let names = ["relays"];
    let list = Fields::of(&v, &names)
        .and_then(|f| f.strings("relays"))
        .unwrap_or_default()
        .unwrap_or_default();
    let a = run(srv, op("relays", &[("relays", json!(list))])).await?;
    Ok(json_body(StatusCode::OK, a))
}

async fn invite(srv: &Server, req: Request<Incoming>) -> Result<Response<Body>, Response<Body>> {
    let v = decode_body(req, &[("ttlMs", Kind::I64)]).await?;
    let names = ["ttlMs"];
    let ttl = Fields::of(&v, &names)
        .and_then(|f| f.i64("ttlMs"))
        .unwrap_or_default();
    if ttl != 0 && !(MIN_INVITE_MS..=MAX_INVITE_MS).contains(&ttl) {
        return Err(json_error(
            StatusCode::BAD_REQUEST,
            "an invite lasts 1 minute to 24 hours",
        ));
    }
    let a = run(srv, op("invite", &[("ttlMs", json!(ttl))])).await?;
    Ok(json_body(StatusCode::OK, a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn types(body: &str, spec: &[(&str, Kind)]) -> Result<(), String> {
        let names: Vec<&str> = spec.iter().map(|(n, _)| *n).collect();
        let v = strictjson::unmarshal_exact(body.as_bytes(), &names).map_err(|e| e.0)?;
        check_types(&v, spec)
    }

    #[test]
    fn decode_errors_read_as_go_writes_them() {
        assert_eq!(
            types(r#"{"token":1}"#, &[("token", Kind::Str)]),
            Err("json: cannot unmarshal number into Go struct field .token of type string".into())
        );
        assert_eq!(
            types(r#"{"on":"yes"}"#, &[("on", Kind::OptBool)]),
            Err("json: cannot unmarshal string into Go struct field .on of type bool".into())
        );
        assert_eq!(
            types(r#"{"ttlMs":1.5}"#, &[("ttlMs", Kind::I64)]),
            Err(
                "json: cannot unmarshal number 1.5 into Go struct field .ttlMs of type int64"
                    .into()
            )
        );
        assert_eq!(
            types(r#"{"relays":["a",2]}"#, &[("relays", Kind::Strings)]),
            Err("json: cannot unmarshal number into Go struct field .relays of type string".into())
        );
        assert_eq!(
            types(r#"{"relays":{}}"#, &[("relays", Kind::Strings)]),
            Err(
                "json: cannot unmarshal object into Go struct field .relays of type []string"
                    .into()
            )
        );
        assert_eq!(
            types(r#"{"on":true,"x":1}"#, &[("on", Kind::OptBool)]),
            Err("unknown member \"x\"".into())
        );
        assert_eq!(types(r#"{"on":null}"#, &[("on", Kind::OptBool)]), Ok(()));
    }

    #[test]
    fn fingerprints_normalize_as_go_does() {
        let n = normalize_fingerprint(" abcd ef01 2345 6789 abcd ef01 2345 6789 abcd ef01 ");
        assert_eq!(n, "ABCDEF0123456789ABCDEF0123456789ABCDEF01");
        assert!(is_hex(&n));
        assert!(!is_hex("abcd"));
    }

    #[test]
    fn op_requests_leave_empty_members_out() {
        assert_eq!(op("lock", &[("on", json!(false))]), json!({"op": "lock"}));
        assert_eq!(
            op("invite", &[("ttlMs", json!(0))]),
            json!({"op": "invite"})
        );
        assert_eq!(
            op(
                "revoke",
                &[("subject", json!("k")), ("compromised", json!(true))]
            ),
            json!({"op": "revoke", "subject": "k", "compromised": true})
        );
    }

    #[test]
    fn revoke_answers_keep_the_results_bytes() {
        let line = b"{\"results\":[{\"nodeId\":\"a\",\"name\":\"b\",\"result\":\"ok\"}]}\n";
        assert_eq!(results_only(line), line.to_vec());
        assert_eq!(results_of(b"{\"results\":null}\n"), b"null");
    }
}
