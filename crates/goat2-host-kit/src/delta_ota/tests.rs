use super::*;
use crate::delta_ota::format::encode_varint_u64;
use base64::Engine as _;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::fs;
use std::io::Write;
use std::path::Path;

fn synthetic_binary(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed;
    let mut out = Vec::with_capacity(len);
    for i in 0..len {
        if (i % 4096) < 256 {
            // Structured table-like region (resembling ELF/Mach-O headers/relocations).
            out.push(((i / 4) & 0xff) as u8);
        } else {
            // Deterministic SplitMix64 stream (incompressible machine-code-like entropy).
            state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^= z >> 31;
            out.push((z & 0xff) as u8);
        }
    }
    out
}

fn build_raw_patch(
    base: &[u8],
    target: &[u8],
    compression: CompressionKind,
    op_count: u64,
    raw_ops: &[u8],
) -> Vec<u8> {
    let payload = match compression {
        CompressionKind::None => raw_ops.to_vec(),
        CompressionKind::Zlib => {
            let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
            enc.write_all(raw_ops).unwrap();
            enc.finish().unwrap()
        }
    };
    let header = DeltaHeader {
        format_version: DELTA_FORMAT_VERSION,
        compression,
        flags: 0,
        base_sha256: sha256_bytes(base),
        base_size: base.len() as u64,
        target_sha256: sha256_bytes(target),
        target_size: target.len() as u64,
        op_count,
        payload_len: payload.len() as u64,
    };
    let mut out = Vec::with_capacity(DELTA_HEADER_LEN + payload.len());
    out.extend_from_slice(&header.encode());
    out.extend_from_slice(&payload);
    out
}

fn list_delta_temps(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".delta.") && name.ends_with(".tmp"))
        .collect()
}

fn test_ed25519_keypair(seed_byte: u8) -> (Ed25519KeyPair, [u8; 32], String) {
    let seed = [seed_byte; 32];
    let kp = Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
    let pk: [u8; 32] = kp.public_key().as_ref().try_into().unwrap();
    let mut spki = vec![
        0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
    ];
    spki.extend_from_slice(&pk);
    let b64 = base64::engine::general_purpose::STANDARD.encode(&spki);
    let pem = format!("-----BEGIN PUBLIC KEY-----\n{b64}\n-----END PUBLIC KEY-----\n");
    (kp, pk, pem)
}

#[test]
fn roundtrip_realistic_binary_with_small_edits_achieves_over_80_percent_reduction() {
    let base = synthetic_binary(512 * 1024, 0x1234_5678_9abc_def0);
    let mut target = base.clone();
    // Apply scattered small in-place edits (including wrapping 0xFF -> 0x00 and 0x00 -> 0xFF).
    for offset in [1024usize, 32_768, 128_400, 260_000, 490_000] {
        for j in 0..64 {
            target[offset + j] = target[offset + j].wrapping_add((j as u8).wrapping_add(1));
        }
    }
    target[200_000] = 0x00;
    target[200_001] = 0xff;

    let (patch, stats) = generate_delta_bytes(&base, &target, &DiffOptions::default()).unwrap();
    assert!(
        stats.reduction_ratio() >= 0.80,
        "expected >= 80% size reduction, got {:.2}% (patch={}B, target={}B)",
        stats.reduction_ratio() * 100.0,
        stats.patch_size,
        stats.target_size
    );
    assert!(
        stats.add_ops > 0,
        "expected OP_ADD to be used for short in-place edits between Copy runs"
    );

    let (reconstructed, outcome) =
        apply_delta_bytes(&base, &patch, &ApplyOptions::default()).unwrap();
    assert_eq!(reconstructed, target);
    assert_eq!(outcome.target_size, target.len() as u64);
    assert_eq!(outcome.target_sha256, sha256_bytes(&target));
}

#[test]
fn roundtrip_insertions_deletions_and_shifted_blocks() {
    let base = synthetic_binary(256 * 1024, 0xdead_beef_cafe_babe);

    // 1. Insertion near start shifting nearly the entire binary forward.
    let mut inserted = Vec::with_capacity(base.len() + 4096);
    inserted.extend_from_slice(&base[..1024]);
    inserted.extend_from_slice(&synthetic_binary(4096, 0x7777));
    inserted.extend_from_slice(&base[1024..]);
    let (patch_ins, stats_ins) =
        generate_delta_bytes(&base, &inserted, &DiffOptions::default()).unwrap();
    assert!(stats_ins.reduction_ratio() >= 0.80);
    let (out_ins, _) = apply_delta_bytes(&base, &patch_ins, &ApplyOptions::default()).unwrap();
    assert_eq!(out_ins, inserted);

    // 2. Deletion in the middle.
    let mut deleted = Vec::with_capacity(base.len() - 8192);
    deleted.extend_from_slice(&base[..100_000]);
    deleted.extend_from_slice(&base[108_192..]);
    let (patch_del, stats_del) =
        generate_delta_bytes(&base, &deleted, &DiffOptions::default()).unwrap();
    assert!(stats_del.reduction_ratio() >= 0.95);
    let (out_del, _) = apply_delta_bytes(&base, &patch_del, &ApplyOptions::default()).unwrap();
    assert_eq!(out_del, deleted);

    // 3. Large shifted / transposed blocks.
    let half = base.len() / 2;
    let mut swapped = Vec::with_capacity(base.len());
    swapped.extend_from_slice(&base[half..]);
    swapped.extend_from_slice(&base[..half]);
    swapped[4096] ^= 0x55;
    let (patch_swap, stats_swap) =
        generate_delta_bytes(&base, &swapped, &DiffOptions::default()).unwrap();
    assert!(stats_swap.reduction_ratio() >= 0.95);
    let (out_swap, _) = apply_delta_bytes(&base, &patch_swap, &ApplyOptions::default()).unwrap();
    assert_eq!(out_swap, swapped);
}

#[test]
fn roundtrip_identical_empty_tiny_and_repetitive_binaries() {
    // Empty -> empty
    let (p0, s0) = generate_delta_bytes(b"", b"", &DiffOptions::default()).unwrap();
    assert_eq!(s0.op_count, 0);
    let (r0, _) = apply_delta_bytes(b"", &p0, &ApplyOptions::default()).unwrap();
    assert!(r0.is_empty());

    // Empty -> non-empty
    let payload = b"hello delta ota world";
    let (p1, _) = generate_delta_bytes(b"", payload, &DiffOptions::default()).unwrap();
    let (r1, _) = apply_delta_bytes(b"", &p1, &ApplyOptions::default()).unwrap();
    assert_eq!(r1, payload);

    // Non-empty -> empty
    let (p2, s2) = generate_delta_bytes(payload, b"", &DiffOptions::default()).unwrap();
    assert_eq!(s2.op_count, 0);
    let (r2, _) = apply_delta_bytes(payload, &p2, &ApplyOptions::default()).unwrap();
    assert!(r2.is_empty());

    // Identical 256 KiB binary
    let big = synthetic_binary(256 * 1024, 0x4242);
    let (p3, s3) = generate_delta_bytes(&big, &big, &DiffOptions::default()).unwrap();
    assert_eq!(s3.op_count, 1);
    assert!(s3.reduction_ratio() >= 0.99);
    let (r3, _) = apply_delta_bytes(&big, &p3, &ApplyOptions::default()).unwrap();
    assert_eq!(r3, big);

    // Tiny (< 32B) with edits, uncompressed mode
    let uncompressed = DiffOptions {
        compression: CompressionKind::None,
        ..DiffOptions::default()
    };
    let (p4, _) = generate_delta_bytes(b"short-v1", b"short-v2!", &uncompressed).unwrap();
    let (r4, _) = apply_delta_bytes(b"short-v1", &p4, &ApplyOptions::default()).unwrap();
    assert_eq!(r4, b"short-v2!");

    // Highly repetitive all-zero binary (collision resilience)
    let zeros = vec![0u8; 128 * 1024];
    let mut zeros_mod = zeros.clone();
    zeros_mod[65_536] = 0x99;
    let (p5, s5) = generate_delta_bytes(&zeros, &zeros_mod, &DiffOptions::default()).unwrap();
    assert!(s5.reduction_ratio() >= 0.99);
    let (r5, _) = apply_delta_bytes(&zeros, &p5, &ApplyOptions::default()).unwrap();
    assert_eq!(r5, zeros_mod);
}

#[test]
fn file_roundtrip_atomic_publish_in_place_and_descriptor_pinning() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("app.bin");
    let target_src = dir.path().join("app-next.bin");
    let patch_path = dir.path().join("app.g2dt");
    let out_path = dir.path().join("app-patched.bin");

    let base = synthetic_binary(128 * 1024, 0x1001);
    let mut target = base.clone();
    target[50_000..50_128].fill(0xab);
    fs::write(&base_path, &base).unwrap();
    fs::write(&target_src, &target).unwrap();

    let stats = generate_delta_files(
        &base_path,
        &target_src,
        &patch_path,
        &DiffOptions::default(),
    )
    .unwrap();
    assert!(stats.reduction_ratio() >= 0.80);

    let patch_bytes = fs::read(&patch_path).unwrap();
    let descriptor = DeltaDescriptor {
        from_version: "goat2-v1.0.0".into(),
        to_version: "goat2-v1.0.1".into(),
        base_sha256: encode_sha256_hex(&sha256_bytes(&base)),
        target_sha256: encode_sha256_hex(&sha256_bytes(&target)),
        patch_sha256: encode_sha256_hex(&sha256_bytes(&patch_bytes)),
        patch_size: patch_bytes.len() as u64,
        target_size: target.len() as u64,
        url: "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.0.1/app.g2dt"
            .into(),
    };
    let opts = ApplyOptions::from_descriptor(&descriptor, DeltaLimits::default()).unwrap();
    let outcome = apply_delta_file(&base_path, &patch_path, &out_path, &opts).unwrap();
    assert_eq!(outcome.target_size, target.len() as u64);
    assert_eq!(fs::read(&out_path).unwrap(), target);
    assert!(list_delta_temps(dir.path()).is_empty());

    // In-place aliasing: output_path == base_path must succeed and leave no temps.
    let outcome_inplace = apply_delta_file(&base_path, &patch_path, &base_path, &opts).unwrap();
    assert_eq!(outcome_inplace.target_sha256, sha256_bytes(&target));
    assert_eq!(fs::read(&base_path).unwrap(), target);
    assert!(list_delta_temps(dir.path()).is_empty());
}

#[test]
fn base_mismatch_fails_closed_before_writing_and_signals_fallback() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.bin");
    let patch_path = dir.path().join("patch.g2dt");
    let out_path = dir.path().join("out.bin");

    let base = synthetic_binary(64 * 1024, 0x2002);
    let mut target = base.clone();
    target[100] ^= 0xff;
    let (patch, _) = generate_delta_bytes(&base, &target, &DiffOptions::default()).unwrap();

    // Corrupt 1 byte of the installed base (same size, wrong SHA-256).
    let mut wrong_base = base.clone();
    wrong_base[0] ^= 0x01;
    fs::write(&base_path, &wrong_base).unwrap();
    fs::write(&patch_path, &patch).unwrap();
    fs::write(&out_path, b"existing-good-binary").unwrap();

    let err =
        apply_delta_file(&base_path, &patch_path, &out_path, &ApplyOptions::default()).unwrap_err();
    assert!(matches!(err, DeltaError::BaseMismatch { .. }));
    assert!(err.should_fallback_to_full());
    assert_eq!(fs::read(&out_path).unwrap(), b"existing-good-binary");
    assert!(list_delta_temps(dir.path()).is_empty());
}

#[test]
fn target_mismatch_cleans_up_temp_file_and_leaves_output_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.bin");
    let patch_path = dir.path().join("patch.g2dt");
    let out_path = dir.path().join("out.bin");

    let base = b"0123456789abcdef0123456789abcdef0123456789abcdef";
    let target = b"0123456789abcdefXXXX456789abcdef0123456789abcdef";
    let (mut patch, _) = generate_delta_bytes(base, target, &DiffOptions::default()).unwrap();
    // Flip a bit in header.target_sha256 (bytes 48..80).
    patch[48] ^= 0x80;

    fs::write(&base_path, base).unwrap();
    fs::write(&patch_path, &patch).unwrap();
    fs::write(&out_path, b"original-output").unwrap();

    let err =
        apply_delta_file(&base_path, &patch_path, &out_path, &ApplyOptions::default()).unwrap_err();
    assert!(matches!(err, DeltaError::TargetMismatch { .. }));
    assert!(err.should_fallback_to_full());
    assert_eq!(fs::read(&out_path).unwrap(), b"original-output");
    assert!(list_delta_temps(dir.path()).is_empty());
}

#[test]
fn rejects_corrupt_magic_version_flags_overflow_oob_zero_len_and_truncation() {
    let base = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let target = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let (valid, _) = generate_delta_bytes(base, target, &DiffOptions::default()).unwrap();

    // Bad magic
    let mut bad_magic = valid.clone();
    bad_magic[0] = b'X';
    assert!(matches!(
        apply_delta_bytes(base, &bad_magic, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Unsupported version
    let mut bad_ver = valid.clone();
    bad_ver[4..6].copy_from_slice(&2u16.to_le_bytes());
    assert!(matches!(
        apply_delta_bytes(base, &bad_ver, &ApplyOptions::default()),
        Err(DeltaError::UnsupportedVersion(2))
    ));

    // Non-zero reserved flags
    let mut bad_flags = valid.clone();
    bad_flags[7] = 0x01;
    assert!(matches!(
        apply_delta_bytes(base, &bad_flags, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Truncated header
    assert!(matches!(
        apply_delta_bytes(base, &valid[..50], &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Truncated payload
    assert!(matches!(
        apply_delta_bytes(base, &valid[..valid.len() - 1], &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Trailing garbage outside payload_len
    let mut extra_file_byte = valid.clone();
    extra_file_byte.push(0x00);
    assert!(matches!(
        apply_delta_bytes(base, &extra_file_byte, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Flipping a bit inside the final 4-byte Zlib Adler-32 trailer (preserving length) is caught.
    let mut bad_adler = valid.clone();
    let last_idx = bad_adler.len() - 1;
    bad_adler[last_idx] ^= 0x01;
    let bad_adler_res = apply_delta_bytes(base, &bad_adler, &ApplyOptions::default());
    assert!(
        matches!(bad_adler_res, Err(DeltaError::CorruptPatch(_))),
        "expected CorruptPatch for flipped Zlib Adler-32 trailer, got {bad_adler_res:?}"
    );

    // Trailing garbage INSIDE payload_len after valid Zlib stream (A-Gate P1 #3)
    let mut zlib_trailing = valid.clone();
    let old_payload_len = u64::from_le_bytes(zlib_trailing[96..104].try_into().unwrap());
    zlib_trailing[96..104].copy_from_slice(&(old_payload_len + 1).to_le_bytes());
    zlib_trailing.push(0x42);
    assert!(matches!(
        apply_delta_bytes(base, &zlib_trailing, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Integer overflow in Copy(u64::MAX - 3, 10)
    let mut ops_overflow = vec![OP_COPY];
    encode_varint_u64(u64::MAX - 3, &mut ops_overflow);
    encode_varint_u64(10, &mut ops_overflow);
    let p_overflow = build_raw_patch(base, target, CompressionKind::None, 1, &ops_overflow);
    assert!(matches!(
        apply_delta_bytes(base, &p_overflow, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Out-of-bounds Copy(base.len(), 1)
    let mut ops_oob = vec![OP_COPY];
    encode_varint_u64(base.len() as u64, &mut ops_oob);
    encode_varint_u64(1, &mut ops_oob);
    let p_oob = build_raw_patch(base, b"a", CompressionKind::None, 1, &ops_oob);
    assert!(matches!(
        apply_delta_bytes(base, &p_oob, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Zero-length op rejected
    let mut ops_zero = vec![OP_COPY];
    encode_varint_u64(0, &mut ops_zero);
    encode_varint_u64(0, &mut ops_zero);
    let p_zero = build_raw_patch(base, b"", CompressionKind::None, 1, &ops_zero);
    assert!(matches!(
        apply_delta_bytes(base, &p_zero, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // Non-canonical overlong varint ([0x81, 0x00]) rejected
    let ops_overlong = vec![OP_INSERT, 0x81, 0x00, b'a'];
    let p_overlong = build_raw_patch(base, b"a", CompressionKind::None, 1, &ops_overlong);
    assert!(matches!(
        apply_delta_bytes(base, &p_overlong, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // 10-byte overflowing varint (10th byte = 0x02) rejected
    let mut ops_varint_ovf = vec![OP_COPY];
    ops_varint_ovf.extend_from_slice(&[0x80; 9]);
    ops_varint_ovf.push(0x02);
    let p_varint_ovf = build_raw_patch(base, b"a", CompressionKind::None, 1, &ops_varint_ovf);
    assert!(matches!(
        apply_delta_bytes(base, &p_varint_ovf, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));
}

#[test]
fn enforces_output_decompression_patch_and_op_limits_and_cleans_up_temp() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("base.bin");
    let patch_path = dir.path().join("bomb.g2dt");
    let out_path = dir.path().join("out.bin");

    // 1. Decompression bomb: 256 KiB of zeros compressed to ~300B, capped at 4 KiB decompressed.
    let base = b"seed";
    let bomb_target = vec![0u8; 256 * 1024];
    let (bomb_patch, _) =
        generate_delta_bytes(base, &bomb_target, &DiffOptions::default()).unwrap();
    assert!(bomb_patch.len() < 4096);
    fs::write(&base_path, base).unwrap();
    fs::write(&patch_path, &bomb_patch).unwrap();

    // Limit max_output_bytes below target_size.
    let tight_out = ApplyOptions {
        limits: DeltaLimits {
            max_output_bytes: 1024,
            ..DeltaLimits::default()
        },
        ..ApplyOptions::default()
    };
    let err_out = apply_delta_file(&base_path, &patch_path, &out_path, &tight_out).unwrap_err();
    assert!(matches!(err_out, DeltaError::LimitExceeded(_)));
    assert!(!out_path.exists());
    assert!(list_delta_temps(dir.path()).is_empty());

    // Limit max_decompressed_bytes even if max_output_bytes is large.
    let tight_decomp = ApplyOptions {
        limits: DeltaLimits {
            max_decompressed_bytes: 4096,
            ..DeltaLimits::default()
        },
        ..ApplyOptions::default()
    };
    let err_decomp =
        apply_delta_file(&base_path, &patch_path, &out_path, &tight_decomp).unwrap_err();
    assert!(matches!(err_decomp, DeltaError::LimitExceeded(_)));
    assert!(!out_path.exists());
    assert!(list_delta_temps(dir.path()).is_empty());

    // 2. Patch with header.target_size = 4 but Copy op requesting 100 bytes fails BEFORE writing.
    let big_base = vec![7u8; 200];
    let mut bad_ops = vec![OP_COPY];
    encode_varint_u64(0, &mut bad_ops);
    encode_varint_u64(100, &mut bad_ops);
    let deceptive = build_raw_patch(&big_base, b"7777", CompressionKind::None, 1, &bad_ops);
    assert!(matches!(
        apply_delta_bytes(&big_base, &deceptive, &ApplyOptions::default()),
        Err(DeltaError::CorruptPatch(_))
    ));

    // 3. Patch digest pinning catches tampered patch before decompression.
    let opts_wrong_digest = ApplyOptions {
        expected_patch_sha256: Some([0x11; 32]),
        ..ApplyOptions::default()
    };
    assert!(matches!(
        apply_delta_file(&base_path, &patch_path, &out_path, &opts_wrong_digest),
        Err(DeltaError::PatchDigestMismatch { .. })
    ));
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_fail_closed_without_fallback() {
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let real_base = dir.path().join("real-base.bin");
    let link_base = dir.path().join("link-base.bin");
    let patch_path = dir.path().join("patch.g2dt");
    let out_path = dir.path().join("out.bin");
    let link_out = dir.path().join("link-out.bin");

    let base = b"symlink-test-base-payload";
    let target = b"symlink-test-target-payload";
    let (patch, _) = generate_delta_bytes(base, target, &DiffOptions::default()).unwrap();
    fs::write(&real_base, base).unwrap();
    fs::write(&patch_path, &patch).unwrap();
    symlink(&real_base, &link_base).unwrap();
    symlink(&out_path, &link_out).unwrap();

    let err_base =
        apply_delta_file(&link_base, &patch_path, &out_path, &ApplyOptions::default()).unwrap_err();
    assert!(matches!(err_base, DeltaError::UnsafePath(_)));
    assert!(!err_base.should_fallback_to_full());

    let err_out =
        apply_delta_file(&real_base, &patch_path, &link_out, &ApplyOptions::default()).unwrap_err();
    assert!(matches!(err_out, DeltaError::UnsafePath(_)));
    assert!(!err_out.should_fallback_to_full());

    // generate_delta_files must also refuse a symlink at patch_path.
    let err_gen = generate_delta_files(&real_base, &real_base, &link_out, &DiffOptions::default())
        .unwrap_err();
    assert!(matches!(err_gen, DeltaError::UnsafePath(_)));
    assert!(!err_gen.should_fallback_to_full());
}

#[test]
fn canonical_delta_descriptor_and_signed_manifest_ed25519_verification() {
    let (kp, pk_raw, pk_pem) = test_ed25519_keypair(0x3a);
    let desc = DeltaDescriptor {
        from_version: "goat2-v1.2.0".into(),
        to_version: "goat2-v1.3.0".into(),
        base_sha256: "a".repeat(64),
        target_sha256: "b".repeat(64),
        patch_sha256: "c".repeat(64),
        patch_size: 4096,
        target_size: 1_048_576,
        url: "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.3.0/delta.g2dt"
            .into(),
    };

    let desc_payload = desc.canonical_signing_payload().unwrap();
    assert!(desc_payload.starts_with(DELTA_DESCRIPTOR_DOMAIN));
    // Deterministic canonical key order.
    let desc_json = std::str::from_utf8(&desc_payload[DELTA_DESCRIPTOR_DOMAIN.len()..]).unwrap();
    assert_eq!(
        desc_json,
        format!(
            "{{\"baseSha256\":\"{}\",\"fromVersion\":\"goat2-v1.2.0\",\"patchSha256\":\"{}\",\"patchSize\":4096,\"targetSha256\":\"{}\",\"targetSize\":1048576,\"toVersion\":\"goat2-v1.3.0\",\"url\":\"https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.3.0/delta.g2dt\"}}",
            "a".repeat(64),
            "c".repeat(64),
            "b".repeat(64)
        )
    );

    let mut manifest = SignedDeltaManifest {
        schema_version: 1,
        to_version: "goat2-v1.3.0".into(),
        channel: Some("stable".into()),
        platform: Some("linux-x64".into()),
        serial: Some(42),
        expires_at: Some("2027-01-01T00:00:00Z".into()),
        deltas: vec![desc.clone()],
        ed25519_signature: String::new(),
        mldsa65_signature: None,
    };
    let manifest_payload = manifest.canonical_signing_payload().unwrap();
    assert!(manifest_payload.starts_with(DELTA_MANIFEST_DOMAIN));
    let sig_b64 =
        base64::engine::general_purpose::STANDARD.encode(kp.sign(&manifest_payload).as_ref());
    manifest.ed25519_signature = sig_b64;

    // Verify with both SPKI PEM and raw 32-byte key.
    manifest
        .verify_ed25519(&[pk_pem.as_bytes().to_vec()])
        .unwrap();
    manifest.verify_ed25519(&[pk_raw.to_vec()]).unwrap();

    // Tamper any field -> SignatureInvalid (hard fail, no fallback!).
    let mut tampered = manifest.clone();
    tampered.deltas[0].patch_size += 1;
    let err = tampered
        .verify_ed25519(&[pk_pem.as_bytes().to_vec()])
        .unwrap_err();
    assert!(matches!(err, DeltaError::SignatureInvalid(_)));
    assert!(!err.should_fallback_to_full());

    // Trailing garbage after PEM footer rejected (A-Gate P2 #10).
    let bad_pem = format!("{pk_pem}TRAILING_GARBAGE");
    assert!(decode_ed25519_public_key(bad_pem.as_bytes()).is_err());

    // URL policy enforcement (including unspecified addresses over https://).
    for bad_url in [
        "http://example.com/delta.g2dt",
        "https://user:pass@github.com/delta.g2dt",
        "https://github.com/delta.g2dt?token=1",
        "https://github.com/delta.g2dt#frag",
        "http://0.0.0.0:8080/delta.g2dt",
        "https://0.0.0.0/delta.g2dt",
        "https://[::]/delta.g2dt",
        "https://[::ffff:0.0.0.0]/delta.g2dt",
    ] {
        let mut d = desc.clone();
        d.url = bad_url.into();
        let e = d.validate().unwrap_err();
        assert!(matches!(e, DeltaError::DisallowedUrl(_)));
        assert!(!e.should_fallback_to_full());
    }

    // Invalid expiresAt strings fail schema validation.
    for bad_exp in ["", "not-a-timestamp", " 2027-01-01T00:00:00Z "] {
        let mut m = manifest.clone();
        m.expires_at = Some(bad_exp.into());
        let e = m.validate().unwrap_err();
        assert!(matches!(e, DeltaError::InvalidDescriptor(_)));
        assert!(!e.should_fallback_to_full());
    }

    // Loopback http is allowed for local test mirrors.
    let mut local_desc = desc.clone();
    local_desc.url = "http://127.0.0.1:8080/delta.g2dt".into();
    local_desc.validate().unwrap();

    // Descriptor selection.
    assert_eq!(
        select_delta_for_installed_base(
            &manifest.deltas,
            "goat2-v1.2.0",
            &"a".repeat(64),
            "goat2-v1.3.0"
        ),
        Some(&desc)
    );
    assert_eq!(
        select_delta_for_installed_base(
            &manifest.deltas,
            "goat2-v1.2.0",
            &"f".repeat(64),
            "goat2-v1.3.0"
        ),
        None
    );
}

/// A file of testdata/g2dt-interop.json from its parts, as scripts/release/release-deltas-interop.ts builds it.
fn interop_file(parts: &serde_json::Value, base: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts.as_array().unwrap() {
        let number = |i: usize| part.get(i).and_then(serde_json::Value::as_u64).unwrap_or(0);
        let (at, len) = (number(1) as usize, number(2) as usize);
        match part[0].as_str().unwrap() {
            "zero" => out.resize(out.len() + len, 0),
            "random" => {
                let mut state = at as u32;
                out.extend((0..len).map(|_| {
                    state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (state >> 24) as u8
                }));
            }
            _ => out.extend(base[at..at + len].iter().map(|b| b ^ number(3) as u8)),
        }
    }
    out
}

/// The header without its payload length, and the decompressed op stream: everything two encoders must
/// agree on.
fn encoded_ops(patch: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut ops = Vec::new();
    std::io::Read::read_to_end(
        &mut flate2::read::ZlibDecoder::new(&patch[DELTA_HEADER_LEN..]),
        &mut ops,
    )
    .unwrap();
    (patch[..96].to_vec(), ops)
}

#[test]
fn rust_and_typescript_write_the_same_patches_and_read_each_others() {
    let goldens: serde_json::Value =
        serde_json::from_str(include_str!("testdata/g2dt-interop.json")).unwrap();
    let cases = goldens["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 6);
    for case in cases {
        let name = &case["name"];
        let base = interop_file(&case["base"], &[]);
        let target = interop_file(&case["target"], &base);
        assert_eq!(
            encode_sha256_hex(&sha256_bytes(&target)),
            case["targetSha256"].as_str().unwrap(),
            "{name}"
        );
        let (own, _) = generate_delta_bytes(&base, &target, &DiffOptions::default()).unwrap();
        for writer in ["rustPatch", "typescriptPatch"] {
            let patch = base64::engine::general_purpose::STANDARD
                .decode(case[writer].as_str().unwrap())
                .unwrap();
            assert_eq!(encoded_ops(&patch), encoded_ops(&own), "{name}: {writer}");
            let (rebuilt, _) = apply_delta_bytes(&base, &patch, &ApplyOptions::default()).unwrap();
            assert_eq!(rebuilt, target, "{name}: {writer}");
        }
    }
    // The manifest text TypeScript wrote is this crate's canonical text.
    let text = goldens["manifest"].as_str().unwrap();
    let manifest: SignedDeltaManifest = serde_json::from_str(text).unwrap();
    assert_eq!(manifest.to_canonical_json().unwrap(), text.as_bytes());
}
