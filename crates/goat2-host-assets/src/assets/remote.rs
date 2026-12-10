//! Files of a thread on another machine (H3, peer cap `ui_assets/1`): that machine mints its own
//! asset URL and keeps its own checks; this host keeps the owner's token in a remote claim and
//! answers the client a URL of its own, then serves it by reading the owner's bytes in chunks over
//! the direct peer link ([RemoteAssetReader], set by the host). The owner's token never leaves this
//! host. Limits: [super::MAX_WORKSPACE_FILE] per file, [super::MAX_WORKSPACE_READS] reads at once
//! (shared with local workspace reads), [MAX_REMOTE_CHUNK] per peer request, one ETag for the whole
//! response (a file that changes under the read ends the body early).

use std::sync::Arc;

use axum::http::{HeaderValue, StatusCode};
use axum::response::Response;
use futures_util::future::BoxFuture;
use goat2_contracts::mcp_app::AssetUrl;

use super::{
    AssetError, AssetService, MAX_WORKSPACE_FILE, OwnedRemoteRead, ROUTE_PREFIX, RangeAsk,
    TOKEN_TTL, WorkspaceRead, if_range_matches, now_ms, parse_range, refusal, response_headers,
    with_cors,
};

/// Most bytes this host asks the owner for in one request (the peer op's own limit).
pub const MAX_REMOTE_CHUNK: u32 = 1024 * 1024;
/// Remote claims kept at once; the oldest go first when full.
const MAX_REMOTE_CLAIMS: usize = 1024;

/// One answer from the owner: bytes from the asked offset, and the whole file's size, type and
/// strong ETag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteAssetChunk {
    pub bytes: Vec<u8>,
    pub total: u64,
    pub content_type: String,
    pub etag: Option<String>,
}

/// Reads an owner's asset bytes over the peer link (the host's `ui_asset_read`).
pub trait RemoteAssetReader: Send + Sync {
    /// One open peer stream to the owner `node_id`, reused for every chunk of one response.
    fn open(
        &self,
        node_id: String,
    ) -> BoxFuture<'static, Result<Box<dyn RemoteAssetSession>, AssetError>>;
}

pub trait RemoteAssetSession: Send {
    /// At most `len` bytes of the owner's asset `owner_token` from `offset` (`len` 0: only its size,
    /// type and ETag).
    fn read(
        &mut self,
        owner_token: String,
        offset: u64,
        len: u32,
    ) -> BoxFuture<'_, Result<RemoteAssetChunk, AssetError>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemoteClaim {
    node_id: String,
    owner_token: String,
    expires_at_ms: u64,
}

/// The token and file name of an asset URL this crate minted (`/api/assets/{token}/{name}`).
fn split_asset_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix(ROUTE_PREFIX)?.strip_prefix('/')?;
    let (token, name) = rest.split_once('/')?;
    let plain = |s: &str| !s.is_empty() && !s.contains(['/', '\\', '?', '#', '\0']);
    (plain(token) && token.len() <= 128 && plain(name)).then_some((token, name))
}

impl AssetService {
    /// The reader [Self::mint_remote] URLs are served with (set once by the host).
    pub fn set_remote_reader(&self, reader: Arc<dyn RemoteAssetReader>) {
        let _ = self.remote_reader.set(reader);
    }

    /// A URL of this host for an asset the owner `node_id` minted: it expires no later than the
    /// owner's, and carries this host's token only.
    pub fn mint_remote(&self, node_id: &str, owner: &AssetUrl) -> Result<AssetUrl, AssetError> {
        let (owner_token, name) =
            split_asset_url(&owner.relative_url).ok_or(AssetError::InvalidId)?;
        let now = now_ms();
        let expires_at_ms = owner.expires_at.min(now + TOKEN_TTL.as_millis() as u64);
        if expires_at_ms <= now {
            return Err(AssetError::NotFound);
        }
        let token: String = rand::random::<[u8; 32]>()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let mut claims = self
            .remote_claims
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        claims.retain(|_, c| c.expires_at_ms > now);
        if claims.len() >= MAX_REMOTE_CLAIMS
            && let Some(oldest) = claims
                .iter()
                .min_by_key(|(_, c)| c.expires_at_ms)
                .map(|(k, _)| k.clone())
        {
            claims.remove(&oldest);
        }
        claims.insert(
            token.clone(),
            RemoteClaim {
                node_id: node_id.to_owned(),
                owner_token: owner_token.to_owned(),
                expires_at_ms,
            },
        );
        Ok(AssetUrl {
            relative_url: format!("{ROUTE_PREFIX}/{token}/{name}"),
            expires_at: expires_at_ms,
            image_dimensions: owner.image_dimensions,
            file_revision: owner.file_revision.clone(),
        })
    }

    fn remote_claim(&self, token: &str) -> Option<RemoteClaim> {
        let claims = self
            .remote_claims
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        claims
            .get(token)
            .filter(|c| c.expires_at_ms > now_ms())
            .cloned()
    }

    /// The owner side of `ui_asset_read`: at most `len` ([MAX_REMOTE_CHUNK]) bytes of one of this
    /// host's own asset URLs from `offset`, with its size, type and ETag. Same checks as a GET.
    pub fn read_chunk(
        &self,
        token: &str,
        offset: u64,
        len: u32,
    ) -> Result<RemoteAssetChunk, AssetError> {
        use std::io::{Read, Seek, SeekFrom};
        let len = len.min(MAX_REMOTE_CHUNK);
        // Always a range, as a local Range GET: a file past the whole-file cap (a long video) is
        // still read by range; the person's host refuses a whole read of it (serve_remote). The
        // probe (len 0) asks for the first byte only to learn the size, type and ETag.
        let probe = len == 0;
        let range = if probe {
            "bytes=0-0".to_owned()
        } else {
            format!("bytes={offset}-{}", offset + u64::from(len) - 1)
        };
        let opened = match self.open_for_http(token, Some(&range), None) {
            // An empty file has no first byte; its whole read is empty.
            Err(AssetError::Unsatisfiable(0)) if probe => self.open_for_http(token, None, None)?,
            other => other?,
        };
        let mut bytes = Vec::new();
        if let Some((start, end)) = opened.range.filter(|_| !probe) {
            let _slot = WorkspaceRead::take(&self.workspace_reads).ok_or(AssetError::Busy)?;
            let mut file = opened.file;
            file.seek(SeekFrom::Start(start))
                .map_err(|_| AssetError::NotFound)?;
            file.take(end - start + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| AssetError::NotFound)?;
        }
        Ok(RemoteAssetChunk {
            bytes,
            total: opened.total,
            content_type: opened.content_type,
            etag: opened.etag,
        })
    }
}

/// Cache lifetime of a remote claim's response: what is left of the URL, and checked again after.
fn cache_control(expires_at_ms: u64, now_ms: u64) -> String {
    format!(
        "private, max-age={}, must-revalidate",
        expires_at_ms.saturating_sub(now_ms) / 1000
    )
}

fn status_for(error: &AssetError) -> Response {
    match error {
        AssetError::TooLarge => refusal(StatusCode::PAYLOAD_TOO_LARGE),
        AssetError::Unsatisfiable(total) => {
            let mut r = refusal(StatusCode::RANGE_NOT_SATISFIABLE);
            r.headers_mut()
                .insert("accept-ranges", HeaderValue::from_static("bytes"));
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{total}")) {
                r.headers_mut().insert("content-range", value);
            }
            r
        }
        AssetError::Busy => {
            let mut r = refusal(StatusCode::SERVICE_UNAVAILABLE);
            r.headers_mut()
                .insert("retry-after", HeaderValue::from_static("1"));
            r
        }
        AssetError::Remote => refusal(StatusCode::BAD_GATEWAY),
        _ => refusal(StatusCode::NOT_FOUND),
    }
}

/// GET or HEAD of a remote claim, or None when `token` is not one (a local asset).
pub(super) async fn serve_remote(
    assets: &Arc<AssetService>,
    token: &str,
    head: bool,
    range: Option<&str>,
    if_range: Option<&str>,
) -> Option<Response> {
    let claim = assets.remote_claim(token)?;
    let Some(reader) = assets.remote_reader.get().cloned() else {
        return Some(refusal(StatusCode::NOT_FOUND));
    };
    let Some(slot) = OwnedRemoteRead::take_owned(assets) else {
        return Some(status_for(&AssetError::Busy));
    };
    let mut session = match reader.open(claim.node_id.clone()).await {
        Ok(session) => session,
        Err(error) => return Some(status_for(&error)),
    };
    let probe = match session.read(claim.owner_token.clone(), 0, 0).await {
        Ok(probe) => probe,
        Err(error) => return Some(status_for(&error)),
    };
    let total = probe.total;
    let effective = if if_range_matches(if_range, probe.etag.as_deref()) {
        range
    } else {
        None
    };
    let (start, end) = match parse_range(effective, total) {
        RangeAsk::Unsatisfiable => return Some(status_for(&AssetError::Unsatisfiable(total))),
        RangeAsk::Bytes(start, end) => (start, Some(end)),
        RangeAsk::Whole if total > MAX_WORKSPACE_FILE => {
            return Some(status_for(&AssetError::TooLarge));
        }
        RangeAsk::Whole => (0, None),
    };
    let last = end.unwrap_or(total.saturating_sub(1));
    let length = if total == 0 { 0 } else { last - start + 1 };
    let mut response = if head || length == 0 {
        drop(slot);
        Response::new(axum::body::Body::empty())
    } else {
        let owner_token = claim.owner_token.clone();
        let etag = probe.etag.clone();
        let stream = futures_util::stream::try_unfold(
            (session, start, slot),
            move |(mut session, at, slot)| {
                let owner_token = owner_token.clone();
                let etag = etag.clone();
                async move {
                    if at > last {
                        return Ok::<_, std::io::Error>(None);
                    }
                    let want = (last - at + 1).min(u64::from(MAX_REMOTE_CHUNK)) as u32;
                    let chunk = session
                        .read(owner_token, at, want)
                        .await
                        .map_err(|_| std::io::Error::other("the owner stopped answering"))?;
                    // The file changed under the read, or the owner sent nothing: end the body short.
                    if chunk.etag != etag || chunk.bytes.is_empty() {
                        return Err(std::io::Error::other("the file changed while it was read"));
                    }
                    let next = at + chunk.bytes.len() as u64;
                    Ok(Some((
                        axum::body::Bytes::from(chunk.bytes),
                        (session, next, slot),
                    )))
                }
            },
        );
        Response::new(axum::body::Body::from_stream(stream))
    };
    if end.is_some() {
        *response.status_mut() = StatusCode::PARTIAL_CONTENT;
        if let Ok(value) = HeaderValue::from_str(&format!("bytes {start}-{last}/{total}")) {
            response.headers_mut().insert("content-range", value);
        }
    }
    let headers = response.headers_mut();
    headers.insert(
        axum::http::header::CONTENT_LENGTH,
        HeaderValue::from(length),
    );
    headers.insert("accept-ranges", HeaderValue::from_static("bytes"));
    if let Some(tag) = probe.etag.as_deref()
        && let Ok(value) = HeaderValue::from_str(tag)
    {
        headers.insert(axum::http::header::ETAG, value);
    }
    for (name, value) in response_headers(&probe.content_type) {
        if let Ok(value) = HeaderValue::from_str(&value) {
            headers.insert(name, value);
        }
    }
    // A browser keeps the bytes no longer than this host's URL lives (GOAT 1 http.ts:260-267).
    if let Ok(value) = HeaderValue::from_str(&cache_control(claim.expires_at_ms, now_ms())) {
        headers.insert(axum::http::header::CACHE_CONTROL, value);
    }
    Some(with_cors(response))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_remote_response_is_cached_no_longer_than_its_url_lives() {
        assert_eq!(
            cache_control(1_000_000 + 30_500, 1_000_000),
            "private, max-age=30, must-revalidate"
        );
        assert_eq!(
            cache_control(1_000_000, 1_000_000 + 5),
            "private, max-age=0, must-revalidate"
        );
    }

    #[test]
    fn only_this_crate_s_asset_urls_become_remote_claims() {
        assert_eq!(
            split_asset_url("/api/assets/abc123/shot.png"),
            Some(("abc123", "shot.png"))
        );
        for bad in [
            "/api/assets/abc123",
            "/api/assets//shot.png",
            "/api/assets/abc/../x",
            "https://evil/api/assets/a/b",
            "/api/other/a/b",
            "/api/assets/a/b?c",
        ] {
            assert_eq!(split_asset_url(bad), None, "{bad}");
        }
    }

    #[test]
    fn poisoned_remote_claims_can_mint_and_read() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let assets = AssetService::new(dir.path().join("threads"), Arc::new(store), None);
        std::thread::scope(|scope| {
            let claims = &assets.remote_claims;
            assert!(
                scope
                    .spawn(move || {
                        let _guard = claims.lock().unwrap();
                        panic!("poison remote claims");
                    })
                    .join()
                    .is_err()
            );
        });
        let owner = AssetUrl {
            relative_url: "/api/assets/owner/shot.png".into(),
            expires_at: now_ms() + 60_000,
            image_dimensions: None,
            file_revision: None,
        };
        let minted = assets.mint_remote("peer", &owner).unwrap();
        let token = minted.relative_url.split('/').nth(3).unwrap();
        assert!(assets.remote_claim(token).is_some());
    }
}
