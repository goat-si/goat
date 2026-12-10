use super::REMOVED_HOST_IDENTITY;

#[test]
fn removed_host_identity_includes_passkey_bridge_and_host_runtime_env() {
    assert!(REMOVED_HOST_IDENTITY.contains(&"CODEX_THREAD_ID"));
    for name in [
        "GOAT2_HOST_TOKEN",
        "GOAT2_PASSKEY_BRIDGE_TOKEN",
        "GOAT2_PASSKEY_BRIDGE_SOCKET",
        "GOAT2_PASSKEY_HELPER",
        "GOAT2_DATA_DIR",
        "GOAT2_HOST_PORT",
        "GOAT2_HOST_OWNER",
        "GOAT2_APP_OWNER_ID",
        "GOAT2_ENGINE_HELPER_ENTRY",
        "GOAT2_FORGE_HELPER_ENTRY",
        "GOAT2_EMULATOR_IDLE_TIMEOUT_SECS",
    ] {
        assert!(
            goat2_engine_api::process::HOST_RUNTIME_ENV_KEYS.contains(&name),
            "expected {name} in HOST_RUNTIME_ENV_KEYS"
        );
    }
}

#[test]
fn plan_interaction_mode_overrides_full_access_runtime_mode() {
    use super::PermissionMode;
    use goat2_contracts::{ProviderInteractionMode, RuntimeMode};

    assert_eq!(
        PermissionMode::for_modes(RuntimeMode::FullAccess, Some(ProviderInteractionMode::Plan)),
        PermissionMode::Plan
    );
    assert_eq!(
        PermissionMode::for_modes(
            RuntimeMode::FullAccess,
            Some(ProviderInteractionMode::Default)
        ),
        PermissionMode::BypassPermissions
    );
    assert_eq!(
        PermissionMode::for_modes(RuntimeMode::AutoAcceptEdits, None),
        PermissionMode::AcceptEdits
    );

    let options = super::LaunchOptions {
        launch_args: vec!["--dangerously-skip-permissions".into()],
        ..super::LaunchOptions::default()
    };
    let model = super::CompiledModel::compile(&goat2_contracts::ModelSelection {
        instance_id: "claudeAgent".into(),
        model: "claude-opus-5-5".into(),
        options: None,
    });
    let identity = super::SessionIdentity::New("sess-plan".into());
    let (launch, _, effective) = super::build_launch(
        &options,
        &super::LaunchRequest {
            cwd: "/tmp",
            model: &model,
            permission_mode: PermissionMode::Plan,
            identity: &identity,
            mcp_url: None,
            subagents: super::SubagentPolicy::Default,
        },
    )
    .expect("build_launch");
    assert_eq!(effective, PermissionMode::Plan);
    assert!(
        launch
            .args
            .windows(2)
            .any(|w| w[0] == "--permission-mode" && w[1] == "plan"),
        "args must pass --permission-mode plan: {:?}",
        launch.args
    );
}

#[test]
fn claude_manifest_models_populate_context_window_and_modalities() {
    let models = crate::probe::manifest_models(None);
    assert!(!models.is_empty());
    let opus = models
        .iter()
        .find(|m| m.slug == "claude-opus-5-5")
        .expect("claude-opus-5-5 in manifest");
    let caps = opus.capabilities.as_ref().expect("capabilities");
    assert_eq!(caps.context_window_tokens, Some(1_000_000));
    assert_eq!(caps.supports_reasoning, Some(true));
    assert_eq!(caps.supports_fast_mode, Some(true));
    let inputs = caps.input_modalities.as_ref().expect("input_modalities");
    assert_eq!(inputs.image, Some(true));
    assert_eq!(inputs.pdf, Some(true));
}
