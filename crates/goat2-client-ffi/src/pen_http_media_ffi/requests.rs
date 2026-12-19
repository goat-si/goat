//! Request deserialization, validation, zeroization, response formatting, and pinned media proxy upstream.

use super::dialer::{DialContext, DialShared, context_key};
use super::records::{PenHttpFailure, PenHttpFailureKind, invalid};
use goat2_mobile_transport::pen::identity::{
    PenIdentity, decode_key_32, encode_b64url, valid_node_id, valid_service_name,
};
use goat2_mobile_transport::svc::BoxFuture;
use goat2_mobile_transport::svc::http_pool::{
    FetchResult, MAX_HTTP_TIMEOUT_MS, PoolError, PoolTarget, UploadResult,
};
use goat2_mobile_transport::svc::media_proxy::{
    MediaUpstream, PoolUpstream, UpstreamRequest, UpstreamResponse,
};
use goat2_mobile_transport::svc::owner_gen::valid_owner_name;
use hyper::Method;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use zeroize::{Zeroize, Zeroizing};

/// A request JSON above this is refused unread; large upload bodies must use `sourcePath` or `upload_bytes`.
pub const MAX_HTTP_MEDIA_REQUEST_JSON_BYTES: u64 = 256 * 1024;
const MAX_REQUEST_ID_LEN: usize = 128;
const MAX_RELAYS: usize = 32;
/// Direct hint lines a request may carry (LAN discovery's and the QR's); the dial keeps Go's `NodeFromHints` rules: at
/// most 2 MagicDNS names, at most 16 checked literals, the rest dropped.
const MAX_DIRECT: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct NodeFields {
    pub(super) request_id: String,
    pub(super) noise_key: String,
    pub(super) node_id: String,
    pub(super) noise_pub: String,
    #[serde(default)]
    pub(super) relays: Vec<String>,
    #[serde(default)]
    pub(super) direct: Vec<String>,
    pub(super) service: String,
    pub(super) timeout_ms: u64,
    #[serde(default)]
    pub(super) owner: Option<String>,
    #[serde(default)]
    pub(super) owner_gen: Option<u64>,
}

impl Drop for NodeFields {
    fn drop(&mut self) {
        self.noise_key.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FetchFields {
    #[serde(flatten)]
    pub(super) node: NodeFields,
    #[serde(default)]
    pub(super) method: Option<String>,
    pub(super) path: String,
    #[serde(default)]
    pub(super) headers: Option<serde_json::Value>,
    pub(super) sink_path: String,
    #[serde(default)]
    pub(super) max_bytes: Option<u64>,
    #[serde(default)]
    pub(super) keep_partial: Option<bool>,
    #[serde(default)]
    pub(super) append_on206: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct UploadFields {
    #[serde(flatten)]
    pub(super) node: NodeFields,
    #[serde(default)]
    pub(super) method: Option<String>,
    pub(super) path: String,
    #[serde(default)]
    pub(super) headers: Option<serde_json::Value>,
    #[serde(default)]
    pub(super) source_path: Option<String>,
    #[serde(default)]
    pub(super) body_base64: Option<String>,
    #[serde(default)]
    pub(super) body_text: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CloseIdleFields {
    pub(super) noise_key: String,
    pub(super) node_id: String,
}

impl Drop for CloseIdleFields {
    fn drop(&mut self) {
        self.noise_key.zeroize();
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RouteFields {
    #[serde(flatten)]
    pub(super) node: NodeFields,
    pub(super) path: String,
}

pub(super) fn parse<T: DeserializeOwned>(json: String) -> Result<T, PenHttpFailure> {
    let json = Zeroizing::new(json);
    if json.len() as u64 > MAX_HTTP_MEDIA_REQUEST_JSON_BYTES {
        return Err(PenHttpFailure::new(
            PenHttpFailureKind::TooLarge,
            None,
            "request too large",
        ));
    }
    serde_json::from_str(&json).map_err(|e| {
        invalid(format!(
            "malformed request ({:?} at line {} column {})",
            e.classify(),
            e.line(),
            e.column()
        ))
    })
}

/// One request's checked node fields.
pub(super) struct Prepared {
    pub(super) request_id: String,
    pub(super) target: PoolTarget,
    pub(super) ctx: Arc<DialContext>,
    pub(super) owner: Option<(String, u64)>,
}

fn line_ok(s: &str) -> bool {
    !s.trim().is_empty() && !s.contains(['\n', '\r', '\0'])
}

pub(super) fn prepare(n: &NodeFields) -> Result<Prepared, PenHttpFailure> {
    if n.request_id.is_empty()
        || n.request_id.len() > MAX_REQUEST_ID_LEN
        || n.request_id.chars().any(char::is_control)
    {
        return Err(invalid("requestId must be 1..=128 printable characters"));
    }
    let mut key = decode_key_32(&n.noise_key).map_err(|_| invalid("invalid noiseKey"))?;
    let identity = PenIdentity::from_phone_noise_key(key);
    key.zeroize();
    let identity = identity.map_err(|_| invalid("invalid noiseKey"))?;
    let node_noise_pub = decode_key_32(&n.noise_pub).map_err(|_| invalid("invalid noisePub"))?;
    if !valid_node_id(&n.node_id) {
        return Err(invalid("invalid nodeId"));
    }
    if !valid_service_name(&n.service) {
        return Err(invalid("invalid service"));
    }
    if n.relays.len() > MAX_RELAYS || !n.relays.iter().all(|r| line_ok(r)) {
        return Err(invalid("each relay is one non-empty line"));
    }
    if n.direct.len() > MAX_DIRECT || !n.direct.iter().all(|r| line_ok(r)) {
        return Err(invalid("direct addresses are at most 64 lines"));
    }
    if n.relays.is_empty() && n.direct.is_empty() {
        return Err(invalid("at least one relay or direct address is required"));
    }
    if n.timeout_ms == 0 || n.timeout_ms > MAX_HTTP_TIMEOUT_MS {
        return Err(invalid(format!(
            "timeoutMs must be 1..{MAX_HTTP_TIMEOUT_MS}"
        )));
    }
    let owner = match (&n.owner, n.owner_gen) {
        (None, None) => None,
        (Some(o), Some(g)) if valid_owner_name(o) && g >= 1 => Some((o.clone(), g)),
        _ => return Err(invalid("owner and ownerGen go together")),
    };
    let target = PoolTarget {
        phone_key: identity.noise_pub_b64(),
        node_id: n.node_id.clone(),
        node_noise_pub: encode_b64url(&node_noise_pub),
        service: n.service.clone(),
    };
    Ok(Prepared {
        request_id: n.request_id.clone(),
        target,
        ctx: Arc::new(DialContext {
            identity,
            node_noise_pub,
            relays: n.relays.clone(),
            direct: n.direct.clone(),
            timeout: Duration::from_millis(n.timeout_ms),
            owner: owner.as_ref().map(|(o, _)| o.clone()),
        }),
        owner,
    })
}

/// A path, or a `file://` URI (percent-decoded), as the Go module's `normalizeFilePath`.
pub(super) fn file_path(raw: &str, label: &str) -> Result<PathBuf, PenHttpFailure> {
    if raw.starts_with("file://") {
        return url::Url::parse(raw)
            .ok()
            .and_then(|u| u.to_file_path().ok())
            .ok_or_else(|| invalid(format!("invalid {label}")));
    }
    if !line_ok(raw) {
        return Err(invalid(format!("invalid {label}")));
    }
    Ok(PathBuf::from(raw))
}

pub(super) fn method(raw: &str) -> Result<Method, PenHttpFailure> {
    Method::from_bytes(raw.as_bytes()).map_err(|_| invalid("invalid method"))
}

pub(super) fn headers_json(h: &Option<serde_json::Value>) -> String {
    h.as_ref().map(|v| v.to_string()).unwrap_or_default()
}

fn headers_value(json: &str) -> serde_json::Value {
    serde_json::from_str(json).unwrap_or_else(|_| serde_json::json!({}))
}

pub(super) fn fetch_json(r: FetchResult) -> String {
    serde_json::json!({
        "status": r.status,
        "headers": headers_value(&r.headers_json),
        "contentType": r.content_type,
        "bytesWritten": r.bytes_written,
    })
    .to_string()
}

pub(super) fn upload_json(r: UploadResult) -> String {
    serde_json::json!({
        "status": r.status,
        "headers": headers_value(&r.headers_json),
        "contentType": r.content_type,
        "body": r.body,
    })
    .to_string()
}

/// [PoolUpstream] that pins the route's dial context while its request dials.
pub(super) struct PinnedUpstream {
    pub(super) pool: PoolUpstream,
    pub(super) dialer: Arc<DialShared>,
}

impl MediaUpstream for PinnedUpstream {
    fn fetch(
        &self,
        req: UpstreamRequest,
    ) -> BoxFuture<'static, Result<UpstreamResponse, PoolError>> {
        let ctx = req
            .context
            .clone()
            .and_then(|c| c.downcast::<DialContext>().ok());
        if let Some(c) = &ctx {
            let owner = req
                .owner
                .as_ref()
                .map(|t| (t.fence().owner().name(), t.fence().generation()));
            self.dialer.remember(context_key(&req.target, owner), c);
        }
        let fetch = self.pool.fetch(req);
        Box::pin(async move {
            let out = fetch.await;
            drop(ctx);
            out
        })
    }
}
