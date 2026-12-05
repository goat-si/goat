//! Model management and HTTPS transport.
use super::{ModelByteSource, ModelByteStream, ModelDownloadError, SpeechService, catalog};
use async_trait::async_trait;
use futures_util::TryStreamExt;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::watch;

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
#[async_trait]
impl ModelByteSource for HttpsSource {
    async fn open(&self, url: &str, offset: u64) -> Result<ModelByteStream, ModelDownloadError> {
        let client = reqwest::Client::builder()
            .https_only(true)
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
        if self.is_shutting_down() {
            return Err("speech_busy");
        }
        let mut state = self
            .download_state
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        if state.cancel.is_some() {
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
                    let mut current = service.settings.write().unwrap_or_else(|p| p.into_inner());
                    if !service
                        .model(&current.model_id)
                        .is_some_and(|m| service.model_installed(&m))
                    {
                        let mut selected = current.clone();
                        selected.model_id = model.id;
                        match selected.save(service.data_dir()) {
                            Ok(()) => {
                                *current = selected;
                                Ok(())
                            }
                            Err(_) => Err("Could not save model selection."),
                        }
                    } else {
                        Ok(())
                    }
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
