//! Node Exit EH-1: with no switch set, Cursor, Muse and OpenCode run on their native Rust drivers
//! and a host never resolves or starts the `apps/engine-helper` Node process for them, even when the
//! helper is configured; `=0` on one switch puts that engine (and only that one) back on the helper. The
//! one default exception: Cursor with its switch unset stays on an available helper when the host has
//! no Cursor CLI.
//!
//! "node" here is a shell script that records every start, so the test sees each helper spawn
//! without Node. One test in this binary, with no other thread running: it changes the process
//! environment (the switches, PATH, GOAT2_CURSOR_BIN).
#![cfg(unix)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::EngineFactory;
use goat2_engine_sdk::HelperLaunch;
use goat2_host_engines::engine::sdk::{MUSE_NATIVE_ENV, NativeEngines, host_sdk_factories};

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

/// SAFETY (every caller): the only test in this binary, and no other thread runs.
unsafe fn set(name: &str, value: Option<&std::ffi::OsStr>) {
    unsafe {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

/// Sets the one switch named by `only` (driver, value) and clears the others.
fn set_switches(only: Option<(&str, &str)>) {
    for (driver, name) in SWITCHES {
        let value = only.filter(|(d, _)| *d == driver).map(|(_, v)| v.as_ref());
        unsafe { set(name, value) };
    }
}

#[test]
fn default_hosts_run_cursor_muse_and_opencode_natively_and_never_spawn_the_engine_helper() {
    let dir = tempfile::tempdir().unwrap();
    let (node, record) = recording_node(dir.path());
    let empty_path = dir.path().join("empty-path");
    std::fs::create_dir(&empty_path).unwrap();
    // A named Cursor program that does not exist: the host counts it as "Cursor CLI present", and
    // every native probe (nothing else on PATH) ends at "not installed" without starting anything.
    let cursor_bin = dir.path().join("cursor-agent");
    unsafe {
        set("PATH", Some(empty_path.as_os_str()));
        set(goat2_engine_cursor::BIN_ENV, Some(cursor_bin.as_os_str()));
    }
    let entry = dir.path().join("engine-helper/dist/main.js");
    let resolved = Cell::new(0);
    let helper = || {
        resolved.set(resolved.get() + 1);
        Some(HelperLaunch::new(&node, &entry))
    };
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

    // Default: every switch unset. The helper is configured, yet nothing resolves or starts it.
    set_switches(None);
    let (native, factories) = host_sdk_factories(dir.path(), helper);
    assert_eq!(native, NativeEngines::ALL);
    assert_eq!(
        resolved.get(),
        0,
        "an all-native host resolved the engine helper"
    );
    let keys: Vec<&str> = factories.keys().map(String::as_str).collect();
    assert_eq!(keys, ["cursor", "muse", "omo", "opencode", "pi"]);
    for (kind, _) in SWITCHES {
        probe(&factories, kind);
    }
    assert_eq!(
        spawns(&record),
        0,
        "a default host started the engine helper"
    );

    // `=0` (and its other spellings) on one switch: that engine alone goes back to the helper.
    for (driver, off) in [("cursor", "0"), ("muse", "off"), ("opencode", "false")] {
        set_switches(Some((driver, off)));
        let (native, factories) = host_sdk_factories(dir.path(), helper);
        assert!(native.needs_helper(), "{driver}={off}");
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
        // Switched off with no helper on this host: the engine is not registered at all.
        let (_, without) = host_sdk_factories(dir.path(), || None);
        assert!(!without.contains_key(driver), "{driver}={off}");
    }

    // No Cursor CLI on this host (nothing named, nothing on PATH), switches unset: Cursor stays on
    // the helper, which needs no CLI; the other two stay native.
    set_switches(None);
    unsafe { set(goat2_engine_cursor::BIN_ENV, None) };
    let (native, factories) = host_sdk_factories(dir.path(), helper);
    assert_eq!(
        native,
        NativeEngines {
            cursor: false,
            ..NativeEngines::ALL
        }
    );
    let before = spawns(&record);
    probe(&factories, "muse");
    probe(&factories, "opencode");
    assert_eq!(
        spawns(&record),
        before,
        "native Muse/OpenCode spawned the helper"
    );
    probe(&factories, "cursor");
    assert!(
        spawns(&record) > before,
        "Cursor without a CLI is not on the helper"
    );
    // ... unless the host has no helper either (native Cursor then reports "not installed"), or
    // the switch says `1` explicitly.
    let (native, factories) = host_sdk_factories(dir.path(), || None);
    assert_eq!(native, NativeEngines::ALL);
    assert!(factories.contains_key("cursor"));
    set_switches(Some(("cursor", "1")));
    let calls = resolved.get();
    let (native, _) = host_sdk_factories(dir.path(), helper);
    assert_eq!(native, NativeEngines::ALL);
    assert_eq!(resolved.get(), calls, "an explicit =1 resolved the helper");
    set_switches(None);
}
