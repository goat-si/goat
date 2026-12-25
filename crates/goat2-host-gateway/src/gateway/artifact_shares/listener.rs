//! The listener guests reach (after [crate::gateway::isolated_webhook_listener]): the share page, the
//! copy a link opens and the frame of a drawn one. Everything else is 404, so an owner can put it
//! behind a public address without publishing any route of the host.
//!
//! The page takes the link's secret from the URL fragment, which no request carries, and sends it once
//! in an `Authorization` header to its own origin. The listener has no cookie and no other credential,
//! so it checks neither `Host` nor `Origin`: a page elsewhere gains nothing here without a link.

use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use goat2_host_assets::artifact_render::{FrameAncestor, frame_headers};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::time::Sleep;

use super::{ArtifactShares, GuestMiss};

pub const PAGE_ROUTE: &str = "/share/artifact";
pub const OPEN_ROUTE: &str = "/api/artifacts/shared/open";
pub const VIEW_ROUTE: &str = "/api/artifacts/shared/view/{ticket}";
/// Copies read at once; a request past it answers 503.
const MAX_READS: usize = 8;
/// Connections at once; the next one waits, so guests cannot use up the host's file descriptors.
const MAX_CONNECTIONS: usize = 64;
/// A connection ends after this long, whatever it does: long enough for the largest copy.
const CONNECTION_LIFE: Duration = Duration::from_secs(60);

const PAGE: &str = include_str!("page.html");

#[derive(Clone)]
struct Guests {
    shares: Arc<ArtifactShares>,
    reads: Arc<Semaphore>,
}

pub(super) fn bind(addr: SocketAddr) -> std::io::Result<TcpListener> {
    let listener = std::net::TcpListener::bind(addr)?;
    listener.set_nonblocking(true)?;
    TcpListener::from_std(listener)
}

/// Accepts a few connections at a time, each for a limited life.
pub(super) struct GuestConnections {
    listener: TcpListener,
    slots: Arc<Semaphore>,
    life: Duration,
}

impl GuestConnections {
    pub(super) fn new(listener: TcpListener, most: usize, life: Duration) -> Self {
        Self {
            listener,
            slots: Arc::new(Semaphore::new(most)),
            life,
        }
    }
}

impl axum::serve::Listener for GuestConnections {
    type Io = GuestConnection;
    type Addr = SocketAddr;

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        let slot = self.slots.clone().acquire_owned().await.ok();
        let (stream, addr) = axum::serve::Listener::accept(&mut self.listener).await;
        let connection = GuestConnection {
            stream,
            end: Box::pin(tokio::time::sleep(self.life)),
            _slot: slot,
        };
        (connection, addr)
    }

    fn local_addr(&self) -> std::io::Result<SocketAddr> {
        self.listener.local_addr()
    }
}

pub(super) struct GuestConnection {
    stream: TcpStream,
    end: Pin<Box<Sleep>>,
    _slot: Option<OwnedSemaphorePermit>,
}

impl GuestConnection {
    /// Fails once the connection's life is over. Also wakes a connection that waits for its guest.
    fn alive(&mut self, cx: &mut Context<'_>) -> std::io::Result<()> {
        match self.end.as_mut().poll(cx) {
            Poll::Ready(()) => Err(std::io::ErrorKind::TimedOut.into()),
            Poll::Pending => Ok(()),
        }
    }
}

impl AsyncRead for GuestConnection {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        self.alive(cx)?;
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for GuestConnection {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        self.alive(cx)?;
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        self.alive(cx)?;
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

pub(super) async fn serve(listener: TcpListener, shares: Arc<ArtifactShares>) {
    let guests = GuestConnections::new(listener, MAX_CONNECTIONS, CONNECTION_LIFE);
    if let Err(e) = axum::serve(guests, router(shares)).await {
        tracing::warn!(error_kind = %e.kind(), "the listener of artifact links stopped");
    }
}

/// The guest routes alone.
pub fn router(shares: Arc<ArtifactShares>) -> Router {
    let guests = Guests {
        shares,
        reads: Arc::new(Semaphore::new(MAX_READS)),
    };
    Router::new()
        .route(PAGE_ROUTE, get(page).fallback(not_found))
        .route(OPEN_ROUTE, get(open).fallback(not_found))
        .route(VIEW_ROUTE, get(view).fallback(not_found))
        .fallback(not_found)
        .layer(axum::middleware::map_response(guest_headers))
        .with_state(guests)
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

/// Nothing here may be kept, indexed, sniffed or named to another site.
async fn guest_headers(mut response: Response) -> Response {
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (
            HeaderName::from_static("x-robots-tag"),
            "noindex, nofollow, noarchive",
        ),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    response
}

async fn page() -> Response {
    let nonce = rand::random::<[u8; 16]>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    let policy = format!(
        "default-src 'none'; script-src 'nonce-{nonce}'; style-src 'nonce-{nonce}'; connect-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
    );
    let mut response = axum::response::Html(PAGE.replace("__NONCE__", &nonce)).into_response();
    if let Ok(policy) = HeaderValue::from_str(&policy) {
        response
            .headers_mut()
            .insert(header::CONTENT_SECURITY_POLICY, policy);
        response
    } else {
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}

/// Runs one read off the async runtime, a few at a time. A copy that is not there is the same 404
/// whatever the cause; one that cannot be read now is 503, which the page offers to try again.
async fn read<T: Send + 'static>(
    guests: Guests,
    read: impl FnOnce(&ArtifactShares) -> Result<T, GuestMiss> + Send + 'static,
) -> Result<T, StatusCode> {
    let _permit = guests
        .reads
        .clone()
        .try_acquire_owned()
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
    tokio::task::spawn_blocking(move || read(&guests.shares))
        .await
        .unwrap_or(Err(GuestMiss::Busy))
        .map_err(|miss| match miss {
            GuestMiss::Gone => StatusCode::NOT_FOUND,
            GuestMiss::Busy => StatusCode::SERVICE_UNAVAILABLE,
        })
}

async fn open(State(guests): State<Guests>, headers: HeaderMap) -> Response {
    let link = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_owned);
    match read(guests, move |shares| {
        shares.open_link(link.as_deref().ok_or(GuestMiss::Gone)?)
    })
    .await
    {
        Ok(copy) => axum::Json(copy).into_response(),
        Err(status) => status.into_response(),
    }
}

async fn view(State(guests): State<Guests>, Path(ticket): Path<String>) -> Response {
    match read(guests, move |shares| shares.open_view(&ticket)).await {
        Ok(document) => {
            let mut response = document.into_response();
            for (name, value) in frame_headers(&FrameAncestor::SelfOrigin) {
                if let Ok(value) = HeaderValue::from_str(&value) {
                    response.headers_mut().insert(name, value);
                }
            }
            response
        }
        Err(status) => status.into_response(),
    }
}
