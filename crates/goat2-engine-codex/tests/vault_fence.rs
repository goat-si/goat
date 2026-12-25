//! Sessions and helpers of Codex behind the Vault fence, with a launcher that puts up nothing and the fake app-server.
#![cfg(unix)]

mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use goat2_contracts::{EngineConfig, ProviderInstanceId, RuntimeModeKnown, ThreadId};
use goat2_engine_api::vault_fence::{FenceOutcome, FenceRequest};
use goat2_engine_api::{EngineFactory, McpEndpoint, SessionSpec};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use support::fake::{load, write_temp};

/// Writes down each start, puts up nothing and becomes the program.
const LAUNCHER: &str = r#"#!/bin/sh
echo start >> "HERE/starts"
read -r length
dd bs=1 count="$length" of=/dev/null 2>/dev/null
while [ "$1" != -- ]; do shift; done
shift
printf 'exec\n'
exec "$@"
"#;

fn script(path: &Path, text: &str) {
    goat2_engine_api::spawn_guard::create_locked(|| {
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    });
}

struct Scene {
    folder: tempfile::TempDir,
    request: FenceRequest,
}

impl Scene {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let launcher = folder.path().join("launcher");
        let here = folder.path().display().to_string();
        script(&launcher, &LAUNCHER.replace("HERE", &here));
        Self {
            folder,
            request: FenceRequest::new(launcher, *b"{}"),
        }
    }

    fn starts(&self) -> usize {
        let text = std::fs::read_to_string(self.folder.path().join("starts"));
        text.unwrap_or_default().lines().count()
    }

    /// A session with this program behind the fence.
    async fn start(&self, program: PathBuf) -> Result<(), String> {
        let recording = write_temp(&load("codex-0.167.0/basic.json"));
        let options = CodexEngineOptions {
            program,
            env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), recording.into())],
            client_version: "0.0.0".into(),
            ..CodexEngineOptions::default()
        };
        let engine = EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::new("codex"),
            model_selection: serde_json::from_value(serde_json::json!({
                "instanceId": "codex",
                "model": "gpt-6-luna",
                "options": [{"id": "reasoningEffort", "value": "low"}],
            }))
            .unwrap(),
            // As in the recording. The driver goes by the request alone.
            runtime_mode: RuntimeModeKnown::ApprovalRequired.into(),
            cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        };
        let mcp = McpEndpoint {
            url: "http://127.0.0.1:3873/mcp".into(),
            bearer_token: "test-token-0123456789abcdef".into(),
        };
        let mut spec = SessionSpec::new(ThreadId::new("goat-thread-1"), engine, mcp);
        spec.vault_fence = Some(self.request.clone());
        let started = CodexEngineFactory::new(options).start(spec).await;
        started.map(drop).map_err(|error| error.to_string())
    }
}

#[tokio::test]
async fn a_session_counts_after_its_handshake_and_not_before() {
    let scene = Scene::new();
    let answer = scene
        .start(env!("CARGO_BIN_EXE_goat2-fake-codex").into())
        .await;
    answer.unwrap();
    assert_eq!(scene.starts(), 1);
    assert_eq!(scene.request.outcome(), Some(FenceOutcome::Confirmed));

    // The launcher said exec, and then the program was not there or ended.
    for text in ["#!/nowhere/interpreter\n", "#!/bin/sh\nexit 0\n"] {
        let scene = Scene::new();
        let program = scene.folder.path().join("codex");
        script(&program, text);
        scene.start(program).await.unwrap_err();
        assert!(scene.starts() >= 1);
        assert_ne!(
            scene.request.outcome(),
            Some(FenceOutcome::Confirmed),
            "{text}"
        );
    }
}

#[tokio::test]
async fn a_launcher_that_refuses_starts_nothing() {
    let scene = Scene::new();
    script(
        &scene.folder.path().join("launcher"),
        "#!/bin/sh\nprintf 'fence:kernel_too_old\\n'\nexit 1\n",
    );
    let ran = scene.folder.path().join("ran");
    let program = scene.folder.path().join("codex");
    script(&program, &format!("#!/bin/sh\ntouch '{}'\n", ran.display()));
    let error = scene.start(program).await.unwrap_err();
    assert!(!ran.exists(), "{error}");
    assert_ne!(scene.request.outcome(), Some(FenceOutcome::Confirmed));
}
