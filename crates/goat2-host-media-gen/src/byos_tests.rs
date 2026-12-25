//! Deterministic offline tests for BYOS CLIs (`codex_cli`, `antigravity_cli`, `grok_cli`),
//! pre-spawn security boundaries, inline Vault key CRUD, and provider ON/OFF preferences.

use std::collections::{HashMap, VecDeque};
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use goat2_contracts::{
    MediaEditImageArgs, MediaGenerateImageArgs, MediaProviderChoice, MediaRouteKind, RuntimeMode,
    ThreadId,
};
use goat2_host_assets::assets::AssetService;
use image::{DynamicImage, ImageFormat, Rgba, RgbaImage};
use serde_json::json;
use tokio::sync::Mutex;

use crate::byos::antigravity_cli::AGY_STRIPPED_ENV_VARS;
use crate::byos::grok_cli::{GROK_STRIPPED_ENV_PREFIXES, GROK_STRIPPED_ENV_VARS};
use crate::byos::probe::ByosRuntime;
use crate::byos::{ByosCliRunner, CliCommandOutput, CliCommandSpec};
use crate::context::MediaExecutionContext;
use crate::error::MediaGenError;
use crate::providers::ProviderEndpoints;
use crate::service::MediaGenService;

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

type MockExecStep = (CliCommandOutput, Option<(PathBuf, Vec<u8>)>);

#[derive(Default)]
struct MockCliState {
    installed: HashMap<String, PathBuf>,
    specs: Vec<CliCommandSpec>,
    codex_logged_in: bool,
    agy_logged_in: bool,
    grok_logged_in: bool,
    codex_exec_output: Option<CliCommandOutput>,
    codex_write_file: Option<(PathBuf, Vec<u8>)>,
    agy_exec_output: Option<CliCommandOutput>,
    agy_write_file: Option<(PathBuf, Vec<u8>)>,
    agy_exec_queue: VecDeque<MockExecStep>,
    grok_exec_output: Option<CliCommandOutput>,
    grok_write_rel_file: Option<(String, Vec<u8>)>,
    grok_require_existing_rel_paths: Vec<String>,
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
        if spec.program == "/usr/local/bin/codex"
            && spec.args.first().map(String::as_str) == Some("login")
        {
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
        // `grok whoami` is no `grok` subcommand: the CLI runs it as a prompt (#6207).
        assert!(
            !(spec.program == "grok" && spec.args.iter().any(|a| a == "whoami")),
            "Media Studio must never run `grok whoami`"
        );
        if spec.program == "grok" && spec.args.first().map(String::as_str) == Some("models") {
            self.probe_calls.fetch_add(1, Ordering::SeqCst);
            // `grok models` exits 0 either way; only its text tells the login state.
            return Ok(CliCommandOutput {
                exit_code: Some(0),
                stdout: if st.grok_logged_in {
                    "You are logged in as private@example.com\nAvailable models:\n  * grok-build (default)\n".into()
                } else {
                    "You are not logged in. Run `grok login`.\n".into()
                },
                stderr: String::new(),
            });
        }
        self.exec_calls.fetch_add(1, Ordering::SeqCst);
        if spec.program == "/usr/local/bin/codex" {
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
            if let Some((out, write_file)) = st.agy_exec_queue.pop_front() {
                if let Some((path, bytes)) = write_file {
                    if let Some(parent) = path.parent() {
                        std::fs::create_dir_all(parent).unwrap();
                    }
                    std::fs::write(&path, bytes).unwrap();
                }
                return Ok(out);
            }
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
        if spec.program == "grok" {
            if let Some(cwd) = spec.cwd.as_deref() {
                for req_rel in &st.grok_require_existing_rel_paths {
                    assert!(
                        cwd.join(req_rel).is_file(),
                        "expected staged reference file '{}' inside grok cwd",
                        req_rel
                    );
                }
                if let Some((rel, bytes)) = st.grok_write_rel_file.clone() {
                    let dest = cwd.join(rel);
                    if let Some(parent) = dest.parent() {
                        std::fs::create_dir_all(parent).unwrap();
                    }
                    std::fs::write(&dest, bytes).unwrap();
                }
            }
            return Ok(st.grok_exec_output.clone().unwrap_or(CliCommandOutput {
                exit_code: Some(0),
                stdout: String::new(),
                stderr: String::new(),
            }));
        }
        Err(MediaGenError::Provider("unexpected mock program".into()))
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
                google_workspace_connectors: None,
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
        fenced: None,
        may_receive: None,
    }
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
        codex_home: Some(codex_home.clone()),
        agy_brain_dir: Some(data_dir.join("agy_brain")),
        grok_home: None,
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
                quality: None,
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
    let login = specs
        .specs
        .iter()
        .find(|s| s.args == ["login", "status"])
        .expect("login probe");
    assert_eq!(login.program, "/usr/local/bin/codex");
    let exec_spec = specs
        .specs
        .iter()
        .find(|s| s.args.first().map(String::as_str) == Some("exec"))
        .expect("exec spec recorded");
    assert_eq!(exec_spec.program, login.program);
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
                quality: None,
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
async fn antigravity_cli_strips_acp_env_uses_non_plan_accept_edits_sandbox_and_never_falls_back_to_byok()
 {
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
        codex_home: Some(data_dir.join("codex_home")),
        agy_brain_dir: Some(brain_dir),
        grok_home: None,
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
                quality: None,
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
        assert!(
            exec_spec
                .args
                .windows(2)
                .any(|w| w == ["--mode", "accept-edits"]),
            "agy must use non-plan --mode accept-edits, got: {:?}",
            exec_spec.args
        );
        assert!(
            !exec_spec.args.windows(2).any(|w| w == ["--mode", "plan"]),
            "agy must NEVER pass --mode plan (causes implementation_plan.md hijack)"
        );
        assert!(
            exec_spec
                .args
                .contains(&"--disable-slash-commands".to_owned()),
            "agy must pass --disable-slash-commands"
        );
        assert!(
            exec_spec.args.windows(2).any(|w| w == ["--effort", "low"]),
            "agy must pass --effort low to avoid thinking-token waste"
        );
        assert!(
            !exec_spec
                .args
                .contains(&"--dangerously-skip-permissions".to_owned())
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
                quality: None,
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
                quality: None,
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
async fn grok_cli_enforces_sandbox_scrubs_ocx_env_reads_confined_output_and_blocks_byok_fallback() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let mut installed = HashMap::new();
    installed.insert("grok".to_owned(), PathBuf::from("/usr/local/bin/grok"));
    let stream_ok = format!(
        "{}\n{}\n",
        json!({
            "type": "tool_call",
            "subtype": "completed",
            "tool_call": {
                "function": {
                    "name": "image_gen",
                    "result": { "success": { "path": "output.png" } }
                }
            }
        }),
        json!({"type": "result", "subtype": "success", "is_error": false})
    );
    let runner = MockCliRunner::new(MockCliState {
        installed,
        grok_logged_in: true,
        grok_write_rel_file: Some(("output.png".to_owned(), sample_png(false))),
        grok_exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: stream_ok,
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: runner.clone(),
            codex_home: None,
            agy_brain_dir: None,
            grok_home: None,
            enable_live_probes: true,
        },
    );
    // Even with a paid xAI BYOK key stored in Vault, explicit grok_cli MUST NOT silently bill xAI BYOK.
    svc.set_provider_api_key("xai", "xai-never-bill-this")
        .await
        .unwrap();

    // 1. Live capabilities expose grok_cli as ready BYOS CLI (and no opencodex route exists).
    let caps = svc.capabilities_live().await;
    assert!(caps.models.iter().any(|m| {
        m.provider == "grok_cli"
            && m.model_id == "grok-cli-image"
            && m.configured
            && m.route_kind == Some(MediaRouteKind::ByosCli)
    }));
    assert!(
        caps.providers
            .iter()
            .any(|p| { p.provider == "grok_cli" && p.detected && p.enabled && p.ready })
    );

    // 2. Explicit grok_cli generation executes with OS sandbox, denied shell/exec tools, and scrubbed proxy env.
    let res = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "Minimal studio product photo of a matte ceramic mug".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: Some("1:1".into()),
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-gen-1".into()),
            },
        )
        .await
        .expect("grok_cli generation succeeds");
    assert_eq!(res.provider, "grok_cli");
    assert_eq!(res.model, "grok-cli-image");
    assert_eq!(res.mime_type, "image/png");

    {
        let st = runner.state.lock().await;
        let exec_spec = st
            .specs
            .iter()
            .find(|s| s.program == "grok" && s.args.contains(&"-p".to_owned()))
            .expect("grok -p spec recorded");
        assert!(
            exec_spec.args.windows(2).any(|w| w == ["-m", "grok-build"]),
            "expected discovered default model from `grok models`, got {:?}",
            exec_spec.args
        );
        assert!(
            exec_spec
                .args
                .windows(2)
                .any(|w| w == ["--sandbox", "enabled"])
        );
        assert!(exec_spec.args.contains(&"--disable-web-search".to_owned()));
        assert!(exec_spec.args.contains(&"--no-subagents".to_owned()));
        assert!(exec_spec.args.contains(&"--no-memory".to_owned()));
        assert!(
            exec_spec
                .args
                .windows(2)
                .any(|w| w == ["--deny", "Shell(*)"])
        );
        assert!(
            exec_spec
                .args
                .windows(2)
                .any(|w| w == ["--disallowed-tools", "Shell,Execute,Delete,Task"])
        );
        for var in GROK_STRIPPED_ENV_VARS {
            assert!(
                exec_spec.env_remove.iter().any(|k| k == var),
                "grok must scrub {var}"
            );
        }
        for prefix in GROK_STRIPPED_ENV_PREFIXES {
            assert!(
                exec_spec.env_remove_prefixes.iter().any(|p| p == prefix),
                "grok must scrub prefix {prefix}"
            );
        }
    }

    // 2b. Edit image with reference passes actual staged relative path (`inputs/ref_0.png`)
    //     that exists under `cwd`, and reads nested reported output (`renders/out.png`) directly.
    let ref_path = data_dir.join("ws").join("source.png");
    std::fs::write(&ref_path, sample_png(false)).unwrap();
    {
        let mut st = runner.state.lock().await;
        st.grok_require_existing_rel_paths = vec!["inputs/ref_0.png".to_owned()];
        st.grok_write_rel_file = Some(("renders/out.png".to_owned(), sample_png(false)));
        st.grok_exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: format!(
                "{}\n",
                json!({
                    "type": "tool_call",
                    "subtype": "completed",
                    "tool_call": {
                        "function": {
                            "name": "image_gen",
                            "result": { "success": { "path": "renders/out.png" } }
                        }
                    }
                })
            ),
            stderr: String::new(),
        });
    }
    let edit_res = svc
        .edit_image(
            &thread_ctx(&data_dir, false, false),
            &MediaEditImageArgs {
                quality: None,
                prompt: "Warm studio sunset lighting on the ceramic mug".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: vec!["source.png".into()],
                mask_path: None,
                aspect_ratio: Some("16:9".into()),
                resolution: None,
                transparent_background: None,
                output_format: Some("png".into()),
                output_path: None,
                client_request_id: Some("grok-edit-1".into()),
            },
        )
        .await
        .expect("grok_cli edit with staged ref and nested reported path succeeds");
    assert_eq!(edit_res.provider, "grok_cli");
    assert_eq!(edit_res.mime_type, "image/png");
    {
        let mut st = runner.state.lock().await;
        let edit_spec = st.specs.last().expect("grok edit spec recorded");
        let prompt_arg = edit_spec.args.last().expect("prompt arg");
        assert!(
            prompt_arg.contains("inputs/ref_0.png"),
            "grok edit prompt must pass confined relative staged path inputs/ref_0.png, got: {prompt_arg}"
        );
        st.grok_require_existing_rel_paths.clear();
    }

    // 3. Upfront rejection of transparentBackground / mask / svg (0 extra exec calls).
    let before = runner.exec_calls.load(Ordering::SeqCst);
    let err_alpha = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "transparent emblem".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: Some(true),
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-alpha-reject".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err_alpha.code(), "capability_unsupported");
    assert_eq!(runner.exec_calls.load(Ordering::SeqCst), before);

    // 4. Structured GenerateImage error returns clean provider error (zero silent xAI BYOK fallback, zero email PII).
    {
        let mut st = runner.state.lock().await;
        st.grok_write_rel_file = None;
        st.grok_exec_output = Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "type": "tool_call",
                "subtype": "completed",
                "tool_call": {
                    "function": {
                        "name": "image_gen",
                        "result": {
                            "error": [{"type": "content", "content": {"type": "text", "text": "Error"}}]
                        }
                    }
                }
            })
            .to_string(),
            stderr: String::new(),
        });
    }
    let tool_err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "minimal ceramic vase on stone pedestal".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-tool-err".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(tool_err.code(), "provider_error");
    assert!(!tool_err.to_string().contains("private@example.com"));

    // 5. Disabling grok_cli prevents execution even when logged in and paid xAI BYOK exists.
    let caps_off = svc.set_provider_enabled("grok_cli", false).await.unwrap();
    assert!(
        !caps_off
            .models
            .iter()
            .any(|m| m.provider == "grok_cli" && m.configured)
    );
    let disabled_err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "minimal ceramic bowl".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-disabled".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(disabled_err.code(), "auth_missing");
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
            codex_home: Some(data_dir.join("codex_home")),
            agy_brain_dir: None,
            grok_home: None,
            enable_live_probes: true,
        },
    );

    // 1. Plan mode refuses BEFORE any probe or CLI spawn (0 probe & 0 exec calls).
    let plan_err = svc
        .generate_image(
            &thread_ctx(&data_dir, true, false),
            &MediaGenerateImageArgs {
                quality: None,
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
                quality: None,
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
                quality: None,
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

/// `codex login status` that never answers beside a signed-in `agy`. A run ends at its own limit, as
/// `SystemByosCliRunner` ends it.
struct HungCodexRunner;

#[async_trait]
impl ByosCliRunner for HungCodexRunner {
    fn which(&self, program: &str) -> Option<PathBuf> {
        matches!(program, "codex" | "agy").then(|| PathBuf::from("/usr/local/bin").join(program))
    }

    async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError> {
        if spec.program == "agy" {
            return Ok(CliCommandOutput {
                exit_code: Some(0),
                stdout: "Signed in.".into(),
                stderr: String::new(),
            });
        }
        let hung = std::future::pending::<Result<CliCommandOutput, MediaGenError>>();
        tokio::time::timeout(spec.timeout, hung)
            .await
            .unwrap_or_else(|_| Err(MediaGenError::Timeout("hung".into())))
    }
}

#[tokio::test(start_paused = true)]
async fn a_hung_cli_does_not_hide_another_signed_in_cli() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let service = MediaGenService::with_byos_runtime(
        assets,
        data_dir,
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: Arc::new(HungCodexRunner),
            ..ByosRuntime::default()
        },
    );
    let caps = service.capabilities_live().await;
    let configured: Vec<&str> = caps
        .models
        .iter()
        .filter(|m| m.configured)
        .map(|m| m.provider.as_str())
        .collect();
    assert_eq!(configured, ["antigravity_cli"]);
}

#[tokio::test]
async fn provider_prefs_fails_closed_on_corrupt_file_and_serializes_concurrent_toggles() {
    // 1. Corrupt existing provider-prefs.json -> fails closed (all disabled) & refuses toggle overwrite.
    let (_tmp1, assets1, data_dir1) = make_assets_and_dir();
    let svc1 = MediaGenService::with_byos_runtime(
        assets1,
        data_dir1.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime::disabled_for_tests(),
    );
    svc1.set_provider_api_key("openai", "sk-original-unchanged")
        .await
        .expect("initial key save succeeds");
    std::fs::create_dir_all(data_dir1.join("media-gen")).unwrap();
    std::fs::write(
        data_dir1.join("media-gen").join("provider-prefs.json"),
        b"{corrupt json",
    )
    .unwrap();
    svc1.set_provider_enabled("openai", true)
        .await
        .expect_err("toggle must refuse to silently overwrite corrupt prefs");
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

    // 3. Saving/rotating a key on an explicitly OFF provider stores the credential in Vault
    //    WITHOUT ever flipping its durable OFF preference back ON (zero two-phase crash window).
    let after_key_while_off = svc2
        .set_provider_api_key("openai", "sk-stored-while-off")
        .await
        .expect("saving key into vault succeeds independently of OFF toggle");
    let openai_off = after_key_while_off
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap();
    assert!(openai_off.has_stored_key && openai_off.detected);
    assert!(
        !openai_off.enabled && !openai_off.ready,
        "saving a key must NEVER silently re-enable an explicitly disabled paid provider"
    );

    // 4. Vault failure on a disabled provider leaves provider OFF and returns storage_error.
    let (_tmp3, assets3, data_dir3) = make_assets_and_dir();
    let svc3 = MediaGenService::with_byos_runtime(
        assets3,
        data_dir3.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime::disabled_for_tests(),
    );
    svc3.set_provider_enabled("openai", false).await.unwrap();
    let _ = std::fs::remove_dir_all(data_dir3.join("secrets"));
    std::fs::write(data_dir3.join("secrets"), b"not-a-directory").unwrap();
    let vault_fail_err = svc3
        .set_provider_api_key("openai", "sk-vault-fail")
        .await
        .expect_err("vault open failure must fail set_provider_api_key");
    assert_eq!(vault_fail_err.code(), "storage_error");
    let after_vault_fail = svc3.capabilities_live().await;
    let openai_still_off = after_vault_fail
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap();
    assert!(!openai_still_off.enabled && !openai_still_off.ready);
}

#[tokio::test]
async fn antigravity_cli_surfaces_and_retries_transient_503_once() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let brain_dir = data_dir.join("agy_brain");
    let conv_ok = "conv_retry_ok";
    let generated_ok = brain_dir.join(conv_ok).join("generated_media.png");
    let mut installed = HashMap::new();
    installed.insert("agy".to_owned(), PathBuf::from("/usr/local/bin/agy"));

    let mut queue = VecDeque::new();
    // Attempt 1: transient 503 UNAVAILABLE via structured AGY_ERROR.
    queue.push_back((
        CliCommandOutput {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: r#"AGY_ERROR: {"short_error":"503 no capacity for model","status":"UNAVAILABLE","retryable":true}"#.into(),
        },
        None,
    ));
    // Attempt 2: succeeds and writes generated raster image.
    queue.push_back((
        CliCommandOutput {
            exit_code: Some(0),
            stdout: json!({
                "conversation_id": conv_ok,
                "status": "SUCCESS",
                "response": "Generated image.",
            })
            .to_string(),
            stderr: String::new(),
        },
        Some((generated_ok, sample_png(false))),
    ));

    let runner = MockCliRunner::new(MockCliState {
        installed,
        agy_logged_in: true,
        agy_exec_queue: queue,
        ..Default::default()
    });
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: runner.clone(),
            codex_home: None,
            agy_brain_dir: Some(brain_dir),
            grok_home: None,
            enable_live_probes: true,
        },
    );

    // 1. Transient 503 retries once and succeeds on attempt 2.
    let res = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "minimal ripe yellow banana icon".into(),
                provider: Some(MediaProviderChoice::AntigravityCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: Some("1:1".into()),
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("agy-503-retry-ok".into()),
            },
        )
        .await
        .expect("transient 503 should succeed on single retry");
    assert_eq!(res.provider, "antigravity_cli");
    assert_eq!(runner.exec_calls.load(Ordering::SeqCst), 2);

    // 2. Exit-0 JSON response reporting upstream 503 UNAVAILABLE without producing an image
    //    must surface 503 (never generic "without producing a raster image") and cap at 1 retry.
    let before = runner.exec_calls.load(Ordering::SeqCst);
    {
        let mut st = runner.state.lock().await;
        for _ in 0..2 {
            st.agy_exec_queue.push_back((
                CliCommandOutput {
                    exit_code: Some(0),
                    stdout: json!({
                        "conversation_id": "conv_503_resp",
                        "status": "SUCCESS",
                        "response": "The image-generator subagent failed with HTTP 503 UNAVAILABLE (model overloaded).",
                    })
                    .to_string(),
                    stderr: String::new(),
                },
                None,
            ));
        }
    }
    let err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "minimal studio mug".into(),
                provider: Some(MediaProviderChoice::AntigravityCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("agy-503-response-err".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err.code(), "provider_error");
    let msg = err.to_string().to_ascii_lowercase();
    assert!(
        msg.contains("503") || msg.contains("unavailable"),
        "expected 503/unavailable error message, got: {err}"
    );
    assert_eq!(
        runner.exec_calls.load(Ordering::SeqCst) - before,
        2,
        "must retry at most once on transient 503"
    );

    // 3. Non-503 quota errors (429 RESOURCE_EXHAUSTED) must NOT retry.
    let before_429 = runner.exec_calls.load(Ordering::SeqCst);
    {
        let mut st = runner.state.lock().await;
        st.agy_exec_queue.push_back((
            CliCommandOutput {
                exit_code: Some(1),
                stdout: String::new(),
                stderr: r#"AGY_ERROR: {"short_error":"rate limited","status":"RESOURCE_EXHAUSTED","retryable":true}"#.into(),
            },
            None,
        ));
    }
    let err_429 = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "minimal studio mug".into(),
                provider: Some(MediaProviderChoice::AntigravityCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("agy-429-no-retry".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err_429.code(), "quota_exceeded");
    assert_eq!(
        runner.exec_calls.load(Ordering::SeqCst) - before_429,
        1,
        "429 quota error must not trigger transient-503 retry"
    );
}

#[test]
fn http_status_code_matcher_avoids_timestamps_uuids_and_decimals() {
    use crate::byos::contains_http_status_code;

    assert!(contains_http_status_code(
        "http 429 too many requests",
        "429"
    ));
    assert!(contains_http_status_code("status=503 unavailable", "503"));
    assert!(contains_http_status_code("failed (503)", "503"));
    assert!(contains_http_status_code("429", "429"));

    assert!(!contains_http_status_code("1797039742912", "429"));
    assert!(!contains_http_status_code("0429abcd-1429-4290-9429", "429"));
    assert!(!contains_http_status_code("call-429-uuid", "429"));
    assert!(!contains_http_status_code("elapsed 429ms", "429"));
    assert!(!contains_http_status_code(
        "duration_seconds: 12.503",
        "503"
    ));
}

#[tokio::test]
async fn grok_cli_never_misclassifies_stream_json_429_timestamps_uuids_or_user_prompt_as_quota() {
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let mut installed = HashMap::new();
    installed.insert("grok".to_owned(), PathBuf::from("/usr/local/bin/grok"));

    // Real-world stream-json shape where timestamps, UUIDs, and token counts contain "429",
    // and the echoed user prompt mentions "safety" and "quota", while image_gen returns "Error".
    let stream_with_429_noise = [
        json!({
            "type": "system",
            "subtype": "init",
            "session_id": "0429abcd-1429-4290-9429-123456789429",
            "model": "auto"
        })
        .to_string(),
        json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": "Generate a safety vest icon for a quota dashboard"}]
            },
            "session_id": "0429abcd-1429-4290-9429-123456789429"
        })
        .to_string(),
        json!({
            "type": "tool_call",
            "subtype": "completed",
            "call_id": "call-429f-9999",
            "tool_call": {
                "function": {
                    "name": "image_gen",
                    "result": {
                        "error": [{"type": "content", "content": {"type": "text", "text": "Error"}}]
                    }
                },
                "startedAtMs": "1797039742900",
                "completedAtMs": "1797039742999"
            },
            "session_id": "0429abcd-1429-4290-9429-123456789429",
            "timestamp_ms": 1797039742999_u64
        })
        .to_string(),
        json!({
            "type": "result",
            "subtype": "success",
            "is_error": false,
            "duration_ms": 1429,
            "result": "Image generation failed with a generic error from GenerateImage.",
            "session_id": "0429abcd-1429-4290-9429-123456789429",
            "usage": {"inputTokens": 24290, "outputTokens": 429, "reasoningTokens": 429}
        })
        .to_string(),
    ]
    .join("\n");

    let runner = MockCliRunner::new(MockCliState {
        installed,
        grok_logged_in: true,
        grok_exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: stream_with_429_noise,
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let svc = MediaGenService::with_byos_runtime(
        assets,
        data_dir.clone(),
        ProviderEndpoints::default(),
        false,
        ByosRuntime {
            cli_runner: runner.clone(),
            codex_home: None,
            agy_brain_dir: None,
            grok_home: None,
            enable_live_probes: true,
        },
    );

    // 1. Timestamps/UUIDs containing 429 and prompt words must NEVER trigger QuotaExceeded or SafetyBlocked.
    let err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "Generate a safety vest icon for a quota dashboard".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: Some("1:1".into()),
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-429-false-positive".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.code(),
        "provider_error",
        "429 in timestamps/UUIDs must not misclassify as quota_exceeded; got: {err}"
    );

    // 2. Real Grok CLI usage-limit stderr ("You're out of usage") MUST classify as QuotaExceeded.
    {
        let mut st = runner.state.lock().await;
        st.grok_exec_output = Some(CliCommandOutput {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "Error: Increase limits for faster responses: You're out of usage. Switch to Auto, or ask your admin to increase your limit to continue.".into(),
        });
    }
    let usage_err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "ceramic cup".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-real-usage-limit".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(usage_err.code(), "quota_exceeded");

    // 3. Real HTTP 429 in stderr MUST still classify as QuotaExceeded.
    {
        let mut st = runner.state.lock().await;
        st.grok_exec_output = Some(CliCommandOutput {
            exit_code: Some(1),
            stdout: String::new(),
            stderr: "Upstream request failed: HTTP 429 Too Many Requests".into(),
        });
    }
    let http429_err = svc
        .generate_image(
            &thread_ctx(&data_dir, false, false),
            &MediaGenerateImageArgs {
                quality: None,
                prompt: "ceramic cup".into(),
                provider: Some(MediaProviderChoice::GrokCli),
                model: None,
                reference_images: Vec::new(),
                aspect_ratio: None,
                resolution: None,
                transparent_background: None,
                output_format: None,
                output_path: None,
                client_request_id: Some("grok-real-http-429".into()),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(http429_err.code(), "quota_exceeded");
}

/// #6207: Media Studio's Grok row follows GOAT's signed-in Grok provider slot. The probe runs
/// `grok models` (never `grok whoami`, which `grok` runs as an agent turn) in the slot's
/// `GROK_HOME`, generation runs in that same home, and a missing CLI reads "not installed".
#[tokio::test]
async fn grok_media_status_follows_the_signed_in_provider_slot_and_tells_three_states() {
    use goat2_contracts::MediaCliAuthState;
    use goat2_engine_acp::agents::grok_slots::{GrokAuthSlot, GrokSlotStore};

    let grok_row = |caps: &goat2_contracts::MediaCapabilitiesResponse| {
        caps.providers
            .iter()
            .find(|p| p.provider == "grok_cli")
            .cloned()
            .expect("grok_cli provider row")
    };
    let service = |assets, data_dir: PathBuf, runner: Arc<MockCliRunner>| {
        MediaGenService::with_byos_runtime(
            assets,
            data_dir.clone(),
            ProviderEndpoints::default(),
            false,
            ByosRuntime {
                cli_runner: runner,
                codex_home: None,
                agy_brain_dir: None,
                grok_home: Some(data_dir.join("terminal-grok-home")),
                enable_live_probes: true,
            },
        )
    };

    // Signed in through GOAT's Grok provider (Slot A) and installed: signed in, in the slot home.
    let (_tmp, assets, data_dir) = make_assets_and_dir();
    let store = GrokSlotStore::under_data_dir(&data_dir);
    store
        .save_slot_auth_file(
            GrokAuthSlot::Unified,
            "grok",
            br#"{"access_token":"slot-a"}"#,
        )
        .unwrap();
    let slot_home = store.slot_home(GrokAuthSlot::Unified, "grok");
    let mut installed = HashMap::new();
    installed.insert("grok".to_owned(), PathBuf::from("/usr/local/bin/grok"));
    let stream_ok = format!(
        "{}\n",
        json!({
            "type": "tool_call",
            "tool_call": {"function": {"name": "image_gen", "result": {"success": {"path": "output.png"}}}}
        })
    );
    let runner = MockCliRunner::new(MockCliState {
        installed,
        grok_logged_in: true,
        grok_write_rel_file: Some(("output.png".to_owned(), sample_png(false))),
        grok_exec_output: Some(CliCommandOutput {
            exit_code: Some(0),
            stdout: stream_ok,
            stderr: String::new(),
        }),
        ..Default::default()
    });
    let svc = service(assets, data_dir.clone(), runner.clone());
    let caps = svc.capabilities_live().await;
    let row = grok_row(&caps);
    assert!(
        row.detected && row.ready,
        "signed-in Grok must be ready: {row:?}"
    );
    assert_eq!(row.cli_auth, Some(MediaCliAuthState::SignedIn));
    let codex = caps
        .providers
        .iter()
        .find(|p| p.provider == "codex_cli")
        .unwrap();
    assert_eq!(codex.cli_auth, Some(MediaCliAuthState::NotInstalled));
    let openai = caps
        .providers
        .iter()
        .find(|p| p.provider == "openai")
        .unwrap();
    assert_eq!(openai.cli_auth, None, "BYOK rows carry no CLI state");

    let slot_home_text = slot_home.to_string_lossy().into_owned();
    {
        let st = runner.state.lock().await;
        let probe = st
            .specs
            .iter()
            .find(|s| s.program == "grok" && s.args == ["models"])
            .expect("grok models probe recorded");
        assert_eq!(probe.env_set.get("GROK_HOME"), Some(&slot_home_text));
    }

    svc.generate_image(
        &thread_ctx(&data_dir, false, false),
        &MediaGenerateImageArgs {
            quality: None,
            prompt: "A matte ceramic mug".into(),
            provider: Some(MediaProviderChoice::GrokCli),
            model: None,
            reference_images: Vec::new(),
            aspect_ratio: None,
            resolution: None,
            output_format: None,
            transparent_background: None,
            output_path: None,
            client_request_id: Some("grok-slot-home".into()),
        },
    )
    .await
    .expect("grok_cli generation in the slot home succeeds");
    {
        let st = runner.state.lock().await;
        let run = st
            .specs
            .iter()
            .find(|s| s.program == "grok" && s.args.iter().any(|a| a == "-p"))
            .expect("grok -p spec recorded");
        assert_eq!(run.env_set.get("GROK_HOME"), Some(&slot_home_text));
        assert!(run.env_remove.iter().any(|n| n == "GROK_AUTH_PATH"));
    }

    // Installed, nobody signed in: not signed in.
    let (_tmp2, assets2, data_dir2) = make_assets_and_dir();
    let mut installed = HashMap::new();
    installed.insert("grok".to_owned(), PathBuf::from("/usr/local/bin/grok"));
    let runner = MockCliRunner::new(MockCliState {
        installed,
        grok_logged_in: false,
        ..Default::default()
    });
    let row = grok_row(
        &service(assets2, data_dir2, runner)
            .capabilities_live()
            .await,
    );
    assert!(!row.detected && !row.ready);
    assert_eq!(row.cli_auth, Some(MediaCliAuthState::NotSignedIn));

    // Not installed, even with a GOAT slot sign-in: not installed, and nothing is run.
    let (_tmp3, assets3, data_dir3) = make_assets_and_dir();
    GrokSlotStore::under_data_dir(&data_dir3)
        .save_slot_auth_file(
            GrokAuthSlot::Unified,
            "grok",
            br#"{"access_token":"slot-a"}"#,
        )
        .unwrap();
    let runner = MockCliRunner::new(MockCliState::default());
    let row = grok_row(
        &service(assets3, data_dir3, runner.clone())
            .capabilities_live()
            .await,
    );
    assert!(!row.detected);
    assert_eq!(row.cli_auth, Some(MediaCliAuthState::NotInstalled));
    assert!(runner.state.lock().await.specs.is_empty());
}

/// The desktop app ends the group of a host that crashed, and knows no other group of these programs.
#[cfg(unix)]
#[tokio::test]
async fn a_cli_stays_in_the_process_group_of_the_host() {
    let spec = CliCommandSpec {
        program: "/bin/sh".into(),
        args: vec!["-c".into(), "/bin/ps -o pgid= -p $$".into()],
        cwd: None,
        env_remove: Vec::new(),
        env_remove_prefixes: Vec::new(),
        env_set: Default::default(),
        timeout: std::time::Duration::from_secs(60),
    };
    let said = crate::byos::SystemByosCliRunner
        .run(spec)
        .await
        .unwrap()
        .stdout;
    // SAFETY: getpgrp takes nothing and cannot fail.
    let own = unsafe { libc::getpgrp() };
    assert_eq!(said.trim(), own.to_string());
}
