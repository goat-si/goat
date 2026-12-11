use goat2_contracts::MemoryFileKind;

use super::*;
use crate::chunker::chunk_markdown_doc;

fn dot_f32(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(&x, &y)| x * y).sum()
}

/// The `default = [...]` entry of a manifest's `[features]` table.
fn default_features(manifest: &str) -> Vec<String> {
    let features = manifest
        .split("\n[")
        .find(|section| section.starts_with("features]"))
        .expect("[features] table");
    let line = features
        .lines()
        .find(|line| line.trim_start().starts_with("default ="))
        .expect("default features entry");
    let list = line.split_once('=').expect("default = [...]").1.trim();
    list.trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|item| item.trim().trim_matches('"').to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// ort links ONNX Runtime (`download-binaries`), which broke Linux CI for every crate that only
/// needs the memory store; only goat2-host, the shipped binary, turns semantic-onnx on.
#[test]
fn semantic_onnx_is_opt_in_and_only_goat2_host_enables_it() {
    let memory = include_str!("../../Cargo.toml");
    assert!(
        default_features(memory).is_empty(),
        "goat2-memory default features must be empty, got {:?}",
        default_features(memory)
    );
    let host = include_str!("../../../goat2-host/Cargo.toml");
    assert!(
        default_features(host).iter().any(|f| f == "semantic-onnx"),
        "goat2-host must keep semantic-onnx on by default for the packaged app"
    );
}

#[test]
fn int8_quantization_preserves_cosine_within_0_02() {
    let embedder = DeterministicHashEmbedder::default();
    let samples = vec![
        "GOAT 2 folder-first markdown memory architecture with Pen 2 sync".to_owned(),
        "folder-first markdown memory storage for GOAT 2 projects".to_owned(),
        "병준은 마크다운 기반 로컬 메모리와 시맨틱 검색을 사용한다".to_owned(),
        "병준 로컬 메모리 시맨틱 검색 설정".to_owned(),
        "completely unrelated astronomy nebula telescope supernova".to_owned(),
    ];
    let vecs = embedder.embed(&samples).unwrap();

    for i in 0..vecs.len() {
        let (q_i8, scale) = quantize_i8(&vecs[i]);
        for j in 0..vecs.len() {
            let exact = dot_f32(&vecs[j], &vecs[i]);
            let approx = dot_f32_i8(&vecs[j], &q_i8, scale);
            let err = (exact - approx).abs();
            assert!(
                err < 0.02,
                "quantization cosine error too high for pair ({i}, {j}): exact={exact}, approx={approx}, err={err}"
            );
        }
    }

    // Overlapping texts have high cosine (>= 0.45); unrelated texts stay low (< 0.20).
    let en_sim = dot_f32(&vecs[0], &vecs[1]);
    let ko_sim = dot_f32(&vecs[2], &vecs[3]);
    let unrelated = dot_f32(&vecs[0], &vecs[4]);
    assert!(
        en_sim >= 0.45,
        "expected English overlap >= 0.45, got {en_sim}"
    );
    assert!(
        ko_sim >= 0.45,
        "expected Korean overlap >= 0.45, got {ko_sim}"
    );
    assert!(
        unrelated.abs() < 0.20,
        "expected unrelated cosine < 0.20, got {unrelated}"
    );
}

#[test]
fn vector_index_delete_safe_recovery_and_remove_path() {
    let dir = tempfile::tempdir().unwrap();
    let embedder = DeterministicHashEmbedder::default();

    let chunks_a = chunk_markdown_doc(
        "projects/goat2.md",
        MemoryFileKind::Project,
        "## Current\n- Folder-first Markdown memory with Pen 2 P2P sync.\n",
    );
    let chunks_b = chunk_markdown_doc(
        "people/jun.md",
        MemoryFileKind::People,
        "## Current\n- 병준은 Rust와 로컬 시맨틱 검색을 선호한다.\n",
    );
    let mut all_chunks = Vec::new();
    all_chunks.extend(chunks_a);
    all_chunks.extend(chunks_b);

    let mut idx = VectorIndex::open(dir.path());
    assert!(!idx.is_available());

    let count = idx.rebuild(&all_chunks, &embedder).unwrap();
    assert_eq!(count, 2);
    assert!(idx.is_available());
    assert!(idx.is_compatible_with(&embedder));
    assert_eq!(idx.chunk_count(), 2);

    let q = embedder
        .embed_one("folder-first markdown memory Pen 2")
        .unwrap();
    let hits_before = idx.search(&q, 5);
    assert_eq!(hits_before.len(), 2);
    assert_eq!(hits_before[0].entry.path, "projects/goat2.md");

    // Reopen from disk and verify persistence.
    let mut reopened = VectorIndex::open(dir.path());
    assert!(reopened.is_available());
    assert_eq!(reopened.chunk_count(), 2);
    let built_at = idx.meta().unwrap().last_built_at.clone().unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(&built_at).is_ok());
    assert_eq!(
        reopened.meta().unwrap().last_built_at.as_ref(),
        Some(&built_at)
    );

    // Old formats must be distinguishable from a missing index for rebuild reporting.
    let meta_path = dir.path().join(INDEX_DIR).join(VECTOR_INDEX_META_FILE);
    let original_meta = fs::read(&meta_path).unwrap();
    let mut legacy: serde_json::Value = serde_json::from_slice(&original_meta).unwrap();
    legacy.as_object_mut().unwrap().remove("lastBuiltAt");
    fs::write(&meta_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    let legacy_index = VectorIndex::open(dir.path());
    assert!(legacy_index.is_available());
    assert_eq!(legacy_index.meta().unwrap().last_built_at, None);
    fs::write(&meta_path, &original_meta).unwrap();
    let failed =
        VectorIndex::build_in_memory_batched(dir.path(), "test", "", 2, &all_chunks, None, |_| {
            Err(MemoryError::IndexUnavailable("failed".into()))
        });
    assert!(failed.is_err());
    assert_eq!(
        VectorIndex::open(dir.path())
            .meta()
            .unwrap()
            .last_built_at
            .as_ref(),
        Some(&built_at)
    );
    let mut old_meta: VectorIndexMeta = serde_json::from_slice(&original_meta).unwrap();
    old_meta.format_version = VECTOR_INDEX_FORMAT_VERSION + 1;
    fs::write(&meta_path, serde_json::to_vec(&old_meta).unwrap()).unwrap();
    let old = VectorIndex::open(dir.path());
    assert!(!old.is_available());
    assert!(old.version_mismatch());
    fs::write(&meta_path, original_meta).unwrap();

    // remove_path must permanently remove vectors for the forgotten path.
    reopened.remove_path("projects/goat2.md").unwrap();
    assert_eq!(
        VectorIndex::open(dir.path())
            .meta()
            .unwrap()
            .last_built_at
            .as_ref(),
        Some(&built_at)
    );
    assert_eq!(reopened.chunk_count(), 1);
    let after_remove = reopened.search(&q, 5);
    assert_eq!(after_remove.len(), 1);
    assert_eq!(after_remove[0].entry.path, "people/jun.md");

    // Delete `.index/bekko-vectors.*` externally -> search must degrade cleanly (delete-safe!).
    fs::remove_file(dir.path().join(INDEX_DIR).join(VECTOR_INDEX_BIN_FILE)).unwrap();
    fs::remove_file(dir.path().join(INDEX_DIR).join(VECTOR_INDEX_META_FILE)).unwrap();
    assert!(!reopened.is_available());
    assert!(reopened.search(&q, 5).is_empty());

    // Reopen on missing files never errors, and rebuild restores identical top hits.
    let mut recovered = VectorIndex::open(dir.path());
    assert!(!recovered.is_available());
    recovered.rebuild(&all_chunks, &embedder).unwrap();
    let hits_after = recovered.search(&q, 5);
    assert_eq!(hits_after.len(), hits_before.len());
    assert_eq!(hits_after[0].entry.chunk_id, hits_before[0].entry.chunk_id);
}

#[test]
fn bekko_onnx_embedder_graceful_fallback_states() {
    let dir = tempfile::tempdir().unwrap();

    // 1. Disabled
    let disabled = BekkoOnnxEmbedder::new(BekkoOnnxConfig {
        model_dir: dir.path().to_path_buf(),
        expected_sha256: None,
        enabled: false,
        model_id: BEKKO_MODEL_ID.to_owned(),
    });
    assert!(!disabled.is_ready());
    assert_eq!(disabled.semantic_state(), MemorySemanticState::Disabled);
    assert!(disabled.embed_one("hello").is_err());

    // 2. Missing model files -> NotDownloaded
    let missing = BekkoOnnxEmbedder::new(BekkoOnnxConfig::new(dir.path()));
    assert!(!missing.is_ready());
    assert_eq!(missing.semantic_state(), MemorySemanticState::NotDownloaded);
    let snap = missing.status_snapshot(0, 3);
    assert!(snap.enabled);
    assert_eq!(snap.state, MemorySemanticState::NotDownloaded);
    assert_eq!(snap.model_id, BEKKO_MODEL_ID);
    assert_eq!(snap.stale_files, 3);
    assert!(matches!(
        missing.embed_one("hello"),
        Err(MemoryError::IndexUnavailable(_))
    ));

    // 3. Present files with mismatched SHA-256 -> Error
    fs::write(dir.path().join("model_quantized.onnx"), b"fake-onnx-bytes").unwrap();
    fs::write(dir.path().join("tokenizer.json"), b"{}").unwrap();
    let bad_sha = BekkoOnnxEmbedder::new(BekkoOnnxConfig {
        model_dir: dir.path().to_path_buf(),
        expected_sha256: Some("0".repeat(64)),
        enabled: true,
        model_id: BEKKO_MODEL_ID.to_owned(),
    });
    assert!(!bad_sha.is_ready());
    assert_eq!(bad_sha.semantic_state(), MemorySemanticState::Error);

    // 4. Present files with valid SHA-256 without ONNX runtime feature -> FallbackFtsOnly
    let present = BekkoOnnxEmbedder::new(BekkoOnnxConfig::new(dir.path()));
    assert!(!present.is_ready());
    assert_eq!(
        present.semantic_state(),
        MemorySemanticState::FallbackFtsOnly
    );
    assert_eq!(present.model_sha256().len(), 64);
    assert!(matches!(
        present.embed_one("hello"),
        Err(MemoryError::IndexUnavailable(_))
    ));
}
