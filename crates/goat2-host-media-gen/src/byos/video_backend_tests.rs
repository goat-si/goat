use super::*;
use std::path::PathBuf;
use std::sync::Arc;

use goat2_contracts::{
    MEDIA_GENERATED_VIDEO_MAX_BYTES, MediaCliAuthState, MediaGenerateVideoArgs, MediaKind,
    MediaOperation, MediaProviderChoice, MediaRouteKind, RuntimeMode, ThreadId,
};
use goat2_host_assets::assets::AssetService;
use serde_json::json;

use crate::byos::CliCommandOutput;
use crate::capabilities::MediaKindSpec;
use crate::context::MediaExecutionContext;
use crate::providers::ProviderEndpoints;
use crate::save_path::SavePathPolicy;
use crate::service::MediaGenService;
use crate::validate::validate_generate_video_with_backends;

const CUSTOM_VIDEO_ASPECTS: &[&str] = &["16:9", "9:16"];
const CUSTOM_VIDEO_RES: &[&str] = &["720p", "1080p"];
const CUSTOM_VIDEO_DURATIONS: &[u32] = &[4, 8];

static CUSTOM_VIDEO_PROFILE: ModelProfile = ModelProfile {
    provider: "custom_video_cli",
    model_id: "custom-cli-video",
    display_name: "Custom CLI Video",
    kind: MediaKindSpec::Video,
    supports_edit: true,
    supports_extend: true,
    required_secret: "",
    max_reference_images: 4,
    supports_transparent_background: false,
    supports_mask: false,
    needs_local_mask_composite: false,
    supports_svg: false,
    supports_first_frame: true,
    supports_last_frame: false,
    max_keyframes: 0,
    keyframe_grid_thirds: false,
    supports_audio: true,
    aspect_ratios: CUSTOM_VIDEO_ASPECTS,
    resolutions: CUSTOM_VIDEO_RES,
    durations_seconds: CUSTOM_VIDEO_DURATIONS,
    max_two_frame_duration_seconds: None,
    r2v_max_resolution: Some("720p"),
    qualities: &[],
    output_formats: &[],
    output_sizes: &[],
};

static CUSTOM_VIDEO_SPEC: ByosVideoBackendSpec = ByosVideoBackendSpec {
    provider: "custom_video_cli",
    display_name: "Custom Video CLI",
    route_detail: "custom-video CLI",
    login_hint: "Run `custom-video login` to sign in.",
    install_hint: "Install `custom-video` on PATH.",
    default_duration_seconds: 8,
    max_exec_timeout_secs: 300,
    max_output_bytes: MEDIA_GENERATED_VIDEO_MAX_BYTES,
    caps_multi_frame_resolution: false,
    profile: &CUSTOM_VIDEO_PROFILE,
};

struct FakeCustomVideoBackend {
    auth: MediaCliAuthState,
}

#[async_trait]
impl ByosVideoBackend for FakeCustomVideoBackend {
    fn spec(&self) -> &'static ByosVideoBackendSpec {
        &CUSTOM_VIDEO_SPEC
    }

    async fn probe(
        &self,
        _runner: &dyn ByosCliRunner,
        _data_dir: &Path,
        _runtime: &ByosRuntime,
    ) -> MediaCliAuthState {
        self.auth.clone()
    }

    async fn run_video(
        &self,
        _req: &ValidatedVideoRequest,
        _inputs: ByosVideoExecutionInputs<'_>,
        _runner: &dyn ByosCliRunner,
        _data_dir: &Path,
        _runtime: &ByosRuntime,
        _download_policy: DownloadPolicy,
    ) -> Result<ProviderMediaOutput, MediaGenError> {
        Ok(ProviderMediaOutput {
            bytes: b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2mp41".to_vec(),
            mime_hint: "video/mp4".to_owned(),
            revised_prompt: None,
            duration_ms: Some(8000),
            has_audio: Some(true),
        })
    }
}

fn base_video_args(prompt: &str) -> MediaGenerateVideoArgs {
    MediaGenerateVideoArgs {
        prompt: prompt.to_owned(),
        provider: Some(MediaProviderChoice::Auto),
        model: None,
        image_path: None,
        last_frame_path: None,
        keyframes: Vec::new(),
        reference_images: Vec::new(),
        duration_seconds: None,
        aspect_ratio: None,
        resolution: None,
        audio: None,
        source_video_path: None,
        output_path: None,
        client_request_id: None,
    }
}

#[test]
fn registry_validates_specs_and_advertises_structured_capabilities() {
    GROK_CLI_VIDEO_BACKEND_SPEC
        .validate_spec()
        .expect("grok video spec valid");
    CUSTOM_VIDEO_SPEC
        .validate_spec()
        .expect("custom video spec valid");

    let registry = ByosVideoRegistry::default()
        .with_backend(Arc::new(FakeCustomVideoBackend {
            auth: MediaCliAuthState::SignedIn,
        }))
        .expect("register additional video CLI backend");
    assert_eq!(registry.specs().len(), 2);

    // Duplicate provider/model registration must be rejected cleanly.
    let dup = registry
        .with_backend(Arc::new(FakeCustomVideoBackend {
            auth: MediaCliAuthState::SignedIn,
        }))
        .err()
        .expect("duplicate backend rejected");
    assert_eq!(dup.code(), "invalid_params");

    // Colliding with a built-in BYOK model ID must also be rejected cleanly.
    static COLLIDING_PROFILE: ModelProfile = ModelProfile {
        provider: "colliding_video_cli",
        model_id: "veo-3.1-generate-001",
        display_name: "Colliding Video CLI",
        ..CUSTOM_VIDEO_PROFILE
    };
    static COLLIDING_SPEC: ByosVideoBackendSpec = ByosVideoBackendSpec {
        provider: "colliding_video_cli",
        display_name: "Colliding Video CLI",
        route_detail: "colliding CLI",
        login_hint: "Run login.",
        install_hint: "Install CLI.",
        default_duration_seconds: 8,
        max_exec_timeout_secs: 60,
        max_output_bytes: MEDIA_GENERATED_VIDEO_MAX_BYTES,
        caps_multi_frame_resolution: false,
        profile: &COLLIDING_PROFILE,
    };
    struct CollidingBackend;
    #[async_trait]
    impl ByosVideoBackend for CollidingBackend {
        fn spec(&self) -> &'static ByosVideoBackendSpec {
            &COLLIDING_SPEC
        }
        async fn probe(
            &self,
            _runner: &dyn ByosCliRunner,
            _data_dir: &Path,
            _runtime: &ByosRuntime,
        ) -> MediaCliAuthState {
            MediaCliAuthState::SignedIn
        }
        async fn run_video(
            &self,
            _req: &ValidatedVideoRequest,
            _inputs: ByosVideoExecutionInputs<'_>,
            _runner: &dyn ByosCliRunner,
            _data_dir: &Path,
            _runtime: &ByosRuntime,
            _download_policy: DownloadPolicy,
        ) -> Result<ProviderMediaOutput, MediaGenError> {
            Err(MediaGenError::Provider("unused".into()))
        }
    }
    let collision = ByosVideoRegistry::default()
        .with_backend(Arc::new(CollidingBackend))
        .err()
        .expect("BYOK model ID collision rejected");
    assert_eq!(collision.code(), "invalid_params");

    let registry = ByosVideoRegistry::default()
        .with_backend(Arc::new(FakeCustomVideoBackend {
            auth: MediaCliAuthState::SignedIn,
        }))
        .unwrap();
    let statuses = registry.advertise_capabilities(
        |provider| match provider {
            "custom_video_cli" => MediaCliAuthState::SignedIn,
            _ => MediaCliAuthState::NotInstalled,
        },
        &MediaProviderPrefs::default(),
    );
    assert_eq!(statuses.len(), 2);
    let custom = statuses
        .iter()
        .find(|s| s.provider == "custom_video_cli")
        .expect("custom status advertised");
    assert_eq!(custom.readiness, ByosVideoReadiness::Ready);
    assert!(custom.capability.configured);
    assert_eq!(custom.capability.kind, MediaKind::Video);
    assert_eq!(custom.capability.route_kind, Some(MediaRouteKind::ByosCli));
    assert_eq!(
        custom.capability.route_detail.as_deref(),
        Some("custom-video CLI")
    );
    assert_eq!(
        custom.capability.operations,
        vec![
            MediaOperation::GenerateVideo,
            MediaOperation::EditVideo,
            MediaOperation::ExtendVideo,
        ]
    );
    assert!(custom.capability.supports_audio);
    assert!(custom.capability.supports_video_edit);
    assert!(custom.capability.supports_video_extend);
}

#[test]
fn bounded_spec_validation_and_unconfigured_error_typing() {
    let invalid_cases = [
        ByosVideoBackendSpec {
            provider: "",
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            provider: "openai",
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            provider: "auto",
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            default_duration_seconds: 99,
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            max_exec_timeout_secs: 0,
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            max_exec_timeout_secs: MAX_BYOS_VIDEO_TIMEOUT_SECS + 1,
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            max_output_bytes: 0,
            ..CUSTOM_VIDEO_SPEC
        },
        ByosVideoBackendSpec {
            max_output_bytes: MEDIA_GENERATED_VIDEO_MAX_BYTES + 1,
            ..CUSTOM_VIDEO_SPEC
        },
    ];
    for spec in invalid_cases {
        assert_eq!(spec.validate_spec().unwrap_err().code(), "invalid_params");
    }

    for (auth, enabled, expected_state, needle) in [
        (
            MediaCliAuthState::SignedIn,
            false,
            ByosVideoReadiness::DisabledInSettings,
            "turned off",
        ),
        (
            MediaCliAuthState::NotInstalled,
            true,
            ByosVideoReadiness::CliNotInstalled,
            "not installed",
        ),
        (
            MediaCliAuthState::NotSignedIn,
            true,
            ByosVideoReadiness::CliNotSignedIn,
            "not signed in",
        ),
    ] {
        let state = CUSTOM_VIDEO_SPEC.evaluate_readiness(auth, enabled);
        assert_eq!(state, expected_state);
        let err = CUSTOM_VIDEO_SPEC.unconfigured_error(state);
        assert_eq!(err.code(), "auth_missing");
        assert!(
            err.to_string().to_ascii_lowercase().contains(needle),
            "expected '{needle}' in '{err}'"
        );
    }
}

#[test]
fn validation_routes_additional_byos_video_backends_and_enforces_bounds() {
    let policy = SavePathPolicy {
        workspace_root: Some(PathBuf::from("/tmp")),
        data_dir: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
    };
    let backends: &[&'static ByosVideoBackendSpec] =
        &[&GROK_CLI_VIDEO_BACKEND_SPEC, &CUSTOM_VIDEO_SPEC];
    let prefs = MediaProviderPrefs::default();

    // Auto selects custom backend when audio + source video edit are required and grok lacks them.
    let edit_args = MediaGenerateVideoArgs {
        source_video_path: Some("clip.mp4".into()),
        audio: Some(true),
        duration_seconds: Some(8),
        resolution: Some("1080p".into()),
        ..base_video_args("extend clip with ambient rain audio")
    };
    let validated = validate_generate_video_with_backends(
        &edit_args,
        &policy,
        |_| false,
        |_| MediaCliAuthState::SignedIn,
        &prefs,
        |_| false,
        backends,
    )
    .expect("auto routes to audio/edit-capable BYOS video backend");
    assert_eq!(validated.profile.provider, "custom_video_cli");
    assert_eq!(validated.profile.model_id, "custom-cli-video");

    // Explicit unconfigured custom backend returns typed auth_missing.
    let unconfigured = validate_generate_video_with_backends(
        &MediaGenerateVideoArgs {
            provider: Some(MediaProviderChoice::Unknown("custom_video_cli".into())),
            ..base_video_args("calm wave")
        },
        &policy,
        |_| false,
        |_| MediaCliAuthState::NotInstalled,
        &prefs,
        |_| false,
        backends,
    )
    .unwrap_err();
    assert_eq!(unconfigured.code(), "auth_missing");
    assert!(unconfigured.to_string().contains("not installed"));

    // Explicit audio=true on audio-less Grok CLI is cleanly rejected as capability_unsupported.
    let audio_err = validate_generate_video_with_backends(
        &MediaGenerateVideoArgs {
            provider: Some(MediaProviderChoice::GrokCli),
            audio: Some(true),
            ..base_video_args("ocean with thunder")
        },
        &policy,
        |_| false,
        |_| MediaCliAuthState::SignedIn,
        &prefs,
        |_| false,
        backends,
    )
    .unwrap_err();
    assert_eq!(audio_err.code(), "capability_unsupported");
}

struct EmptyCliRunner;

#[async_trait]
impl ByosCliRunner for EmptyCliRunner {
    fn which(&self, _program: &str) -> Option<PathBuf> {
        None
    }

    async fn run(
        &self,
        _spec: crate::byos::CliCommandSpec,
    ) -> Result<CliCommandOutput, MediaGenError> {
        Err(MediaGenError::AuthMissing("not installed".into()))
    }
}

#[tokio::test]
async fn service_advertises_and_executes_additional_byos_video_backend() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let ws_dir = tmp.path().join("ws");
    std::fs::create_dir_all(&ws_dir).unwrap();
    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(store);
    let tid = ThreadId::new("thr_byos_vid_custom");
    let engine: goat2_contracts::EngineConfig = serde_json::from_value(json!({
        "providerInstanceId": "codex",
        "modelSelection": {"instanceId": "codex", "model": "test"},
        "runtimeMode": "full-access",
        "cwd": ws_dir.display().to_string(),
    }))
    .unwrap();
    store
        .create(
            &tid,
            goat2_contracts::ThreadCreated {
                capability_ceiling: None,
                kind: goat2_contracts::ThreadKind::User,
                title: "custom byos video".into(),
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
    let registry = Arc::new(
        ByosVideoRegistry::default()
            .with_backend(Arc::new(FakeCustomVideoBackend {
                auth: MediaCliAuthState::SignedIn,
            }))
            .unwrap(),
    );
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir,
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: Arc::new(EmptyCliRunner),
            codex_home: None,
            agy_brain_dir: None,
            grok_home: None,
            enable_live_probes: true,
        },
    )
    .with_byos_video_registry(registry);

    let caps = svc.capabilities_live().await;
    assert!(caps.models.iter().any(|m| m.provider == "custom_video_cli"
        && m.model_id == "custom-cli-video"
        && m.configured));
    assert!(
        caps.providers
            .iter()
            .any(|p| p.provider == "custom_video_cli"
                && p.ready
                && p.route_kind == MediaRouteKind::ByosCli)
    );

    let ctx = MediaExecutionContext {
        thread_id: Some(tid),
        workspace_root: Some(ws_dir),
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
        may_receive: None,
    };
    let out = svc
        .generate_video(
            &ctx,
            &MediaGenerateVideoArgs {
                audio: Some(true),
                duration_seconds: Some(8),
                client_request_id: Some("custom-vid-e2e".into()),
                ..base_video_args("sunset waves with ocean audio")
            },
        )
        .await
        .expect("service routes and executes registered BYOS video backend");
    assert_eq!(out.provider, "custom_video_cli");
    assert_eq!(out.model, "custom-cli-video");
    assert_eq!(out.mime_type, "video/mp4");
    assert_eq!(out.has_audio, Some(true));
}

static OVERSIZED_VIDEO_PROFILE: ModelProfile = ModelProfile {
    provider: "oversized_video_cli",
    model_id: "oversized-cli-video",
    display_name: "Oversized CLI Video",
    ..CUSTOM_VIDEO_PROFILE
};

static OVERSIZED_VIDEO_SPEC: ByosVideoBackendSpec = ByosVideoBackendSpec {
    provider: "oversized_video_cli",
    display_name: "Oversized Video CLI",
    route_detail: "oversized-video CLI",
    login_hint: "Run `oversized-video login`.",
    install_hint: "Install `oversized-video`.",
    default_duration_seconds: 8,
    max_exec_timeout_secs: 30,
    max_output_bytes: 16,
    caps_multi_frame_resolution: false,
    profile: &OVERSIZED_VIDEO_PROFILE,
};

struct OversizedOutputVideoBackend;

#[async_trait]
impl ByosVideoBackend for OversizedOutputVideoBackend {
    fn spec(&self) -> &'static ByosVideoBackendSpec {
        &OVERSIZED_VIDEO_SPEC
    }

    async fn probe(
        &self,
        _runner: &dyn ByosCliRunner,
        _data_dir: &Path,
        _runtime: &ByosRuntime,
    ) -> MediaCliAuthState {
        MediaCliAuthState::SignedIn
    }

    async fn run_video(
        &self,
        _req: &ValidatedVideoRequest,
        _inputs: ByosVideoExecutionInputs<'_>,
        _runner: &dyn ByosCliRunner,
        _data_dir: &Path,
        _runtime: &ByosRuntime,
        _download_policy: DownloadPolicy,
    ) -> Result<ProviderMediaOutput, MediaGenError> {
        Ok(ProviderMediaOutput {
            bytes: vec![0xAA; 64],
            mime_hint: "video/mp4".to_owned(),
            revised_prompt: None,
            duration_ms: Some(4000),
            has_audio: Some(false),
        })
    }
}

#[tokio::test]
async fn bounded_execution_rejects_oversized_output_and_isolated_probe_timeouts() {
    let policy = SavePathPolicy {
        workspace_root: Some(PathBuf::from("/tmp")),
        data_dir: None,
        runtime_mode: RuntimeMode::FullAccess,
        is_plan_mode: false,
        is_phone_caller: false,
        fenced: None,
    };
    let req = validate_generate_video_with_backends(
        &MediaGenerateVideoArgs {
            provider: Some(MediaProviderChoice::Unknown("oversized_video_cli".into())),
            ..base_video_args("test oversized clip")
        },
        &policy,
        |_| false,
        |_| MediaCliAuthState::SignedIn,
        &MediaProviderPrefs::default(),
        |_| false,
        &[&OVERSIZED_VIDEO_SPEC],
    )
    .unwrap();
    let inputs = ByosVideoExecutionInputs {
        first_frame: None,
        last_frame: None,
        keyframes: &[],
        references: &[],
        source_video: None,
    };
    let err = execute_byos_video_backend(
        &OversizedOutputVideoBackend,
        &req,
        inputs,
        &EmptyCliRunner,
        Path::new("/tmp"),
        &ByosRuntime::disabled_for_tests(),
        DownloadPolicy::strict(),
    )
    .await
    .unwrap_err();
    assert_eq!(err.code(), "provider_error");
    assert!(err.to_string().contains("outside its allowed size bounds"));

    // Per-backend probe timeout must not hide another healthy extra BYOS video backend.
    struct HungProbeVideoBackend;

    #[async_trait]
    impl ByosVideoBackend for HungProbeVideoBackend {
        fn spec(&self) -> &'static ByosVideoBackendSpec {
            &OVERSIZED_VIDEO_SPEC
        }

        async fn probe(
            &self,
            _runner: &dyn ByosCliRunner,
            _data_dir: &Path,
            _runtime: &ByosRuntime,
        ) -> MediaCliAuthState {
            std::future::pending::<MediaCliAuthState>().await
        }

        async fn run_video(
            &self,
            _req: &ValidatedVideoRequest,
            _inputs: ByosVideoExecutionInputs<'_>,
            _runner: &dyn ByosCliRunner,
            _data_dir: &Path,
            _runtime: &ByosRuntime,
            _download_policy: DownloadPolicy,
        ) -> Result<ProviderMediaOutput, MediaGenError> {
            std::future::pending::<Result<ProviderMediaOutput, MediaGenError>>().await
        }
    }

    tokio::time::pause();
    let timeout_err = execute_byos_video_backend(
        &HungProbeVideoBackend,
        &req,
        ByosVideoExecutionInputs {
            first_frame: None,
            last_frame: None,
            keyframes: &[],
            references: &[],
            source_video: None,
        },
        &EmptyCliRunner,
        Path::new("/tmp"),
        &ByosRuntime::disabled_for_tests(),
        DownloadPolicy::strict(),
    )
    .await
    .unwrap_err();
    assert_eq!(timeout_err.code(), "upstream_timeout");

    let registry = ByosVideoRegistry::default()
        .with_backend(Arc::new(FakeCustomVideoBackend {
            auth: MediaCliAuthState::SignedIn,
        }))
        .unwrap()
        .with_backend(Arc::new(HungProbeVideoBackend))
        .unwrap();
    let states = crate::byos::probe::probe_extra_video_backends(
        &ByosRuntime {
            cli_runner: Arc::new(EmptyCliRunner),
            enable_live_probes: true,
            ..ByosRuntime::default()
        },
        Path::new("/tmp"),
        &registry,
    )
    .await;
    assert_eq!(
        states.get("custom_video_cli"),
        Some(&MediaCliAuthState::SignedIn)
    );
    assert!(matches!(
        states.get("oversized_video_cli"),
        Some(MediaCliAuthState::Unknown(_))
    ));
}
