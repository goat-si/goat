//! The Slack transport never starts the removed engine helper, even when a helper is configured and
//! the retired switch is set. (`slack_factory` does not read the switch; the host refuses a
//! `GOAT2_SLACK_NATIVE=0` one layer up through `slack_factory_checked`.)
//!
//! "node" here is a shell script that records every start. One test in this binary, on a
//! current-thread runtime that runs only inside `block_on`, so no other thread is running while it
//! changes the process environment.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_host_channels::slack_bridge::slack_factory;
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
fn the_slack_transport_never_starts_node_whatever_the_helper_configuration() {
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
        set("GOAT2_SLACK_NATIVE", None);
    }

    for value in [None, Some("0")] {
        unsafe { set("GOAT2_SLACK_NATIVE", value.map(std::ffi::OsStr::new)) };
        let factory = slack_factory();
        let (events, _rx) = mpsc::unbounded_channel();
        let transport = factory(events).expect("the native transport starts");
        let answer = runtime
            .block_on(transport.request(
                "slack/stop",
                serde_json::json!({ "connectionId": "probe" }),
                Duration::from_secs(10),
            ))
            .expect("native transport answers");
        assert_eq!(answer, serde_json::json!({ "stopped": false }));
        runtime.block_on(transport.close());
        // discipline-allow: test-fixed-sleep negative check: a spawned helper would write the record at once
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(
            spawns(&record),
            0,
            "retired switch value {value:?} spawned Node"
        );
    }
    // No helper entry is needed even with the retired switch set to 0.
    unsafe { set("GOAT2_ENGINE_HELPER_ENTRY", None) };
    let (events, _rx) = mpsc::unbounded_channel();
    let transport = slack_factory()(events).expect("native Slack needs no helper entry");
    runtime.block_on(transport.close());
    assert_eq!(spawns(&record), 0);
    unsafe { set("GOAT2_SLACK_NATIVE", None) };
}
