//! Pi native fork (`EngineFactory::fork`) and capability-contract alignment tests.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let seq = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "goat2-pi-fork-{label}-{}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

use goat2_contracts::{
    EngineConfig, EngineDriver, EngineRef, EngineTurnRef, ModelSelection, ProviderInstanceId,
    RuntimeMode, ThreadId,
};
use goat2_engine_api::{EngineError, EngineFactory, LaunchSpec, NativeForkSpec, ProviderTarget};
use goat2_engine_sdk::pi::{PiFactory, PiProfile};
use serde_json::Value;

fn fork_spec(
    driver: EngineDriver,
    source_id: &str,
    source_turn: Option<EngineTurnRef>,
    cwd: PathBuf,
    env: BTreeMap<String, String>,
) -> NativeForkSpec {
    NativeForkSpec {
        request_id: "fork-req-1".into(),
        source: EngineRef {
            driver: driver.clone(),
            id: source_id.into(),
        },
        source_turn,
        target_thread_id: ThreadId::from("fork-target-thread"),
        target_engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: ProviderInstanceId::from("pi"),
            model_selection: ModelSelection {
                instance_id: ProviderInstanceId::from("pi"),
                model: "fake/fake-model".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: cwd.to_string_lossy().into_owned(),
        },
        target_instance: ProviderTarget {
            instance_id: "pi".into(),
            launch: Some(LaunchSpec {
                binary: Some(env!("CARGO_BIN_EXE_goat2-fake-pi").into()),
                args: vec![],
                env,
            }),
            home: None,
            shared_home: None,
            server_url: None,
            server_password: None,
        },
    }
}

#[test]
fn pi_capabilities_match_whole_session_native_fork_contract() {
    for profile in [PiProfile::Pi, PiProfile::Omo, PiProfile::Mhc] {
        let caps = PiFactory::new(profile).capabilities();
        assert!(
            caps.threads.can_fork_thread,
            "{profile:?} must advertise whole-session native fork"
        );
        assert!(
            !caps.threads.can_fork_from_turn,
            "{profile:?} must not advertise turn-level native fork without guaranteed turn entry IDs"
        );
        assert_eq!(caps.threads.fork_honors_target_cwd, Some(true));
    }
}

#[tokio::test]
async fn pi_factory_forks_whole_session_over_rpc_without_starting_a_turn() {
    let dir = ScratchDir::new("ok");
    let record_path = dir.path().join("fork-record.jsonl");
    let mut env = BTreeMap::new();
    env.insert(
        "FAKE_PI_RECORD".into(),
        record_path.to_string_lossy().into_owned(),
    );
    env.insert("GOAT_SECRET_LEAK".into(), "must-be-stripped".into());

    let factory = PiFactory::new(PiProfile::Pi);
    let source_path = dir.path().join("source-session.jsonl");
    let source_id = source_path.to_string_lossy().into_owned();
    let result = factory
        .fork(fork_spec(
            EngineDriver::Pi,
            &source_id,
            None,
            dir.path().to_path_buf(),
            env,
        ))
        .await
        .expect("whole-session fork succeeds");

    assert_eq!(result.driver, EngineDriver::Pi);
    assert_eq!(result.id, format!("{source_id}.forked"));

    let recorded = std::fs::read_to_string(&record_path).unwrap();
    let lines: Vec<Value> = recorded
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(
        lines[0]["argv"],
        serde_json::json!(["--mode", "rpc", "--fork", source_id])
    );
    // Only read-only get_state is sent; no prompt or turn is started.
    assert_eq!(lines.len(), 2, "expected argv + get_state only: {lines:?}");
    assert_eq!(lines[1]["type"], "get_state");
}

#[tokio::test]
async fn pi_factory_rejects_turn_level_foreign_and_empty_forks_before_spawn() {
    let dir = ScratchDir::new("ok");
    let record_path = dir.path().join("must-not-exist.jsonl");
    let mut env = BTreeMap::new();
    env.insert(
        "FAKE_PI_RECORD".into(),
        record_path.to_string_lossy().into_owned(),
    );
    let factory = PiFactory::new(PiProfile::Pi);

    // 1. Turn-level fork is Unsupported because canForkFromTurn is false.
    let turn_err = factory
        .fork(fork_spec(
            EngineDriver::Pi,
            "/tmp/source.jsonl",
            Some(EngineTurnRef {
                driver: EngineDriver::Pi,
                id: "pi-1-1-1".into(),
            }),
            dir.path().to_path_buf(),
            env.clone(),
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(turn_err, EngineError::Unsupported(_)),
        "{turn_err:?}"
    );

    // 2. Foreign driver is Unsupported.
    let foreign_err = factory
        .fork(fork_spec(
            EngineDriver::Codex,
            "/tmp/source.jsonl",
            None,
            dir.path().to_path_buf(),
            env.clone(),
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(foreign_err, EngineError::Unsupported(_)),
        "{foreign_err:?}"
    );

    // 3. Empty source id is Unsupported.
    let empty_err = factory
        .fork(fork_spec(
            EngineDriver::Pi,
            "   ",
            None,
            dir.path().to_path_buf(),
            env,
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(empty_err, EngineError::Unsupported(_)),
        "{empty_err:?}"
    );

    assert!(
        !record_path.exists(),
        "none of the refused forks may spawn a Pi process"
    );
}

#[tokio::test]
async fn pi_factory_fork_refuses_unchanged_session_file_and_redacts_state_errors() {
    let dir = ScratchDir::new("ok");
    let factory = PiFactory::new(PiProfile::Pi);

    let mut same_env = BTreeMap::new();
    same_env.insert("FAKE_PI_FORK_SAME_SESSION".into(), "1".into());
    let same_err = factory
        .fork(fork_spec(
            EngineDriver::Pi,
            "/tmp/source.jsonl",
            None,
            dir.path().to_path_buf(),
            same_env,
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(same_err, EngineError::Unsupported(_)),
        "unchanged sessionFile must return Unsupported for safe fallback: {same_err:?}"
    );

    let mut err_env = BTreeMap::new();
    err_env.insert("FAKE_PI_STATE_ERROR".into(), "1".into());
    let state_err = factory
        .fork(fork_spec(
            EngineDriver::Pi,
            "/tmp/source.jsonl",
            None,
            dir.path().to_path_buf(),
            err_env,
        ))
        .await
        .unwrap_err();
    assert!(
        matches!(state_err, EngineError::Transport(_)),
        "post-spawn get_state error must return Transport: {state_err:?}"
    );
    assert!(
        !state_err.to_string().contains("SECRET123"),
        "raw provider error text must never leak: {state_err}"
    );
}
