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
