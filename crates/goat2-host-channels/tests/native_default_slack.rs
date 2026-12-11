//! Node Exit EH-1: with GOAT2_SLACK_NATIVE unset, the host's Slack transport is the native Rust
//! runtime even when the engine helper is configured, and starting it spawns no Node process;
//! `=0` (or `false`/`off`/`no`) goes back to the helper.
//!
//! "node" here is a shell script that records every start. One test in this binary, on a
//! current-thread runtime that runs only inside `block_on`, so no other thread is running while it
//! changes the process environment.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use goat2_host_channels::slack_bridge::{SLACK_NATIVE_ENV, helper_factory_from_env};
use tokio::sync::mpsc;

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

/// SAFETY (every caller): the only test in this binary; no other thread reads the environment.
unsafe fn set(name: &str, value: Option<&std::ffi::OsStr>) {
    unsafe {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }
}

#[test]
fn slack_runs_natively_by_default_and_the_helper_only_with_an_explicit_off() {
    let dir = tempfile::tempdir().unwrap();
    let (node, record) = recording_node(dir.path());
    let entry = dir.path().join("engine-helper/dist/main.js");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let _guard = runtime.enter();
    unsafe {
        set("GOAT2_ENGINE_HELPER_RUN_AS_NODE", None);
        set("GOAT2_ENGINE_HELPER_ENTRY", Some(entry.as_os_str()));
        set("GOAT2_ENGINE_HELPER_NODE", Some(node.as_os_str()));
        set(SLACK_NATIVE_ENV, None);
    }

    // Default: the helper is configured, but the native runtime serves Slack and nothing spawns.
    let factory = helper_factory_from_env().expect("Slack is served by default");
    let (events, _rx) = mpsc::unbounded_channel();
    let transport = factory(events).expect("the native transport starts");
    runtime.block_on(transport.close());
    // discipline-allow: test-fixed-sleep negative check: a spawned helper would write the record at once
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        spawns(&record),
        0,
        "the default Slack transport started the engine helper"
    );
    // Default with no helper at all: Slack is still served (natively).
    unsafe { set("GOAT2_ENGINE_HELPER_ENTRY", None) };
    assert!(
        helper_factory_from_env().is_some(),
        "native Slack needs no helper"
    );

    for off in ["0", "false", "off", "no"] {
        unsafe {
            set(SLACK_NATIVE_ENV, Some(off.as_ref()));
            set("GOAT2_ENGINE_HELPER_ENTRY", None);
        }
        assert!(
            helper_factory_from_env().is_none(),
            "{off}: switched off with no helper, Slack is unavailable"
        );
        unsafe { set("GOAT2_ENGINE_HELPER_ENTRY", Some(entry.as_os_str())) };
        let before = spawns(&record);
        let factory = helper_factory_from_env().expect("the helper serves Slack");
        let (events, _rx) = mpsc::unbounded_channel();
        let started = factory(events);
        let deadline = Instant::now() + Duration::from_secs(10);
        while spawns(&record) == before {
            assert!(
                Instant::now() < deadline,
                "{off}: the helper fallback never started the helper ({:?})",
                started.as_ref().err()
            );
            // discipline-allow: test-fixed-sleep poll interval of a bounded wait for the recording script
            std::thread::sleep(Duration::from_millis(20));
        }
        if let Ok(transport) = started {
            runtime.block_on(transport.close());
        }
    }
    unsafe { set(SLACK_NATIVE_ENV, None) };
}
