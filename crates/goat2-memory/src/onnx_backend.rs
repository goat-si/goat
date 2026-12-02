//! Production ONNX Runtime (`ort`) + Hugging Face `tokenizers` inference backend for
//! `hotchpotch/bekko-embedding-v1-a8m` (and compatible encoder ONNX models).

use std::borrow::Cow;
use std::fmt;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;
use ort::session::builder::GraphOptimizationLevel;
use ort::session::{Session, SessionInputValue, SessionInputs};
use ort::value::Tensor;
use tokenizers::{
    PaddingDirection, PaddingParams, PaddingStrategy, Tokenizer, TruncationDirection,
    TruncationParams, TruncationStrategy,
};

use crate::MemoryError;
use crate::semantic::{BEKKO_EMBEDDING_DIM, BekkoInferenceBackend, l2_normalize};

const BEKKO_MAX_SEQUENCE_LENGTH: usize = 512;
const EMBED_MICRO_BATCH_SIZE: usize = 16;
const ONE_MIB: u64 = 1024 * 1024;
const RUNTIME_OVERHEAD_BYTES: u64 = 16 * 1024 * 1024;

static ORT_ENV: OnceLock<Result<Environment, String>> = OnceLock::new();

fn ort_environment() -> Result<&'static Environment, MemoryError> {
    let result = ORT_ENV.get_or_init(|| {
        ort::init()
            .with_name("goat2-bekko")
            .build()
            .map_err(|err| format!("failed to initialize ONNX Runtime environment: {err}"))
    });
    result
        .as_ref()
        .map_err(|msg| MemoryError::IndexUnavailable(msg.clone()))
}

struct LoadedOrtSession {
    session: Session,
    tokenizer: Tokenizer,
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

fn configure_tokenizer(tokenizer_path: &Path) -> Result<Tokenizer, MemoryError> {
    let mut tokenizer = Tokenizer::from_file(tokenizer_path).map_err(|err| {
        MemoryError::IndexUnavailable(format!(
            "failed to load bekko tokenizer `{}`: {err}",
            tokenizer_path.display()
        ))
    })?;

    tokenizer
        .with_truncation(Some(TruncationParams {
            max_length: BEKKO_MAX_SEQUENCE_LENGTH,
            strategy: TruncationStrategy::LongestFirst,
            stride: 0,
            direction: TruncationDirection::Right,
        }))
        .map_err(|err| {
            MemoryError::IndexUnavailable(format!(
                "failed to configure bekko tokenizer truncation: {err}"
            ))
        })?;

    let (pad_id, pad_token, pad_type_id) = if let Some(existing) = tokenizer.get_padding() {
        (
            existing.pad_id,
            existing.pad_token.clone(),
            existing.pad_type_id,
        )
    } else if let Some(id) = tokenizer.token_to_id("[PAD]") {
        (id, "[PAD]".to_owned(), 0)
    } else if let Some(id) = tokenizer.token_to_id("<pad>") {
        (id, "<pad>".to_owned(), 0)
    } else {
        (0, "[PAD]".to_owned(), 0)
    };

    tokenizer.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::BatchLongest,
        direction: PaddingDirection::Right,
        pad_to_multiple_of: None,
        pad_id,
        pad_type_id,
        pad_token,
    }));

    Ok(tokenizer)
}

impl BekkoInferenceBackend for OrtBekkoInferenceBackend {
    fn load(&self, model_path: &Path, tokenizer_path: &Path) -> Result<u64, MemoryError> {
        let model_len = validate_regular_non_symlink(model_path)?;
        let tokenizer_len = validate_regular_non_symlink(tokenizer_path)?;

        let tokenizer = configure_tokenizer(tokenizer_path)?;
        let env = ort_environment()?;
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4));

        let session = Session::builder(env)
            .map_err(|err| {
                MemoryError::IndexUnavailable(format!(
                    "failed to create ONNX Runtime session builder: {err}"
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
            let batch_refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
            let encodings = loaded
                .tokenizer
                .encode_batch(batch_refs, true)
                .map_err(|err| {
                    MemoryError::IndexUnavailable(format!("bekko tokenization failed: {err}"))
                })?;

            let batch_len = encodings.len();
            let seq_len = encodings
                .iter()
                .map(|enc| enc.get_ids().len())
                .max()
                .unwrap_or(0);

            if seq_len == 0 {
                return Err(MemoryError::IndexUnavailable(
                    "bekko tokenizer produced zero tokens for input batch".to_owned(),
                ));
            }

            let total_tokens = batch_len.checked_mul(seq_len).ok_or_else(|| {
                MemoryError::IndexUnavailable("bekko token batch size overflow".to_owned())
            })?;
            let mut input_ids = vec![0i64; total_tokens];
            let mut attention_mask = vec![0i64; total_tokens];
            let mut token_type_ids = loaded
                .token_type_ids_name
                .as_ref()
                .map(|_| vec![0i64; total_tokens]);

            for (row_idx, enc) in encodings.iter().enumerate() {
                let row_offset = row_idx * seq_len;
                let ids = enc.get_ids();
                let mask = enc.get_attention_mask();
                let type_ids = enc.get_type_ids();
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

            let input_ids_tensor =
                Tensor::from_array(([batch_len, seq_len], input_ids)).map_err(|err| {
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
                    Tensor::from_array(([batch_len, seq_len], attention_mask.clone())).map_err(
                        |err| {
                            MemoryError::IndexUnavailable(format!(
                                "failed to build `attention_mask` tensor: {err}"
                            ))
                        },
                    )?;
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

                    for item_idx in 0..batch_len {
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
                        all_embeddings.push(pooled);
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

                    for item_idx in 0..batch_len {
                        let base = item_idx * hidden;
                        let mut vec = data[base..base + BEKKO_EMBEDDING_DIM].to_vec();
                        l2_normalize(&mut vec);
                        all_embeddings.push(vec);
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

        Ok(all_embeddings)
    }
}

#[cfg(test)]
mod tests {
    use goat2_contracts::MemorySemanticState;

    use super::*;
    use crate::semantic::{BekkoOnnxConfig, BekkoOnnxEmbedder, Embedder};

    // --- Minimal pure-Rust ONNX ModelProto protobuf encoder for offline unit tests ---

    const ONNX_TENSOR_FLOAT: i64 = 1;
    const ONNX_TENSOR_INT64: i64 = 7;
    const ONNX_ATTR_INT: i64 = 2;

    fn pb_varint(buf: &mut Vec<u8>, mut val: u64) {
        loop {
            let mut byte = (val & 0x7f) as u8;
            val >>= 7;
            if val != 0 {
                byte |= 0x80;
            }
            buf.push(byte);
            if val == 0 {
                break;
            }
        }
    }

    fn pb_tag(buf: &mut Vec<u8>, field: u32, wire_type: u32) {
        pb_varint(buf, u64::from((field << 3) | wire_type));
    }

    fn pb_int64(buf: &mut Vec<u8>, field: u32, val: i64) {
        pb_tag(buf, field, 0);
        pb_varint(buf, val as u64);
    }

    fn pb_bytes(buf: &mut Vec<u8>, field: u32, data: &[u8]) {
        pb_tag(buf, field, 2);
        pb_varint(buf, data.len() as u64);
        buf.extend_from_slice(data);
    }

    fn pb_string(buf: &mut Vec<u8>, field: u32, s: &str) {
        pb_bytes(buf, field, s.as_bytes());
    }

    enum DimSpec<'a> {
        Fixed(i64),
        Param(&'a str),
    }

    fn encode_value_info(name: &str, elem_type: i64, dims: &[DimSpec<'_>]) -> Vec<u8> {
        let mut shape = Vec::new();
        for dim in dims {
            let mut dim_msg = Vec::new();
            match dim {
                DimSpec::Fixed(v) => pb_int64(&mut dim_msg, 1, *v),
                DimSpec::Param(p) => pb_string(&mut dim_msg, 2, p),
            }
            pb_bytes(&mut shape, 1, &dim_msg);
        }

        let mut tensor_type = Vec::new();
        pb_int64(&mut tensor_type, 1, elem_type);
        pb_bytes(&mut tensor_type, 2, &shape);

        let mut type_proto = Vec::new();
        pb_bytes(&mut type_proto, 1, &tensor_type);

        let mut value_info = Vec::new();
        pb_string(&mut value_info, 1, name);
        pb_bytes(&mut value_info, 2, &type_proto);
        value_info
    }

    fn encode_f32_initializer(name: &str, dims: &[i64], values: &[f32]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(values.len() * 4);
        for &v in values {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        let mut t = Vec::new();
        for &d in dims {
            pb_int64(&mut t, 1, d);
        }
        pb_int64(&mut t, 2, ONNX_TENSOR_FLOAT);
        pb_string(&mut t, 8, name);
        pb_bytes(&mut t, 9, &raw);
        t
    }

    fn encode_i64_initializer(name: &str, dims: &[i64], values: &[i64]) -> Vec<u8> {
        let mut raw = Vec::with_capacity(values.len() * 8);
        for &v in values {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        let mut t = Vec::new();
        for &d in dims {
            pb_int64(&mut t, 1, d);
        }
        pb_int64(&mut t, 2, ONNX_TENSOR_INT64);
        pb_string(&mut t, 8, name);
        pb_bytes(&mut t, 9, &raw);
        t
    }

    fn encode_int_attr(name: &str, value: i64) -> Vec<u8> {
        let mut a = Vec::new();
        pb_string(&mut a, 1, name);
        pb_int64(&mut a, 3, value);
        pb_int64(&mut a, 20, ONNX_ATTR_INT);
        a
    }

    fn encode_node(
        name: &str,
        op_type: &str,
        inputs: &[&str],
        outputs: &[&str],
        attrs: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut n = Vec::new();
        for &inp in inputs {
            pb_string(&mut n, 1, inp);
        }
        for &out in outputs {
            pb_string(&mut n, 2, out);
        }
        pb_string(&mut n, 3, name);
        pb_string(&mut n, 4, op_type);
        for attr in attrs {
            pb_bytes(&mut n, 5, attr);
        }
        n
    }

    fn wrap_model(graph_bytes: &[u8]) -> Vec<u8> {
        let mut opset = Vec::new();
        pb_int64(&mut opset, 2, 13);

        let mut model = Vec::new();
        pb_int64(&mut model, 1, 8);
        pb_string(&mut model, 2, "goat2-memory-test");
        pb_bytes(&mut model, 7, graph_bytes);
        pb_bytes(&mut model, 8, &opset);
        model
    }

    fn test_weights_and_bias() -> (Vec<f32>, Vec<f32>) {
        // Linearly independent weights and biases across 384 dimensions so distinct token IDs
        // map to distinct directions even after L2 normalization.
        let weights: Vec<f32> = (0..BEKKO_EMBEDDING_DIM)
            .map(|d| ((d % 7) as f32 - 3.0) * 0.25 + 0.1)
            .collect();
        let bias: Vec<f32> = (0..BEKKO_EMBEDDING_DIM)
            .map(|d| ((d % 11) as f32 - 5.0) * 0.35 + 0.2)
            .collect();
        (weights, bias)
    }

    /// Builds a valid ONNX opset-13 model:
    /// inputs:  `input_ids: int64[batch, seq]`, `attention_mask: int64[batch, seq]`
    /// output:  `last_hidden_state: float32[batch, seq, 384]`
    /// formula: `(unsqueeze(cast(input_ids), -1) * W + B) * unsqueeze(cast(attention_mask), -1)`
    fn build_test_onnx_3d_model() -> Vec<u8> {
        let (weights, bias) = test_weights_and_bias();
        let cast_to_float = encode_int_attr("to", ONNX_TENSOR_FLOAT);

        let nodes = vec![
            encode_node(
                "cast_ids",
                "Cast",
                &["input_ids"],
                &["ids_f32"],
                std::slice::from_ref(&cast_to_float),
            ),
            encode_node(
                "unsq_ids",
                "Unsqueeze",
                &["ids_f32", "axis2"],
                &["ids_3d"],
                &[],
            ),
            encode_node("mul_w", "Mul", &["ids_3d", "W"], &["scaled"], &[]),
            encode_node("add_b", "Add", &["scaled", "B"], &["shifted"], &[]),
            encode_node(
                "cast_mask",
                "Cast",
                &["attention_mask"],
                &["mask_f32"],
                std::slice::from_ref(&cast_to_float),
            ),
            encode_node(
                "unsq_mask",
                "Unsqueeze",
                &["mask_f32", "axis2"],
                &["mask_3d"],
                &[],
            ),
            encode_node(
                "apply_mask",
                "Mul",
                &["shifted", "mask_3d"],
                &["last_hidden_state"],
                &[],
            ),
        ];

        let inits = vec![
            encode_i64_initializer("axis2", &[1], &[2]),
            encode_f32_initializer("W", &[1, 1, BEKKO_EMBEDDING_DIM as i64], &weights),
            encode_f32_initializer("B", &[1, 1, BEKKO_EMBEDDING_DIM as i64], &bias),
        ];

        let inputs = vec![
            encode_value_info(
                "input_ids",
                ONNX_TENSOR_INT64,
                &[DimSpec::Param("batch"), DimSpec::Param("seq")],
            ),
            encode_value_info(
                "attention_mask",
                ONNX_TENSOR_INT64,
                &[DimSpec::Param("batch"), DimSpec::Param("seq")],
            ),
        ];
        let outputs = vec![encode_value_info(
            "last_hidden_state",
            ONNX_TENSOR_FLOAT,
            &[
                DimSpec::Param("batch"),
                DimSpec::Param("seq"),
                DimSpec::Fixed(BEKKO_EMBEDDING_DIM as i64),
            ],
        )];

        let mut graph = Vec::new();
        for node in &nodes {
            pb_bytes(&mut graph, 1, node);
        }
        pb_string(&mut graph, 2, "bekko_test_3d");
        for init in &inits {
            pb_bytes(&mut graph, 5, init);
        }
        for inp in &inputs {
            pb_bytes(&mut graph, 11, inp);
        }
        for out in &outputs {
            pb_bytes(&mut graph, 12, out);
        }
        wrap_model(&graph)
    }

    /// Builds a valid ONNX opset-13 model with pre-pooled 2D output:
    /// inputs:  `input_ids: int64[batch, seq]`, `attention_mask: int64[batch, seq]`
    /// output:  `sentence_embedding: float32[batch, 384]`
    fn build_test_onnx_2d_model() -> Vec<u8> {
        let (weights, bias) = test_weights_and_bias();
        let cast_to_float = encode_int_attr("to", ONNX_TENSOR_FLOAT);
        let keepdims = encode_int_attr("keepdims", 1);

        let nodes = vec![
            encode_node(
                "cast_ids",
                "Cast",
                &["input_ids"],
                &["ids_f32"],
                std::slice::from_ref(&cast_to_float),
            ),
            encode_node(
                "cast_mask",
                "Cast",
                &["attention_mask"],
                &["mask_f32"],
                std::slice::from_ref(&cast_to_float),
            ),
            encode_node(
                "mask_ids",
                "Mul",
                &["ids_f32", "mask_f32"],
                &["masked"],
                &[],
            ),
            encode_node(
                "sum_seq",
                "ReduceSum",
                &["masked", "axis1"],
                &["summed"],
                std::slice::from_ref(&keepdims),
            ),
            encode_node("mul_w", "Mul", &["summed", "W2d"], &["scaled"], &[]),
            encode_node(
                "add_b",
                "Add",
                &["scaled", "B2d"],
                &["sentence_embedding"],
                &[],
            ),
        ];

        let inits = vec![
            encode_i64_initializer("axis1", &[1], &[1]),
            encode_f32_initializer("W2d", &[1, BEKKO_EMBEDDING_DIM as i64], &weights),
            encode_f32_initializer("B2d", &[1, BEKKO_EMBEDDING_DIM as i64], &bias),
        ];

        let inputs = vec![
            encode_value_info(
                "input_ids",
                ONNX_TENSOR_INT64,
                &[DimSpec::Param("batch"), DimSpec::Param("seq")],
            ),
            encode_value_info(
                "attention_mask",
                ONNX_TENSOR_INT64,
                &[DimSpec::Param("batch"), DimSpec::Param("seq")],
            ),
        ];
        let outputs = vec![encode_value_info(
            "sentence_embedding",
            ONNX_TENSOR_FLOAT,
            &[
                DimSpec::Param("batch"),
                DimSpec::Fixed(BEKKO_EMBEDDING_DIM as i64),
            ],
        )];

        let mut graph = Vec::new();
        for node in &nodes {
            pb_bytes(&mut graph, 1, node);
        }
        pb_string(&mut graph, 2, "bekko_test_2d");
        for init in &inits {
            pb_bytes(&mut graph, 5, init);
        }
        for inp in &inputs {
            pb_bytes(&mut graph, 11, inp);
        }
        for out in &outputs {
            pb_bytes(&mut graph, 12, out);
        }
        wrap_model(&graph)
    }

    fn minimal_wordlevel_tokenizer_json() -> &'static str {
        r#"{
  "version": "1.0",
  "truncation": null,
  "padding": null,
  "added_tokens": [
    {"id": 0, "content": "[PAD]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true},
    {"id": 1, "content": "[UNK]", "single_word": false, "lstrip": false, "rstrip": false, "normalized": false, "special": true}
  ],
  "normalizer": {
    "type": "Lowercase"
  },
  "pre_tokenizer": {
    "type": "Whitespace"
  },
  "post_processor": null,
  "decoder": null,
  "model": {
    "type": "WordLevel",
    "vocab": {
      "[PAD]": 0,
      "[UNK]": 1,
      "rust": 2,
      "memory": 3,
      "korean": 4,
      "search": 5,
      "local": 6,
      "semantic": 7
    },
    "unk_token": "[UNK]"
  }
}"#
    }

    fn l2_norm(v: &[f32]) -> f32 {
        v.iter().map(|&x| x * x).sum::<f32>().sqrt()
    }

    fn cosine(a: &[f32], b: &[f32]) -> f32 {
        a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
    }

    #[test]
    fn ort_backend_load_embed_and_unload_3d_hidden_state() {
        let dir = tempfile::tempdir().unwrap();
        let model_path = dir.path().join("model_quantized.onnx");
        let tokenizer_path = dir.path().join("tokenizer.json");
        fs::write(&model_path, build_test_onnx_3d_model()).unwrap();
        fs::write(&tokenizer_path, minimal_wordlevel_tokenizer_json()).unwrap();

        let backend = OrtBekkoInferenceBackend::new();
        assert!(!backend.is_loaded());
        assert!(backend.embed_batch(&[]).unwrap().is_empty());
        assert!(matches!(
            backend.embed_batch(&["rust memory".to_owned()]),
            Err(MemoryError::IndexUnavailable(_))
        ));

        let ram_bytes = backend.load(&model_path, &tokenizer_path).unwrap();
        assert!(backend.is_loaded());
        assert!(ram_bytes > 0);

        // Varying token lengths exercise BatchLongest padding + masked mean pooling.
        let inputs = vec![
            "rust memory".to_owned(),
            "korean search".to_owned(),
            "local".to_owned(),
        ];
        let vecs = backend.embed_batch(&inputs).unwrap();
        assert_eq!(vecs.len(), 3);
        for vec in &vecs {
            assert_eq!(vec.len(), BEKKO_EMBEDDING_DIM);
            assert!(
                (l2_norm(vec) - 1.0).abs() < 1e-4,
                "expected unit-norm vector, got norm {}",
                l2_norm(vec)
            );
        }
        assert!(
            cosine(&vecs[0], &vecs[1]) < 0.999,
            "distinct inputs must produce distinct embeddings"
        );
        assert!(
            cosine(&vecs[0], &vecs[2]) < 0.999,
            "padded shorter sequence must remain distinct"
        );

        // Micro-batching (> 16 texts) returns exact count and deterministic vectors.
        let many: Vec<String> = (0..20)
            .map(|i| {
                if i % 2 == 0 {
                    "rust memory".to_owned()
                } else {
                    "korean search".to_owned()
                }
            })
            .collect();
        let many_vecs = backend.embed_batch(&many).unwrap();
        assert_eq!(many_vecs.len(), 20);
        assert!((cosine(&many_vecs[0], &vecs[0]) - 1.0).abs() < 1e-4);
        assert!((cosine(&many_vecs[1], &vecs[1]) - 1.0).abs() < 1e-4);

        backend.unload();
        assert!(!backend.is_loaded());
        assert!(matches!(
            backend.embed_batch(&["rust memory".to_owned()]),
            Err(MemoryError::IndexUnavailable(_))
        ));
    }

    #[test]
    fn bekko_onnx_embedder_with_default_backend_lifecycle() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(
            dir.path().join("model_quantized.onnx"),
            build_test_onnx_3d_model(),
        )
        .unwrap();
        fs::write(
            dir.path().join("tokenizer.json"),
            minimal_wordlevel_tokenizer_json(),
        )
        .unwrap();

        let mut embedder =
            BekkoOnnxEmbedder::with_default_backend(BekkoOnnxConfig::new(dir.path()));
        assert!(!embedder.is_ready());
        assert_eq!(
            embedder.semantic_state(),
            MemorySemanticState::ReadyUnloaded
        );
        assert_eq!(embedder.ram_bytes(), 0);

        embedder.prewarm().unwrap();
        assert!(embedder.is_ready());
        assert_eq!(embedder.semantic_state(), MemorySemanticState::ReadyWarm);
        assert!(embedder.ram_bytes() > 0);

        let vecs = embedder
            .embed(&["rust memory".to_owned(), "korean search".to_owned()])
            .unwrap();
        assert_eq!(vecs.len(), 2);
        assert_eq!(vecs[0].len(), BEKKO_EMBEDDING_DIM);
        assert_eq!(vecs[1].len(), BEKKO_EMBEDDING_DIM);
        assert!((l2_norm(&vecs[0]) - 1.0).abs() < 1e-4);
        assert!((l2_norm(&vecs[1]) - 1.0).abs() < 1e-4);
        assert!(
            cosine(&vecs[0], &vecs[1]) < 0.999,
            "distinct phrases should yield distinct normalized embeddings"
        );

        embedder.unload();
        assert!(!embedder.is_ready());
        assert_eq!(
            embedder.semantic_state(),
            MemorySemanticState::ReadyUnloaded
        );
        assert_eq!(embedder.ram_bytes(), 0);
        assert!(matches!(
            embedder.embed_one("rust memory"),
            Err(MemoryError::IndexUnavailable(_))
        ));
    }

    #[test]
    fn ort_backend_2d_sentence_embedding_output() {
        let dir = tempfile::tempdir().unwrap();
        let model_path = dir.path().join("model.onnx");
        let tokenizer_path = dir.path().join("tokenizer.json");
        fs::write(&model_path, build_test_onnx_2d_model()).unwrap();
        fs::write(&tokenizer_path, minimal_wordlevel_tokenizer_json()).unwrap();

        let backend = OrtBekkoInferenceBackend::new();
        let ram_bytes = backend.load(&model_path, &tokenizer_path).unwrap();
        assert!(ram_bytes > 0);
        assert!(backend.is_loaded());

        let vecs = backend
            .embed_batch(&["rust memory".to_owned(), "korean search".to_owned()])
            .unwrap();
        assert_eq!(vecs.len(), 2);
        assert_eq!(vecs[0].len(), BEKKO_EMBEDDING_DIM);
        assert_eq!(vecs[1].len(), BEKKO_EMBEDDING_DIM);
        assert!((l2_norm(&vecs[0]) - 1.0).abs() < 1e-4);
        assert!((l2_norm(&vecs[1]) - 1.0).abs() < 1e-4);
        assert!(cosine(&vecs[0], &vecs[1]) < 0.999);
    }

    #[test]
    fn ort_backend_rejects_corrupt_onnx_and_stays_unloaded() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("model_quantized.onnx"), b"not-valid-onnx").unwrap();
        fs::write(
            dir.path().join("tokenizer.json"),
            minimal_wordlevel_tokenizer_json(),
        )
        .unwrap();

        let mut embedder =
            BekkoOnnxEmbedder::with_default_backend(BekkoOnnxConfig::new(dir.path()));
        assert_eq!(
            embedder.semantic_state(),
            MemorySemanticState::ReadyUnloaded
        );

        let err = embedder.prewarm().unwrap_err();
        assert!(matches!(err, MemoryError::IndexUnavailable(_)));
        assert!(!embedder.is_ready());
        assert_eq!(embedder.semantic_state(), MemorySemanticState::Error);
        assert!(embedder.last_error().is_some());
        assert_eq!(embedder.ram_bytes(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn ort_backend_refuses_symlinked_model_artifact() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let real_model = dir.path().join("real.onnx");
        let link_model = dir.path().join("model_quantized.onnx");
        let tokenizer_path = dir.path().join("tokenizer.json");
        fs::write(&real_model, build_test_onnx_3d_model()).unwrap();
        fs::write(&tokenizer_path, minimal_wordlevel_tokenizer_json()).unwrap();
        symlink(&real_model, &link_model).unwrap();

        let backend = OrtBekkoInferenceBackend::new();
        let err = backend.load(&link_model, &tokenizer_path).unwrap_err();
        assert!(matches!(err, MemoryError::SymlinkRefused { .. }));
        assert!(!backend.is_loaded());
    }
}
