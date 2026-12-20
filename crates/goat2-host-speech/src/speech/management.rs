//! Model management and HTTPS transport.
use super::{ModelByteSource, ModelByteStream, ModelDownloadError, SpeechService, catalog};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::watch;

/// TCP/TLS connect timeout for HTTPS model downloads.
pub(crate) const HTTPS_CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// Per-read idle timeout for HTTPS model download headers and body chunks.
pub(crate) const HTTPS_READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Upper-bound wall-clock timeout for a single model download HTTP request.
pub(crate) const HTTPS_TOTAL_REQUEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);
/// Maximum redirect hops followed during an HTTPS model download.
pub(crate) const HTTPS_MAX_REDIRECTS: usize = 5;

/// Validates an HTTPS redirect destination for speech model downloads, permitting only HTTPS
/// redirects to the initial non-local host or known Hugging Face / CDN storage domains and
/// blocking cleartext, credentials-in-URL, raw IP literals, and loopback/local hostnames.
pub(crate) fn is_allowed_https_redirect(initial_host: Option<&str>, target: &reqwest::Url) -> bool {
    if target.scheme() != "https" || !target.username().is_empty() || target.password().is_some() {
        return false;
    }
    let Some(url::Host::Domain(domain)) = target.host() else {
        return false;
    };
    let lower = domain.trim_end_matches('.').to_ascii_lowercase();
    if lower.is_empty()
        || lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
    {
        return false;
    }
    if initial_host.is_some_and(|host| host.trim_end_matches('.').eq_ignore_ascii_case(&lower)) {
        return true;
    }
    lower == "huggingface.co"
        || lower.ends_with(".huggingface.co")
        || lower == "hf.co"
        || lower.ends_with(".hf.co")
        || lower.ends_with(".amazonaws.com")
        || lower.ends_with(".cloudfront.net")
        || lower.ends_with(".r2.cloudflarestorage.com")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadSnapshot {
    pub model_id: String,
    pub state: String,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Default)]
pub struct DownloadState {
    pub snapshot: Option<DownloadSnapshot>,
    pub cancel: Option<watch::Sender<bool>>,
}

pub struct HttpsSource;

impl HttpsSource {
    pub(crate) async fn open_with_timeouts(
        &self,
        url: &str,
        offset: u64,
        connect_timeout: Duration,
        read_timeout: Duration,
        total_timeout: Duration,
    ) -> Result<ModelByteStream, ModelDownloadError> {
        let initial_host = reqwest::Url::parse(url).ok().and_then(|parsed| {
            parsed
                .host_str()
                .map(|host| host.trim_end_matches('.').to_ascii_lowercase())
        });
        let client = reqwest::Client::builder()
            .https_only(true)
            .connect_timeout(connect_timeout)
            .read_timeout(read_timeout)
            .timeout(total_timeout)
            .redirect(reqwest::redirect::Policy::custom(move |attempt| {
                if attempt.previous().len() >= HTTPS_MAX_REDIRECTS {
                    return attempt.error("too many redirects");
                }
                if !is_allowed_https_redirect(initial_host.as_deref(), attempt.url()) {
                    return attempt.error("disallowed model download redirect target");
                }
                attempt.follow()
            }))
            .build()
            .map_err(|_| ModelDownloadError::SourceError("HTTP client unavailable".into()))?;
        let mut request = client.get(url);
        if offset > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={offset}-"));
        }
        let response = request
            .send()
            .await
            .map_err(|_| ModelDownloadError::SourceError("model download request failed".into()))?;
        let start_offset = match response.status() {
            reqwest::StatusCode::OK => 0,
            reqwest::StatusCode::PARTIAL_CONTENT if offset > 0 => {
                let prefix = format!("bytes {offset}-");
                if !response
                    .headers()
                    .get(reqwest::header::CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .is_some_and(|v| v.starts_with(&prefix))
                {
                    return Err(ModelDownloadError::SourceError(
                        "invalid range response".into(),
                    ));
                }
                offset
            }
            _ => {
                return Err(ModelDownloadError::SourceError(format!(
                    "model download HTTP {}",
                    response.status()
                )));
            }
        };
        let stream = response.bytes_stream().map_err(std::io::Error::other);
        Ok(ModelByteStream {
            start_offset,
            reader: Box::pin(tokio_util::io::StreamReader::new(stream)),
        })
    }
}

#[async_trait]
impl ModelByteSource for HttpsSource {
    async fn open(&self, url: &str, offset: u64) -> Result<ModelByteStream, ModelDownloadError> {
        self.open_with_timeouts(
            url,
            offset,
            HTTPS_CONNECT_TIMEOUT,
            HTTPS_READ_TIMEOUT,
            HTTPS_TOTAL_REQUEST_TIMEOUT,
        )
        .await
    }
}

impl SpeechService {
    pub fn download_snapshot(&self) -> Option<DownloadSnapshot> {
        self.download_state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .snapshot
            .clone()
    }

    pub fn model(&self, id: &str) -> Option<catalog::CatalogModel> {
        catalog::catalog()
            .ok()?
            .models
            .into_iter()
            .find(|m| m.id == id)
    }

    pub fn model_installed(&self, model: &catalog::CatalogModel) -> bool {
        self.models
            .list_installed_models()
            .iter()
            .any(|entry| entry.filename == model.filename && entry.size_bytes == model.size)
    }

    pub fn start_download(
        self: &Arc<Self>,
        id: &str,
        source: Arc<dyn ModelByteSource>,
    ) -> Result<(), &'static str> {
        let model = self.model(id).ok_or("unknown_model")?;
        if !model.compatible_with_engine(super::worker::native::ENGINE_VERSION) {
            return Err("engine_upgrade_required");
        }
        if self.is_shutting_down() {
            return Err("speech_busy");
        }
        let mut state = self
            .download_state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if state.cancel.is_some() || self.is_removing_model() {
            return Err("speech_busy");
        }
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        state.snapshot = Some(DownloadSnapshot {
            model_id: model.id.clone(),
            state: "downloading".into(),
            downloaded_bytes: 0,
            total_bytes: model.size,
            error: None,
        });
        state.cancel = Some(cancel_tx);
        drop(state);
        let service = self.clone();
        tokio::spawn(async move {
            let progress_service = service.clone();
            let progress = move |bytes, verifying| {
                let mut state = progress_service
                    .download_state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner());
                if let Some(snapshot) = state.snapshot.as_mut() {
                    snapshot.downloaded_bytes = bytes;
                    snapshot.state = if verifying {
                        "verifying"
                    } else {
                        "downloading"
                    }
                    .into();
                }
            };
            let mut shutdown = service.subscribe_shutdown();
            let entry = model.download_entry();
            let result = tokio::select! {
                result = service.models.download_with_progress(&entry, source.as_ref(), service.subscribe_shutdown(), &progress) => Some(result),
                _ = cancel_rx.changed() => None,
                _ = shutdown.changed() => None,
            };
            let result = match result {
                Some(Ok(_)) => {
                    let svc = service.clone();
                    let downloaded_model_id = model.id.clone();
                    tokio::task::spawn_blocking(move || {
                        let _io_guard = svc
                            .settings_io_lock
                            .lock()
                            .unwrap_or_else(|p| p.into_inner());
                        let current_snapshot = svc.settings();
                        if svc
                            .model(&current_snapshot.model_id)
                            .is_some_and(|m| svc.model_installed(&m))
                        {
                            return Ok(());
                        }
                        let mut selected = current_snapshot;
                        selected.model_id = downloaded_model_id;
                        selected
                            .save(svc.data_dir())
                            .map_err(|_| "Could not save model selection.")?;
                        let mut current = svc.settings.write().unwrap_or_else(|p| p.into_inner());
                        *current = selected;
                        Ok(())
                    })
                    .await
                    .unwrap_or(Err("Could not save model selection."))
                }
                Some(Err(_)) => Err("Model download failed."),
                None => Ok(()),
            };
            let mut state = service
                .download_state
                .lock()
                .unwrap_or_else(|p| p.into_inner());
            state.cancel = None;
            if let Err(error) = result {
                if let Some(snapshot) = state.snapshot.as_mut() {
                    snapshot.state = "failed".into();
                    snapshot.error = Some(error.into());
                }
            } else {
                state.snapshot = None;
            }
        });
        Ok(())
    }

    pub fn cancel_download(&self, id: &str) -> Result<(), &'static str> {
        if self.model(id).is_none() {
            return Err("unknown_model");
        }
        let state = self
            .download_state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if let Some(cancel) = &state.cancel
            && state.snapshot.as_ref().is_some_and(|s| s.model_id == id)
        {
            cancel.send_replace(true);
        }
        Ok(())
    }
}
