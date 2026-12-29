//! Codex hook discovery (`hooks/list`) through goat2-fake-codex: recovers from a broken first PATH
//! candidate (#6136).

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

#[cfg(unix)]
#[tokio::test]
async fn hooks_probe_falls_back_past_a_broken_path_shim() {
    use goat2_contracts::{CodexHookTrustStatus, CodexHooksStatus};
    use goat2_engine_codex::hooks::{HooksGenerations, list_hooks};
    use serde_json::json;
    use std::sync::Arc;
    use support::fake::{
        basic_handshake, default_target, emit, expect_wild, fake_options, synthetic,
    };

    let mut entries = basic_handshake();
    entries.push(expect_wild(
        json!({"id": 2, "method": "hooks/list", "params": {}}),
        &["/id", "/params"],
    ));
    entries.push(emit(json!({"id": 2, "result": {"data": [{
        "cwd": "C:\\Users\\user\\project",
        "hooks": [{
            "key": "codexclaw@codexclaw:hooks\\stop-checking-pabcd-continuation.json:stop:0:0",
            "eventName": "stop", "handlerType": "command", "command": "node cli.js hook stop",
            "async": false, "matcher": null, "timeoutSec": 15,
            "statusMessage": "(codexclaw) Checking PABCD continuation",
            "additionalContextLimit": null,
            "sourcePath": "C:\\Users\\user\\.codex\\plugins\\cache\\codexclaw\\codexclaw\\0.2.47\\hooks\\stop-checking-pabcd-continuation.json",
            "source": "plugin", "pluginId": "codexclaw@codexclaw", "environmentId": null,
            "displayOrder": 12, "enabled": true, "isManaged": false,
            "currentHash": "sha256:5be9da5eadafb4043c6576a5fa2805a8cb7cc259ad811a67251fde7b77f04f4a/sha256:83ff790a7ae8dd5bb0468b8c8aa41ac5a4c2b07e94a27f51088b7fdeb15d7592",
            "trustStatus": "modified"
        }],
        "warnings": [], "errors": []
    }]}})));

    let dir = tempfile::tempdir().unwrap();
    let (broken, good, home) = (
        dir.path().join("broken"),
        dir.path().join("good"),
        dir.path().join("codex-home"),
    );
    for folder in [&broken, &good, &home] {
        std::fs::create_dir_all(folder).unwrap();
    }
    test_script::write_script(
        &broken.join("codex"),
        &format!(
            "#!/bin/sh\necho spawn >> '{}'\necho 'Error: Missing optional dependency @openai/codex-win32-x64' >&2\necho 'Node.js v26.12.1' >&2\nexit 1\n",
            dir.path().join("broken-spawns").display()
        ),
    );
    test_script::write_script(
        &good.join("codex"),
        &format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let mut options = fake_options(&synthetic("hooks-probe-fallback", entries));
    options.program = "codex".into();
    options.env_set.push((
        "PATH".into(),
        std::env::join_paths([&broken, &good]).unwrap(),
    ));
    options
        .env_set
        .push(("CODEX_HOME".into(), home.into_os_string()));

    let result = list_hooks(
        &options,
        &default_target("codex"),
        &[],
        &Arc::new(HooksGenerations::new()),
    )
    .await
    .expect("hooks/list through the second PATH candidate");
    assert_eq!(result.status, CodexHooksStatus::Ok);
    let hooks: Vec<_> = result.entries.iter().flat_map(|e| e.hooks.iter()).collect();
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].trust_status, CodexHookTrustStatus::Modified);
    assert_eq!(hooks[0].plugin_id.as_deref(), Some("codexclaw@codexclaw"));
    assert!(hooks[0].hook_id.starts_with("codex_hook_"));
    assert!(
        std::fs::read_to_string(dir.path().join("broken-spawns"))
            .unwrap()
            .lines()
            .count()
            >= 1
    );
}
