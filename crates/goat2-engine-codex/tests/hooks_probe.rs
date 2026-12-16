//! Codex hook discovery (`hooks/list`) through goat2-fake-codex: the short-lived probe recovers
//! from a broken first PATH candidate the way sessions and the workspace probe do (#6136), so a
//! machine whose Codex npm launcher lost its platform package (seen on Windows) still lists hooks.

mod support;

#[cfg(unix)]
#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

#[cfg(unix)]
use {
    goat2_contracts::{CodexHookTrustStatus, CodexHooksStatus, ProviderInstanceId},
    goat2_engine_api::ProviderTarget,
    goat2_engine_codex::CodexEngineOptions,
    goat2_engine_codex::hooks::{HooksGenerations, list_hooks},
    goat2_engine_codex::transcript::{Entry, Transcript},
    serde_json::json,
    std::sync::Arc,
    std::time::Duration,
    support::fake::{load, write_temp},
};

#[cfg(unix)]
fn hooks_transcript() -> Transcript {
    let mut entries: Vec<Entry> = load("codex-0.167.0/basic.json").entries[..3].to_vec();
    entries.push(Entry::ExpectOutbound {
        label: None,
        frame: json!({"id": 2, "method": "hooks/list", "params": {}}),
        wildcards: vec!["/id".into(), "/params".into()],
    });
    entries.push(Entry::EmitInbound {
        label: None,
        frame: json!({"id": 2, "result": {"data": [{
            "cwd": "C:\\Users\\user\\project",
            "hooks": [{
                "key": "codexclaw@codexclaw:hooks\\stop-checking-pabcd-continuation.json:stop:0:0",
                "eventName": "stop",
                "handlerType": "command",
                "command": "node cli.js hook stop",
                "async": false,
                "matcher": null,
                "timeoutSec": 15,
                "statusMessage": "(codexclaw) Checking PABCD continuation",
                "additionalContextLimit": null,
                "sourcePath": "C:\\Users\\user\\.codex\\plugins\\cache\\codexclaw\\codexclaw\\0.2.47\\hooks\\stop-checking-pabcd-continuation.json",
                "source": "plugin",
                "pluginId": "codexclaw@codexclaw",
                "environmentId": null,
                "displayOrder": 12,
                "enabled": true,
                "isManaged": false,
                "currentHash": "sha256:5be9da5eadafb4043c6576a5fa2805a8cb7cc259ad811a67251fde7b77f04f4a/sha256:83ff790a7ae8dd5bb0468b8c8aa41ac5a4c2b07e94a27f51088b7fdeb15d7592",
                "trustStatus": "modified"
            }],
            "warnings": [],
            "errors": []
        }]}}),
        after_ms: None,
    });
    let mut t = Transcript::new("hooks-probe-fallback");
    t.entries = entries;
    t
}

#[cfg(unix)]
fn fresh_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "goat2-codex-hooks-probe-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

#[cfg(unix)]
#[tokio::test]
async fn hooks_probe_falls_back_past_a_broken_path_shim() {
    let dir = fresh_dir("broken-shim");
    let broken = dir.join("broken");
    let good = dir.join("good");
    let home = dir.join("codex-home");
    for folder in [&broken, &good, &home] {
        std::fs::create_dir_all(folder).expect("folder");
    }
    test_script::write_script(
        &broken.join("codex"),
        &format!(
            "#!/bin/sh\necho spawn >> '{}'\necho 'Error: Missing optional dependency @openai/codex-win32-x64' >&2\necho 'Node.js v26.12.1' >&2\nexit 1\n",
            dir.join("broken-spawns").display()
        ),
    );
    test_script::write_script(
        &good.join("codex"),
        &format!(
            "#!/bin/sh\nexec '{}' \"$@\"\n",
            env!("CARGO_BIN_EXE_goat2-fake-codex")
        ),
    );
    let transcript = write_temp(&hooks_transcript());
    let options = CodexEngineOptions {
        program: "codex".into(),
        env_set: vec![
            (
                "GOAT2_FAKE_CODEX_TRANSCRIPT".into(),
                transcript.into_os_string(),
            ),
            (
                "PATH".into(),
                std::env::join_paths([&broken, &good]).expect("PATH"),
            ),
            ("CODEX_HOME".into(), home.clone().into_os_string()),
        ],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        ..CodexEngineOptions::default()
    };
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let gens = Arc::new(HooksGenerations::new());
    let result = list_hooks(&options, &target, &[], &gens)
        .await
        .expect("hooks/list through the second PATH candidate");
    assert_eq!(result.status, CodexHooksStatus::Ok);
    let hooks: Vec<_> = result.entries.iter().flat_map(|e| e.hooks.iter()).collect();
    assert_eq!(hooks.len(), 1);
    assert_eq!(hooks[0].trust_status, CodexHookTrustStatus::Modified);
    assert_eq!(hooks[0].plugin_id.as_deref(), Some("codexclaw@codexclaw"));
    assert!(hooks[0].hook_id.starts_with("codex_hook_"));
    assert!(
        std::fs::read_to_string(dir.join("broken-spawns"))
            .expect("the broken shim ran first")
            .lines()
            .count()
            >= 1
    );
    let _ = std::fs::remove_dir_all(&dir);
}
