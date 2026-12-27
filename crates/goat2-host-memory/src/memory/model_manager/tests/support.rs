//! Mock byte sources, fake inference backends and manifest builders shared by the model manager
//! tests.

use async_trait::async_trait;

use super::*;

pub(in crate::memory::model_manager) struct MockArtifactData {
    pub(super) bytes: Vec<u8>,
    /// If set on the first open call, truncate stream after this many bytes to simulate a drop.
    pub(super) fail_after_first_open: Option<usize>,
}

pub(in crate::memory::model_manager) struct MockByteSource {
    pub(super) files: HashMap<String, MockArtifactData>,
    pub(super) open_calls: AtomicUsize,
    pub(super) requested_ranges: Mutex<Vec<(String, u64)>>,
    pub(super) forced_error: Mutex<Option<fn() -> BekkoDownloadError>>,
}

impl MockByteSource {
    pub(in crate::memory::model_manager) fn new(files: HashMap<String, MockArtifactData>) -> Self {
        Self {
            files,
            open_calls: AtomicUsize::new(0),
            requested_ranges: Mutex::new(Vec::new()),
            forced_error: Mutex::new(None),
        }
    }

    pub(super) fn failing(err_fn: fn() -> BekkoDownloadError) -> Self {
        Self {
            files: HashMap::new(),
            open_calls: AtomicUsize::new(0),
            requested_ranges: Mutex::new(Vec::new()),
            forced_error: Mutex::new(Some(err_fn)),
        }
    }

    pub(super) fn calls(&self) -> usize {
        self.open_calls.load(AtomicOrdering::SeqCst)
    }

    pub(super) fn ranges(&self) -> Vec<(String, u64)> {
        self.requested_ranges
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }
}

#[async_trait]
impl BekkoByteSource for MockByteSource {
    async fn open(
        &self,
        url: &str,
        range_start: u64,
    ) -> Result<BekkoByteStream, BekkoDownloadError> {
        let call_num = self.open_calls.fetch_add(1, AtomicOrdering::SeqCst);
        self.requested_ranges
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .push((url.to_owned(), range_start));

        if let Some(err_fn) = *self.forced_error.lock().unwrap_or_else(|p| p.into_inner()) {
            return Err(err_fn());
        }

        let Some(data) = self.files.get(url) else {
            return Err(BekkoDownloadError::HttpStatus {
                status: 404,
                url: url.to_owned(),
            });
        };

        let start = (range_start as usize).min(data.bytes.len());
        let slice = if call_num == 0
            && let Some(limit) = data.fail_after_first_open
        {
            let end = (start + limit).min(data.bytes.len());
            data.bytes[start..end].to_vec()
        } else {
            data.bytes[start..].to_vec()
        };

        Ok(BekkoByteStream {
            start_offset: start as u64,
            total_bytes: Some(data.bytes.len() as u64),
            reader: Box::pin(std::io::Cursor::new(slice)),
        })
    }
}

/// Deterministic in-process stand-in for the `ort` session: loads instantly and reports the
/// estimated Bekko RAM footprint.
#[derive(Default)]
pub(super) struct FakeInferenceBackend {
    pub(super) loaded: AtomicBool,
}

impl BekkoInferenceBackend for FakeInferenceBackend {
    fn load(&self, _model: &Path, _tokenizer: &Path) -> Result<u64, goat2_memory::MemoryError> {
        self.loaded.store(true, AtomicOrdering::SeqCst);
        Ok(BEKKO_ESTIMATED_RAM_BYTES)
    }
    fn unload(&self) {
        self.loaded.store(false, AtomicOrdering::SeqCst);
    }
    fn is_loaded(&self) -> bool {
        self.loaded.load(AtomicOrdering::SeqCst)
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, goat2_memory::MemoryError> {
        Ok(texts
            .iter()
            .map(|_| vec![0.0; goat2_memory::semantic::BEKKO_EMBEDDING_DIM])
            .collect())
    }
}

/// Fake backend whose embeddings take `delay` (a long index batch).
#[derive(Default)]
pub(super) struct SlowInferenceBackend {
    pub(super) inner: FakeInferenceBackend,
    pub(super) delay: Duration,
}

impl BekkoInferenceBackend for SlowInferenceBackend {
    fn load(&self, model: &Path, tokenizer: &Path) -> Result<u64, goat2_memory::MemoryError> {
        self.inner.load(model, tokenizer)
    }
    fn unload(&self) {
        self.inner.unload();
    }
    fn is_loaded(&self) -> bool {
        self.inner.is_loaded()
    }
    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, goat2_memory::MemoryError> {
        std::thread::sleep(self.delay); // discipline-allow: test-fixed-sleep simulated slow inference, moved unchanged from model_manager.rs
        self.inner.embed_batch(texts)
    }
}

pub(in crate::memory::model_manager) fn build_test_manifest(
    model_bytes: &[u8],
    tok_bytes: &[u8],
    notice_bytes: &[u8],
) -> BekkoModelManifest {
    BekkoModelManifest {
        model_id: BEKKO_MODEL_ID.to_owned(),
        revision: BEKKO_DEFAULT_REVISION.to_owned(),
        license: BEKKO_LICENSE.to_owned(),
        artifacts: vec![
            BekkoArtifactSpec {
                filename: "model_quantized.onnx".to_owned(),
                url: "https://example.test/bekko/model_quantized.onnx".to_owned(),
                sha256: sha256_hex(model_bytes),
                size_bytes: model_bytes.len() as u64,
            },
            BekkoArtifactSpec {
                filename: "tokenizer.json".to_owned(),
                url: "https://example.test/bekko/tokenizer.json".to_owned(),
                sha256: sha256_hex(tok_bytes),
                size_bytes: tok_bytes.len() as u64,
            },
            BekkoArtifactSpec {
                filename: "NOTICE.txt".to_owned(),
                url: "https://example.test/bekko/NOTICE.txt".to_owned(),
                sha256: sha256_hex(notice_bytes),
                size_bytes: notice_bytes.len() as u64,
            },
        ],
    }
}
