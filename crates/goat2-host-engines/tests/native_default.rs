//! Native registrations never start the removed engine helper: its configuration is ignored, and a
//! retired switch at 0 refuses only its own engine with the migration message.
#![cfg(unix)]

use goat2_host_engines::engine::sdk::host_sdk_factories;
use std::path::Path;
use std::time::Duration;

const SWITCHES: [&str; 4] = [
    "GOAT2_SLACK_NATIVE",
    "GOAT2_CURSOR_NATIVE",
    "GOAT2_MUSE_NATIVE",
    "GOAT2_OPENCODE_NATIVE",
];

fn switch_of(kind: &str) -> &'static str {
    match kind {
        "cursor" => "GOAT2_CURSOR_NATIVE",
        "muse" => "GOAT2_MUSE_NATIVE",
        _ => "GOAT2_OPENCODE_NATIVE",
    }
}

#[test]
fn native_probes_never_start_the_configured_helper() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let record = dir.path().join("spawns");
    let node = dir.path().join("node");
    std::fs::write(
        &node,
        format!(
            "#!/bin/sh\nprintf '%s\\n' spawned >> '{}'\nexit 1\n",
            record.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    let empty = dir.path().join("empty");
    std::fs::create_dir(&empty).unwrap();
    let entry = dir.path().join("helper.js");
    std::fs::write(&entry, "").unwrap();
    // SAFETY: this is the only test in this process and the runtime is current-thread.
    unsafe {
        std::env::set_var("PATH", &empty);
        std::env::set_var("GOAT2_ENGINE_HELPER_NODE", &node);
        std::env::set_var("GOAT2_ENGINE_HELPER_ENTRY", &entry);
        std::env::remove_var(goat2_engine_cursor::BIN_ENV);
        for name in SWITCHES {
            std::env::remove_var(name);
        }
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    for retired in std::iter::once(None).chain(SWITCHES.into_iter().map(Some)) {
        if let Some(name) = retired {
            unsafe { std::env::set_var(name, "0") };
        }
        let factories = host_sdk_factories(dir.path());
        for kind in ["cursor", "muse", "opencode"] {
            let refused = retired.is_some_and(|name| name == switch_of(kind));
            runtime.block_on(async {
                let answer = tokio::time::timeout(Duration::from_secs(60), factories[kind].probe())
                    .await
                    .expect("probe timed out");
                if refused {
                    // Its retired switch at 0 asks for the removed helper: refused with the migration
                    // message, never answered by Node (forge Step 6B's rule).
                    let err = answer
                        .expect_err("a switch at 0 was not refused")
                        .to_string();
                    assert!(
                        err.contains("asks for the Node engine helper, which was removed"),
                        "{err}"
                    );
                } else {
                    let probe = answer.expect("native probe failed");
                    assert!(!probe.installed, "{kind} unexpectedly installed");
                }
            });
        }
        assert!(
            !Path::new(&record).exists(),
            "retired switch {retired:?} started helper"
        );
        if let Some(name) = retired {
            unsafe { std::env::remove_var(name) };
        }
    }
}
