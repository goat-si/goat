use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use goat2_contracts::{
    MediaEditImageArgs, MediaGenerateImageArgs, MediaGenerateVideoArgs, MediaKind,
    MediaProviderChoice, MediaVideoKeyframe, RuntimeMode, SecretPlaintext, SecretScope, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use goat2_host_secrets::{CreateManagedSecretInput, ManagedSecretsVault, system_clock};
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};

use crate::capabilities::{SECRET_GEMINI_API_KEY, SECRET_OPENAI_API_KEY, SECRET_XAI_API_KEY};
use crate::context::MediaExecutionContext;
use crate::download::{DownloadPolicy, download_media_url, is_globally_routable_ip};
use crate::error::MediaGenError;
use crate::imaging;
use crate::inputs::{InputRoots, read_image_input};
use crate::providers::ProviderEndpoints;
use crate::save_path::{SavePathPolicy, validate_output_path};
use crate::service::MediaGenService;
use crate::validate::{validate_edit_image, validate_generate_image, validate_generate_video};

fn make_rgba_png(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba(px));
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn make_fake_mp4() -> Vec<u8> {
    let mut bytes = Vec::from(&b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom"[..]);
    bytes.extend_from_slice(&[0u8; 64]);
    bytes
}

fn test_policy(ws: &std::path::Path, data: &std::path::Path) -> SavePathPolicy {
    SavePathPolicy {
        workspace_root: Some(ws.to_path_buf()),
        data_dir: Some(data.to_path_buf()),
        runtime_mode: RuntimeMode::ApprovalRequired,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
    }
}

fn setup_host_dirs() -> (
    tempfile::TempDir,
    std::path::PathBuf,
    std::path::PathBuf,
    ThreadId,
    Arc<AssetService>,
) {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("workspace");
    let thread_id = ThreadId::new("thr_media_test_1");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&ws_dir).unwrap();
    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(store);
    let engine: goat2_contracts::EngineConfig = serde_json::from_value(serde_json::json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": ws_dir.display().to_string(),
    }))
    .unwrap();
    store
        .create(
            &thread_id,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "media-gen test".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: goat2_contracts::FollowUpMode::Steer,
                bot_work_kind: None,
                google_workspace_connectors: None,
            },
        )
        .unwrap();
    let assets = Arc::new(AssetService::new(
        data_dir.join("threads"),
        store,
        Some(data_dir.clone()),
    ));
    (tmp, data_dir, ws_dir, thread_id, assets)
}

fn seed_vault_secret(data_dir: &std::path::Path, name: &str, value: &str) {
    let vault = ManagedSecretsVault::open(data_dir.join("secrets"), system_clock()).unwrap();
    vault
        .create(CreateManagedSecretInput {
            name: name.to_owned(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new(value),
        })
        .unwrap();
}

#[test]
fn offline_validation_rejects_sunset_and_unsupported_capabilities_at_0ms() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let data = tmp.path().join("data");
    std::fs::create_dir_all(&ws).unwrap();
    let policy = test_policy(&ws, &data);

    // 1. OpenAI Sora video is permanently sunset.
    let sora_err = validate_generate_video(
        &MediaGenerateVideoArgs {
            prompt: "cinematic waves at dusk".into(),
            provider: Some(MediaProviderChoice::OpenAi),
            model: None,
            image_path: None,
            last_frame_path: None,
            keyframes: vec![],
            reference_images: vec![],
            duration_seconds: Some(6),
            aspect_ratio: Some("16:9".into()),
            resolution: Some("720p".into()),
            audio: None,
            source_video_path: None,
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(sora_err.code(), "model_shutdown");

    // 2. local_cli is rejected in BYOK direct path.
    let cli_err = validate_generate_image(
        &MediaGenerateImageArgs {
            quality: None,
            prompt: "a clean monochrome icon".into(),
            provider: Some(MediaProviderChoice::LocalCli),
            model: None,
            reference_images: vec![],
            aspect_ratio: None,
            resolution: None,
            transparent_background: None,
            output_format: None,
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(cli_err.code(), "capability_unsupported");

    // 3. xAI image rejects transparent_background and mask_path.
    let xai_trans = validate_generate_image(
        &MediaGenerateImageArgs {
            quality: None,
            prompt: "a geometric mark".into(),
            provider: Some(MediaProviderChoice::Xai),
            model: Some("grok-imagine-image-2.0".into()),
            reference_images: vec![],
            aspect_ratio: None,
            resolution: None,
            transparent_background: Some(true),
            output_format: Some("png".into()),
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(xai_trans.code(), "capability_unsupported");

    let xai_mask = validate_edit_image(
        &MediaEditImageArgs {
            quality: None,
            prompt: "replace sky".into(),
            provider: Some(MediaProviderChoice::Xai),
            model: Some("grok-imagine-image-2.0".into()),
            reference_images: vec!["photo.png".into()],
            mask_path: Some("mask.png".into()),
            aspect_ratio: None,
            resolution: None,
            transparent_background: None,
            output_format: None,
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(xai_mask.code(), "capability_unsupported");

    // 4. transparent_background + jpeg conflict.
    let jpeg_conflict = validate_generate_image(
        &MediaGenerateImageArgs {
            quality: None,
            prompt: "transparent emblem".into(),
            provider: Some(MediaProviderChoice::Google),
            model: Some("gemini-nano-banana-3".into()),
            reference_images: vec![],
            aspect_ratio: None,
            resolution: None,
            transparent_background: Some(true),
            output_format: Some("jpeg".into()),
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(jpeg_conflict.code(), "param_conflict");

    // 5. xAI reference-to-video caps at 720p.
    let r2v_1080 = validate_generate_video(
        &MediaGenerateVideoArgs {
            prompt: "character walking through rain".into(),
            provider: Some(MediaProviderChoice::Xai),
            model: Some("grok-imagine-video-1.5".into()),
            image_path: None,
            last_frame_path: None,
            keyframes: vec![],
            reference_images: vec!["ref.png".into()],
            duration_seconds: Some(6),
            aspect_ratio: Some("16:9".into()),
            resolution: Some("1080p".into()),
            audio: Some(true),
            source_video_path: None,
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(r2v_1080.code(), "param_conflict");

    // 6. xAI keyframes colliding on 1/3s grid rejected.
    let kf_collide = validate_generate_video(
        &MediaGenerateVideoArgs {
            prompt: "smooth transition".into(),
            provider: Some(MediaProviderChoice::Xai),
            model: Some("grok-imagine-video-1.5".into()),
            image_path: None,
            last_frame_path: None,
            keyframes: vec![
                MediaVideoKeyframe {
                    timestamp_seconds: 2.0,
                    image_path: "a.png".into(),
                },
                MediaVideoKeyframe {
                    timestamp_seconds: 2.1,
                    image_path: "b.png".into(),
                },
            ],
            reference_images: vec![],
            duration_seconds: Some(8),
            aspect_ratio: Some("16:9".into()),
            resolution: Some("720p".into()),
            audio: None,
            source_video_path: None,
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(kf_collide.code(), "param_conflict");

    // 7. Google Omni first+last frame duration > 10s rejected.
    let omni_two = validate_generate_video(
        &MediaGenerateVideoArgs {
            prompt: "interpolate sunrise to noon".into(),
            provider: Some(MediaProviderChoice::Google),
            model: Some("gemini-omni-1.2-flash".into()),
            image_path: Some("start.png".into()),
            last_frame_path: Some("end.png".into()),
            keyframes: vec![],
            reference_images: vec![],
            duration_seconds: Some(12),
            aspect_ratio: Some("16:9".into()),
            resolution: Some("720p".into()),
            audio: Some(true),
            source_video_path: None,
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(omni_two.code(), "param_conflict");

    // 8. outputFormat="svg" is rejected upfront before any paid API call.
    let svg_err = validate_generate_image(
        &MediaGenerateImageArgs {
            quality: None,
            prompt: "vector compass".into(),
            provider: Some(MediaProviderChoice::Google),
            model: Some("gemini-nano-banana-3".into()),
            reference_images: vec![],
            aspect_ratio: None,
            resolution: None,
            transparent_background: None,
            output_format: Some("svg".into()),
            output_path: None,
            client_request_id: None,
        },
        &policy,
        |_| true,
    )
    .unwrap_err();
    assert_eq!(svg_err.code(), "invalid_params");
}

#[test]
fn save_path_security_blocks_traversal_secrets_symlinks_data_dir_and_phone() {
    let tmp = tempfile::tempdir().unwrap();
    let temp_path = std::fs::canonicalize(tmp.path()).unwrap();
    let ws = temp_path.join("ws");
    let data = temp_path.join("data");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let policy = test_policy(&ws, &data);

    for bad in [
        "../outside.png",
        ".git/hooks/out.png",
        ".env",
        ".env.local",
        "sub/.ssh/id_rsa",
        "CON.png",
        "nested/NUL.mp4",
        "/tmp/abs.png",
    ] {
        assert!(
            matches!(
                validate_output_path(bad, &policy),
                Err(MediaGenError::PathDenied(_))
            ),
            "expected PathDenied for {bad}"
        );
    }

    // FullAccess allows safe absolute path outside data_dir, but still blocks data_dir.
    let full_policy = SavePathPolicy {
        runtime_mode: RuntimeMode::FullAccess,
        ..policy.clone()
    };
    let ok_abs = temp_path.join("exports/hero.png");
    assert!(validate_output_path(ok_abs.to_str().unwrap(), &full_policy).is_ok());
    let in_data = data.join("host.json");
    assert!(validate_output_path(in_data.to_str().unwrap(), &full_policy).is_err());

    // Paired phone is always denied host output_path writes.
    let phone_policy = SavePathPolicy {
        is_phone_caller: true,
        runtime_mode: RuntimeMode::FullAccess,
        ..policy.clone()
    };
    assert!(validate_output_path("assets/out.png", &phone_policy).is_err());

    // Plan mode is always denied host output_path writes (even relative workspace paths).
    let plan_policy = SavePathPolicy {
        is_plan_mode: true,
        runtime_mode: RuntimeMode::FullAccess,
        ..policy.clone()
    };
    assert!(matches!(
        validate_output_path("assets/out.png", &plan_policy),
        Err(MediaGenError::PathDenied(_))
    ));

    // Traversal threadId is rejected by validate_thread_id.
    assert!(crate::service::validate_thread_id(&ThreadId::new("../escape")).is_err());
    assert!(crate::service::validate_thread_id(&ThreadId::new("a/b")).is_err());
    assert!(crate::service::validate_thread_id(&ThreadId::new("thr_valid-1.2")).is_ok());

    #[cfg(unix)]
    {
        let outside = tmp.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, ws.join("linked_dir")).unwrap();
        assert!(validate_output_path("linked_dir/evil.png", &policy).is_err());
    }
}

#[test]
fn ssrf_ip_classifier_blocks_private_loopback_link_local_cgnat_and_mapped_v6() {
    for blocked in [
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1)),
        IpAddr::V4(Ipv4Addr::new(172, 16, 5, 4)),
        IpAddr::V4(Ipv4Addr::new(192, 168, 1, 1)),
        IpAddr::V4(Ipv4Addr::new(169, 254, 169, 254)),
        IpAddr::V4(Ipv4Addr::new(100, 64, 0, 1)),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6("fc00::1".parse().unwrap()),
        IpAddr::V6("fe80::1".parse().unwrap()),
        IpAddr::V6("::ffff:127.0.0.1".parse().unwrap()),
        IpAddr::V6("::ffff:169.254.169.254".parse().unwrap()),
        IpAddr::V6("64:ff9b::7f00:1".parse().unwrap()),
        IpAddr::V6("fec0::1".parse().unwrap()),
        IpAddr::V6("2001:0::1".parse().unwrap()),
        IpAddr::V6("2002:7f00:1::1".parse().unwrap()),
        IpAddr::V6("100::1".parse().unwrap()),
    ] {
        assert!(!is_globally_routable_ip(blocked), "must block {blocked}");
    }
    assert!(is_globally_routable_ip(IpAddr::V4(Ipv4Addr::new(
        93, 184, 216, 34
    ))));
}

#[test]
fn imaging_mask_lock_and_real_pixel_alpha_verification() {
    let source = make_rgba_png(4, 4, [10, 20, 30, 255]);
    let edited = make_rgba_png(4, 4, [200, 150, 100, 255]);
    let mut mask_img = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
    // Edit only pixel (1,1) (alpha=0 => apply edited pixel).
    mask_img.put_pixel(1, 1, Rgba([255, 255, 255, 0]));
    let mut mask = Vec::new();
    DynamicImage::ImageRgba8(mask_img)
        .write_to(&mut Cursor::new(&mut mask), ImageFormat::Png)
        .unwrap();

    let composited = imaging::preserve_outside_mask_sync(&source, &edited, &mask).unwrap();
    let decoded = image::load_from_memory(&composited).unwrap().to_rgba8();
    assert_eq!(decoded.get_pixel(0, 0).0, [10, 20, 30, 255]);
    assert_eq!(decoded.get_pixel(1, 1).0, [200, 150, 100, 255]);

    let opaque = make_rgba_png(2, 2, [255, 0, 0, 255]);
    let transparent = make_rgba_png(2, 2, [255, 0, 0, 0]);
    assert!(!imaging::verify_alpha(&opaque).unwrap());
    assert!(imaging::verify_alpha(&transparent).unwrap());
}

fn png_chunk(chunk_type: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    let mut out = Vec::with_capacity(12 + data.len());
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    out.extend_from_slice(&(!crc).to_be_bytes());
    out
}

fn make_crafted_png_ihdr_bomb(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::from(&b"\x89PNG\r\n\x1a\n"[..]);
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit grayscale
    out.extend_from_slice(&png_chunk(b"IHDR", &ihdr));
    // Include a minimal IDAT chunk so `PngDecoder::new` advances past header framing and
    // exercises our explicit `Limits` / `MAX_DECODE_PIXELS` guards rather than `MissingImageData`.
    out.extend_from_slice(&png_chunk(b"IDAT", &[0x78, 0x01]));
    out.extend_from_slice(&png_chunk(b"IEND", &[]));
    out
}

#[test]
fn imaging_rejects_oversized_dimension_and_pixel_bomb_images() {
    // 16385x1 is a tiny valid PNG on disk (~100 B) that exceeds MAX_DECODE_DIMENSION (16384).
    let over_width = make_rgba_png(16_385, 1, [10, 20, 30, 255]);
    assert!(
        imaging::verify_alpha(&over_width).is_err(),
        "verify_alpha must reject images exceeding max decode width"
    );
    assert!(
        imaging::compress_reference_image(&over_width, "image/png", 1024 * 1024, 1024).is_err(),
        "compress_reference_image must reject images exceeding max decode width"
    );
    let ok_small = make_rgba_png(4, 4, [10, 20, 30, 255]);
    assert!(
        imaging::preserve_outside_mask_sync(&ok_small, &over_width, &ok_small).is_err(),
        "preserve_outside_mask_sync must reject oversized edited image"
    );
    assert!(
        imaging::preserve_outside_mask_sync(&ok_small, &ok_small, &over_width).is_err(),
        "preserve_outside_mask_sync must reject oversized mask image"
    );

    // Crafted 65535x65535 PNG header bomb must be rejected by decoder limits without allocating.
    assert_eq!(imaging::image_dimensions(&over_width), Some((16_385, 1)));
    let bomb = make_crafted_png_ihdr_bomb(65_535, 65_535);
    let err = imaging::verify_alpha(&bomb).unwrap_err();
    let msg = err.to_string().to_ascii_lowercase();
    assert!(
        msg.contains("limit") || msg.contains("dimension") || msg.contains("exceed"),
        "expected limit error for pixel bomb, got: {msg}"
    );

    // 16384x4096 8-bit grayscale = 64 MiB raw (< 128 MiB max_alloc), but 67 MP (> 32 MiP cap,
    // which would expand to 256 MiB in RGBA8); must fail specifically with LimitErrorKind::DimensionError
    // BEFORE attempting to read IDAT.
    let gray_bomb = make_crafted_png_ihdr_bomb(16_384, 4_096);
    let gray_err = imaging::decode_image_bounded(&gray_bomb).expect_err(
        "pixel count above MAX_DECODE_PIXELS must be rejected even for 1-bpp grayscale",
    );
    assert!(
        matches!(
            gray_err,
            image::ImageError::Limits(ref l)
                if l.kind() == image::error::LimitErrorKind::DimensionError
        ),
        "expected LimitErrorKind::DimensionError before IDAT decoding, got: {gray_err:?}"
    );
}

#[cfg(unix)]
#[test]
fn input_reader_blocks_symlinks_and_hashes_original_bytes() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&ws).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let png = make_rgba_png(2, 2, [1, 2, 3, 255]);
    std::fs::write(ws.join("real.png"), &png).unwrap();
    std::fs::write(outside.join("secret.png"), &png).unwrap();
    std::os::unix::fs::symlink(outside.join("secret.png"), ws.join("link.png")).unwrap();

    let roots = InputRoots {
        workspace_root: Some(ws.clone()),
        thread_blobs_dir: None,
        data_dir: None,
        fenced: None,
    };
    let ok = read_image_input("real.png", &roots, 1024 * 1024).unwrap();
    assert_eq!(ok.mime_type, "image/png");
    assert_eq!(ok.sha256.len(), 64);

    let err = read_image_input("link.png", &roots, 1024 * 1024).unwrap_err();
    assert_eq!(err.code(), "path_denied");
}

#[tokio::test]
async fn strict_ssrf_blocks_http_and_loopback_urls() {
    let err = download_media_url(
        "http://127.0.0.1:9/clip.mp4",
        HeaderMap::new(),
        1024,
        DownloadPolicy::strict(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code(), "ssrf_blocked");
}

#[tokio::test]
async fn mock_http_openai_google_xai_end_to_end_and_idempotency() {
    let (_tmp, data_dir, ws_dir, thread_id, assets) = setup_host_dirs();
    let canary_openai = "sk-canary-openai-secret-9988776655";
    let canary_google = "AIzaCanaryGoogleKey1234567890abcdef";
    let canary_xai = "xai-canary-secret-value-4455667788";
    seed_vault_secret(&data_dir, SECRET_OPENAI_API_KEY, canary_openai);
    seed_vault_secret(&data_dir, SECRET_GEMINI_API_KEY, canary_google);
    seed_vault_secret(&data_dir, SECRET_XAI_API_KEY, canary_xai);

    let png_transparent = make_rgba_png(8, 8, [12, 34, 56, 0]);
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_transparent);
    let mp4_bytes = make_fake_mp4();

    #[derive(Clone)]
    struct MockState {
        png_b64: String,
        mp4_bytes: Vec<u8>,
        base_url: String,
        openai_hits: Arc<AtomicUsize>,
        xai_polls: Arc<AtomicUsize>,
    }

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base_url = format!("http://{addr}");
    let openai_hits = Arc::new(AtomicUsize::new(0));
    let xai_polls = Arc::new(AtomicUsize::new(0));

    let state = MockState {
        png_b64: png_b64.clone(),
        mp4_bytes: mp4_bytes.clone(),
        base_url: base_url.clone(),
        openai_hits: openai_hits.clone(),
        xai_polls: xai_polls.clone(),
    };

    let app = Router::new()
        .route(
            "/v1/images/generations",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                assert!(headers.get("authorization").is_some());
                if body["model"].as_str().unwrap_or("").starts_with("gpt-image") {
                    st.openai_hits.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "data": [{ "b64_json": st.png_b64, "revised_prompt": "revised clean icon" }]
                    })),
                )
            }),
        )
        .route(
            "/v1/images/edits",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                // Verify xAI edits are JSON-only with data URLs.
                assert!(headers.get("authorization").is_some());
                assert!(body["images"].as_array().is_some_and(|a| !a.is_empty()));
                (
                    StatusCode::OK,
                    Json(json!({ "data": [{ "b64_json": st.png_b64 }] })),
                )
            }),
        )
        .route(
            "/v1beta/interactions",
            post(|State(st): State<MockState>, headers: HeaderMap, Json(body): Json<Value>| async move {
                assert!(headers.get("x-goog-api-key").is_some());
                if body.get("background").and_then(Value::as_bool) == Some(true) {
                    return (StatusCode::OK, Json(json!({ "id": "inter-vid-1", "status": "running" })));
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "id": "inter-img-1",
                        "status": "completed",
                        "outputs": [{ "type": "image", "mime_type": "image/png", "data": st.png_b64 }]
                    })),
                )
            }),
        )
        .route(
            "/v1beta/interactions/inter-vid-1",
            get(|State(st): State<MockState>| async move {
                (
                    StatusCode::OK,
                    Json(json!({
                        "id": "inter-vid-1",
                        "status": "completed",
                        "outputs": [{
                            "type": "video",
                            "mime_type": "video/mp4",
                            "uri": format!("{}/download/omni.mp4", st.base_url)
                        }]
                    })),
                )
            }),
        )
        .route(
            "/v1/videos/generations",
            post(|Json(body): Json<Value>| async move {
                assert_eq!(body["model"], "grok-imagine-video-1.5");
                assert_eq!(body["keyframes"].as_array().map(Vec::len), Some(1));
                (StatusCode::OK, Json(json!({ "request_id": "xai-vid-1" })))
            }),
        )
        .route(
            "/v1/videos/xai-vid-1",
            get(|State(st): State<MockState>| async move {
                let n = st.xai_polls.fetch_add(1, Ordering::SeqCst);
                if n == 0 {
                    return (StatusCode::OK, Json(json!({ "status": "pending" })));
                }
                (
                    StatusCode::OK,
                    Json(json!({
                        "status": "done",
                        "video": {
                            "url": format!("{}/download/grok.mp4", st.base_url),
                            "duration": 6,
                            "respect_moderation": true
                        }
                    })),
                )
            }),
        )
        .route(
            "/download/{name}",
            get(|State(st): State<MockState>| async move { (StatusCode::OK, st.mp4_bytes) }),
        )
        .with_state(state);

    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let endpoints = ProviderEndpoints {
        openai_base: base_url.clone(),
        google_base: base_url.clone(),
        vertex_base_template: base_url.clone(),
        allow_non_google_vertex_host: true,
        xai_base: base_url.clone(),
        download_policy: DownloadPolicy::for_loopback_test(),
        poll_interval: Duration::from_millis(10),
        poll_timeout: Duration::from_secs(5),
    };
    let svc =
        MediaGenService::with_endpoints(assets.clone(), data_dir.clone(), endpoints.clone(), false);
    let svc2 = MediaGenService::with_endpoints(assets.clone(), data_dir.clone(), endpoints, false);
    let ctx = MediaExecutionContext {
        thread_id: Some(thread_id.clone()),
        workspace_root: Some(ws_dir.clone()),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    };

    // 1. OpenAI transparent PNG + save to workspace + idempotency replay.
    let img_args = MediaGenerateImageArgs {
        quality: None,
        prompt: "minimal geometric app icon".into(),
        provider: Some(MediaProviderChoice::OpenAi),
        model: Some("gpt-image-2.6-sunburst".into()),
        reference_images: vec![],
        aspect_ratio: Some("1:1".into()),
        resolution: Some("1024x1024".into()),
        transparent_background: Some(true),
        output_format: Some("png".into()),
        output_path: Some("assets/icon.png".into()),
        client_request_id: Some("req-img-1".into()),
    };
    let (first, duplicate) = tokio::join!(
        svc.generate_image(&ctx, &img_args),
        svc2.generate_image(&ctx, &img_args)
    );
    let res1 = first.unwrap();
    assert_eq!(duplicate.unwrap().attachment_id, res1.attachment_id);
    assert_eq!(res1.kind, MediaKind::Image);
    assert_eq!(res1.provider, "openai");
    assert_eq!(res1.width, Some(8));
    assert_eq!(res1.height, Some(8));
    assert_eq!(res1.transparent_background, Some(true));
    assert!(ws_dir.join("assets/icon.png").exists());
    let serialized = serde_json::to_string(&res1).unwrap();
    assert!(!serialized.contains(canary_openai));

    // Replay same clientRequestId across a SECOND MediaGenService instance on same data_dir -> 0 extra OpenAI calls.
    let res1_replay = svc2.generate_image(&ctx, &img_args).await.unwrap();
    assert_eq!(res1_replay.attachment_id, res1.attachment_id);
    assert_eq!(openai_hits.load(Ordering::SeqCst), 1);

    // Different args with same clientRequestId -> conflict.
    let mut conflict_args = img_args.clone();
    conflict_args.prompt = "different prompt".into();
    assert_eq!(
        svc.generate_image(&ctx, &conflict_args)
            .await
            .unwrap_err()
            .code(),
        "idempotency_conflict"
    );

    // 2. Google Nano Banana 3 image generation.
    let nb3 = svc
        .generate_image(
            &ctx,
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "studio lighting ceramic vase".into(),
                provider: Some(MediaProviderChoice::Google),
                model: Some("gemini-nano-banana-3".into()),
                reference_images: vec![],
                aspect_ratio: Some("16:9".into()),
                resolution: Some("2K".into()),
                transparent_background: Some(true),
                output_format: Some("png".into()),
                output_path: None,
                client_request_id: Some("req-nb3".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(nb3.provider, "google");
    assert_eq!(nb3.model, "gemini-nano-banana-3");

    // 3. xAI JSON-only image edit referencing saved workspace PNG.
    let xai_edit = svc
        .edit_image(
            &ctx,
            &MediaEditImageArgs {
                quality: None,
                prompt: "change background to matte slate".into(),
                provider: Some(MediaProviderChoice::Xai),
                model: Some("grok-imagine-image-2.0".into()),
                reference_images: vec!["assets/icon.png".into()],
                mask_path: None,
                aspect_ratio: Some("1:1".into()),
                resolution: Some("1k".into()),
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("req-xai-edit".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(xai_edit.provider, "xai");
    assert_eq!(xai_edit.reference_count, 1);

    // 4. xAI video generation with keyframe + polling + save_path.
    let xai_vid = svc
        .generate_video(
            &ctx,
            &MediaGenerateVideoArgs {
                prompt: "slow camera orbit around sculpture".into(),
                provider: Some(MediaProviderChoice::Xai),
                model: Some("grok-imagine-video-1.5".into()),
                image_path: Some("assets/icon.png".into()),
                last_frame_path: None,
                keyframes: vec![MediaVideoKeyframe {
                    timestamp_seconds: 3.0,
                    image_path: "assets/icon.png".into(),
                }],
                reference_images: vec![],
                duration_seconds: Some(6),
                aspect_ratio: Some("16:9".into()),
                resolution: Some("720p".into()),
                audio: Some(true),
                source_video_path: None,
                output_path: Some("assets/clip.mp4".into()),
                client_request_id: Some("req-xai-vid".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(xai_vid.kind, MediaKind::Video);
    assert_eq!(xai_vid.mime_type, "video/mp4");
    assert_eq!(xai_vid.keyframe_count, 1);
    assert!(ws_dir.join("assets/clip.mp4").exists());

    // 5. Google Omni 1.2 Flash video generation + subsequent Save-to-Path call.
    let omni_vid = svc
        .generate_video(
            &ctx,
            &MediaGenerateVideoArgs {
                prompt: "rain on window glass".into(),
                provider: Some(MediaProviderChoice::Google),
                model: Some("gemini-omni-1.2-flash".into()),
                image_path: None,
                last_frame_path: None,
                keyframes: vec![],
                reference_images: vec![],
                duration_seconds: Some(5),
                aspect_ratio: Some("16:9".into()),
                resolution: Some("720p".into()),
                audio: Some(true),
                source_video_path: None,
                output_path: None,
                client_request_id: Some("req-omni-vid".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(omni_vid.provider, "google");
    assert_eq!(omni_vid.model, "gemini-omni-1.2-flash");
    let saved = svc
        .save_output_to_path(&ctx, &omni_vid.attachment_id, "assets/omni_saved.mp4")
        .unwrap();
    assert!(ws_dir.join("assets/omni_saved.mp4").exists());
    assert_eq!(saved.sha256, omni_vid.sha256);

    // Verify capabilities report configured models cleanly.
    let caps = svc.capabilities();
    assert!(
        caps.models
            .iter()
            .any(|m| m.model_id == "gemini-nano-banana-3" && m.configured)
    );
    assert!(
        caps.models
            .iter()
            .any(|m| m.model_id == "grok-imagine-video-1.5" && m.configured)
    );
    assert!(
        !serde_json::to_string(&caps)
            .unwrap()
            .contains(canary_google)
    );
    assert!(!serde_json::to_string(&caps).unwrap().contains(canary_xai));

    let thread_item = res1.library_item_id.as_ref().expect("thread item recorded");
    let library = crate::library::MediaLibrary::new(&data_dir).unwrap();
    assert_eq!(
        library.get(thread_item).unwrap().unwrap().origin,
        goat2_contracts::MediaLibraryOrigin::Thread
    );
    let studio = MediaExecutionContext {
        thread_id: None,
        workspace_root: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: true,
        fenced: None,
        may_receive: None,
    };
    let mut studio_args = img_args.clone();
    studio_args.output_path = None;
    studio_args.client_request_id = None;
    let result = svc.generate_image(&studio, &studio_args).await.unwrap();
    let item = library
        .get(result.library_item_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(item.origin, goat2_contracts::MediaLibraryOrigin::Studio);
    assert!(result.blob_path.starts_with("media-gen/library/blobs/"));
    assert_eq!(result.attachment_id, item.id);
    assert!(std::path::Path::new(&item.input_path).is_file());
    let thread_input = library.get(thread_item).unwrap().unwrap().input_path;
    let roots = InputRoots {
        workspace_root: None,
        thread_blobs_dir: None,
        data_dir: Some(data_dir.clone()),
        fenced: None,
    };
    assert!(
        read_image_input(
            &thread_input,
            &roots,
            goat2_contracts::MEDIA_GENERATED_IMAGE_MAX_BYTES
        )
        .is_ok()
    );
    let edit_args = MediaEditImageArgs {
        quality: None,
        prompt: "edit reference".into(),
        provider: serde_json::from_value(json!(nb3.provider)).unwrap(),
        model: Some(nb3.model.clone()),
        reference_images: vec![item.input_path.clone()],
        mask_path: None,
        aspect_ratio: None,
        resolution: None,
        transparent_background: None,
        output_format: None,
        output_path: None,
        client_request_id: None,
    };
    let edited = svc.edit_image(&studio, &edit_args).await.unwrap();
    let edited_item = library
        .get(edited.library_item_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert_eq!(
        edited_item.source_item_id.as_deref(),
        Some(item.id.as_str())
    );
    studio_args.output_path = Some("/tmp/denied.png".into());
    assert_eq!(
        svc.generate_image(&studio, &studio_args)
            .await
            .unwrap_err()
            .code(),
        "path_denied"
    );
    assert_eq!(
        svc.save_output_to_path(&studio, &result.attachment_id, "out.png")
            .unwrap_err()
            .code(),
        "invalid_params"
    );

    // A studio output lives only in the library: when its record cannot be written the request
    // fails instead of reporting a result nobody can find, and a retry with the same key stores the
    // already generated output again without a second (paid) provider call.
    let index = data_dir.join("media-gen/library/index.json");
    let index_backup = std::fs::read(&index).unwrap();
    std::fs::remove_file(&index).unwrap();
    std::fs::create_dir(&index).unwrap();
    studio_args.output_path = None;
    studio_args.client_request_id = Some("studio-retry-1".into());
    let calls_before = openai_hits.load(Ordering::SeqCst);
    assert_eq!(
        svc.generate_image(&studio, &studio_args)
            .await
            .unwrap_err()
            .code(),
        "storage_error"
    );
    assert_eq!(openai_hits.load(Ordering::SeqCst), calls_before + 1);
    std::fs::remove_dir(&index).unwrap();
    std::fs::write(&index, &index_backup).unwrap();
    let recovered = svc.generate_image(&studio, &studio_args).await.unwrap();
    assert_eq!(
        openai_hits.load(Ordering::SeqCst),
        calls_before + 1,
        "retry must not call the provider again"
    );
    assert!(
        library
            .get(recovered.library_item_id.as_deref().unwrap())
            .unwrap()
            .is_some()
    );
    let replay = svc.generate_image(&studio, &studio_args).await.unwrap();
    assert_eq!(replay.library_item_id, recovered.library_item_id);
    assert_eq!(openai_hits.load(Ordering::SeqCst), calls_before + 1);

    // A library full of starred items refuses a new studio output. The file written for it is
    // removed again, so retries do not pile up files no record points at, and a retry after the
    // library has room still stores the already generated output without a second provider call.
    let blobs = data_dir.join("media-gen/library/blobs");
    let count_blobs = || std::fs::read_dir(&blobs).unwrap().count();
    let index_backup = std::fs::read(&index).unwrap();
    let starred = library
        .get(recovered.library_item_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    let items: Vec<_> = (0..5000u32)
        .map(|n| {
            let mut entry = starred.clone();
            entry.id = format!("ml_{n:032x}");
            entry.saved = true;
            entry
        })
        .collect();
    std::fs::write(
        &index,
        serde_json::to_vec(&json!({ "version": 1, "items": items })).unwrap(),
    )
    .unwrap();
    let blobs_before = count_blobs();
    studio_args.client_request_id = Some("studio-full-1".into());
    for attempt in 0..3 {
        assert_eq!(
            svc.generate_image(&studio, &studio_args)
                .await
                .unwrap_err()
                .code(),
            "storage_error"
        );
        assert_eq!(
            count_blobs(),
            blobs_before,
            "attempt {attempt} left a file behind"
        );
    }
    assert_eq!(openai_hits.load(Ordering::SeqCst), calls_before + 2);
    std::fs::write(&index, &index_backup).unwrap();
    let stored = svc.generate_image(&studio, &studio_args).await.unwrap();
    assert_eq!(openai_hits.load(Ordering::SeqCst), calls_before + 2);
    let stored = library
        .get(stored.library_item_id.as_deref().unwrap())
        .unwrap()
        .unwrap();
    assert!(std::path::Path::new(&stored.input_path).is_file());
    assert_eq!(count_blobs(), blobs_before + 1);

    server.abort();
}

fn test_video_request(model: &str) -> crate::validate::ValidatedVideoRequest {
    crate::validate::ValidatedVideoRequest {
        profile: crate::capabilities::find_model(model).unwrap(),
        prompt: "test".into(),
        image_path: None,
        last_frame_path: None,
        keyframes: vec![],
        reference_images: vec![],
        duration_seconds: 6,
        aspect_ratio: None,
        resolution: None,
        audio: None,
        source_video_path: None,
        output_path: None,
    }
}

#[tokio::test]
async fn vertex_rejects_invalid_authority_before_network() {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new().fallback(move || {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            "{}"
        }
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let endpoints = ProviderEndpoints {
        vertex_base_template: base,
        ..Default::default()
    };
    let req = test_video_request("veo-3.1-generate-001");
    let secret = SecretPlaintext::new("test");
    for (project, location) in [
        ("valid-project", "evil.example#"),
        ("valid-project", "x@evil"),
        ("valid-project", "a/b"),
        ("evil.example#", "us-central1"),
        ("p@x", "us-central1"),
        ("a/b", "us-central1"),
        ("my project", "us-central1"),
        ("..", "us-central1"),
        ("-abcde", "us-central1"),
        ("valid-project", "-us-central1"),
        ("valid-project", "us-central1"),
    ] {
        let err = crate::providers::google::run_video_vertex_veo(
            &req, None, None, &secret, project, location, &endpoints,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(err, MediaGenError::InvalidRequest(_)),
            "{project}, {location}: {err}"
        );
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    let mut mock_endpoints = endpoints.clone();
    mock_endpoints.allow_non_google_vertex_host = true;
    let err = crate::providers::google::run_video_vertex_veo(
        &req,
        None,
        None,
        &secret,
        "valid-project",
        "us-central1",
        &mock_endpoints,
    )
    .await
    .unwrap_err();
    assert!(!matches!(err, MediaGenError::InvalidRequest(_)));
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    server.abort();
}

#[tokio::test]
async fn oversized_video_submit_is_rejected() {
    let app = Router::new().route(
        "/v1/videos/generations",
        post(|| async { "x".repeat(3 * 1024 * 1024) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let endpoints = ProviderEndpoints {
        xai_base: base,
        ..Default::default()
    };
    let req = test_video_request("grok-imagine-video-1.5");
    let err = crate::providers::xai::run_video(
        &req,
        None,
        None,
        &[],
        &[],
        None,
        &SecretPlaintext::new("test"),
        &endpoints,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(err, MediaGenError::Provider(ref message) if message.contains("response too large")),
        "{err}"
    );
    server.abort();
}

#[tokio::test]
async fn in_flight_conflict_and_cancellation_release_reservation() {
    use crate::idempotency::{Begin, IdempotencyCache};
    let cache = IdempotencyCache::default();
    let guard = match cache.begin("key", "same").await.unwrap() {
        Begin::Reserved(guard) => guard,
        Begin::Cached(_) => panic!("unexpected cache hit"),
    };
    assert!(matches!(
        cache.begin("key", "different").await,
        Err(MediaGenError::IdempotencyConflict(_))
    ));
    let waiting = cache.begin("key", "same");
    tokio::pin!(waiting);
    assert!(
        tokio::time::timeout(Duration::from_millis(20), &mut waiting)
            .await
            .is_err()
    );
    drop(guard);
    // The waiter never re-submits on its own: the first request may already have been billed.
    assert!(matches!(
        waiting.await,
        Err(MediaGenError::IdempotencyConflict(_))
    ));
    // The key is free again, so an explicit client retry can submit.
    assert!(matches!(
        cache.begin("key", "same").await.unwrap(),
        Begin::Reserved(_)
    ));
}

#[tokio::test]
async fn oversized_chunked_response_is_rejected() {
    let app = Router::new().route(
        "/",
        get(|| async {
            let chunks = (0..3).map(|_| Ok::<_, std::io::Error>(vec![b'x'; 1024 * 1024]));
            axum::body::Body::from_stream(futures_util::stream::iter(chunks))
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let response = reqwest::get(url).await.unwrap();
    assert!(response.content_length().is_none());
    let err = crate::providers::read_body_limited(response, 2 * 1024 * 1024)
        .await
        .unwrap_err();
    assert!(
        matches!(err, MediaGenError::Provider(ref message) if message.contains("response too large"))
    );
    server.abort();
}

/// A cancelled job (its future dropped: the HTTP client went away and axum dropped the handler)
/// gives its image slot back at once, so later jobs are not stuck behind a vendor call nobody waits for.
#[tokio::test]
async fn dropped_jobs_release_their_image_slots() {
    let (_tmp, data_dir, ws_dir, thread_id, assets) = setup_host_dirs();
    seed_vault_secret(&data_dir, SECRET_OPENAI_API_KEY, "sk-test-slot-release");

    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    // The vendor accepts every request and never answers.
    let app = Router::new().route(
        "/v1/images/generations",
        post(move || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                std::future::pending::<()>().await;
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let endpoints = ProviderEndpoints {
        openai_base: base_url,
        download_policy: DownloadPolicy::for_loopback_test(),
        ..Default::default()
    };
    let svc = Arc::new(MediaGenService::with_endpoints(
        assets, data_dir, endpoints, false,
    ));
    let ctx = MediaExecutionContext {
        thread_id: Some(thread_id),
        workspace_root: Some(ws_dir),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    };
    let args = MediaGenerateImageArgs {
        quality: None,
        prompt: "slot test".into(),
        provider: Some(MediaProviderChoice::OpenAi),
        model: Some("gpt-image-2.6-sunburst".into()),
        reference_images: vec![],
        aspect_ratio: None,
        resolution: None,
        transparent_background: None,
        output_format: None,
        output_path: None,
        client_request_id: None,
    };
    let start = |svc: Arc<MediaGenService>| {
        let (ctx, args) = (ctx.clone(), args.clone());
        tokio::spawn(async move { svc.generate_image(&ctx, &args).await })
    };
    let wait_for_hits = |want: usize| {
        let hits = hits.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while hits.load(Ordering::SeqCst) < want {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .is_ok()
        }
    };

    let max = crate::service::MAX_CONCURRENT_IMAGE_JOBS;
    let holders: Vec<_> = (0..max).map(|_| start(svc.clone())).collect();
    assert!(
        wait_for_hits(max).await,
        "every slot holder reached the vendor"
    );

    // All slots are taken: one more job waits for a slot and never reaches the vendor.
    let queued = start(svc.clone());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(hits.load(Ordering::SeqCst), max);

    for holder in &holders {
        holder.abort();
    }
    for holder in holders {
        assert!(holder.await.unwrap_err().is_cancelled());
    }
    assert!(
        wait_for_hits(max + 1).await,
        "a dropped job must release its slot so the queued job reaches the vendor"
    );

    queued.abort();
    server.abort();
}

#[tokio::test]
async fn byok_circuit_breaker_trips_fails_fast_deprioritizes_auto_and_resets_on_key_update() {
    use crate::circuit_breaker::{ByokCircuitBreaker, ByokCircuitConfig};
    use goat2_contracts::MediaProviderCircuitState;

    let (_tmp, data_dir, ws_dir, thread_id, assets) = setup_host_dirs();
    seed_vault_secret(&data_dir, SECRET_OPENAI_API_KEY, "sk-openai-breaker-test");
    seed_vault_secret(&data_dir, SECRET_GEMINI_API_KEY, "gm-google-breaker-test");

    let google_hits = Arc::new(AtomicUsize::new(0));
    let openai_hits = Arc::new(AtomicUsize::new(0));
    let google_counter = google_hits.clone();
    let openai_counter = openai_hits.clone();
    let png_b64 =
        base64::engine::general_purpose::STANDARD.encode(make_rgba_png(8, 8, [10, 20, 30, 255]));
    let openai_png = png_b64.clone();

    let app = Router::new()
        .route(
            "/v1beta/interactions",
            post(move || {
                let counter = google_counter.clone();
                let data = png_b64.clone();
                async move {
                    let hit = counter.fetch_add(1, Ordering::SeqCst);
                    if hit < 2 {
                        (
                            StatusCode::SERVICE_UNAVAILABLE,
                            Json(json!({"error": {"message": "upstream unavailable"}})),
                        )
                    } else {
                        (
                            StatusCode::OK,
                            Json(json!({
                                "id": "inter-img-breaker",
                                "status": "completed",
                                "outputs": [{
                                    "type": "image",
                                    "mime_type": "image/png",
                                    "data": data,
                                }]
                            })),
                        )
                    }
                }
            }),
        )
        .route(
            "/v1/images/generations",
            post(move || {
                let counter = openai_counter.clone();
                let data = openai_png.clone();
                async move {
                    counter.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        Json(json!({
                            "data": [{ "b64_json": data }]
                        })),
                    )
                }
            }),
        );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let endpoints = ProviderEndpoints {
        openai_base: base_url.clone(),
        google_base: base_url,
        download_policy: DownloadPolicy::for_loopback_test(),
        ..Default::default()
    };
    let breaker = ByokCircuitBreaker::new(ByokCircuitConfig {
        failure_threshold: 2,
        window: Duration::from_secs(60),
        cooldown: Duration::from_secs(60),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_providers: 16,
    })
    .unwrap();
    let svc = MediaGenService::with_endpoints(assets, data_dir, endpoints, false)
        .with_circuit_breaker(breaker);
    let ctx = MediaExecutionContext {
        thread_id: Some(thread_id),
        workspace_root: Some(ws_dir),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    };

    let google_args = MediaGenerateImageArgs {
        quality: None,
        prompt: "minimal geometric mark".into(),
        provider: Some(MediaProviderChoice::Google),
        model: None,
        reference_images: vec![],
        aspect_ratio: None,
        resolution: None,
        transparent_background: None,
        output_format: None,
        output_path: None,
        client_request_id: None,
    };

    // 1. Two upstream 503 failures trip Google's BYOK circuit breaker.
    let err1 = svc.generate_image(&ctx, &google_args).await.unwrap_err();
    assert_eq!(err1.code(), "provider_error");
    let err2 = svc.generate_image(&ctx, &google_args).await.unwrap_err();
    assert_eq!(err2.code(), "provider_error");
    assert_eq!(google_hits.load(Ordering::SeqCst), 2);

    // 2. Third explicit Google call fails fast with CircuitOpen and zero extra upstream HTTP hits.
    let err3 = svc.generate_image(&ctx, &google_args).await.unwrap_err();
    match err3 {
        MediaGenError::CircuitOpen(ref open) => {
            assert_eq!(open.provider, "google");
            assert_eq!(open.state, MediaProviderCircuitState::Open);
            assert!(open.retry_after_ms > 0);
        }
        other => panic!("expected CircuitOpen, got {other:?}"),
    }
    assert_eq!(google_hits.load(Ordering::SeqCst), 2);

    // 3. Operator capabilities_live() exposes circuit.state=Open while keeping ready=true.
    let caps = svc.capabilities_live().await;
    let google_status = caps
        .providers
        .iter()
        .find(|p| p.provider == "google")
        .expect("google provider status");
    assert!(
        google_status.ready,
        "open circuit must not report provider unconfigured"
    );
    let circuit = google_status
        .circuit
        .as_ref()
        .expect("circuit telemetry present");
    assert_eq!(circuit.state, MediaProviderCircuitState::Open);
    assert!(circuit.retry_after_ms.unwrap_or(0) > 0);

    // 4. Auto route deprioritizes tripped Google and succeeds via healthy OpenAI.
    let auto_args = MediaGenerateImageArgs {
        provider: Some(MediaProviderChoice::Auto),
        ..google_args.clone()
    };
    let auto_res = svc
        .generate_image(&ctx, &auto_args)
        .await
        .expect("auto fallback to openai");
    assert_eq!(auto_res.provider, "openai");
    assert_eq!(openai_hits.load(Ordering::SeqCst), 1);
    assert_eq!(google_hits.load(Ordering::SeqCst), 2);

    // 5. Updating the Google API key resets the breaker immediately so the next Google call succeeds.
    svc.set_provider_api_key("google", "gm-google-rotated-key")
        .await
        .expect("rotate google key");
    let after_reset = svc
        .generate_image(&ctx, &google_args)
        .await
        .expect("google recovers after operator key update");
    assert_eq!(after_reset.provider, "google");
    assert_eq!(google_hits.load(Ordering::SeqCst), 3);

    // 6. Deleting a provider API key also resets an open circuit so stale telemetry never lingers.
    let breaker2 = svc.circuit_snapshot("google");
    assert_eq!(
        breaker2.map(|s| s.state),
        Some(MediaProviderCircuitState::Closed)
    );
    // Trip OpenAI manually via breaker reset/delete check on a fresh service instance.
    let (_tmp2, data_dir2, ws_dir2, thread_id2, assets2) = setup_host_dirs();
    seed_vault_secret(&data_dir2, SECRET_OPENAI_API_KEY, "sk-bad-vault-key");
    let breaker_del = ByokCircuitBreaker::new(ByokCircuitConfig {
        failure_threshold: 1,
        window: Duration::from_secs(60),
        cooldown: Duration::from_secs(60),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_providers: 16,
    })
    .unwrap();
    let app_401 = Router::new().route(
        "/v1/images/generations",
        post(|| async {
            (
                StatusCode::UNAUTHORIZED,
                Json(json!({"error": {"message": "invalid api key"}})),
            )
        }),
    );
    let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url2 = format!("http://{}", listener2.local_addr().unwrap());
    let server2 = tokio::spawn(async move {
        let _ = axum::serve(listener2, app_401).await;
    });
    let svc_del = MediaGenService::with_endpoints(
        assets2,
        data_dir2,
        ProviderEndpoints {
            openai_base: base_url2,
            download_policy: DownloadPolicy::for_loopback_test(),
            ..Default::default()
        },
        false,
    )
    .with_circuit_breaker(breaker_del);
    let ctx2 = MediaExecutionContext {
        thread_id: Some(thread_id2),
        workspace_root: Some(ws_dir2),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    };
    let oa_args = MediaGenerateImageArgs {
        provider: Some(MediaProviderChoice::OpenAi),
        model: Some("gpt-image-2.6-sunburst".into()),
        ..google_args
    };
    let _ = svc_del.generate_image(&ctx2, &oa_args).await.unwrap_err();
    assert_eq!(
        svc_del.circuit_snapshot("openai").map(|s| s.state),
        Some(MediaProviderCircuitState::Open)
    );
    let caps_after_del = svc_del
        .delete_provider_api_key("openai")
        .await
        .expect("delete provider api key");
    let oa_status = caps_after_del
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .expect("openai status");
    assert!(
        oa_status
            .circuit
            .as_ref()
            .is_none_or(|c| c.state == MediaProviderCircuitState::Closed),
        "delete_provider_api_key must reset open circuit telemetry: {:?}",
        oa_status.circuit
    );

    server2.abort();
    server.abort();
}

#[tokio::test]
async fn byok_circuit_breaker_does_not_trip_on_http_400_client_errors() {
    use crate::circuit_breaker::{ByokCircuitBreaker, ByokCircuitConfig};

    let (_tmp, data_dir, ws_dir, thread_id, assets) = setup_host_dirs();
    seed_vault_secret(&data_dir, SECRET_OPENAI_API_KEY, "sk-openai-400-test");

    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new().route(
        "/v1/images/generations",
        post(move || {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                (
                    StatusCode::BAD_REQUEST,
                    Json(json!({"error": {"message": "unsupported size parameter"}})),
                )
            }
        }),
    );

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let endpoints = ProviderEndpoints {
        openai_base: base_url,
        download_policy: DownloadPolicy::for_loopback_test(),
        ..Default::default()
    };
    let breaker = ByokCircuitBreaker::new(ByokCircuitConfig {
        failure_threshold: 2,
        window: Duration::from_secs(60),
        cooldown: Duration::from_secs(60),
        half_open_max_probes: 1,
        half_open_success_threshold: 1,
        max_tracked_providers: 16,
    })
    .unwrap();
    let svc = MediaGenService::with_endpoints(assets, data_dir, endpoints, false)
        .with_circuit_breaker(breaker);
    let ctx = MediaExecutionContext {
        thread_id: Some(thread_id),
        workspace_root: Some(ws_dir),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    };
    let args = MediaGenerateImageArgs {
        quality: None,
        prompt: "bad client params".into(),
        provider: Some(MediaProviderChoice::OpenAi),
        model: Some("gpt-image-2.6-sunburst".into()),
        reference_images: vec![],
        aspect_ratio: None,
        resolution: None,
        transparent_background: None,
        output_format: None,
        output_path: None,
        client_request_id: None,
    };

    for _ in 0..4 {
        let err = svc.generate_image(&ctx, &args).await.unwrap_err();
        assert_eq!(
            err.code(),
            "invalid_params",
            "HTTP 400 must stay invalid_params, not trip breaker: {err}"
        );
    }
    assert_eq!(hits.load(Ordering::SeqCst), 4);
    assert!(
        svc.circuit_snapshot("openai")
            .is_none_or(|s| s.failure_count == 0),
        "client HTTP 400 errors must never increment BYOK failure_count"
    );

    server.abort();
}

/// The prompt an agent wrote in a chat holding Google Workspace data stays here when the media
/// vendor may not receive it. A refused route is asked by its own reserved id.
#[tokio::test]
async fn a_refused_receiver_gets_no_prompt() {
    let (_tmp, data_dir, ws_dir, thread_id, assets) = setup_host_dirs();
    seed_vault_secret(&data_dir, SECRET_OPENAI_API_KEY, "sk-test-receiver");
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let app = Router::new().route(
        "/v1/images/generations",
        post(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            async { StatusCode::SERVICE_UNAVAILABLE }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base_url = format!("http://{}", listener.local_addr().unwrap());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    let endpoints = ProviderEndpoints {
        openai_base: base_url,
        download_policy: DownloadPolicy::for_loopback_test(),
        ..Default::default()
    };
    let svc = MediaGenService::with_endpoints(assets, data_dir, endpoints, false);
    let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
    for allowed in [false, true] {
        let seen = asked.clone();
        let ctx = MediaExecutionContext {
            thread_id: Some(thread_id.clone()),
            workspace_root: Some(ws_dir.clone()),
            runtime_mode: RuntimeMode::FullAccess,
            is_plan_mode: false,
            is_phone_caller: false,
            fenced: None,
            may_receive: Some(crate::MediaReceiverCheck(Arc::new(move |receiver| {
                seen.lock().unwrap().push(receiver.to_owned());
                allowed
            }))),
        };
        let args = MediaGenerateImageArgs {
            prompt: "words of a mail".into(),
            provider: Some(MediaProviderChoice::OpenAi),
            model: Some("gpt-image-2.6-sunburst".into()),
            reference_images: vec![],
            aspect_ratio: None,
            resolution: None,
            quality: None,
            transparent_background: None,
            output_format: None,
            output_path: None,
            client_request_id: None,
        };
        let err = svc.generate_image(&ctx, &args).await.unwrap_err();
        assert_eq!(matches!(err, MediaGenError::WorkspaceData), !allowed);
        assert_eq!(hits.load(Ordering::SeqCst) > 0, allowed);
    }
    assert_eq!(asked.lock().unwrap()[0], "media-gen:openai");
    server.abort();
}
