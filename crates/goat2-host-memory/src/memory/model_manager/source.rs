//! Byte sources for model downloads: the stream type, the reqwest source and transport error classification.

use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;
use std::task::Context;
use std::task::Poll;
use std::time::Duration;

use async_trait::async_trait;
use tokio::io::AsyncRead;
use tokio::io::DuplexStream;
use tokio::io::ReadBuf;
use tokio::io::AsyncWriteExt;

use super::{BekkoDownloadError, DUPLEX_BRIDGE_CAPACITY_BYTES};

/// Stream returned by a [`BekkoByteSource`] for a full or ranged download.
pub struct BekkoByteStream {
    /// Byte offset where `reader` starts (`0` on HTTP 200 full restart, or `range_start` on HTTP 206).
    pub start_offset: u64,
    /// Optional total artifact size reported by the upstream response.
    pub total_bytes: Option<u64>,
    pub reader: Pin<Box<dyn AsyncRead + Send>>,
}

/// Pluggable byte source supporting HTTP `Range` resumption and deterministic test mocks.
#[async_trait]
pub trait BekkoByteSource: Send + Sync {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<BekkoByteStream, BekkoDownloadError>;
}

/// Production [`BekkoByteSource`] backed by `reqwest::Client`.
///
/// Bridges `reqwest::Response::chunk()` through `tokio::io::duplex` so no `reqwest/stream`
/// Cargo feature is required, while still propagating mid-stream transport errors.
#[derive(Debug, Clone)]
pub struct ReqwestBekkoByteSource {
    client: reqwest::Client,
}

impl ReqwestBekkoByteSource {
    /// Builds a default HTTP client with connect/request timeouts suitable for model downloads.
    pub fn new() -> Result<Self, BekkoDownloadError> {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .user_agent("goat2-host/bekko-model-manager")
            .build()
            .map_err(classify_reqwest_error)?;
        Ok(Self { client })
    }

    /// Wraps an existing configured [`reqwest::Client`].
    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client }
    }
}

#[async_trait]
impl BekkoByteSource for ReqwestBekkoByteSource {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<BekkoByteStream, BekkoDownloadError> {
        let mut req = self.client.get(url);
        if range_start > 0 {
            req = req.header(reqwest::header::RANGE, format!("bytes={range_start}-"));
        }

        let mut resp = req.send().await.map_err(classify_reqwest_error)?;
        let status = resp.status();

        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return Err(BekkoDownloadError::ProxyError(
                "HTTP 407 Proxy Authentication Required".to_owned(),
            ));
        }

        let (start_offset, total_bytes) = if status == reqwest::StatusCode::PARTIAL_CONTENT {
            let total = parse_content_range_total(resp.headers()).or_else(|| {
                resp.content_length()
                    .map(|len| range_start.saturating_add(len))
            });
            (range_start, total)
        } else if status == reqwest::StatusCode::OK {
            (0u64, resp.content_length())
        } else {
            return Err(BekkoDownloadError::HttpStatus {
                status: status.as_u16(),
                url: url.to_owned(),
            });
        };

        let (mut writer, reader) = tokio::io::duplex(DUPLEX_BRIDGE_CAPACITY_BYTES);
        let stream_error: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let stream_error_writer = Arc::clone(&stream_error);

        tokio::spawn(async move {
            loop {
                match resp.chunk().await {
                    Ok(Some(chunk)) => {
                        if writer.write_all(&chunk).await.is_err() {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = writer.shutdown().await;
                        break;
                    }
                    Err(err) => {
                        let classified = classify_reqwest_error(err);
                        *stream_error_writer
                            .lock()
                            .unwrap_or_else(|p| p.into_inner()) = Some(classified.to_string());
                        break;
                    }
                }
            }
        });

        Ok(BekkoByteStream {
            start_offset,
            total_bytes,
            reader: Box::pin(DuplexErrorReader {
                inner: reader,
                stream_error,
            }),
        })
    }
}

struct DuplexErrorReader {
    inner: DuplexStream,
    stream_error: Arc<Mutex<Option<String>>>,
}

impl AsyncRead for DuplexErrorReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        match Pin::new(&mut self.inner).poll_read(cx, buf) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Err(err)) => Poll::Ready(Err(err)),
            Poll::Ready(Ok(())) => {
                if buf.filled().len() == before
                    && let Some(msg) = self
                        .stream_error
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .take()
                {
                    return Poll::Ready(Err(std::io::Error::other(msg)));
                }
                Poll::Ready(Ok(()))
            }
        }
    }
}

fn parse_content_range_total(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    let raw = headers.get(reqwest::header::CONTENT_RANGE)?.to_str().ok()?;
    let (_, total_str) = raw.rsplit_once('/')?;
    total_str.trim().parse::<u64>().ok()
}

fn classify_reqwest_error(err: reqwest::Error) -> BekkoDownloadError {
    if let Some(status) = err.status() {
        if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED {
            return BekkoDownloadError::ProxyError(err.to_string());
        }
        return BekkoDownloadError::HttpStatus {
            status: status.as_u16(),
            url: err
                .url()
                .map(|u| u.to_string())
                .unwrap_or_else(|| "<unknown>".to_owned()),
        };
    }

    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("proxy") || lower.contains("tunnel") || lower.contains("407") {
        return BekkoDownloadError::ProxyError(msg);
    }

    BekkoDownloadError::OfflineOrNetwork(msg)
}

pub(super) fn classify_stream_io_error(err: std::io::Error) -> BekkoDownloadError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("proxy") || lower.contains("407") {
        BekkoDownloadError::ProxyError(msg)
    } else {
        BekkoDownloadError::OfflineOrNetwork(msg)
    }
}
