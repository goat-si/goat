use super::*;
use base64::Engine as _;
use goat2_host_kit::delta_ota::{
    ApplyOptions, DeltaLimits, DiffOptions, apply_delta_file, encode_sha256_hex,
    generate_delta_bytes, sha256_bytes,
};
use ml_dsa::{B32, MlDsa65, SigningKey};
use ring::signature::{Ed25519KeyPair, KeyPair};
use std::fs;

fn ed25519_test_key(seed_byte: u8) -> (Ed25519KeyPair, Vec<u8>) {
    let kp = Ed25519KeyPair::from_seed_unchecked(&[seed_byte; 32]).unwrap();
    let pk = kp.public_key().as_ref().to_vec();
    (kp, pk)
}

fn mldsa_test_key(seed_byte: u8) -> (SigningKey<MlDsa65>, pq::ReleaseKey) {
    let sk = SigningKey::<MlDsa65>::from_seed(&B32::from([seed_byte; 32]));
    let pem = pq::tests::public_key_pem(&sk);
    let rk = pq::parse_public_key_pem(pem.as_bytes()).unwrap();
    (sk, rk)
}

fn sign_manifest(
    manifest: &mut SignedDeltaManifest,
    ed_kp: &Ed25519KeyPair,
    ml_sk: Option<&SigningKey<MlDsa65>>,
) {
    let payload = manifest.canonical_signing_payload().unwrap();
    manifest.ed25519_signature =
        base64::engine::general_purpose::STANDARD.encode(ed_kp.sign(&payload).as_ref());
    manifest.mldsa65_signature = ml_sk.map(|sk| {
        pq::tests::signature_file(sk, &payload, DELTA_MANIFEST_MLDSA65_CONTEXT)
            .trim_end()
            .to_owned()
    });
}

fn sample_manifest(from: &str, to: &str, channel: &str, url: &str) -> SignedDeltaManifest {
    SignedDeltaManifest {
        schema_version: 1,
        to_version: to.into(),
        channel: Some(channel.into()),
        platform: Some("linux-x64".into()),
        serial: Some(100),
        expires_at: Some("2027-12-31T00:00:00Z".into()),
        deltas: vec![DeltaDescriptor {
            from_version: from.into(),
            to_version: to.into(),
            base_sha256: "a".repeat(64),
            target_sha256: "b".repeat(64),
            patch_sha256: "c".repeat(64),
            patch_size: 2048,
            target_size: 256 * 1024,
            url: url.into(),
        }],
        ed25519_signature: String::new(),
        mldsa65_signature: None,
    }
}

#[test]
fn dual_signature_ed25519_and_mldsa65_plans_apply_and_fallback_cleanly() {
    let (ed_kp, ed_pk) = ed25519_test_key(0x11);
    let (ml_sk, ml_rk) = mldsa_test_key(0x22);
    let trust = pq::Trust {
        key: Some(ml_rk),
        policy: pq::Policy::Require,
    };
    let origin =
        Url::parse("https://github.com/goat-si/goat2-releases/releases/download/").unwrap();
    let mut manifest = sample_manifest(
        "goat2-v1.0.0",
        "goat2-v1.1.0",
        "stable",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.1.0/host.g2dt",
    );
    sign_manifest(&mut manifest, &ed_kp, Some(&ml_sk));

    // Fixed deterministic timestamp (2026-12-21T00:00:00Z = 1_797_811_200_000 ms).
    const NOW_MS: i64 = 1_797_811_200_000;

    // Matching base selects ApplyDelta with Verified PQ outcome.
    let plan = evaluate_delta_update_plan(
        &manifest,
        std::slice::from_ref(&ed_pk),
        &trust,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: Some("goat2-v1.1.0"),
            expected_platform: Some("linux-x64"),
            min_serial: Some(100),
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap();
    assert!(matches!(
        plan,
        DeltaUpdatePlan::ApplyDelta {
            pq_outcome: pq::Outcome::Verified,
            ..
        }
    ));

    // Unknown local base digest falls back cleanly to full installer.
    let fallback = evaluate_delta_update_plan(
        &manifest,
        &[ed_pk],
        &trust,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"f".repeat(64),
            expected_to_version: Some("goat2-v1.1.0"),
            expected_platform: Some("linux-x64"),
            min_serial: Some(100),
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap();
    assert!(matches!(fallback, DeltaUpdatePlan::FallbackToFull { .. }));
}

#[test]
fn rejects_missing_required_mldsa65_wrong_context_downgrade_channel_switch_and_ssrf() {
    let (ed_kp, ed_pk) = ed25519_test_key(0x33);
    let (ml_sk, ml_rk) = mldsa_test_key(0x44);
    let origin =
        Url::parse("https://github.com/goat-si/goat2-releases/releases/download/").unwrap();
    let trust_require = pq::Trust {
        key: Some(ml_rk),
        policy: pq::Policy::Require,
    };

    const NOW_MS: i64 = 1_797_811_200_000;

    // 1. Missing ML-DSA-65 under Policy::Require -> hard fail, NO fallback.
    let mut no_pq = sample_manifest(
        "goat2-v1.0.0",
        "goat2-v1.1.0",
        "stable",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.1.0/host.g2dt",
    );
    sign_manifest(&mut no_pq, &ed_kp, None);
    let err_pq = evaluate_delta_update_plan(
        &no_pq,
        std::slice::from_ref(&ed_pk),
        &trust_require,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: None,
            expected_platform: None,
            min_serial: None,
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap_err();
    assert!(matches!(err_pq, DeltaError::PqPolicyViolation(_)));
    assert!(!err_pq.should_fallback_to_full());

    // 2. ML-DSA-65 signed under SHA256SUMS_CONTEXT (wrong domain context!) -> hard fail.
    let mut wrong_ctx = no_pq.clone();
    let payload = wrong_ctx.canonical_signing_payload().unwrap();
    wrong_ctx.mldsa65_signature = Some(
        pq::tests::signature_file(&ml_sk, &payload, pq::SHA256SUMS_CONTEXT)
            .trim_end()
            .to_owned(),
    );
    let err_ctx = verify_signed_delta_manifest(
        &wrong_ctx,
        std::slice::from_ref(&ed_pk),
        &trust_require,
        &origin,
    )
    .unwrap_err();
    assert!(matches!(err_ctx, DeltaError::PqPolicyViolation(_)));
    assert!(!err_ctx.should_fallback_to_full());

    // 3. Signed downgrade (goat2-v1.1.0 -> goat2-v1.0.0) -> TargetPolicyRejected, NO fallback.
    let mut downgrade = sample_manifest(
        "goat2-v1.1.0",
        "goat2-v1.0.0",
        "stable",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.0.0/host.g2dt",
    );
    sign_manifest(&mut downgrade, &ed_kp, Some(&ml_sk));
    let err_down = evaluate_delta_update_plan(
        &downgrade,
        std::slice::from_ref(&ed_pk),
        &trust_require,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.1.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: None,
            expected_platform: None,
            min_serial: None,
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap_err();
    assert!(matches!(err_down, DeltaError::TargetPolicyRejected(_)));
    assert!(!err_down.should_fallback_to_full());

    // 4. Signed cross-channel switch (stable -> nightly) -> TargetPolicyRejected, NO fallback.
    let mut cross_ch = sample_manifest(
        "goat2-v1.0.0",
        "goat2-v1.1.0-nightly.20261221.1",
        "nightly",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.1.0-nightly.20261221.1/host.g2dt",
    );
    sign_manifest(&mut cross_ch, &ed_kp, Some(&ml_sk));
    let err_ch = evaluate_delta_update_plan(
        &cross_ch,
        std::slice::from_ref(&ed_pk),
        &trust_require,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: None,
            expected_platform: None,
            min_serial: None,
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap_err();
    assert!(matches!(err_ch, DeltaError::TargetPolicyRejected(_)));
    assert!(!err_ch.should_fallback_to_full());

    // 5. Remote origin pointing delta URL at loopback (SSRF) -> DisallowedUrl, NO fallback.
    let mut ssrf = sample_manifest(
        "goat2-v1.0.0",
        "goat2-v1.1.0",
        "stable",
        "http://127.0.0.1:9000/evil.g2dt",
    );
    sign_manifest(&mut ssrf, &ed_kp, Some(&ml_sk));
    let err_ssrf =
        verify_signed_delta_manifest(&ssrf, std::slice::from_ref(&ed_pk), &trust_require, &origin)
            .unwrap_err();
    assert!(matches!(err_ssrf, DeltaError::DisallowedUrl(_)));
    assert!(!err_ssrf.should_fallback_to_full());

    // 6. Expired signed manifest -> TargetPolicyRejected, NO fallback.
    let mut expired = sample_manifest(
        "goat2-v1.0.0",
        "goat2-v1.1.0",
        "stable",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.1.0/host.g2dt",
    );
    expired.expires_at = Some("2020-01-01T00:00:00Z".into());
    sign_manifest(&mut expired, &ed_kp, Some(&ml_sk));
    let err_exp = evaluate_delta_update_plan(
        &expired,
        std::slice::from_ref(&ed_pk),
        &trust_require,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: None,
            expected_platform: None,
            min_serial: None,
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap_err();
    assert!(matches!(err_exp, DeltaError::TargetPolicyRejected(_)));
    assert!(!err_exp.should_fallback_to_full());

    // 7. Monotonic serial floor & platform mismatch -> TargetPolicyRejected, NO fallback.
    let mut valid_fresh = sample_manifest(
        "goat2-v1.0.0",
        "goat2-v1.1.0",
        "stable",
        "https://github.com/goat-si/goat2-releases/releases/download/goat2-v1.1.0/host.g2dt",
    );
    sign_manifest(&mut valid_fresh, &ed_kp, Some(&ml_sk));
    let err_serial = evaluate_delta_update_plan(
        &valid_fresh,
        std::slice::from_ref(&ed_pk),
        &trust_require,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: None,
            expected_platform: Some("linux-x64"),
            min_serial: Some(101),
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap_err();
    assert!(matches!(err_serial, DeltaError::TargetPolicyRejected(_)));
    assert!(!err_serial.should_fallback_to_full());

    let err_plat = evaluate_delta_update_plan(
        &valid_fresh,
        &[ed_pk],
        &trust_require,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v1.0.0",
            installed_base_sha256: &"a".repeat(64),
            expected_to_version: None,
            expected_platform: Some("darwin-arm64"),
            min_serial: Some(100),
            now_unix_millis: Some(NOW_MS),
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap_err();
    assert!(matches!(err_plat, DeltaError::TargetPolicyRejected(_)));
    assert!(!err_plat.should_fallback_to_full());
}

#[test]
fn end_to_end_signed_manifest_to_streaming_patch_application() {
    let dir = tempfile::tempdir().unwrap();
    let base_path = dir.path().join("goat2-host");
    let patch_path = dir.path().join("delta.g2dt");
    let out_path = dir.path().join("goat2-host.next");

    let mut base = vec![0u8; 64 * 1024];
    for (i, b) in base.iter_mut().enumerate() {
        *b = ((i.wrapping_mul(31)) & 0xff) as u8;
    }
    let mut target = base.clone();
    target[8192..8256].fill(0xde);

    let (patch, stats) = generate_delta_bytes(&base, &target, &DiffOptions::default()).unwrap();
    assert!(stats.reduction_ratio() >= 0.80);
    fs::write(&base_path, &base).unwrap();
    fs::write(&patch_path, &patch).unwrap();

    let (ed_kp, ed_pk) = ed25519_test_key(0x55);
    let (ml_sk, ml_rk) = mldsa_test_key(0x66);
    let trust = pq::Trust {
        key: Some(ml_rk),
        policy: pq::Policy::Require,
    };
    let origin =
        Url::parse("https://github.com/goat-si/goat2-releases/releases/download/").unwrap();
    let base_hex = encode_sha256_hex(&sha256_bytes(&base));
    let mut manifest = SignedDeltaManifest {
        schema_version: 1,
        to_version: "goat2-v2.0.1".into(),
        channel: Some("stable".into()),
        platform: Some("linux-x64".into()),
        serial: Some(200),
        expires_at: None,
        deltas: vec![DeltaDescriptor {
            from_version: "goat2-v2.0.0".into(),
            to_version: "goat2-v2.0.1".into(),
            base_sha256: base_hex.clone(),
            target_sha256: encode_sha256_hex(&sha256_bytes(&target)),
            patch_sha256: encode_sha256_hex(&sha256_bytes(&patch)),
            patch_size: patch.len() as u64,
            target_size: target.len() as u64,
            url:
                "https://github.com/goat-si/goat2-releases/releases/download/goat2-v2.0.1/host.g2dt"
                    .into(),
        }],
        ed25519_signature: String::new(),
        mldsa65_signature: None,
    };
    sign_manifest(&mut manifest, &ed_kp, Some(&ml_sk));

    let plan = evaluate_delta_update_plan(
        &manifest,
        &[ed_pk],
        &trust,
        &DeltaPlanRequest {
            origin_url: &origin,
            current_version: "goat2-v2.0.0",
            installed_base_sha256: &base_hex,
            expected_to_version: Some("goat2-v2.0.1"),
            expected_platform: Some("linux-x64"),
            min_serial: Some(200),
            now_unix_millis: None,
            target_policy: release_source::TargetPolicy::default(),
        },
    )
    .unwrap();
    let DeltaUpdatePlan::ApplyDelta { descriptor, .. } = plan else {
        panic!("expected ApplyDelta plan");
    };

    let apply_opts = ApplyOptions::from_descriptor(&descriptor, DeltaLimits::default()).unwrap();
    let outcome = apply_delta_file(&base_path, &patch_path, &out_path, &apply_opts).unwrap();
    assert_eq!(outcome.target_sha256, sha256_bytes(&target));
    assert_eq!(fs::read(&out_path).unwrap(), target);
}

/// A manifest the release tooling signed (TypeScript, both keys) passes the host's own checks.
#[test]
fn a_manifest_signed_by_the_release_tooling_verifies_here() {
    let goldens: serde_json::Value = serde_json::from_str(include_str!(
        "../../../goat2-host-kit/src/delta_ota/testdata/g2dt-interop.json"
    ))
    .unwrap();
    let text = |key: &str| goldens[key].as_str().unwrap();
    let mut manifest: SignedDeltaManifest = serde_json::from_str(text("manifest")).unwrap();
    let keys = [text("ed25519PublicKeyPem").as_bytes().to_vec()];
    let trust = pq::Trust {
        key: Some(pq::parse_public_key_pem(text("mldsa65PublicKeyPem").as_bytes()).unwrap()),
        policy: pq::Policy::Require,
    };
    let origin = Url::parse(&manifest.deltas[0].url).unwrap();
    verify_signed_delta_manifest(&manifest, &keys, &trust, &origin).unwrap();
    manifest.serial = Some(1);
    let error = verify_signed_delta_manifest(&manifest, &keys, &trust, &origin).unwrap_err();
    assert!(matches!(error, DeltaError::SignatureInvalid(_)), "{error}");
}
