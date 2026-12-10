//! Node Exit EH-1: with no switch set, Muse and OpenCode run on their native Rust drivers and a host
//! never starts the `apps/engine-helper` Node process for them, even when the helper is configured;
//! `=0` on one switch puts that engine (and only that one) back on the helper. Cursor's native driver is
//! not at parity yet, so with its switch unset Cursor stays on the helper when the host has one, and
//! runs natively without a helper or with `GOAT2_CURSOR_NATIVE=1` (then a host resolves no helper at all).
//!
//! "node" here is a shell script that records every start, so the test sees each helper spawn
//! without Node. One test in this binary, with no other thread running: it changes the process
//! environment (the switches, PATH).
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

/// Sets the switches named in `values` (driver, value) and clears the others.
fn set_switches(values: &[(&str, &str)]) {
    for (driver, name) in SWITCHES {
        let value = values
            .iter()
            .find(|(d, _)| *d == driver)
            .map(|(_, v)| std::ffi::OsStr::new(*v));
        unsafe { set(name, value) };
    }
}

#[test]
fn default_hosts_run_muse_and_opencode_natively_and_start_the_helper_only_for_cursor() {
    let dir = tempfile::tempdir().unwrap();
    let (node, record) = recording_node(dir.path());
    let empty_path = dir.path().join("empty-path");
    std::fs::create_dir(&empty_path).unwrap();
    // No provider CLI on PATH: every native probe ends at "not installed" without starting anything.
    unsafe {
        set("PATH", Some(empty_path.as_os_str()));
        set(goat2_engine_cursor::BIN_ENV, None);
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

    // Default: every switch unset, the helper configured. Muse and OpenCode never start it;
    // Cursor does (it stays on the helper).
    set_switches(&[]);
    let (native, factories) = host_sdk_factories(dir.path(), helper);
    assert_eq!(
        native,
        NativeEngines {
            cursor: false,
            ..NativeEngines::ALL
        }
    );
    let keys: Vec<&str> = factories.keys().map(String::as_str).collect();
    assert_eq!(keys, ["cursor", "muse", "omo", "opencode", "pi"]);
    probe(&factories, "muse");
    probe(&factories, "opencode");
    assert_eq!(
        spawns(&record),
        0,
        "native Muse/OpenCode started the engine helper"
    );
    probe(&factories, "cursor");
    assert!(spawns(&record) > 0, "default Cursor is not on the helper");

    // Default on a host without a helper: all three native.
    let (native, factories) = host_sdk_factories(dir.path(), || None);
    assert_eq!(native, NativeEngines::ALL);
    assert_eq!(factories.len(), 5);

    // GOAT2_CURSOR_NATIVE=1 with the others unset: everything native, the helper never resolved
    // and never started.
    set_switches(&[("cursor", "1")]);
    let (calls, before) = (resolved.get(), spawns(&record));
    let (native, factories) = host_sdk_factories(dir.path(), helper);
    assert_eq!(native, NativeEngines::ALL);
    assert_eq!(
        resolved.get(),
        calls,
        "an all-native host resolved the engine helper"
    );
    for (kind, _) in SWITCHES {
        probe(&factories, kind);
    }
    assert_eq!(
        spawns(&record),
        before,
        "an all-native host started the engine helper"
    );

    // `=0` (and its other spellings) on one switch, Cursor forced native: that engine alone goes
    // back to the helper; with no helper it is not registered at all.
    for (driver, off) in [("cursor", "0"), ("muse", "off"), ("opencode", "false")] {
        let mut values = vec![(driver, off)];
        if driver != "cursor" {
            values.push(("cursor", "1"));
        }
        set_switches(&values);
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
        let (_, without) = host_sdk_factories(dir.path(), || None);
        assert!(!without.contains_key(driver), "{driver}={off}");
    }
    set_switches(&[]);
}
