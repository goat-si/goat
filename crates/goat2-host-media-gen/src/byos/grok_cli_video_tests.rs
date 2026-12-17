use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use goat2_contracts::{
    MediaGenerateVideoArgs, MediaProviderChoice, MediaVideoKeyframe, RuntimeMode, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use serde_json::json;
use tokio::sync::Mutex;

use crate::byos::probe::ByosRuntime;
use crate::byos::{CliCommandOutput, CliCommandSpec};
use crate::providers::ProviderEndpoints;
use crate::service::{MediaExecutionContext, MediaGenService};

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
    write_rel_file: Option<(String, Vec<u8>)>,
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
            let logged_in = self.state.lock().await.logged_in;
            return Ok(CliCommandOutput {
                exit_code: Some(0),
                stdout: if logged_in {
                    "You are logged in as user@example.com\n".into()
                } else {
                    "You are not logged in.\n".into()
                },
                stderr: String::new(),
            });
        }
        self.exec_calls.fetch_add(1, Ordering::SeqCst);
        let mut st = self.state.lock().await;
        st.recorded_specs.push(spec.clone());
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
            grok_home: None,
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

    // Verify sandbox & env hygiene on recorded CLI spec.
    let spec0 = runner.state.lock().await.recorded_specs[0].clone();
    assert!(spec0.args.windows(2).any(|w| w == ["-m", "auto"]));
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
