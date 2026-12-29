//! Archive downloads: HTTPS only, redirects included.

use async_trait::async_trait;
use futures::StreamExt;
use futures::stream::BoxStream;

use super::super::download_resume;
use super::super::index::valid_https_url;

/// Archive bytes, streamed.
pub type ByteStream = BoxStream<'static, Result<Vec<u8>, String>>;

/// Opens an archive download (v1 uses the host `HttpClient`).
#[async_trait]
pub trait ArchiveDownload: Send + Sync {
    async fn open(&self, url: &str) -> Result<ByteStream, String>;

    /// Open `url` resuming from `offset` bytes when `offset > 0`. Defaults to a full download
    /// via [`Self::open`] so non-resumable transports remain compatible.
    async fn open_from(
        &self,
        url: &str,
        offset: u64,
    ) -> Result<download_resume::DownloadStream, download_resume::DownloadOpenError> {
        let _ = offset;
        self.open(url)
            .await
            .map(|stream| download_resume::DownloadStream {
                resumed: false,
                total_bytes: None,
                stream,
            })
            .map_err(download_resume::DownloadOpenError::Fatal)
    }
}

/// HTTPS downloads; redirects must stay on HTTPS without credentials.
pub struct HttpsDownload {
    pub(super) client: reqwest::Client,
}

impl HttpsDownload {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            client: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::custom(|a| {
                    if valid_https_url(a.url().as_str()) && a.previous().len() < 10 {
                        a.follow()
                    } else {
                        a.stop()
                    }
                }))
                .build()
                .map_err(|e| e.to_string())?,
        })
    }
}

/// GET `url` and stream the body; any final status other than 2xx fails, including a redirect
/// the client's policy stopped (v1 `filterStatusOk`, AcpRegistrySupport.ts:1313-1315).
pub(crate) async fn http_stream(client: &reqwest::Client, url: &str) -> Result<ByteStream, String> {
    let response = client.get(url).send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("HTTP status {status} for {}", response.url()));
    }
    Ok(response
        .bytes_stream()
        .map(|chunk| chunk.map(|b| b.to_vec()).map_err(|e| e.to_string()))
        .boxed())
}

#[async_trait]
impl ArchiveDownload for HttpsDownload {
    async fn open(&self, url: &str) -> Result<ByteStream, String> {
        if !valid_https_url(url) {
            return Err("ACP Registry URLs must use HTTPS without embedded credentials.".into());
        }
        http_stream(&self.client, url).await
    }

    async fn open_from(
        &self,
        url: &str,
        offset: u64,
    ) -> Result<download_resume::DownloadStream, download_resume::DownloadOpenError> {
        if !valid_https_url(url) {
            return Err(download_resume::DownloadOpenError::Fatal(
                "ACP Registry URLs must use HTTPS without embedded credentials.".into(),
            ));
        }
        download_resume::http_stream_from(&self.client, url, offset).await
    }
}
