//! Generation options: documented sizes, quality and output format validation, provider request
//! fields, and recording on results and library items (Media Studio options stack, PR1).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine as _;
use goat2_contracts::{
    MediaCapabilitiesResponse, MediaGenerateImageArgs, MediaKind, MediaModelCapability,
    MediaProviderChoice, RuntimeMode, SecretPlaintext, SecretScope,
};
use goat2_host_secrets::{CreateManagedSecretInput, ManagedSecretsVault, system_clock};
use serde_json::{Value, json};

use crate::capabilities::{SECRET_OPENAI_API_KEY, SECRET_XAI_API_KEY, build_capabilities};
use crate::context::MediaExecutionContext;
use crate::download::DownloadPolicy;
use crate::error::MediaGenError;
use crate::library::MediaLibrary;
use crate::providers::ProviderEndpoints;
use crate::save_path::SavePathPolicy;
use crate::service::MediaGenService;
use crate::validate::{ValidatedImageRequest, validate_generate_image};

fn args(provider: MediaProviderChoice, model: &str) -> MediaGenerateImageArgs {
    MediaGenerateImageArgs {
        prompt: "a ceramic cup".into(),
        provider: Some(provider),
        model: Some(model.into()),
        reference_images: vec![],
        aspect_ratio: None,
        resolution: None,
        quality: None,
        transparent_background: None,
        output_format: None,
        output_path: None,
        client_request_id: None,
    }
}

fn policy() -> SavePathPolicy {
    SavePathPolicy {
        workspace_root: None,
        data_dir: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
    }
}

fn validate(a: &MediaGenerateImageArgs) -> Result<ValidatedImageRequest, MediaGenError> {
    validate_generate_image(a, &policy(), |_| true)
}

fn openai(ratio: Option<&str>, resolution: Option<&str>) -> MediaGenerateImageArgs {
    let mut a = args(MediaProviderChoice::OpenAi, "gpt-image-2.6-sunburst");
    a.aspect_ratio = ratio.map(str::to_owned);
    a.resolution = resolution.map(str::to_owned);
    a
}

#[test]
fn openai_ratio_alone_maps_to_the_documented_size() {
    for (ratio, size) in [
        ("1:1", "1024x1024"),
        ("3:2", "1536x1024"),
        ("2:3", "1024x1536"),
    ] {
        let req = validate(&openai(Some(ratio), None)).unwrap();
        assert_eq!(req.resolution.as_deref(), Some(size), "{ratio}");
        assert_eq!(req.aspect_ratio.as_deref(), Some(ratio));
        // "auto" with a ratio sends the ratio's size: the ratio is the more specific choice.
        let req = validate(&openai(Some(ratio), Some("auto"))).unwrap();
        assert_eq!(req.resolution.as_deref(), Some(size), "{ratio} + auto");
    }
}

#[test]
fn openai_keeps_agent_pixel_sizes_and_accepts_a_matching_pair() {
    let req = validate(&openai(None, Some("1536x1024"))).unwrap();
    assert_eq!(req.resolution.as_deref(), Some("1536x1024"));
    let req = validate(&openai(None, Some("auto"))).unwrap();
    assert_eq!(req.resolution.as_deref(), Some("auto"));
    // Lane U sends the ratio together with its pixel size for older hosts.
    let req = validate(&openai(Some("2:3"), Some("1024x1536"))).unwrap();
    assert_eq!(req.resolution.as_deref(), Some("1024x1536"));
}

#[test]
fn openai_ratio_and_different_pixel_size_is_a_request_error() {
    let err = validate(&openai(Some("3:2"), Some("1024x1024"))).unwrap_err();
    assert!(matches!(err, MediaGenError::ParamConflict(_)), "{err:?}");
    assert!(err.to_string().contains("1536x1024"), "{err}");
}

#[test]
fn openai_advertises_only_ratios_with_a_documented_size() {
    for ratio in ["16:9", "9:16", "4:3", "3:4"] {
        let err = validate(&openai(Some(ratio), None)).unwrap_err();
        assert!(
            matches!(err, MediaGenError::InvalidRequest(_)),
            "{ratio}: {err:?}"
        );
    }
}

#[test]
fn quality_is_checked_against_the_chosen_model() {
    let mut a = openai(None, None);
    a.quality = Some("HIGH".into());
    assert_eq!(validate(&a).unwrap().quality.as_deref(), Some("high"));
    a.quality = Some("ultra".into());
    assert!(matches!(
        validate(&a).unwrap_err(),
        MediaGenError::InvalidRequest(_)
    ));

    let mut g = args(MediaProviderChoice::Google, "gemini-nano-banana-3");
    g.quality = Some("high".into());
    assert!(matches!(
        validate(&g).unwrap_err(),
        MediaGenError::UnsupportedCapability(_)
    ));

    let mut x = args(MediaProviderChoice::Xai, "grok-imagine-image-2.0");
    x.quality = Some("low".into());
    assert_eq!(validate(&x).unwrap().quality.as_deref(), Some("low"));
    x.quality = Some("high".into());
    assert!(matches!(
        validate(&x).unwrap_err(),
        MediaGenError::InvalidRequest(_)
    ));
    let mut old = args(MediaProviderChoice::Xai, "grok-imagine-image");
    old.quality = Some("low".into());
    assert!(matches!(
        validate(&old).unwrap_err(),
        MediaGenError::UnsupportedCapability(_)
    ));
}

#[test]
fn output_format_is_checked_against_the_chosen_model() {
    let mut a = openai(None, None);
    a.output_format = Some("webp".into());
    assert_eq!(validate(&a).unwrap().output_format, "webp");
    a.output_format = Some("jpg".into());
    assert_eq!(validate(&a).unwrap().output_format, "jpeg");
    a.output_format = Some("gif".into());
    assert!(matches!(
        validate(&a).unwrap_err(),
        MediaGenError::InvalidRequest(_)
    ));

    // Models without a format choice keep accepting the values agents always sent: the baseline
    // returned an image for them, and the recorded format comes from the file bytes.
    for (provider, model) in [
        (MediaProviderChoice::Xai, "grok-imagine-image-2.0"),
        (MediaProviderChoice::Google, "gemini-nano-banana-3"),
    ] {
        for format in ["png", "jpeg", "webp"] {
            let mut x = args(provider.clone(), model);
            x.output_format = Some(format.into());
            assert_eq!(
                validate(&x).unwrap().output_format,
                format,
                "{model} {format}"
            );
        }
    }
}

#[test]
fn auto_routing_keeps_models_without_a_format_choice_for_jpeg() {
    let mut a = args(MediaProviderChoice::Auto, "");
    a.model = None;
    a.output_format = Some("jpeg".into());
    let req = validate_generate_image(&a, &policy(), |name| {
        name == crate::capabilities::SECRET_GEMINI_API_KEY
    })
    .unwrap();
    assert_eq!(req.provider, "google");
}

#[test]
fn transparent_background_with_jpeg_stays_an_error() {
    for (provider, model) in [
        (MediaProviderChoice::OpenAi, "gpt-image-2.6-sunburst"),
        (MediaProviderChoice::Google, "gemini-nano-banana-3"),
    ] {
        let mut a = args(provider, model);
        a.transparent_background = Some(true);
        a.output_format = Some("jpeg".into());
        assert!(matches!(
            validate(&a).unwrap_err(),
            MediaGenError::ParamConflict(_)
        ));
    }
}

#[test]
fn undocumented_resolution_tiers_are_refused_before_spending() {
    let mut g = args(MediaProviderChoice::Google, "gemini-nano-banana-3");
    g.resolution = Some("8K".into());
    assert!(matches!(
        validate(&g).unwrap_err(),
        MediaGenError::InvalidRequest(_)
    ));
    let mut x = args(MediaProviderChoice::Xai, "grok-imagine-image-2.0");
    x.resolution = Some("1.5k".into());
    assert!(matches!(
        validate(&x).unwrap_err(),
        MediaGenError::InvalidRequest(_)
    ));
}

#[test]
fn auto_routing_skips_models_without_the_requested_quality() {
    let mut a = args(MediaProviderChoice::Auto, "");
    a.model = None;
    a.quality = Some("high".into());
    let req = validate_generate_image(&a, &policy(), |name| {
        name == SECRET_OPENAI_API_KEY || name == crate::capabilities::SECRET_GEMINI_API_KEY
    })
    .unwrap();
    assert_eq!(req.provider, "openai");
}

fn model<'a>(caps: &'a MediaCapabilitiesResponse, id: &str) -> &'a MediaModelCapability {
    caps.models.iter().find(|m| m.model_id == id).unwrap()
}

#[test]
fn capability_lists_come_from_the_profiles() {
    let caps = build_capabilities(|_| true);
    for id in ["gpt-image-2.6-sunburst", "gpt-image-2.6-flare"] {
        let m = model(&caps, id);
        assert_eq!(m.aspect_ratios, ["1:1", "3:2", "2:3"]);
        assert_eq!(m.qualities, ["auto", "low", "medium", "high"]);
        assert_eq!(m.output_formats, ["png", "jpeg", "webp"]);
        assert!(!m.output_sizes_approximate);
        let sizes: Vec<_> = m
            .output_sizes
            .iter()
            .map(|s| {
                (
                    s.aspect_ratio.as_str(),
                    s.width,
                    s.height,
                    s.resolution.clone(),
                )
            })
            .collect();
        assert_eq!(
            sizes,
            [
                ("1:1", 1024, 1024, None),
                ("3:2", 1536, 1024, None),
                ("2:3", 1024, 1536, None)
            ]
        );
        // Every advertised ratio has a size and every size's ratio is advertised.
        for s in &m.output_sizes {
            assert!(m.aspect_ratios.contains(&s.aspect_ratio));
            assert!(m.resolutions.contains(&format!("{}x{}", s.width, s.height)));
        }
    }
    let g = model(&caps, "gemini-nano-banana-3");
    assert_eq!(g.resolutions, ["1K", "2K", "4K"]);
    assert!(g.qualities.is_empty() && g.output_formats.is_empty() && g.output_sizes.is_empty());
    let x = model(&caps, "grok-imagine-image-2.0");
    assert_eq!(x.resolutions, ["1k", "2k"]);
    assert_eq!(x.qualities, ["auto", "low", "medium"]);
    assert!(x.output_formats.is_empty() && x.output_sizes.is_empty());
    assert!(model(&caps, "grok-imagine-image").qualities.is_empty());
    for video in caps.models.iter().filter(|m| m.kind == MediaKind::Video) {
        assert!(video.qualities.is_empty() && video.output_formats.is_empty());
        assert!(video.output_sizes.is_empty() && !video.output_sizes_approximate);
    }
}

#[test]
fn capability_wire_omits_empty_lists_and_reads_older_hosts() {
    let caps = build_capabilities(|_| true);
    let google = serde_json::to_value(model(&caps, "gemini-nano-banana-3")).unwrap();
    for key in [
        "outputFormats",
        "qualities",
        "outputSizes",
        "outputSizesApproximate",
    ] {
        assert!(google.get(key).is_none(), "{key} should be omitted");
    }
    let openai = serde_json::to_value(model(&caps, "gpt-image-2.6-sunburst")).unwrap();
    assert_eq!(openai["outputSizes"][1]["width"], 1536);
    assert!(openai.get("outputSizesApproximate").is_none());
    // A capability record from a host older than these fields still reads, with no choices.
    let mut old = openai.clone();
    for key in ["outputFormats", "qualities", "outputSizes"] {
        old.as_object_mut().unwrap().remove(key);
    }
    let parsed: MediaModelCapability = serde_json::from_value(old).unwrap();
    assert!(parsed.qualities.is_empty() && parsed.output_sizes.is_empty());
    assert!(!parsed.output_sizes_approximate);
}

#[test]
fn library_index_written_before_the_option_fields_still_loads() {
    let tmp = tempfile::tempdir().unwrap();
    let lib = MediaLibrary::new(tmp.path()).unwrap();
    let id = format!("ml_{:032x}", 7);
    let blob = lib
        .write_blob(&id, "png", b"\x89PNG\r\n\x1a\n0000")
        .unwrap();
    let index = json!({
        "version": 1,
        "items": [{
            "id": id,
            "kind": "image",
            "operation": "generate_image",
            "origin": "studio",
            "provider": "openai",
            "model": "gpt-image-2.6-sunburst",
            "prompt": "old item",
            "aspectRatio": "1:1",
            "mimeType": "image/png",
            "sizeBytes": 12,
            "sha256": "test",
            "createdAtMs": 5,
            "saved": true,
            "inputPath": blob.to_string_lossy(),
            "fileName": "goat-image.png"
        }]
    });
    std::fs::write(
        tmp.path().join("media-gen/library/index.json"),
        serde_json::to_vec(&index).unwrap(),
    )
    .unwrap();
    let page = lib.list(None, None, None, 10).unwrap();
    assert_eq!(page.total, 1);
    let item = &page.items[0];
    assert_eq!(item.prompt, "old item");
    assert_eq!(item.resolution, None);
    assert_eq!(item.quality, None);
    assert_eq!(item.output_format, None);
    assert_eq!(item.transparent_background, None);
}

fn seed_secret(data_dir: &std::path::Path, name: &str) {
    let vault = ManagedSecretsVault::open(data_dir.join("secrets"), system_clock()).unwrap();
    vault
        .create(CreateManagedSecretInput {
            name: name.to_owned(),
            scope: SecretScope::Global,
            domain: None,
            description: None,
            value: SecretPlaintext::new("sk-test-not-a-real-key"),
        })
        .unwrap();
}

fn transparent_png() -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 0]));
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

#[derive(Clone)]
struct Mock {
    bodies: Arc<Mutex<Vec<Value>>>,
    png_b64: String,
}

async fn start_mock() -> (String, Arc<Mutex<Vec<Value>>>) {
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let state = Mock {
        bodies: bodies.clone(),
        png_b64: base64::engine::general_purpose::STANDARD.encode(transparent_png()),
    };
    let app = Router::new()
        .route(
            "/v1/images/generations",
            post(
                |State(st): State<Mock>, Json(body): Json<Value>| async move {
                    st.bodies.lock().unwrap().push(body);
                    (
                        StatusCode::OK,
                        Json(json!({ "data": [{ "b64_json": st.png_b64 }] })),
                    )
                },
            ),
        )
        .with_state(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (base, bodies)
}

fn service(data_dir: &std::path::Path, base: &str) -> MediaGenService {
    let assets = Arc::new(goat2_host_assets::assets::AssetService::new(
        data_dir.join("threads"),
        Arc::new(goat2_host_store::LaneAStore::open(data_dir).unwrap().0),
        Some(data_dir.to_path_buf()),
    ));
    let endpoints = ProviderEndpoints {
        openai_base: base.to_owned(),
        google_base: base.to_owned(),
        vertex_base_template: base.to_owned(),
        allow_non_google_vertex_host: true,
        xai_base: base.to_owned(),
        download_policy: DownloadPolicy::for_loopback_test(),
        poll_interval: Duration::from_millis(10),
        poll_timeout: Duration::from_secs(5),
    };
    MediaGenService::with_endpoints(assets, data_dir.to_path_buf(), endpoints, false)
}

fn studio_ctx() -> MediaExecutionContext {
    MediaExecutionContext {
        thread_id: None,
        workspace_root: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    }
}

/// Regression: the OpenAI route used to send only `resolution` as `size` and ignore the ratio,
/// so choosing a ratio had no effect on the request.
#[tokio::test]
async fn openai_request_carries_the_ratio_size_and_quality_and_records_them() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    seed_secret(&data_dir, SECRET_OPENAI_API_KEY);
    seed_secret(&data_dir, SECRET_XAI_API_KEY);
    let (base, bodies) = start_mock().await;
    let svc = service(&data_dir, &base);

    let mut a = openai(Some("3:2"), None);
    a.quality = Some("high".into());
    a.output_format = Some("webp".into());
    a.transparent_background = Some(true);
    let result = svc.generate_image(&studio_ctx(), &a).await.unwrap();
    {
        let sent = bodies.lock().unwrap();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0]["size"], "1536x1024");
        assert_eq!(sent[0]["quality"], "high");
        assert_eq!(sent[0]["output_format"], "webp");
        assert_eq!(sent[0]["background"], "transparent");
    }
    assert_eq!(result.resolution.as_deref(), Some("1536x1024"));
    assert_eq!(result.quality.as_deref(), Some("high"));
    // The recorded format is read from the bytes: the mock answers with a PNG.
    assert_eq!(result.output_format.as_deref(), Some("png"));
    assert_eq!(result.transparent_background, Some(true));

    let lib = MediaLibrary::new(&data_dir).unwrap();
    let page = lib.list(None, None, None, 10).unwrap();
    let item = page
        .items
        .iter()
        .find(|i| Some(&i.id) == result.library_item_id.as_ref())
        .unwrap();
    assert_eq!(item.resolution.as_deref(), Some("1536x1024"));
    assert_eq!(item.quality.as_deref(), Some("high"));
    assert_eq!(item.output_format.as_deref(), Some("png"));
    assert_eq!(item.transparent_background, Some(true));
    assert_eq!(item.aspect_ratio.as_deref(), Some("3:2"));

    // xAI documents quality for grok-imagine-image-2.0 and no format choice.
    let mut x = args(MediaProviderChoice::Xai, "grok-imagine-image-2.0");
    x.quality = Some("medium".into());
    x.resolution = Some("2k".into());
    x.output_format = Some("jpeg".into());
    let result = svc.generate_image(&studio_ctx(), &x).await.unwrap();
    {
        let sent = bodies.lock().unwrap();
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1]["quality"], "medium");
        assert_eq!(sent[1]["resolution"], "2k");
        // xAI documents no format parameter, so none is sent.
        assert!(sent[1].get("output_format").is_none());
    }
    assert_eq!(result.quality.as_deref(), Some("medium"));
    assert_eq!(result.resolution.as_deref(), Some("2k"));
    assert_eq!(result.output_format.as_deref(), Some("png"));
    assert_eq!(result.transparent_background, None);
}

#[tokio::test]
async fn conflicting_ratio_and_size_fails_before_any_provider_call() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(&data_dir).unwrap();
    seed_secret(&data_dir, SECRET_OPENAI_API_KEY);
    let (base, bodies) = start_mock().await;
    let svc = service(&data_dir, &base);
    let err = svc
        .generate_image(&studio_ctx(), &openai(Some("2:3"), Some("1536x1024")))
        .await
        .unwrap_err();
    assert!(matches!(err, MediaGenError::ParamConflict(_)), "{err:?}");
    let mut q = openai(None, None);
    q.quality = Some("ultra".into());
    assert!(svc.generate_image(&studio_ctx(), &q).await.is_err());
    assert!(bodies.lock().unwrap().is_empty());
}
