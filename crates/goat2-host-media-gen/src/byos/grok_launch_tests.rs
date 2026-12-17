//! #6207 regressions: Media Studio's Grok probe never runs `grok whoami`, runs `grok models`
//! in GOAT's active Grok slot home, and tells not installed, not signed in and signed in apart.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::MediaCliAuthState;
use goat2_engine_acp::agents::grok_slots::{GrokAuthSlot, GrokSlotStore};
use tokio::sync::Mutex;

use super::*;
use crate::byos::{ByosCliRunner, CliCommandOutput, CliCommandSpec};
use crate::error::MediaGenError;

/// A fake `grok`: `models` answers from a queue; `whoami` (an agent turn on real `grok`) fails
/// the test on the spot.
#[derive(Default)]
struct FakeGrok {
    installed: HashMap<String, PathBuf>,
    models: Mutex<VecDeque<Result<CliCommandOutput, MediaGenError>>>,
    specs: Mutex<Vec<CliCommandSpec>>,
}

impl FakeGrok {
    fn installed(program: &str) -> Self {
        let mut installed = HashMap::new();
        installed.insert(program.to_owned(), PathBuf::from("/usr/local/bin/grok"));
        Self {
            installed,
            ..Self::default()
        }
    }

    fn answering(self, answers: Vec<Result<CliCommandOutput, MediaGenError>>) -> Arc<Self> {
        *self.models.try_lock().unwrap() = answers.into();
        Arc::new(self)
    }

    async fn specs(&self) -> Vec<CliCommandSpec> {
        self.specs.lock().await.clone()
    }
}

#[async_trait]
impl ByosCliRunner for FakeGrok {
    fn which(&self, program: &str) -> Option<PathBuf> {
        self.installed.get(program).cloned()
    }

    async fn run(&self, spec: CliCommandSpec) -> Result<CliCommandOutput, MediaGenError> {
        assert!(
            !spec.args.iter().any(|a| a == "whoami"),
            "Media Studio must never run `grok whoami` (it starts an agent turn): {:?}",
            spec.args
        );
        assert_eq!(
            spec.args,
            vec!["models".to_owned()],
            "only `grok models` probes"
        );
        self.specs.lock().await.push(spec);
        self.models
            .lock()
            .await
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected extra `grok models` run"))
    }
}

fn out(code: i32, stdout: &str) -> Result<CliCommandOutput, MediaGenError> {
    Ok(CliCommandOutput {
        exit_code: Some(code),
        stdout: stdout.to_owned(),
        stderr: String::new(),
    })
}

const LOGGED_IN: &str =
    "You are logged in as person@example.com\nAvailable models:\n  * grok-build (default)\n";
const LOGGED_OUT: &str = "You are not logged in. Run `grok login`.\n";

fn signed_in_slot(data_dir: &Path, slot: GrokAuthSlot) -> PathBuf {
    let store = GrokSlotStore::under_data_dir(data_dir);
    store
        .save_slot_auth_file(
            slot,
            GROK_MEDIA_INSTANCE_ID,
            br#"{"access_token":"slot-token"}"#,
        )
        .unwrap();
    store.slot_home(slot, GROK_MEDIA_INSTANCE_ID)
}

fn write_grok_instance(data_dir: &Path, config: serde_json::Value) {
    std::fs::create_dir_all(data_dir).unwrap();
    let instances = serde_json::json!([
        {"instanceId": "codex", "driver": "codex", "enabled": true},
        {"instanceId": "grok", "driver": "grok", "enabled": true, "config": config},
    ]);
    std::fs::write(
        data_dir.join("provider-instances.json"),
        serde_json::to_vec(&instances).unwrap(),
    )
    .unwrap();
}

fn env<'a>(spec: &'a CliCommandSpec, name: &str) -> Option<&'a str> {
    spec.env_set.get(name).map(String::as_str)
}

#[test]
fn signed_in_unified_slot_pins_its_grok_home_and_provider_env_hygiene() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let slot_home = signed_in_slot(&data_dir, GrokAuthSlot::Unified);

    let launch = GrokCliLaunch::resolve(&data_dir, Some(&tmp.path().join("dot-grok")));
    assert_eq!(
        launch.home_source,
        GrokHomeSource::ActiveSlot(GrokAuthSlot::Unified)
    );
    assert_eq!(launch.program, "grok");
    assert_eq!(launch.grok_home.as_deref(), Some(slot_home.as_path()));

    let spec = launch.command(vec!["-p".into(), "x".into()], None, Duration::from_secs(1));
    let slot_home_text = slot_home.to_string_lossy();
    assert_eq!(env(&spec, "GROK_HOME"), Some(slot_home_text.as_ref()));
    assert_eq!(
        env(&spec, "GOAT2_GROK_AUTH_NAMESPACE"),
        Some("goat2.provider.grok.unified.v1")
    );
    for inherited in [
        "GROK_HOME",
        "GROK_AUTH_PATH",
        "GROK_PRIVATE_INFERENCE",
        "GROK_CLI_CHAT_PROXY_BASE_URL",
    ] {
        assert!(
            spec.env_remove.iter().any(|n| n == inherited),
            "inherited {inherited} must be scrubbed before the slot is pinned"
        );
    }
    assert!(spec.env_remove_prefixes.iter().any(|p| p == "OCX_"));
    assert!(spec.env_remove_prefixes.iter().any(|p| p == "OPENCODEX_"));
}

#[test]
fn legacy_toggle_uses_the_legacy_slot_its_pinned_binary_and_private_inference() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    write_grok_instance(
        &data_dir,
        serde_json::json!({
            "grokLegacySub": "true",
            "grokLegacyBinaryPath": "/opt/grok-legacy/grok",
            "grokPrivateInference": "true",
            "grokPrivateEndpoint": "https://bedrock.example.com/v1",
        }),
    );
    // Only the unified slot is signed in: the legacy slot is active, so the unified sign-in is not used.
    signed_in_slot(&data_dir, GrokAuthSlot::Unified);
    let cli_home = tmp.path().join("dot-grok");
    let launch = GrokCliLaunch::resolve(&data_dir, Some(&cli_home));
    assert_eq!(launch.home_source, GrokHomeSource::CliDefault);
    assert_eq!(launch.program, "grok");
    assert_eq!(launch.grok_home.as_deref(), Some(cli_home.as_path()));

    let legacy_home = signed_in_slot(&data_dir, GrokAuthSlot::LegacySub);
    let launch = GrokCliLaunch::resolve(&data_dir, Some(&cli_home));
    assert_eq!(
        launch.home_source,
        GrokHomeSource::ActiveSlot(GrokAuthSlot::LegacySub)
    );
    assert_eq!(launch.program, "/opt/grok-legacy/grok");
    let spec = launch.command(Vec::new(), None, Duration::from_secs(1));
    let legacy_home_text = legacy_home.to_string_lossy();
    assert_eq!(env(&spec, "GROK_HOME"), Some(legacy_home_text.as_ref()));
    assert_eq!(
        env(&spec, "GOAT2_GROK_AUTH_NAMESPACE"),
        Some("goat2.provider.grok.legacy-sub.v1")
    );
    assert_eq!(env(&spec, "GROK_PRIVATE_INFERENCE"), Some("1"));
    assert_eq!(
        env(&spec, "GROK_PRIVATE_INFERENCE_ENDPOINT"),
        Some("https://bedrock.example.com/v1")
    );
}

#[test]
fn without_a_slot_sign_in_the_cli_keeps_its_own_home() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let launch = GrokCliLaunch::resolve(&data_dir, None);
    assert_eq!(launch.home_source, GrokHomeSource::CliDefault);
    assert_eq!(launch.grok_home, None);
    let spec = launch.command(Vec::new(), None, Duration::from_secs(1));
    assert_eq!(
        env(&spec, "GROK_HOME"),
        None,
        "the CLI picks GROK_HOME or ~/.grok itself"
    );
    assert!(!spec.env_remove.iter().any(|n| n == "GROK_HOME"));
}

#[tokio::test]
async fn missing_cli_reads_not_installed_without_running_anything() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    signed_in_slot(&data_dir, GrokAuthSlot::Unified);
    let runner = Arc::new(FakeGrok::default());
    let launch = GrokCliLaunch::resolve(&data_dir, None);
    assert_eq!(
        probe(runner.as_ref(), &launch).await,
        MediaCliAuthState::NotInstalled
    );
    assert!(runner.specs().await.is_empty());
}

#[tokio::test]
async fn models_in_the_slot_home_reads_signed_in() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let slot_home = signed_in_slot(&data_dir, GrokAuthSlot::Unified);
    let runner = FakeGrok::installed("grok").answering(vec![out(0, LOGGED_IN)]);
    let launch = GrokCliLaunch::resolve(&data_dir, Some(&tmp.path().join("dot-grok")));
    assert_eq!(
        probe(runner.as_ref(), &launch).await,
        MediaCliAuthState::SignedIn
    );
    let specs = runner.specs().await;
    assert_eq!(specs.len(), 1);
    let slot_home_text = slot_home.to_string_lossy();
    assert_eq!(env(&specs[0], "GROK_HOME"), Some(slot_home_text.as_ref()));
    assert_eq!(env(&specs[0], "GROK_DISABLE_AUTOUPDATER"), Some("1"));
    assert!(specs[0].timeout <= Duration::from_secs(2));
}

#[tokio::test]
async fn logged_out_answer_without_any_sign_in_reads_not_signed_in() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let runner = FakeGrok::installed("grok").answering(vec![out(0, LOGGED_OUT)]);
    let launch = GrokCliLaunch::resolve(&data_dir, Some(&tmp.path().join("dot-grok")));
    assert_eq!(
        probe(runner.as_ref(), &launch).await,
        MediaCliAuthState::NotSignedIn
    );
    assert_eq!(
        runner.specs().await.len(),
        1,
        "no recheck without a sign-in on disk"
    );
}

#[tokio::test]
async fn logged_out_answer_with_a_slot_sign_in_is_rechecked_once_for_a_token_refresh() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    signed_in_slot(&data_dir, GrokAuthSlot::Unified);
    let launch = GrokCliLaunch::resolve(&data_dir, None);

    let refreshed =
        FakeGrok::installed("grok").answering(vec![out(0, LOGGED_OUT), out(0, LOGGED_IN)]);
    assert_eq!(
        probe(refreshed.as_ref(), &launch).await,
        MediaCliAuthState::SignedIn
    );
    assert_eq!(refreshed.specs().await.len(), 2);

    let expired =
        FakeGrok::installed("grok").answering(vec![out(0, LOGGED_OUT), out(0, LOGGED_OUT)]);
    assert_eq!(
        probe(expired.as_ref(), &launch).await,
        MediaCliAuthState::NotSignedIn
    );
}

#[tokio::test]
async fn no_answer_falls_back_to_the_sign_in_on_disk() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let timeout = || {
        Err(MediaGenError::Timeout(
            "CLI 'grok' timed out after 2s.".into(),
        ))
    };

    // Slot signed in: a slow or failing `grok models` keeps it signed in.
    signed_in_slot(&data_dir, GrokAuthSlot::Unified);
    let launch = GrokCliLaunch::resolve(&data_dir, None);
    let runner = FakeGrok::installed("grok").answering(vec![timeout()]);
    assert_eq!(
        probe(runner.as_ref(), &launch).await,
        MediaCliAuthState::SignedIn
    );

    // CLI's own home: its auth.json decides; nothing there is not signed in.
    let other = tmp.path().join("other");
    let cli_home = tmp.path().join("dot-grok");
    std::fs::create_dir_all(&cli_home).unwrap();
    let launch = GrokCliLaunch::resolve(&other, Some(&cli_home));
    let runner = FakeGrok::installed("grok").answering(vec![out(1, "boom")]);
    assert_eq!(
        probe(runner.as_ref(), &launch).await,
        MediaCliAuthState::NotSignedIn
    );

    std::fs::write(cli_home.join("auth.json"), b"{\"k\":\"v\"}").unwrap();
    let launch = GrokCliLaunch::resolve(&other, Some(&cli_home));
    let runner = FakeGrok::installed("grok").answering(vec![out(0, "unrecognized output")]);
    assert_eq!(
        probe(runner.as_ref(), &launch).await,
        MediaCliAuthState::SignedIn
    );
}

#[cfg(unix)]
#[test]
fn a_signed_in_record_beside_a_symlinked_auth_json_never_pins_the_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    let store = GrokSlotStore::under_data_dir(&data_dir);
    store
        .save_slot_record(GrokAuthSlot::Unified, GROK_MEDIA_INSTANCE_ID, None, None)
        .unwrap();
    let elsewhere = tmp.path().join("elsewhere-auth.json");
    std::fs::write(&elsewhere, br#"{"access_token":"not-goat"}"#).unwrap();
    std::os::unix::fs::symlink(
        &elsewhere,
        store.slot_auth_path(GrokAuthSlot::Unified, GROK_MEDIA_INSTANCE_ID),
    )
    .unwrap();
    assert!(
        store
            .slot_status(GrokAuthSlot::Unified, GROK_MEDIA_INSTANCE_ID)
            .signed_in,
        "the record alone reads signed in"
    );
    let launch = GrokCliLaunch::resolve(&data_dir, None);
    assert_eq!(launch.home_source, GrokHomeSource::CliDefault);
    assert_eq!(launch.grok_home, None);
}

#[test]
fn every_grok_call_drops_other_providers_keys_and_keeps_xai_ones() {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    signed_in_slot(&data_dir, GrokAuthSlot::Unified);
    for launch in [
        GrokCliLaunch::resolve(&data_dir, None),
        GrokCliLaunch::resolve(&tmp.path().join("other"), None),
    ] {
        let spec = launch.command(Vec::new(), None, Duration::from_secs(1));
        for foreign in [
            "ANTHROPIC_API_KEY",
            "OPENAI_API_KEY",
            "CLAUDE_CODE_OAUTH_TOKEN",
        ] {
            assert!(
                spec.env_remove.iter().any(|n| n == foreign),
                "{foreign} must not reach grok"
            );
        }
        for own in ["XAI_API_KEY", "GROK_API_KEY"] {
            assert!(!spec.env_remove.iter().any(|n| n == own), "{own} stays");
        }
    }
}
