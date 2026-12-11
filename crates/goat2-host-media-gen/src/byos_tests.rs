//! Deterministic offline tests for BYOS CLIs (`codex_cli`, `antigravity_cli`), verified
//! OpenCodex loopback routing, composite `(provider, model)` collision guards, pre-spawn
//! security boundaries, inline Vault key CRUD, and provider ON/OFF preferences.

use std::collections::HashMap;
use std::io::Cursor;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use goat2_contracts::{
    MediaEditImageArgs, MediaGenerateImageArgs, MediaProviderChoice, MediaRouteKind, RuntimeMode,
    ThreadId,
};
use goat2_host_assets::assets::AssetService;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use serde_json::{Value, json};
use tokio::sync::Mutex;

use crate::byos::antigravity_cli::AGY_STRIPPED_ENV_VARS;
use crate::byos::probe::ByosRuntime;
use crate::byos::{ByosCliRunner, CliCommandOutput, CliCommandSpec};
use crate::error::MediaGenError;
use crate::providers::ProviderEndpoints;
use crate::providers::opencodex::{LoopbackPeerVerifier, SystemLoopbackPeerVerifier};
use crate::service::{MediaExecutionContext, MediaGenService};

fn sample_png(transparent: bool) -> Vec<u8> {
    let mut img = RgbaImage::new(4, 4);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let alpha = if transparent && x == 0 && y == 0 {
            0
        } else {
            255
        };
        *px = Rgba([220, 40, 40, alpha]);
    }
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

#[derive(Default)]
struct MockCliState {
    installed: HashMap<String, PathBuf>,
    specs: Vec<CliCommandSpec>,
    codex_logged_in: bool,
    agy_logged_in: bool,
    codex_exec_output: Option<CliCommandOutput>,
    codex_write_file: Option<(PathBuf, Vec<u8>)>,
    agy_exec_output: Option<CliCommandOutput>,
    agy_write_file: Option<(PathBuf, Vec<u8>)>,
}

struct MockCliRunner {
    state: Mutex<MockCliState>,
    probe_calls: AtomicUsize,
    exec_calls: AtomicUsize,
}

impl MockCliRunner {
    fn new(state: MockCliState) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            probe_calls: AtomicUsize::new(0),
            exec_calls: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl ByosCliRunner for MockCliRunner {
    fn which(&self, program: &str) -> Option<PathBuf> {
        self.state
            .try_lock()
            .ok()
            .and_then(|s| s.installed.get(program).cloned())
    }

    async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError> {
        let mut st = self.state.lock().await;
        st.specs.push(spec.clone());
        if spec.program == "codex" && spec.args.first().map(String::as_str) == Some("login") {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            return Ok(if st.codex_logged_in {
                CliCommandOutput {
                    exit_code: Some(0),
                    stdout: "Logged in using ChatGPT\n".into(),
                    stderr: String::new(),
                }
            } else {
                CliCommandOutput {
                    exit_code: Some(1),
                    stdout: String::new(),
                    stderr: "Not logged in".into(),
                }
            });
        }
        if spec.program == "agy" && spec.args.first().map(String::as_str) == Some("login") {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            return Ok(if st.agy_logged_in {
                CliCommandOutput {
                    exit_code: Some(0),
                    stdout: "Signed in as user@example.com (Google OAuth).\n".into(),
                    stderr: String::new(),
                }
            } else {
                CliCommandOutput {
                    exit_code: Some(1),
                    stdout: String::new(),
                    stderr: "Error: Please sign in.".into(),
                }
            });
        }
        self.exec_calls.fetch_add(1, Ordering::SeqCst);
        if spec.program == "codex" {
            if let Some((path, bytes)) = st.codex_write_file.clone() {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&path, bytes).unwrap();
            }
            return Ok(st.codex_exec_output.clone().unwrap_or(CliCommandOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }));
        }
        if spec.program == "agy" {
            if let Some((path, bytes)) = st.agy_write_file.clone() {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&path, bytes).unwrap();
            }
            return Ok(st.agy_exec_output.clone().unwrap_or(CliCommandOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }));
        }
        Err(MediaGenError::Provider("unexpected mock program".into()))
    }
}

struct MockPeerVerifier {
    expected: Mutex<Option<(u32, SocketAddr)>>,
}

impl MockPeerVerifier {
    fn none() -> Arc<Self> {
        Arc::new(Self {
            expected: Mutex::new(None),
        })
    }

    fn v4(pid: u32, port: u16) -> Arc<Self> {
        Arc::new(Self {
            expected: Mutex::new(Some((
                pid,
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port),
            ))),
        })
    }
}

#[async_trait]
impl LoopbackPeerVerifier for MockPeerVerifier {
    async fn verify_connected_peer(
        &self,
        pid: u32,
        client_local: SocketAddr,
        server_peer: SocketAddr,
    ) -> bool {
        if client_local.is_ipv4() != server_peer.is_ipv4() {
            return false;
        }
        *self.expected.lock().await == Some((pid, server_peer))
    }
}

fn make_assets_and_dir() -> (tempfile::TempDir, Arc<AssetService>, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let ws_dir = data_dir.join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(store);
    let engine: goat2_contracts::EngineConfig = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": ws_dir.display().to_string(),
    }))
    .unwrap();
    store
        .create(
            &ThreadId::new("thr_byos_1"),
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "byos media-gen test".into(),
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
            },
        )
        .unwrap();
    let assets = Arc::new(AssetService::new(
        data_dir.join("threads"),
        store,
        Some(data_dir.clone()),
    ));
    (tmp, assets, data_dir)
}

fn thread_ctx(data_dir: &Path, is_plan_mode: bool, is_phone_caller: bool) -> MediaExecutionContext {
    MediaExecutionContext {
        thread_id: Some(ThreadId::new("thr_byos_1")),
        workspace_root: Some(data_dir.join("ws")),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode,
        is_phone_caller,
    }
}

fn write_runtime_port(home: &Path, json_val: &Value) {
    std::fs::create_dir_all(home).unwrap();
    let path = home.join("runtime-port.json");
    std::fs::write(&path, serde_json::to_vec(json_val).unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[derive(Clone, Default)]
struct MockHttpState {
    gen_calls: Arc<AtomicUsize>,
    edit_calls: Arc<AtomicUsize>,
    last_gen_body: Arc<Mutex<Option<Value>>>,
    last_edit_body: Arc<Mutex<Option<Value>>>,
}

async fn spawn_mock_opencodex(
    models: Vec<String>,
    html_health: bool,
) -> (u16, MockHttpState, tokio::task::JoinHandle<()>) {
    let st = MockHttpState::default();
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(sample_png(true));
    let models_json = json!({
        "object": "list",
        "data": models.into_iter().map(|id| json!({"id": id, "object": "model"})).collect::<Vec<_>>()
    });
    let app = Router::new()
        .route(
            "/healthz",
            get({
                move || async move {
                    if html_health {
                        (StatusCode::OK, "<html>not opencodex</html>").into_response()
                    } else {
                        (StatusCode::OK, Json(json!({"ok": true}))).into_response()
                    }
                }
            }),
        )
        .route(
            "/v1/models",
            get({
                let models_json = models_json.clone();
                move || async move { (StatusCode::OK, Json(models_json.clone())) }
            }),
        )
        .route(
            "/v1/images/generations",
            post({
                let png_b64 = png_b64.clone();
                move |State(st): State<MockHttpState>, Json(body): Json<Value>| {
                    let png_b64 = png_b64.clone();
                    async move {
                        st.gen_calls.fetch_add(1, Ordering::SeqCst);
                        *st.last_gen_body.lock().await = Some(body);
                        (
                            StatusCode::OK,
                            Json(json!({"data": [{"b64_json": png_b64}]})),
                        )
                    }
                }
            }),
        )
        .route(
            "/v1/images/edits",
            post({
                let png_b64 = png_b64.clone();
                move |State(st): State<MockHttpState>, Json(body): Json<Value>| {
                    let png_b64 = png_b64.clone();
                    async move {
                        st.edit_calls.fetch_add(1, Ordering::SeqCst);
                        *st.last_edit_body.lock().await = Some(body);
                        (
                            StatusCode::OK,
                            Json(json!({"data": [{"b64_json": png_b64}]})),
                        )
                    }
                }
            }),
        )
        .with_state(st.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (port, st, handle)
}

#[tokio::test]
async fn codex_cli_runs_read_only_sandbox_verifies_alpha_and_rejects_unsafe_paths() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let codex_home = data_dir.join("codex_home");
    let tid = "tid_valid_123";
    let generated = codex_home
        .join("generated_images")
        .join(tid)
        .join("exec-1.png");

    let mut installed = HashMap::new();
    installed.insert("codex".to_owned(), PathBuf::from("/usr/local/bin/codex"));
    let runner = MockCliRunner::new(MockCliState {
        installed,
        codex_logged_in: true,
        codex_write_file: Some((generated, sample_png(true))),
        codex_exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: format!("{{\"type\":\"thread.started\",\"thread_id\":\"{tid}\"}}\n"),
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let runtime = ByosRuntime {
        cli_runner: runner.clone(),
        peer_verifier: MockPeerVerifier::none(),
        opencodex_home: Some(data_dir.join("missing_ocx")),
        codex_home: Some(codex_home.clone()),
        agy_brain_dir: Some(data_dir.join("agy_brain")),
        enable_live_probes: true,
    };
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        runtime,
    );

    let res = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "--dangerously-bypass flat red star".into(),
                provider: Some(MediaProviderChoice::CodexCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: Some("1:1".into()),
                resolution: None,
                transparent_background: Some(true),
                output_format: Some("png".into()),
                output_path: None,
                client_request_id: Some("codex-alpha-1".into()),
            },
        )
        .await
        .expect("codex cli transparent png succeeds");
    assert_eq!(res.provider, "codex_cli");
    assert_eq!(res.model, "codex-cli-image");
    assert_eq!(res.transparent_background, Some(true));

    // Verify sandbox flags and `--` separator before user prompt.
    let specs = runner.state.lock().await;
    let exec_spec = specs
        .specs
        .iter()
        .find(|s| s.args.first().map(String::as_str) == Some("exec"))
        .expect("exec spec recorded");
    assert!(exec_spec.args.windows(2).any(|w| w == ["-s", "read-only"]));
    assert!(exec_spec.args.contains(&"--ephemeral".to_owned()));
    assert!(exec_spec.args.contains(&"--".to_owned()));
    drop(specs);

    // Unsafe thread_id traversal must fail closed with PathDenied.
    {
        let mut st = runner.state.lock().await;
        st.codex_exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: "{\"type\":\"thread.started\",\"thread_id\":\"../escape\"}\n".into(),
            stderr: String::new(),
        });
    }
    let err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "star".into(),
                provider: Some(MediaProviderChoice::CodexCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("codex-traversal-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "path_denied");
}

#[tokio::test]
async fn antigravity_cli_strips_acp_env_uses_plan_sandbox_and_never_falls_back_to_byok() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let brain_dir = data_dir.join("agy_brain");
    let mut installed = HashMap::new();
    installed.insert("agy".to_owned(), PathBuf::from("/usr/local/bin/agy"));
    let runner = MockCliRunner::new(MockCliState {
        installed,
        agy_logged_in: true,
        agy_exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "conversation_id": "conv_denied_1",
                "status": "SUCCESS",
                "response": "",
                "denied_actions": [{"action": "command", "display_name": "Bash"}]
            })
            .to_string(),
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let runtime = ByosRuntime {
        cli_runner: runner.clone(),
        peer_verifier: MockPeerVerifier::none(),
        opencodex_home: Some(data_dir.join("missing_ocx")),
        codex_home: Some(data_dir.join("codex_home")),
        agy_brain_dir: Some(brain_dir),
        enable_live_probes: true,
    };
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        runtime,
    );
    // Even with a paid BYOK key stored in Vault, explicit antigravity_cli MUST NOT silently bill BYOK!
    svc.set_provider_api_key("openai", "sk-never-bill-this")
        .await
        .unwrap();

    // 1. Denied non-image action -> SafetyBlocked (no silent BYOK fallback).
    let err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "/evil run bash".into(),
                provider: Some(MediaProviderChoice::AntigravityCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: Some("1:1".into()),
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("agy-denied-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "content_policy_refused");

    // Inspect recorded CLI args & env stripping.
    {
        let st = runner.state.lock().await;
        let exec_spec = st
            .specs
            .iter()
            .find(|s| s.program == "agy" && s.args.contains(&"-p".to_owned()))
            .expect("agy exec recorded");
        assert!(exec_spec.args.contains(&"--sandbox".to_owned()));
        assert!(exec_spec.args.windows(2).any(|w| w == ["--mode", "plan"]));
        assert!(
            !exec_spec
                .args
                .contains(&"--dangerously-skip-permissions".to_owned())
        );
        assert!(
            !exec_spec
                .args
                .contains(&"--disable-slash-commands".to_owned())
        );
        let p_idx = exec_spec.args.iter().position(|a| a == "-p").unwrap();
        assert!(p_idx > 0, "flags must precede -p");
        assert!(
            !exec_spec.args[p_idx + 1].starts_with('/'),
            "prompt framing must prevent slash-command expansion at position 0"
        );
        for var in AGY_STRIPPED_ENV_VARS {
            assert!(
                exec_spec.env_remove.iter().any(|v| v == var),
                "missing stripped ACP env var {var}"
            );
        }
    }

    // 2. Structured 429 RESOURCE_EXHAUSTED -> QuotaExceeded (zero silent BYOK fallback).
    {
        let mut st = runner.state.lock().await;
        st.agy_exec_output = Some(CliCommandOutput {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: r#"AGY_ERROR: {"short_error":"rate limited","status":"RESOURCE_EXHAUSTED","retryable":true}"#.into(),
        });
    }
    let err429 = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "clean studio lamp".into(),
                provider: Some(MediaProviderChoice::AntigravityCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("agy-429-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err429.code(), "quota_exceeded");

    // 3. transparentBackground on antigravity_cli rejected upfront BEFORE spawning CLI.
    let before = runner.exec_calls.load(Ordering::SeqCst);
    let err_alpha = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "icon".into(),
                provider: Some(MediaProviderChoice::AntigravityCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: Some(true),
                output_format: None,
                output_path: None,
                client_request_id: Some("agy-alpha-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err_alpha.code(), "capability_unsupported");
    assert_eq!(runner.exec_calls.load(Ordering::SeqCst), before);
}

#[tokio::test]
async fn opencodex_peer_verification_blocks_spoof_stale_nonloopback_and_enforces_collision_guard() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let ocx_home = data_dir.join("ocx_home");
    let (port, mock_http, server) = spawn_mock_opencodex(
        vec![
            "gpt-image-2.6-sunburst".into(),
            "cursor/gemini-3-pro-image-preview".into(),
            "sora-2-video".into(),
        ],
        false,
    )
    .await;

    // Case A: Non-loopback hostname -> rejected (0 HTTP calls).
    write_runtime_port(
        &ocx_home,
        &json!({"hostname": "192.168.1.50", "port": port, "pid": 4242}),
    );
    let svc_non_loopback = MediaGenService::with_byos_runtime(
        assets.clone(),
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: MockCliRunner::new(MockCliState::default()),
            peer_verifier: MockPeerVerifier::v4(4242, port),
            opencodex_home: Some(ocx_home.clone()),
            codex_home: None,
            agy_brain_dir: None,
            enable_live_probes: true,
        },
    );
    svc_non_loopback.invalidate_live_capabilities_cache().await;
    let caps_bad_host = svc_non_loopback.capabilities_live().await;
    assert!(
        !caps_bad_host
            .models
            .iter()
            .any(|m| m.provider == "opencodex")
    );

    // Case B: Live PID does NOT own listening socket on `port` (PID reuse / wrong listener) -> refused.
    write_runtime_port(
        &ocx_home,
        &json!({"hostname": "127.0.0.1", "port": port, "pid": 9999}),
    );
    svc_non_loopback.invalidate_live_capabilities_cache().await;
    let caps_wrong_pid = svc_non_loopback.capabilities_live().await;
    assert!(
        !caps_wrong_pid
            .models
            .iter()
            .any(|m| m.provider == "opencodex")
    );

    // Case C: Verified socket-bound PID -> discovers image models (excludes sora video), executes JSON images[].
    write_runtime_port(
        &ocx_home,
        &json!({"hostname": "127.0.0.1", "port": port, "pid": 4242}),
    );
    svc_non_loopback.invalidate_live_capabilities_cache().await;
    let caps_ok = svc_non_loopback.capabilities_live().await;
    assert!(caps_ok.models.iter().any(|m| m.provider == "opencodex"
        && m.model_id == "cursor/gemini-3-pro-image-preview"
        && m.route_kind == Some(MediaRouteKind::OpenCodex)));
    assert!(!caps_ok.models.iter().any(|m| m.model_id == "sora-2-video"));

    // Collision guard: store OPENAI_API_KEY so `gpt-image-2.6-sunburst` is active on BOTH BYOK & OpenCodex.
    svc_non_loopback
        .set_provider_api_key("openai", "sk-collision-test")
        .await
        .unwrap();
    let collision_err = svc_non_loopback
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "minimal watch".into(),
                provider: None,
                model: Some("gpt-image-2.6-sunburst".into()),
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("ocx-collision-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(collision_err.code(), "param_conflict");
    assert_eq!(mock_http.gen_calls.load(Ordering::SeqCst), 0);

    // Explicit provider=opencodex disambiguates cleanly and sends JSON images[] + aspect_ratio on edit.
    let ref_path = data_dir.join("ws").join("ref.png");
    std::fs::write(&ref_path, sample_png(false)).unwrap();
    let edit_res = svc_non_loopback
        .edit_image(
            &thread_ctx(&data_dir, false, false),
            &MediaEditImageArgs {
                prompt: "warmer lighting".into(),
                provider: Some(MediaProviderChoice::OpenCodex),
                model: Some("gpt-image-2.6-sunburst".into()),
                reference_images: vec!["ref.png".into()],
                mask_path: None,
                aspect_ratio: Some("16:9".into()),
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("ocx-edit-1".into()),
            },
        )
        .await
        .expect("explicit opencodex edit succeeds");
    assert_eq!(edit_res.provider, "opencodex");
    assert_eq!(mock_http.edit_calls.load(Ordering::SeqCst), 1);
    let sent = mock_http.last_edit_body.lock().await.clone().unwrap();
    assert!(
        sent["images"][0]["image_url"]
            .as_str()
            .is_some_and(|u| u.starts_with("data:image/png;base64,")),
        "OpenCodex edit must send JSON images[{{image_url}}], got: {sent}"
    );
    assert_eq!(sent["aspect_ratio"], json!("16:9"));
    assert_eq!(sent["size"], json!("1536x1024"));

    // Explicit provider=opencodex generation also forwards aspect_ratio and mapped size.
    let gen_res = svc_non_loopback
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "minimal desk".into(),
                provider: Some(MediaProviderChoice::OpenCodex),
                model: Some("cursor/gemini-3-pro-image-preview".into()),
                reference_images: Vec::new(),
                aspect_ratio: Some("9:16".into()),
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("ocx-gen-ar-1".into()),
            },
        )
        .await
        .expect("explicit opencodex generate succeeds");
    assert_eq!(gen_res.provider, "opencodex");
    let gen_sent = mock_http.last_gen_body.lock().await.clone().unwrap();
    assert_eq!(gen_sent["aspect_ratio"], json!("9:16"));
    assert_eq!(gen_sent["size"], json!("1024x1536"));
    server.abort();

    // Case D: Spoofed HTML /healthz listener -> rejected even if PID matches.
    let (spoof_port, _, spoof_server) =
        spawn_mock_opencodex(vec!["gpt-image-1".into()], true).await;
    write_runtime_port(
        &ocx_home,
        &json!({"hostname": "127.0.0.1", "port": spoof_port, "pid": 5555}),
    );
    let svc_spoof = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: MockCliRunner::new(MockCliState::default()),
            peer_verifier: MockPeerVerifier::v4(5555, spoof_port),
            opencodex_home: Some(ocx_home),
            codex_home: None,
            agy_brain_dir: None,
            enable_live_probes: true,
        },
    );
    svc_spoof.invalidate_live_capabilities_cache().await;
    let caps_spoof = svc_spoof.capabilities_live().await;
    assert!(!caps_spoof.models.iter().any(|m| m.provider == "opencodex"));
    spoof_server.abort();
}

#[tokio::test]
async fn plan_mode_phone_guards_provider_toggles_and_inline_vault_key_crud_work() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let mut installed = HashMap::new();
    installed.insert("codex".to_owned(), PathBuf::from("/usr/local/bin/codex"));
    let runner = MockCliRunner::new(MockCliState {
        installed,
        codex_logged_in: true,
        ..Default::default()
    });
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: runner.clone(),
            peer_verifier: MockPeerVerifier::none(),
            opencodex_home: Some(data_dir.join("missing_ocx")),
            codex_home: Some(data_dir.join("codex_home")),
            agy_brain_dir: None,
            enable_live_probes: true,
        },
    );

    // 1. Plan mode refuses BEFORE any probe or CLI spawn (0 probe & 0 exec calls).
    let plan_err = svc
        .generate_image(
            &thread_ctx(&data_dir, true, false),
            &MediaGenerateImageArgs {
                prompt: "studio chair".into(),
                provider: Some(MediaProviderChoice::CodexCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("plan-guard-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(plan_err.code(), "path_denied");
    assert_eq!(runner.probe_calls.load(Ordering::SeqCst), 0);
    assert_eq!(runner.exec_calls.load(Ordering::SeqCst), 0);

    // 2. Paired phone with output_path refuses BEFORE spawning CLI.
    let phone_err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, true),
            &MediaGenerateImageArgs {
                prompt: "studio chair".into(),
                provider: Some(MediaProviderChoice::CodexCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: Some("assets/out.png".into()),
                client_request_id: Some("phone-guard-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(phone_err.code(), "path_denied");
    assert_eq!(runner.exec_calls.load(Ordering::SeqCst), 0);

    // 3. Toggle codex_cli OFF -> hidden in capabilities & refused on explicit call.
    let caps_off = svc.set_provider_enabled("codex_cli", false).await.unwrap();
    let codex_model = caps_off
        .models
        .iter()
        .find(|m| m.provider == "codex_cli")
        .unwrap();
    assert!(!codex_model.configured);
    let codex_prov = caps_off
        .providers
        .iter()
        .find(|p| p.provider == "codex_cli")
        .unwrap();
    assert!(codex_prov.detected && !codex_prov.enabled && !codex_prov.ready);
    let disabled_err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "lamp".into(),
                provider: Some(MediaProviderChoice::CodexCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("toggle-off-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(disabled_err.code(), "auth_missing");

    // 4. Inline Vault API key save & delete (never leaks plaintext in response).
    let saved = svc
        .set_provider_api_key("openai", "sk-secret-value-12345")
        .await
        .unwrap();
    let serialized = serde_json::to_string(&saved).unwrap();
    assert!(!serialized.contains("sk-secret-value-12345"));
    let openai_prov = saved
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap();
    assert!(openai_prov.has_stored_key && openai_prov.detected && openai_prov.ready);

    let deleted = svc.delete_provider_api_key("openai").await.unwrap();
    let openai_after = deleted
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap();
    assert!(!openai_after.has_stored_key && !openai_after.ready);
}

#[cfg(unix)]
#[tokio::test]
async fn anchored_cli_output_reader_refuses_intermediate_symlink_escape() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("generated_images");
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("escape.png"), sample_png(false)).unwrap();
    symlink(&outside, root.join("tid_link")).unwrap();

    let err =
        crate::byos::find_and_read_generated_image(&root, &["tid_link".into()], None).unwrap_err();
    assert_eq!(err.code(), "path_denied");
}

#[tokio::test]
async fn opencodex_blocks_listener_swap_after_discovery_and_address_family_mismatch() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let ocx_home = data_dir.join("ocx_swap");
    let (port, mock_http, server) =
        spawn_mock_opencodex(vec!["cursor/gemini-3-pro-image-preview".into()], false).await;

    let verifier = MockPeerVerifier::v4(7001, port);
    write_runtime_port(
        &ocx_home,
        &json!({"hostname": "127.0.0.1", "port": port, "pid": 7001}),
    );
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: MockCliRunner::new(MockCliState::default()),
            peer_verifier: verifier.clone(),
            opencodex_home: Some(ocx_home.clone()),
            codex_home: None,
            agy_brain_dir: None,
            enable_live_probes: true,
        },
    );
    svc.invalidate_live_capabilities_cache().await;
    let caps = svc.capabilities_live().await;
    assert!(caps.models.iter().any(|m| m.provider == "opencodex"));

    // Simulate listener replacement (different PID owns the port now) while cache is still warm.
    *verifier.expected.lock().await =
        Some((9999, SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port)));
    let err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                prompt: "sensitive prompt that must never leave".into(),
                provider: Some(MediaProviderChoice::OpenCodex),
                model: Some("cursor/gemini-3-pro-image-preview".into()),
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("ocx-swap-1".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "provider_error");
    assert_eq!(
        mock_http.gen_calls.load(Ordering::SeqCst),
        0,
        "replacement listener must receive 0 POST requests"
    );

    // Address family mismatch: expected is IPv6 [::1]:port while runtime-port.json points to 127.0.0.1:port.
    *verifier.expected.lock().await =
        Some((7001, SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), port)));
    svc.invalidate_live_capabilities_cache().await;
    let caps_mismatch = svc.capabilities_live().await;
    assert!(
        !caps_mismatch
            .models
            .iter()
            .any(|m| m.provider == "opencodex")
    );
    server.abort();
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn system_loopback_peer_verifier_binds_exact_established_socket_and_family() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server_addr = listener.local_addr().unwrap();
    let (accepted_tx, accepted_rx) = tokio::sync::oneshot::channel();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let accept_task = tokio::spawn(async move {
        let (_accepted, _peer) = listener.accept().await.unwrap();
        let _ = accepted_tx.send(());
        let _ = shutdown_rx.await;
    });

    let client = tokio::net::TcpStream::connect(server_addr).await.unwrap();
    let client_local = client.local_addr().unwrap();
    let server_peer = client.peer_addr().unwrap();
    accepted_rx.await.unwrap();

    let verifier = SystemLoopbackPeerVerifier;
    let my_pid = std::process::id();
    assert!(
        verifier
            .verify_connected_peer(my_pid, client_local, server_peer)
            .await,
        "current process owns the accepted loopback TCP socket"
    );
    assert!(
        !verifier
            .verify_connected_peer(my_pid.saturating_add(999_999), client_local, server_peer)
            .await,
        "unrelated PID must be rejected"
    );
    let wrong_family_server = SocketAddr::new(IpAddr::V6(Ipv6Addr::LOCALHOST), server_peer.port());
    assert!(
        !verifier
            .verify_connected_peer(my_pid, client_local, wrong_family_server)
            .await,
        "mismatched address family must be rejected"
    );
    let _ = shutdown_tx.send(());
    drop(client);
    let _ = accept_task.await;
}

#[tokio::test]
async fn provider_prefs_fails_closed_on_corrupt_file_and_serializes_concurrent_toggles() {
    // 1. Corrupt existing provider-prefs.json -> fails closed (all disabled) & refuses vault mutation.
    let (_tmp1, assets1, data_dir1) = make_assets_and_dir();
    let svc1 = MediaGenService::with_byos_runtime(
        assets1,
        data_dir1.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime::disabled_for_tests(),
    );
    // Seed an existing vault credential BEFORE corrupting provider-prefs.json.
    svc1.set_provider_api_key("openai", "sk-original-unchanged")
        .await
        .expect("initial key save succeeds");
    std::fs::create_dir_all(data_dir1.join("media-gen")).unwrap();
    std::fs::write(
        data_dir1.join("media-gen").join("provider-prefs.json"),
        b"{corrupt json",
    )
    .unwrap();
    svc1.set_provider_api_key("openai", "sk-must-not-overwrite")
        .await
        .expect_err("saving key must fail before mutating vault when prefs are corrupt");
    // Verify the prior vault secret was NOT mutated by the failed key save.
    let vault = goat2_host_secrets::ManagedSecretsVault::open(
        data_dir1.join("secrets"),
        goat2_host_secrets::system_clock(),
    )
    .unwrap();
    let revealed = vault
        .read_secret_value_by_name("OPENAI_API_KEY")
        .unwrap()
        .expect("original OPENAI_API_KEY still exists in vault");
    assert_eq!(
        revealed.as_str(),
        "sk-original-unchanged",
        "failed key save must leave prior vault secret untouched"
    );

    let caps_corrupt = svc1.capabilities_live().await;
    assert!(
        caps_corrupt
            .providers
            .iter()
            .all(|p| !p.enabled && !p.ready),
        "corrupt provider-prefs.json must fail closed with all providers disabled"
    );
    assert!(
        caps_corrupt.models.iter().all(|m| !m.configured),
        "corrupt provider-prefs.json must hide all models"
    );

    // 2. Concurrent provider toggles must serialize cleanly without losing either update.
    let (_tmp2, assets2, data_dir2) = make_assets_and_dir();
    let svc2 = MediaGenService::with_byos_runtime(
        assets2,
        data_dir2,
        ProviderEndpoints::default(),
        false,
        ByosRuntime::disabled_for_tests(),
    );
    let (r1, r2) = tokio::join!(
        svc2.set_provider_enabled("openai", false),
        svc2.set_provider_enabled("google", false),
    );
    r1.unwrap();
    r2.unwrap();
    let final_caps = svc2.capabilities_live().await;
    let openai_en = final_caps
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap()
        .enabled;
    let google_en = final_caps
        .providers
        .iter()
        .find(|p| p.provider == "google")
        .unwrap()
        .enabled;
    let xai_en = final_caps
        .providers
        .iter()
        .find(|p| p.provider == "xai")
        .unwrap()
        .enabled;
    assert!(!openai_en, "openai must remain OFF after concurrent toggle");
    assert!(!google_en, "google must remain OFF after concurrent toggle");
    assert!(xai_en, "untouched xai remains ON");

    // 3. Vault failure after flipping OFF -> ON reverts provider-prefs.json back to OFF.
    let (_tmp3, assets3, data_dir3) = make_assets_and_dir();
    let svc3 = MediaGenService::with_byos_runtime(
        assets3,
        data_dir3.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime::disabled_for_tests(),
    );
    svc3.set_provider_enabled("openai", false).await.unwrap();
    // Replace `<data_dir>/secrets` with a regular file so opening `ManagedSecretsVault` fails.
    let _ = std::fs::remove_dir_all(data_dir3.join("secrets"));
    std::fs::write(data_dir3.join("secrets"), b"not-a-directory").unwrap();
    let vault_fail_err = svc3
        .set_provider_api_key("openai", "sk-vault-fail")
        .await
        .expect_err("vault open failure must fail set_provider_api_key");
    assert_eq!(vault_fail_err.code(), "storage_error");
    let after_vault_fail = svc3.capabilities_live().await;
    let openai_reverted = after_vault_fail
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap();
    assert!(
        !openai_reverted.enabled,
        "provider must be rolled back to OFF when vault mutation fails"
    );

    // 4. Prefs write failure (read-only media-gen dir on Unix) aborts BEFORE touching vault.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let (_tmp4, assets4, data_dir4) = make_assets_and_dir();
        let svc4 = MediaGenService::with_byos_runtime(
            assets4,
            data_dir4.clone(),
            ProviderEndpoints::default(),
            false,
            ByosRuntime::disabled_for_tests(),
        );
        svc4.set_provider_api_key("openai", "sk-before-ro")
            .await
            .unwrap();
        svc4.set_provider_enabled("openai", false).await.unwrap();
        let media_gen_dir = data_dir4.join("media-gen");
        std::fs::set_permissions(&media_gen_dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let ro_err = svc4.set_provider_api_key("openai", "sk-after-ro").await;
        std::fs::set_permissions(&media_gen_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // When running as non-root, write fails before touching vault; secret stays "sk-before-ro".
        if ro_err.is_err() {
            let vault4 = goat2_host_secrets::ManagedSecretsVault::open(
                data_dir4.join("secrets"),
                goat2_host_secrets::system_clock(),
            )
            .unwrap();
            let current = vault4
                .read_secret_value_by_name("OPENAI_API_KEY")
                .unwrap()
                .unwrap();
            assert_eq!(current.as_str(), "sk-before-ro");
        }
    }
}
