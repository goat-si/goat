//! Production ONNX Runtime (`ort`) + Hugging Face `tokenizers` inference backend for
//! `hotchpotch/bekko-embedding-v1-a8m` (and compatible encoder ONNX models).

use std::borrow::Cow;
#[cfg(any(feature = "semantic-onnx-dynamic", test))]
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::path::Path;
#[cfg(any(feature = "semantic-onnx-dynamic", test))]
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;
use ort::session::builder::{AutoDevicePolicy, GraphOptimizationLevel};
use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::Tensor;
use tokenizers::Tokenizer;

mod windows;

use crate::MemoryError;
use crate::semantic::{BEKKO_EMBEDDING_DIM, BekkoInferenceBackend, l2_normalize};

/// Windows per ONNX run. Each run pads to its longest window and attention grows with
/// batch x seq^2, so 16 x 512-token windows peaked at 818 MB; 4 peaks at 461 MB and indexes as fast
/// on CPU (600 chunks: 25 s vs 23 s; PERF-P0-01, docs/lanes/goat2_perf_host_memory.md).
const EMBED_MICRO_BATCH_SIZE: usize = 4;
const ONE_MIB: u64 = 1024 * 1024;
const RUNTIME_OVERHEAD_BYTES: u64 = 16 * 1024 * 1024;

#[cfg(any(feature = "semantic-onnx-dynamic", test))]
const ORT_DYLIB_FILE_NAME: &str = if cfg!(target_os = "windows") {
    "onnxruntime.dll"
} else if cfg!(target_os = "macos") {
    "libonnxruntime.dylib"
} else {
    "libonnxruntime.so"
};

/// Resolves the ONNX Runtime shared library path for `ort/load-dynamic`:
/// 1. Non-empty `ORT_DYLIB_PATH` override,
/// 2. Bundled library beside `current_exe`,
/// 3. Bare platform library filename for OS dynamic-loader search paths.
#[cfg(any(feature = "semantic-onnx-dynamic", test))]
pub(crate) fn resolve_dynamic_ort_dylib_path(
    env_override: Option<OsString>,
    current_exe: Option<&Path>,
) -> PathBuf {
    if let Some(override_path) = env_override.filter(|v| !v.is_empty()) {
        return PathBuf::from(override_path);
    }
    if let Some(dir) = current_exe.and_then(Path::parent)
        && !dir.as_os_str().is_empty()
    {
        let candidate = dir.join(ORT_DYLIB_FILE_NAME);
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from(ORT_DYLIB_FILE_NAME)
}

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

fn ort_environment() -> Result<&'static Environment, MemoryError> {
    let result = ORT_ENV.get_or_init(|| {
        #[cfg(feature = "semantic-onnx-dynamic")]
        {
            let dylib_path = resolve_dynamic_ort_dylib_path(
                std::env::var_os("ORT_DYLIB_PATH"),
                std::env::current_exe().ok().as_deref(),
            );
            ort::init_from(&dylib_path)
                .map_err(|err| {
                    format!(
                        "failed to load ONNX Runtime library `{}`: {err}",
                        dylib_path.display()
                    )
                })?
                .with_name("goat2-bekko")
                .build()
                .map_err(|err| format!("failed to initialize ONNX Runtime environment: {err}"))
        }
        #[cfg(not(feature = "semantic-onnx-dynamic"))]
        {
            ort::init()
                .with_name("goat2-bekko")
                .build()
                .map_err(|err| format!("failed to initialize ONNX Runtime environment: {err}"))
        }
    });
    result
        .as_ref()
        .map_err(|msg| MemoryError::IndexUnavailable(msg.clone()))
}

struct LoadedOrtSession {
    session: Session,
    tokenizer: Tokenizer,
    pad_id: u32,
    pad_type_id: u32,
    input_ids_name: String,
    attention_mask_name: Option<String>,
    token_type_ids_name: Option<String>,
    output_name: String,
    ram_bytes: u64,
}

/// ONNX Runtime (`ort`) + `tokenizers` implementation of [`BekkoInferenceBackend`].
pub struct OrtBekkoInferenceBackend {
    session: Mutex<Option<LoadedOrtSession>>,
}

impl Default for OrtBekkoInferenceBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for OrtBekkoInferenceBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let (loaded, ram_bytes, output_name) = match guard.as_ref() {
            Some(s) => (true, s.ram_bytes, Some(s.output_name.as_str())),
            None => (false, 0, None),
        };
        f.debug_struct("OrtBekkoInferenceBackend")
            .field("loaded", &loaded)
            .field("ram_bytes", &ram_bytes)
            .field("output_name", &output_name)
            .finish()
    }
}

impl OrtBekkoInferenceBackend {
    /// Creates an unloaded ONNX Runtime inference backend.
    pub fn new() -> Self {
        Self {
            session: Mutex::new(None),
        }
    }
}

fn validate_regular_non_symlink(path: &Path) -> Result<u64, MemoryError> {
    let meta = fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Err(MemoryError::SymlinkRefused {
            path: path.display().to_string(),
        });
    }
    if !meta.is_file() {
        return Err(MemoryError::InvalidPath {
            path: path.display().to_string(),
            reason: "expected a regular file".to_owned(),
        });
    }
    Ok(meta.len())
}

fn select_output_name(session: &Session) -> Result<String, MemoryError> {
    let outputs = session.outputs();
    if outputs.is_empty() {
        return Err(MemoryError::IndexUnavailable(
            "bekko ONNX model defines no outputs".to_owned(),
        ));
    }
    for preferred in ["sentence_embedding", "last_hidden_state", "pooler_output"] {
        if outputs.iter().any(|o| o.name() == preferred) {
            return Ok(preferred.to_owned());
        }
    }
    Ok(outputs[0].name().to_owned())
}

fn detect_input_names(
    session: &Session,
) -> Result<(String, Option<String>, Option<String>), MemoryError> {
    let inputs = session.inputs();
    if inputs.is_empty() {
        return Err(MemoryError::IndexUnavailable(
            "bekko ONNX model defines no inputs".to_owned(),
        ));
    }
    let has_name = |target: &str| inputs.iter().any(|i| i.name() == target);

    let input_ids_name = if has_name("input_ids") {
        "input_ids".to_owned()
    } else {
        let names: Vec<&str> = inputs.iter().map(|i| i.name()).collect();
        return Err(MemoryError::IndexUnavailable(format!(
            "bekko ONNX model is missing required `input_ids` input (found: {names:?})"
        )));
    };
    let attention_mask_name = has_name("attention_mask").then(|| "attention_mask".to_owned());
    let token_type_ids_name = has_name("token_type_ids").then(|| "token_type_ids".to_owned());
    Ok((input_ids_name, attention_mask_name, token_type_ids_name))
}

fn configure_tokenizer(tokenizer_path: &Path) -> Result<(Tokenizer, u32, u32), MemoryError> {
    let mut tokenizer = Tokenizer::from_file(tokenizer_path).map_err(|err| {
        MemoryError::IndexUnavailable(format!(
            "failed to load bekko tokenizer `{}`: {err}",
            tokenizer_path.display()
        ))
    })?;

    let (pad_id, pad_type_id) = tokenizer
        .get_padding()
        .map(|p| (p.pad_id, p.pad_type_id))
        .unwrap_or_else(|| {
            (
                tokenizer
                    .token_to_id("[PAD]")
                    .or_else(|| tokenizer.token_to_id("<pad>"))
                    .unwrap_or(0),
                0,
            )
        });
    tokenizer.with_truncation(None).map_err(|err| {
        MemoryError::IndexUnavailable(format!(
            "failed to disable bekko tokenizer truncation: {err}"
        ))
    })?;
    tokenizer.with_padding(None);

    Ok((tokenizer, pad_id, pad_type_id))
}

impl BekkoInferenceBackend for OrtBekkoInferenceBackend {
    fn execution_provider(&self) -> Option<&str> {
        Some("CPU")
    }

    fn load(&self, model_path: &Path, tokenizer_path: &Path) -> Result<u64, MemoryError> {
        let model_len = validate_regular_non_symlink(model_path)?;
        let tokenizer_len = validate_regular_non_symlink(tokenizer_path)?;

        let (tokenizer, pad_id, pad_type_id) = configure_tokenizer(tokenizer_path)?;
        let env = ort_environment()?;
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));

        let session = Session::builder(env)
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to create ONNX Runtime session builder: {err}"
                ))
            })?
            .with_auto_device(AutoDevicePolicy::PreferCPU)
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to configure ONNX Runtime CPU device policy: {err}"
                ))
            })?
            .with_optimization_level(GraphOptimizationLevel::Level3)
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to configure ONNX Runtime optimization level: {err}"
                ))
            })?
            .with_intra_threads(threads)
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to configure ONNX Runtime intra-op threads: {err}"
                ))
            })?
            // No CPU memory arena: ONNX Runtime's arena keeps its high-water mark until the
            // session is dropped (+354 MB after indexing 600 chunks); without it each run frees
            // its tensors (PERF-P0-01).
            .with_execution_providers([ort::ep::CPU::default().with_arena_allocator(false).build()])
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to disable the ONNX Runtime CPU memory arena: {err}"
                ))
            })?
            .commit_from_file(model_path)
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to load bekko ONNX model `{}`: {err}",
                    model_path.display()
                ))
            })?;

        let (input_ids_name, attention_mask_name, token_type_ids_name) =
            detect_input_names(&session)?;
        let output_name = select_output_name(&session)?;

        let file_bytes = model_len.saturating_add(tokenizer_len).max(1);
        let ram_bytes = if model_len > ONE_MIB {
            file_bytes.saturating_add(RUNTIME_OVERHEAD_BYTES)
        } else {
            file_bytes
        };

        let loaded = LoadedOrtSession {
            session,
            tokenizer,
            pad_id,
            pad_type_id,
            input_ids_name,
            attention_mask_name,
            token_type_ids_name,
            output_name,
            ram_bytes,
        };

        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(loaded);
        Ok(ram_bytes)
    }

    fn unload(&self) {
        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        *guard = None;
    }

    fn is_loaded(&self) -> bool {
        let guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        guard.is_some()
    }

    fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>, MemoryError> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        let mut guard = self.session.lock().unwrap_or_else(|e| e.into_inner());
        let Some(loaded) = guard.as_mut() else {
            return Err(MemoryError::IndexUnavailable(
                "bekko ONNX session is not loaded".to_owned(),
            ));
        };

        let mut all_embeddings = Vec::with_capacity(texts.len());

        for chunk in texts.chunks(EMBED_MICRO_BATCH_SIZE) {
            let mut window_batch = Vec::new();
            for (input_idx, text) in chunk.iter().enumerate() {
                let encoding = loaded
                    .tokenizer
                    .encode(text.as_str(), true)
                    .map_err(|err| {
                        MemoryError::IndexUnavailable(format!("bekko tokenization failed: {err}"))
                    })?;
                window_batch.extend(windows::split(&encoding, input_idx)?);
            }
            let mut combined = windows::Accumulator::new(chunk.len());
            for encodings in window_batch.chunks(EMBED_MICRO_BATCH_SIZE) {
                let batch_len = encodings.len();
                let seq_len = encodings.iter().map(|enc| enc.ids.len()).max().unwrap_or(0);
                if seq_len == 0 {
                    return Err(MemoryError::IndexUnavailable(
                        "bekko tokenizer produced zero tokens for input batch".to_owned(),
                    ));
                }

                let total_tokens = batch_len.checked_mul(seq_len).ok_or_else(|| {
                    MemoryError::IndexUnavailable("bekko token batch size overflow".to_owned())
                })?;
                let mut input_ids = vec![i64::from(loaded.pad_id); total_tokens];
                let mut attention_mask = vec![0i64; total_tokens];
                let mut token_type_ids = loaded
                    .token_type_ids_name
                    .as_ref()
                    .map(|_| vec![i64::from(loaded.pad_type_id); total_tokens]);

                for (row_idx, enc) in encodings.iter().enumerate() {
                    let row_offset = row_idx * seq_len;
                    let ids = &enc.ids;
                    let mask = &enc.mask;
                    let type_ids = &enc.type_ids;
                    for col_idx in 0..ids.len().min(seq_len) {
                        input_ids[row_offset + col_idx] = i64::from(ids[col_idx]);
                        attention_mask[row_offset + col_idx] =
                            i64::from(mask.get(col_idx).copied().unwrap_or(1));
                        if let Some(ref mut tt) = token_type_ids {
                            tt[row_offset + col_idx] =
                                i64::from(type_ids.get(col_idx).copied().unwrap_or(0));
                        }
                    }
                }

                let input_ids_tensor = Tensor::from_array(([batch_len, seq_len], input_ids))
                    .map_err(|err| {
                        MemoryError::IndexUnavailable(format!(
                            "failed to build `input_ids` tensor: {err}"
                        ))
                    })?;

                let mut inputs: Vec<(Cow<'_, str>, SessionInputValue<'_>)> = Vec::with_capacity(3);
                inputs.push((
                    Cow::Borrowed(loaded.input_ids_name.as_str()),
                    input_ids_tensor.into(),
                ));

                if let Some(ref mask_name) = loaded.attention_mask_name {
                    let mask_tensor =
                        Tensor::from_array(([batch_len, seq_len], attention_mask.clone()))
                            .map_err(|err| {
                                MemoryError::IndexUnavailable(format!(
                                    "failed to build `attention_mask` tensor: {err}"
                                ))
                            })?;
                    inputs.push((Cow::Borrowed(mask_name.as_str()), mask_tensor.into()));
                }

                if let (Some(type_name), Some(type_ids_vec)) =
                    (loaded.token_type_ids_name.as_ref(), token_type_ids)
                {
                    let type_tensor = Tensor::from_array(([batch_len, seq_len], type_ids_vec))
                        .map_err(|err| {
                            MemoryError::IndexUnavailable(format!(
                                "failed to build `token_type_ids` tensor: {err}"
                            ))
                        })?;
                    inputs.push((Cow::Borrowed(type_name.as_str()), type_tensor.into()));
                }

                let outputs = loaded
                    .session
                    .run(SessionInputs::<0>::ValueMap(inputs))
                    .map_err(|err| {
                        MemoryError::IndexUnavailable(format!("bekko ONNX inference failed: {err}"))
                    })?;

                let output_val = outputs.get(&loaded.output_name).ok_or_else(|| {
                    MemoryError::IndexUnavailable(format!(
                        "bekko ONNX output `{}` missing from session results",
                        loaded.output_name
                    ))
                })?;

                let (shape, data) = output_val.try_extract_tensor::<f32>().map_err(|err| {
                    MemoryError::IndexUnavailable(format!(
                        "failed to extract float32 tensor from bekko output `{}`: {err}",
                        loaded.output_name
                    ))
                })?;

                let dims: &[i64] = shape;
                match dims {
                    [b_i64, s_i64, h_i64]
                        if usize::try_from(*b_i64).ok() == Some(batch_len)
                            && usize::try_from(*s_i64).ok() == Some(seq_len)
                            && usize::try_from(*h_i64).ok() == Some(BEKKO_EMBEDDING_DIM) =>
                    {
                        let hidden = BEKKO_EMBEDDING_DIM;
                        let required = batch_len
                            .checked_mul(seq_len)
                            .and_then(|n| n.checked_mul(hidden))
                            .ok_or_else(|| {
                                MemoryError::IndexUnavailable(
                                    "bekko 3D output tensor size overflow".to_owned(),
                                )
                            })?;
                        if data.len() < required {
                            return Err(MemoryError::IndexUnavailable(format!(
                                "bekko 3D output tensor truncated: got {} floats, expected {required}",
                                data.len()
                            )));
                        }

                        for (item_idx, encoding) in encodings.iter().enumerate() {
                            let mut pooled = vec![0.0f32; BEKKO_EMBEDDING_DIM];
                            let mut mask_sum = 0.0f32;
                            for tok_idx in 0..seq_len {
                                let weight = attention_mask[item_idx * seq_len + tok_idx] as f32;
                                if weight <= 0.0 {
                                    continue;
                                }
                                mask_sum += weight;
                                let base = (item_idx * seq_len + tok_idx) * hidden;
                                for (d, slot) in pooled.iter_mut().enumerate() {
                                    *slot += data[base + d] * weight;
                                }
                            }
                            let denom = mask_sum.max(1.0);
                            for slot in &mut pooled {
                                *slot /= denom;
                            }
                            l2_normalize(&mut pooled);
                            combined.add(encoding, &pooled);
                        }
                    }
                    [b_i64, h_i64]
                        if usize::try_from(*b_i64).ok() == Some(batch_len)
                            && usize::try_from(*h_i64).ok().is_some_and(|h| {
                                h == BEKKO_EMBEDDING_DIM
                                    || (loaded.output_name == "sentence_embedding"
                                        && h >= BEKKO_EMBEDDING_DIM)
                            }) =>
                    {
                        let hidden = *h_i64 as usize;
                        let required = batch_len.checked_mul(hidden).ok_or_else(|| {
                            MemoryError::IndexUnavailable(
                                "bekko 2D output tensor size overflow".to_owned(),
                            )
                        })?;
                        if data.len() < required {
                            return Err(MemoryError::IndexUnavailable(format!(
                                "bekko 2D output tensor truncated: got {} floats, expected {required}",
                                data.len()
                            )));
                        }

                        for (item_idx, encoding) in encodings.iter().enumerate() {
                            let base = item_idx * hidden;
                            let mut vec = data[base..base + BEKKO_EMBEDDING_DIM].to_vec();
                            l2_normalize(&mut vec);
                            combined.add(encoding, &vec);
                        }
                    }
                    _ => {
                        return Err(MemoryError::IndexUnavailable(format!(
                            "unexpected bekko ONNX output `{}` shape {:?} (expected [{batch_len}, {seq_len}, {BEKKO_EMBEDDING_DIM}] or [{batch_len}, {BEKKO_EMBEDDING_DIM}])",
                            loaded.output_name, dims
                        )));
                    }
                }
            }
            all_embeddings.extend(combined.finish());
        }

        Ok(all_embeddings)
    }
}

#[cfg(test)]
mod tests;
