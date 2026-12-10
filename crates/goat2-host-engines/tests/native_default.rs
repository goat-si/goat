//! Node Exit EH-1: with no switch set, Cursor, Muse and OpenCode run on their native Rust drivers
//! and a host never starts the `apps/engine-helper` Node process for them, even when the helper is
//! configured; `=0` on one switch puts that engine (and only that one) back on the helper.
//!
//! "node" here is a shell script that records every start, so the test sees each helper spawn
//! without Node. One test in this binary: it changes the process environment (the switches, PATH).
#![cfg(unix)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::EngineFactory;
use goat2_engine_sdk::HelperLaunch;
use goat2_host_engines::engine::sdk::{
    MUSE_NATIVE_ENV, NativeEngines, helper_launch_for, sdk_factories,
};

const SWITCHES: [(&str, &str); 3] = [
    ("cursor", goat2_engine_cursor::NATIVE_SWITCH_ENV),
    ("muse", MUSE_NATIVE_ENV),
    ("opencode", goat2_engine_opencode::NATIVE_SWITCH_ENV),
];

fn recording_node(dir: &Path) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let record = dir.join("helper-spawns.log");
    let node = dir.join("node");
    std::fs::write(
        &node,
        format!(
            "#!/bin/sh\nprintf '%s\\n' spawned >> '{}'\nexit 1\n",
            record.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    (node, record)
}

fn spawns(record: &Path) -> usize {
    std::fs::read_to_string(record)
        .map(|text| text.lines().count())
        .unwrap_or(0)
}

/// Sets the one switch named by `off` (driver, value) and clears the others.
fn set_switches(off: Option<(&str, &str)>) {
    for (driver, name) in SWITCHES {
        // SAFETY: the only test in this binary; no other thread reads the environment meanwhile.
        unsafe {
            match off.filter(|(d, _)| *d == driver) {
                Some((_, value)) => std::env::set_var(name, value),
                None => std::env::remove_var(name),
            }
        }
    }
}

#[test]
fn default_hosts_run_cursor_muse_and_opencode_natively_and_never_spawn_the_engine_helper() {
    let dir = tempfile::tempdir().unwrap();
    let (node, record) = recording_node(dir.path());
    let empty_path = dir.path().join("empty-path");
    std::fs::create_dir(&empty_path).unwrap();
    // SAFETY: as in set_switches. No provider CLI is on PATH, so native probes end at "not installed".
    unsafe {
        std::env::set_var("PATH", &empty_path);
        std::env::remove_var("GOAT2_CURSOR_BIN");
    }
    let entry = dir.path().join("engine-helper/dist/main.js");
    let launch = || Some(HelperLaunch::new(&node, &entry));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let probe = |factories: &BTreeMap<String, Arc<dyn EngineFactory>>, kind: &str| {
        let factory = factories[kind].clone();
        runtime.block_on(async {
            let _ = tokio::time::timeout(Duration::from_secs(60), factory.probe())
                .await
                .unwrap_or_else(|_| panic!("{kind} probe did not end within 60 s"));
        });
    };

    // Default: every switch unset. The helper is configured, yet nothing needs it.
    set_switches(None);
    let native = NativeEngines::from_env();
    assert_eq!(
        native,
        NativeEngines {
            cursor: true,
            muse: true,
            opencode: true
        }
    );
    assert!(!native.needs_helper());
    assert!(
        helper_launch_for(native, launch).is_none(),
        "an all-native host resolves no engine helper"
    );
    for factories in [
        sdk_factories(dir.path(), None),
        sdk_factories(dir.path(), launch()),
    ] {
        let keys: Vec<&str> = factories.keys().map(String::as_str).collect();
        assert_eq!(keys, ["cursor", "muse", "omo", "opencode", "pi"]);
        for (kind, _) in SWITCHES {
            probe(&factories, kind);
        }
    }
    assert_eq!(
        spawns(&record),
        0,
        "a default host started the engine helper"
    );

    // `=0` (and its other spellings) on one switch: that engine alone goes back to the helper.
    for (driver, off) in [("cursor", "0"), ("muse", "off"), ("opencode", "false")] {
        set_switches(Some((driver, off)));
        let native = NativeEngines::from_env();
        assert!(native.needs_helper(), "{driver}={off}");
        assert!(
            helper_launch_for(native, launch).is_some(),
            "{driver}={off}"
        );
        let factories = sdk_factories(dir.path(), launch());
        let before = spawns(&record);
        for (other, _) in SWITCHES.iter().filter(|(other, _)| *other != driver) {
            probe(&factories, other);
        }
        assert_eq!(
            spawns(&record),
            before,
            "{driver}={off}: a native engine spawned the helper"
        );
        probe(&factories, driver);
        assert!(
            spawns(&record) > before,
            "{driver}={off}: the helper fallback did not start the helper"
        );
        // Switched off with no helper configured: the engine is not registered at all.
        assert!(
            !sdk_factories(dir.path(), None).contains_key(driver),
            "{driver}={off}"
        );
    }
    set_switches(None);
}
