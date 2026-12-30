use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use goat2_contracts::{
    MediaGenerateVideoArgs, MediaProviderChoice, MediaRouteKind, MediaVideoKeyframe, RuntimeMode,
    ThreadId,
};
use goat2_host_assets::assets::AssetService;
use serde_json::json;
use tokio::sync::Mutex;

use crate::byos::probe::ByosRuntime;
use crate::byos::{CliCommandOutput, CliCommandSpec};
use crate::context::MediaExecutionContext;
use crate::providers::ProviderEndpoints;
use crate::service::MediaGenService;

const SAMPLE_MP4: &[u8] = b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2mp41";

fn sample_png_bytes() -> Vec<u8> {
    let mut buf = Vec::new();
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([20, 120, 220, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut buf), image::ImageFormat::Png)
        .unwrap();
    buf
}

#[derive(Default)]
struct MockGrokVideoState {
    logged_in: bool,
    models_stdout: Option<String>,
    write_rel_file: Option<(String, Vec<u8>)>,
    write_abs_file: Option<(PathBuf, Vec<u8>)>,
    exec_output: Option<CliCommandOutput>,
    recorded_specs: Vec<CliCommandSpec>,
    observed_inputs: Vec<String>,
}

struct MockGrokVideoRunner {
    state: Mutex<MockGrokVideoState>,
    exec_calls: AtomicUsize,
}

impl MockGrokVideoRunner {
    fn new(state: MockGrokVideoState) -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(state),
            exec_calls: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl ByosCliRunner for MockGrokVideoRunner {
    fn which(&self, program: &str) -> Option<PathBuf> {
        (program == "grok").then(|| PathBuf::from("/usr/local/bin/grok"))
    }

    async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError> {
        assert!(
            !spec.args.iter().any(|a| a == "whoami"),
            "Media Studio must never run `grok whoami` (#6207)"
        );
        if spec.args.first().map(String::as_str) == Some("models") {
            let st = self.state.lock().await;
            let stdout = if let Some(custom) = st.models_stdout.clone() {
                custom
            } else if st.logged_in {
                "You are logged in as user@example.com\n".into()
            } else {
                "You are not logged in.\n".into()
            };
            return Ok(CliCommandOutput {
                exit_code: Some(0),
                stdout,
                stderr: String::new(),
            });
        }
        self.exec_calls.fetch_add(1, Ordering::SeqCst);
        let mut st = self.state.lock().await;
        st.recorded_specs.push(spec.clone());
        if let Some((abs_dest, bytes)) = st.write_abs_file.clone() {
            if let Some(parent) = abs_dest.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(&abs_dest, bytes).unwrap();
        }
        if let Some(cwd) = spec.cwd.as_deref() {
            if let Ok(entries) = std::fs::read_dir(cwd.join("inputs")) {
                let mut names: Vec<String> = entries
                    .flatten()
                    .filter_map(|e| e.file_name().into_string().ok())
                    .collect();
                names.sort();
                st.observed_inputs = names;
            }
            if let Some((rel, bytes)) = st.write_rel_file.clone() {
                let dest = cwd.join(rel);
                if let Some(parent) = dest.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&dest, bytes).unwrap();
            }
        }
        Ok(st.exec_output.clone().unwrap_or(CliCommandOutput {
            exit_code: Some(0),
            stdout: String::new(),
            stderr: String::new(),
        }))
    }
}

fn make_service(
    runner: Arc<MockGrokVideoRunner>,
    download_policy: DownloadPolicy,
) -> (tempfile::TempDir, MediaGenService, PathBuf, PathBuf) {
    make_service_with_grok_home(runner, download_policy, None)
}

fn make_service_with_grok_home(
    runner: Arc<MockGrokVideoRunner>,
    download_policy: DownloadPolicy,
    grok_home: Option<PathBuf>,
) -> (tempfile::TempDir, MediaGenService, PathBuf, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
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
            &ThreadId::new("thr_grok_vid_test"),
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "grok cli video test".into(),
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
    let endpoints = ProviderEndpoints {
        download_policy,
        ..Default::default()
    };
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        endpoints,
        false,
        ByosRuntime {
            cli_runner: runner,
            codex_home: None,
            agy_brain_dir: None,
            grok_home,
            enable_live_probes: true,
        },
    );
    (tmp, svc, data_dir, ws_dir)
}

fn thread_ctx(workspace: &Path) -> MediaExecutionContext {
    MediaExecutionContext {
        thread_id: Some(ThreadId::new("thr_grok_vid_test")),
        workspace_root: Some(workspace.to_path_buf()),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    }
}

#[test]
fn parses_all_grok_video_tool_names_and_avoids_false_429_on_timestamps() {
    for tool_name in [
        "GenerateVideo",
        "generate_video",
        "video_gen",
        "image_to_video",
        "reference_to_video",
        "generate_video_tool_call",
    ] {
        let line = json!({
            "type": "tool_call",
            "subtype": "completed",
            "timestamp_ms": 1797040429856_u64,
            "tool_call": {
                "function": {
                    "name": tool_name,
                    "result": {
                        "success": {
                            "path": "nested/output.mp4",
                            "duration": 5
                        }
                    }
                }
            }
        })
        .to_string();
        let parsed = parse_grok_video_stream(&line);
        assert_eq!(parsed.saved_path.as_deref(), Some("nested/output.mp4"));
        assert_eq!(parsed.duration_ms, Some(5000));
        assert!(parsed.tool_error.is_none());
    }

    // Proto-wrapped generateVideoToolCall + signed video URL extraction.
    let proto_line = json!({
        "type": "tool_call",
        "subtype": "completed",
        "tool_call": {
            "generateVideoToolCall": {
                "result": {
                    "success": {
                        "video": {
                            "url": "https://cdn.example.com/clip.mp4",
                            "duration_ms": 6000
                        }
                    }
                }
            }
        }
    })
    .to_string();
    let proto = parse_grok_video_stream(&proto_line);
    assert_eq!(
        proto.video_url.as_deref(),
        Some("https://cdn.example.com/clip.mp4")
    );
    assert_eq!(proto.duration_ms, Some(6000));

    // Timestamps, UUIDs, and echoed user prompt containing "429" / "quota" / "safety"
    // MUST NOT trigger false QuotaExceeded or SafetyBlocked.
    let stream_with_429_meta = [
        json!({
            "type": "user",
            "session_id": "0429abcd-1234-4290-8888-000000000429",
            "message": {"role": "user", "content": [{"type": "text", "text": "quota safety 429"}]}
        })
        .to_string(),
        json!({
            "type": "tool_call",
            "subtype": "completed",
            "timestamp_ms": 1797040429856_u64,
            "tool_call": {
                "function": {
                    "name": "image_to_video",
                    "result": {
                        "error": [{"type": "content", "content": {"type": "text", "text": "Error"}}]
                    }
                }
            }
        })
        .to_string(),
    ]
    .join("\n");
    let parsed = parse_grok_video_stream(&stream_with_429_meta);
    let err = classify_grok_video_error("", &stream_with_429_meta, &parsed);
    assert_eq!(err.code(), "provider_error");

    // Genuine usage-limit / HTTP 429 errors DO classify as QuotaExceeded.
    let quota_parsed = ParsedGrokVideoStream {
        tool_error: Some("HTTP 429: You're out of usage. Increase your limit.".into()),
        saw_json_events: true,
        ..Default::default()
    };
    assert_eq!(
        classify_grok_video_error("", "", &quota_parsed).code(),
        "quota_exceeded"
    );

    let safety_parsed = ParsedGrokVideoStream {
        tool_error: Some("blocked due to content safety policies".into()),
        saw_json_events: true,
        ..Default::default()
    };
    assert_eq!(
        classify_grok_video_error("", "", &safety_parsed).code(),
        "content_policy_refused"
    );

    let gated_parsed = ParsedGrokVideoStream {
        tool_error: Some("Video generation is not available for this account".into()),
        saw_json_events: true,
        ..Default::default()
    };
    assert_eq!(
        classify_grok_video_error("", "", &gated_parsed).code(),
        "capability_unsupported"
    );
}

#[tokio::test]
async fn grok_cli_video_end_to_end_t2v_i2v_r2v_guards_and_auto_routing() {
    let runner = MockGrokVideoRunner::new(MockGrokVideoState {
        logged_in: true,
        write_rel_file: Some(("output.mp4".into(), SAMPLE_MP4.to_vec())),
        exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "GenerateVideo",
                        "result": {"success": {"path": "output.mp4", "duration": 6}}
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let (_tmp, svc, _data_dir, workspace) = make_service(runner.clone(), DownloadPolicy::strict());
    let frame_path = workspace.join("start.png");
    let end_path = workspace.join("end.png");
    let ref_path = workspace.join("ref.png");
    std::fs::write(&frame_path, sample_png_bytes()).unwrap();
    std::fs::write(&end_path, sample_png_bytes()).unwrap();
    std::fs::write(&ref_path, sample_png_bytes()).unwrap();

    // 1. Live capabilities advertise grok-cli-video under grok_cli BYOS CLI.
    let caps = svc.capabilities_live().await;
    let vid_cap = caps
        .models
        .iter()
        .find(|m| m.provider == GROK_CLI_PROVIDER && m.model_id == GROK_CLI_VIDEO_MODEL_ID)
        .expect("grok-cli-video capability present");
    assert!(vid_cap.configured);
    assert_eq!(vid_cap.kind, MediaKind::Video);
    assert_eq!(vid_cap.route_kind, Some(MediaRouteKind::ByosCli));
    assert_eq!(vid_cap.operations, vec![MediaOperation::GenerateVideo]);
    assert!(vid_cap.supports_first_frame && vid_cap.supports_last_frame);
    assert_eq!(vid_cap.max_reference_images, 14);
    assert_eq!(vid_cap.max_keyframes, 4);
    assert_eq!(vid_cap.r2v_max_resolution.as_deref(), Some("720p"));

    // 2. Auto routing picks grok-cli-video when no BYOK video API key is configured.
    let t2v = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "Calm ocean wave at sunrise".into(),
                provider: Some(MediaProviderChoice::Auto),
                model: None,
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: None,
                aspect_ratio: Some("16:9".into()),
                resolution: Some("1080p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-auto-t2v".into()),
            },
        )
        .await
        .expect("auto text-to-video via grok_cli succeeds");
    assert_eq!(t2v.provider, GROK_CLI_PROVIDER);
    assert_eq!(t2v.model, GROK_CLI_VIDEO_MODEL_ID);
    assert_eq!(t2v.kind, MediaKind::Video);
    assert_eq!(t2v.mime_type, "video/mp4");
    assert_eq!(t2v.duration_ms, Some(6000));

    // Verify sandbox & env hygiene on recorded CLI spec (no hardcoded `-m auto` when `grok models` omits it).
    let spec0 = runner.state.lock().await.recorded_specs[0].clone();
    assert!(!spec0.args.iter().any(|a| a == "-m"));
    assert!(spec0.args.windows(2).any(|w| w == ["--sandbox", "enabled"]));
    assert!(spec0.args.windows(2).any(|w| w == ["--deny", "Shell(*)"]));
    assert!(
        spec0
            .args
            .windows(2)
            .any(|w| w == ["--output-format", "stream-json"])
    );
    assert!(spec0.env_remove_prefixes.iter().any(|p| p == "OCX_"));
    let prompt0 = spec0.args.last().unwrap();
    assert!(prompt0.contains("duration: 6 (seconds)."));
    assert!(prompt0.contains("aspect_ratio: 16:9."));
    assert!(prompt0.contains("resolution: 1080p."));

    // 3. Image-to-video + last frame + keyframe + reference-to-video stages all inputs.
    {
        let mut st = runner.state.lock().await;
        st.write_rel_file = Some(("clips/anim.mp4".into(), SAMPLE_MP4.to_vec()));
        st.exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "image_to_video",
                        "result": {"success": {"file_path": "clips/anim.mp4", "duration_ms": 5000}}
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        });
    }
    let i2v = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "Camera glides forward toward <IMAGE_1>".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
                image_path: Some(frame_path.display().to_string()),
                last_frame_path: Some(end_path.display().to_string()),
                keyframes: vec![MediaVideoKeyframe {
                    timestamp_seconds: 2.5,
                    image_path: ref_path.display().to_string(),
                }],
                reference_images: vec![ref_path.display().to_string()],
                duration_seconds: Some(5),
                aspect_ratio: Some("16:9".into()),
                resolution: Some("720p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-i2v-r2v".into()),
            },
        )
        .await
        .expect("i2v + r2v via grok_cli succeeds");
    assert_eq!(i2v.provider, GROK_CLI_PROVIDER);
    assert_eq!(i2v.duration_ms, Some(5000));
    let st = runner.state.lock().await;
    assert!(st.observed_inputs.contains(&"first_frame.png".to_owned()));
    assert!(st.observed_inputs.contains(&"last_frame.png".to_owned()));
    assert!(st.observed_inputs.contains(&"keyframe_0.png".to_owned()));
    assert!(st.observed_inputs.contains(&"ref_0.png".to_owned()));
    let prompt1 = st.recorded_specs.last().unwrap().args.last().unwrap();
    assert!(prompt1.contains("image_path: inputs/first_frame.png."));
    assert!(prompt1.contains("last_frame_path: inputs/last_frame.png."));
    assert!(
        prompt1.contains("keyframes: [{image_path: \"inputs/keyframe_0.png\", timestamp_s: 2.5}].")
    );
    assert!(prompt1.contains("reference_image_paths: inputs/ref_0.png."));
    drop(st);

    // 4. 1080p with lastFramePath fails offline BEFORE spawning grok.
    let calls_before = runner.exec_calls.load(Ordering::SeqCst);
    let conflict = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "loop".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                image_path: Some(frame_path.display().to_string()),
                last_frame_path: Some(end_path.display().to_string()),
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(6),
                aspect_ratio: Some("16:9".into()),
                resolution: Some("1080p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-1080-cap".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(conflict.code(), "param_conflict");
    assert_eq!(runner.exec_calls.load(Ordering::SeqCst), calls_before);

    // 5. SSRF-blocked remote video URL is refused under DownloadPolicy::strict().
    {
        let mut st = runner.state.lock().await;
        st.write_rel_file = None;
        st.exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "GenerateVideo",
                        "result": {"success": {"video_url": "http://127.0.0.1:9999/secret.mp4"}}
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        });
    }
    let ssrf_err = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "ssrf test".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(4),
                aspect_ratio: None,
                resolution: None,
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-ssrf".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(ssrf_err.code(), "ssrf_blocked");

    // 6. Disabling grok_cli disables grok-cli-video and blocks execution (even if XAI_API_KEY exists).
    svc.set_provider_api_key("xai", "xai-test-key-should-not-run")
        .await
        .unwrap();
    let caps_off = svc.set_provider_enabled("grok_cli", false).await.unwrap();
    assert!(
        !caps_off
            .models
            .iter()
            .any(|m| m.provider == GROK_CLI_PROVIDER && m.configured)
    );
    let disabled_err = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "disabled grok".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(4),
                aspect_ratio: None,
                resolution: None,
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-disabled".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(disabled_err.code(), "auth_missing");
}

#[tokio::test]
async fn grok_cli_video_downloads_signed_remote_url_fallback_and_verifies_mp4_magic() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut sock, _) = listener.accept().await.unwrap();
        let mut req_buf = [0u8; 1024];
        let _ = sock.read(&mut req_buf).await;
        let header = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: video/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            SAMPLE_MP4.len()
        );
        sock.write_all(header.as_bytes()).await.unwrap();
        sock.write_all(SAMPLE_MP4).await.unwrap();
    });

    let runner = MockGrokVideoRunner::new(MockGrokVideoState {
        logged_in: true,
        write_rel_file: None,
        exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "video_gen",
                        "result": {
                            "success": {
                                "video_url": format!("http://127.0.0.1:{}/clip.mp4", addr.port()),
                                "duration": 4
                            }
                        }
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        }),
        ..Default::default()
    });

    let (_tmp, svc, _data_dir, workspace) =
        make_service(runner, DownloadPolicy::for_loopback_test());

    let res = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "Sunrise over mountains".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(4),
                aspect_ratio: Some("16:9".into()),
                resolution: Some("480p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-url-fallback".into()),
            },
        )
        .await
        .expect("guarded URL fallback downloads valid MP4");
    server.await.unwrap();
    assert_eq!(res.provider, GROK_CLI_PROVIDER);
    assert_eq!(res.model, GROK_CLI_VIDEO_MODEL_ID);
    assert_eq!(res.mime_type, "video/mp4");
    assert_eq!(res.duration_ms, Some(4000));
}

#[tokio::test]
async fn grok_cli_video_picks_model_from_grok_models_and_omits_m_when_absent() {
    // 1. grok 1.0.116 lists grok-4.7 (default) without an 'auto' model: GOAT must pass -m grok-4.7.
    let runner = MockGrokVideoRunner::new(MockGrokVideoState {
        logged_in: true,
        models_stdout: Some(
            "You are logged in as user@example.com\nAvailable models:\n  - grok-4.7 (default)\n  - grok-4.5\n"
                .into(),
        ),
        write_rel_file: Some(("output.mp4".into(), SAMPLE_MP4.to_vec())),
        exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "GenerateVideo",
                        "result": {"success": {"path": "output.mp4", "duration": 6}}
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let (_tmp, svc, _data_dir, workspace) = make_service(runner.clone(), DownloadPolicy::strict());
    svc.generate_video(
        &thread_ctx(&workspace),
        &MediaGenerateVideoArgs {
            prompt: "Sunset wave".into(),
            provider: Some(MediaProviderChoice::GrokCli),
            model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
            image_path: None,
            last_frame_path: None,
            keyframes: Vec::new(),
            reference_images: Vec::new(),
            duration_seconds: Some(6),
            aspect_ratio: Some("1:1".into()),
            resolution: Some("720p".into()),
            audio: None,
            source_video_path: None,
            output_path: None,
            client_request_id: Some("grok-vid-model-select-1".into()),
        },
    )
    .await
    .expect("grok 1.0.116 video succeeds with discovered default model");
    let spec = runner.state.lock().await.recorded_specs[0].clone();
    assert!(
        spec.args.windows(2).any(|w| w == ["-m", "grok-4.7"]),
        "expected -m grok-4.7 from `grok models`, got args={:?}",
        spec.args
    );
    assert!(
        !spec.args.windows(2).any(|w| w == ["-m", "auto"]),
        "must not hardcode -m auto when absent from `grok models`"
    );

    // 2. When `grok models` returns no model slugs, omit `-m` entirely instead of passing `-m auto`.
    {
        let mut st = runner.state.lock().await;
        st.models_stdout = Some("You are logged in as user@example.com\n".into());
    }
    svc.generate_video(
        &thread_ctx(&workspace),
        &MediaGenerateVideoArgs {
            prompt: "Morning fog".into(),
            provider: Some(MediaProviderChoice::GrokCli),
            model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
            image_path: None,
            last_frame_path: None,
            keyframes: Vec::new(),
            reference_images: Vec::new(),
            duration_seconds: Some(6),
            aspect_ratio: Some("1:1".into()),
            resolution: Some("720p".into()),
            audio: None,
            source_video_path: None,
            output_path: None,
            client_request_id: Some("grok-vid-model-select-2".into()),
        },
    )
    .await
    .expect("video succeeds when `grok models` lists no models");
    let spec2 = runner.state.lock().await.recorded_specs[1].clone();
    assert!(
        !spec2.args.iter().any(|a| a == "-m"),
        "expected `-m` omitted when `grok models` lists no models, got args={:?}",
        spec2.args
    );
}

#[test]
fn grok_cli_video_error_surfaces_last_error_line_past_leading_warnings() {
    let stderr = [
        "warning: deprecated config key 'foo' in ~/.grok/config.toml will be ignored in a future release",
        "warning: experimental sandbox profile fallback enabled for macOS helper subprocess runtime",
        "warning: telemetry endpoint unreachable; continuing offline without diagnostic uploads today",
        "warning: another long warning line to push the real error well past three hundred characters",
        "Error: Couldn't set model 'auto': Invalid params: \"unknown model id\". Run 'grok models' to see available models.",
    ]
    .join("\n");
    let parsed = ParsedGrokVideoStream::default();
    let err = classify_grok_video_error(&stderr, "", &parsed);
    let msg = err.to_string();
    assert!(
        msg.contains("Couldn't set model 'auto'"),
        "expected last Error: line to be surfaced instead of leading warnings, got: {msg}"
    );
    assert!(
        !msg.contains("deprecated config key"),
        "leading warning lines must not crowd out the Error: line, got: {msg}"
    );
}

#[tokio::test]
async fn grok_cli_video_collects_output_from_grok_session_folder_and_refuses_escape() {
    let grok_home_tmp = tempfile::tempdir().unwrap();
    let grok_home = grok_home_tmp.path().to_path_buf();
    let session_dir = grok_home.join("sessions").join("sess_10116");
    let session_video = session_dir.join("output.mp4");

    // 1. Reported path inside <grok_home>/sessions/<sid>/output.mp4 is collected even when workdir is empty.
    let runner = MockGrokVideoRunner::new(MockGrokVideoState {
        logged_in: true,
        models_stdout: Some("You are logged in as u@e.com\n- grok-4.7 (default)\n".into()),
        write_rel_file: None,
        write_abs_file: Some((session_video.clone(), SAMPLE_MP4.to_vec())),
        exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "session_id": "sess_10116",
                "tool_call": {
                    "function": {
                        "name": "GenerateVideo",
                        "result": {
                            "success": {
                                "path": session_video.display().to_string(),
                                "duration": 13
                            }
                        }
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let (_tmp, svc, _data_dir, workspace) = make_service_with_grok_home(
        runner.clone(),
        DownloadPolicy::strict(),
        Some(grok_home.clone()),
    );

    let res = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "Session folder output test".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(13),
                aspect_ratio: Some("1:1".into()),
                resolution: Some("720p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-session-reported".into()),
            },
        )
        .await
        .expect("video reported in grok session folder succeeds");
    assert_eq!(res.mime_type, "video/mp4");
    assert_eq!(res.duration_ms, Some(13000));

    // 2. Fallback scan finds newly generated video in <grok_home>/sessions/<session_id>/ even when saved_path is absent.
    let session_video_2 = grok_home
        .join("sessions")
        .join("sess_scan")
        .join("generated.mp4");
    {
        let mut st = runner.state.lock().await;
        st.write_abs_file = Some((session_video_2, SAMPLE_MP4.to_vec()));
        st.exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "system",
                "session_id": "sess_scan"
            })
            .to_string(),
            stderr: String::new(),
        });
    }
    let res2 = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "Session folder scan test".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(6),
                aspect_ratio: Some("1:1".into()),
                resolution: Some("720p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-session-scan".into()),
            },
        )
        .await
        .expect("video discovered via session_id folder scan succeeds");
    assert_eq!(res2.mime_type, "video/mp4");

    // 3. Negative security check: file outside <grok_home>/sessions (e.g. directly in <grok_home>/escape.mp4) is REFUSED.
    let outside_video = grok_home.join("escape.mp4");
    std::fs::remove_dir_all(grok_home.join("sessions")).unwrap();
    {
        let mut st = runner.state.lock().await;
        st.write_abs_file = Some((outside_video.clone(), SAMPLE_MP4.to_vec()));
        st.exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "GenerateVideo",
                        "result": {"success": {"path": outside_video.display().to_string()}}
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        });
    }
    let err = svc
        .generate_video(
            &thread_ctx(&workspace),
            &MediaGenerateVideoArgs {
                prompt: "Escape test".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
                image_path: None,
                last_frame_path: None,
                keyframes: Vec::new(),
                reference_images: Vec::new(),
                duration_seconds: Some(6),
                aspect_ratio: Some("1:1".into()),
                resolution: Some("720p".into()),
                audio: None,
                source_video_path: None,
                output_path: None,
                client_request_id: Some("grok-vid-session-escape".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "provider_error");

    // 4. Symlinked `<grok_home>/sessions` root is refused even for reported paths.
    #[cfg(unix)]
    {
        let external = tempfile::tempdir().unwrap();
        let external_vid = external.path().join("secret.mp4");
        std::fs::write(&external_vid, SAMPLE_MP4).unwrap();
        let sessions_link = grok_home.join("sessions");
        std::os::unix::fs::symlink(external.path(), &sessions_link).unwrap();
        {
            let mut st = runner.state.lock().await;
            st.write_abs_file = None;
            st.exec_output = Some(CliCommandOutput {
                exit_code: Some(0),
                stdout: json!({
                    "type": "tool_call",
                    "subtype": "completed",
                    "tool_call": {
                        "function": {
                            "name": "GenerateVideo",
                            "result": {"success": {"path": sessions_link.join("secret.mp4").display().to_string()}}
                        }
                    }
                })
                .to_string(),
                stderr: String::new(),
            });
        }
        let symlink_err = svc
            .generate_video(
                &thread_ctx(&workspace),
                &MediaGenerateVideoArgs {
                    prompt: "Symlinked sessions root test".into(),
                    provider: Some(MediaProviderChoice::GrokCli),
                    model: Some(GROK_CLI_VIDEO_MODEL_ID.into()),
                    image_path: None,
                    last_frame_path: None,
                    keyframes: Vec::new(),
                    reference_images: Vec::new(),
                    duration_seconds: Some(6),
                    aspect_ratio: Some("1:1".into()),
                    resolution: Some("720p".into()),
                    audio: None,
                    source_video_path: None,
                    output_path: None,
                    client_request_id: Some("grok-vid-symlink-sessions-root".into()),
                },
            )
            .await
            .unwrap_err();
        assert_eq!(symlink_err.code(), "provider_error");
    }
}
