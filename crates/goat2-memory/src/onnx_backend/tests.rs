use super::*;

use crate::semantic::{BekkoOnnxConfig, BekkoOnnxEmbedder, Embedder};
use goat2_contracts::MemorySemanticState;

#[test]
fn ort_backend_reports_cpu_provider() {
    let backend = OrtBekkoInferenceBackend::new();
    assert_eq!(backend.execution_provider(), Some("CPU"));
}

#[test]
fn resolve_dynamic_ort_dylib_path_prefers_env_then_exe_sibling_then_bare_name() {
    let dir = tempfile::tempdir().unwrap();
    let exe = dir.path().join("goat2-host");
    let sibling = dir.path().join(ORT_DYLIB_FILE_NAME);

    // 1. Without ORT_DYLIB_PATH or sibling file, falls back to bare platform filename.
    assert_eq!(
        resolve_dynamic_ort_dylib_path(None, None),
        PathBuf::from(ORT_DYLIB_FILE_NAME)
    );
    assert_eq!(
        resolve_dynamic_ort_dylib_path(None, Some(&exe)),
        PathBuf::from(ORT_DYLIB_FILE_NAME)
    );
    assert_eq!(
        resolve_dynamic_ort_dylib_path(None, Some(Path::new("goat2-host"))),
        PathBuf::from(ORT_DYLIB_FILE_NAME)
    );

    // 2. Empty ORT_DYLIB_PATH is ignored; sibling dylib beside current_exe wins when present.
    fs::write(&sibling, b"not-a-real-dylib").unwrap();
    assert_eq!(
        resolve_dynamic_ort_dylib_path(Some(OsString::new()), Some(&exe)),
        sibling
    );
    assert_eq!(resolve_dynamic_ort_dylib_path(None, Some(&exe)), sibling);

    // 3. Non-empty ORT_DYLIB_PATH overrides sibling dylib and fallback.
    let custom = dir.path().join("custom").join(ORT_DYLIB_FILE_NAME);
    assert_eq!(
        resolve_dynamic_ort_dylib_path(Some(custom.as_os_str().to_os_string()), Some(&exe)),
        custom
    );
}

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
fn ort_backend_batch_vectors_match_one_input_at_a_time() {
    // Runs are sorted by window length across all inputs, so each vector must still land on its
    // own input: a long multi-window text and short ones of different lengths, mixed.
    let dir = tempfile::tempdir().unwrap();
    let model_path = dir.path().join("model.onnx");
    let tokenizer_path = dir.path().join("tokenizer.json");
    fs::write(&model_path, build_test_onnx_3d_model()).unwrap();
    fs::write(&tokenizer_path, minimal_wordlevel_tokenizer_json()).unwrap();
    let backend = OrtBekkoInferenceBackend::new();
    backend.load(&model_path, &tokenizer_path).unwrap();

    let long = ["rust memory korean search"; 300].join(" ");
    let mut skewed = ["rust"; 700].join(" ");
    skewed.push_str(&[" semantic"; 200].concat());
    let inputs = vec![
        long,
        "local".to_owned(),
        skewed,
        "memory".to_owned(),
        "korean search local".to_owned(),
    ];
    let batch = backend.embed_batch(&inputs).unwrap();
    assert_eq!(batch.len(), inputs.len());
    for (i, text) in inputs.iter().enumerate() {
        let alone = backend.embed_batch(std::slice::from_ref(text)).unwrap();
        assert!(
            cosine(&batch[i], &alone[0]) > 1.0 - 1e-5,
            "input {i} got another input's vector"
        );
        for (j, other) in batch.iter().enumerate().filter(|(j, _)| *j != i) {
            assert!(
                cosine(&batch[i], other) < 0.9999,
                "inputs {i} and {j} must differ"
            );
        }
    }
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

    let mut embedder = BekkoOnnxEmbedder::with_default_backend(BekkoOnnxConfig::new(dir.path()));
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

    let mut embedder = BekkoOnnxEmbedder::with_default_backend(BekkoOnnxConfig::new(dir.path()));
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

#[test]
fn embedding_uses_one_thread_unless_the_override_asks_for_more() {
    assert_eq!(embed_threads(None, 16), 1);
    assert_eq!(embed_threads(Some("2"), 16), 2);
    assert_eq!(embed_threads(Some(" 4 "), 16), 4);
    // Never more than the machine has, and nonsense keeps the default.
    assert_eq!(embed_threads(Some("64"), 8), 8);
    for bad in ["", "0", "-2", "many"] {
        assert_eq!(embed_threads(Some(bad), 16), 1, "{bad:?}");
    }
    assert_eq!(embed_threads(None, 0), 1);
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
const THREAD_PROBE_ENV: &str = "GOAT2_TEST_EMBED_THREAD_PROBE";

/// Child process of the next test: loads a session and prints how many threads the process has. In the
/// normal test run it does nothing.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn thread_probe_process() {
    if std::env::var_os(THREAD_PROBE_ENV).is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let (model, tokenizer) = (
        dir.path().join("model.onnx"),
        dir.path().join("tokenizer.json"),
    );
    fs::write(&model, build_test_onnx_3d_model()).unwrap();
    fs::write(&tokenizer, minimal_wordlevel_tokenizer_json()).unwrap();
    let backend = OrtBekkoInferenceBackend::new();
    backend.load(&model, &tokenizer).unwrap();
    backend.embed_batch(&["hello".to_owned()]).unwrap();
    #[cfg(target_os = "linux")]
    let threads = fs::read_dir("/proc/self/task").unwrap().count();
    #[cfg(target_os = "macos")]
    let threads = {
        let out = std::process::Command::new("ps")
            .args(["-M", "-p", &std::process::id().to_string()])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).lines().count() - 1
    };
    println!("probe-threads={threads}");
}

/// The cap reaches ONNX Runtime: the default session adds no pool thread, and an override of 2 adds one.
#[cfg(any(target_os = "macos", target_os = "linux"))]
#[test]
fn the_thread_cap_reaches_the_onnx_session() {
    let threads_with = |value: Option<&str>| -> usize {
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "onnx_backend::tests::thread_probe_process",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(THREAD_PROBE_ENV, "1")
        .env_remove(EMBED_THREADS_ENV);
        if let Some(value) = value {
            cmd.env(EMBED_THREADS_ENV, value);
        }
        let out = cmd.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.split("probe-threads=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("no thread count from the probe: {text}"))
    };
    let default = threads_with(None);
    assert_eq!(threads_with(Some("1")), default);
    if std::thread::available_parallelism().map_or(1, usize::from) >= 2 {
        assert_eq!(threads_with(Some("2")), default + 1);
    }
}
