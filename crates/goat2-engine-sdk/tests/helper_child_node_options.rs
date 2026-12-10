//! The NODE_OPTIONS carry for a helper on the shipped Node, through a real spawn: only the value the host
//! vetted reaches the helper, never one the host itself inherited. Own test binary because it sets process
//! environment variables.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_engine_sdk::HelperLaunch;
use goat2_engine_sdk::process::ChildProcess;
use tokio::io::AsyncBufReadExt;

const CARRY: &str = goat2_engine_sdk::HELPER_CHILD_NODE_OPTIONS;

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// <root>/engine-helper/dist/main.js and a fake shipped <root>/node/bin/node that prints what it was handed.
fn resources() -> (Dir, PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("goat2-helper-carry-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let entry = root.join("engine-helper").join("dist").join("main.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "// helper").unwrap();
    let node = root.join("node").join("bin").join("node");
    std::fs::create_dir_all(node.parent().unwrap()).unwrap();
    std::fs::write(
        &node,
        format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"${{{CARRY}-UNSET}}\" \"${{NODE_OPTIONS-UNSET}}\"\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&node, std::fs::Permissions::from_mode(0o755)).unwrap();
    (Dir(root), entry, node)
}

fn host_env(node_options: Option<&str>) {
    // SAFETY: this test binary has one test; set before each spawn, never concurrently.
    unsafe {
        std::env::set_var(CARRY, "--require=/hostile.js");
        match node_options {
            Some(value) => std::env::set_var("NODE_OPTIONS", value),
            None => std::env::remove_var("NODE_OPTIONS"),
        }
        std::env::remove_var("GOAT2_DEV_INSPECT");
        std::env::remove_var("ELECTRON_RUN_AS_NODE");
        std::env::remove_var("GOAT2_ENGINE_HELPER_NODE");
        std::env::remove_var("GOAT2_ENGINE_HELPER_RUN_AS_NODE");
    }
}

async fn handed(launch: &HelperLaunch) -> String {
    let mut child = ChildProcess::spawn(&launch.command()).unwrap();
    let mut line = String::new();
    tokio::time::timeout(
        Duration::from_secs(20),
        tokio::io::BufReader::new(child.take_stdout().unwrap()).read_line(&mut line),
    )
    .await
    .expect("the fake node printed nothing")
    .unwrap();
    child.shutdown().await;
    line.trim_end().to_string()
}

#[tokio::test]
async fn only_the_vetted_node_options_ride_to_the_helpers_children() {
    let (_dir, entry, node) = resources();
    // SAFETY: as in host_env.
    unsafe { std::env::set_var("GOAT2_ENGINE_HELPER_ENTRY", &entry) };
    let shipped = || {
        let launch = HelperLaunch::from_env().unwrap();
        assert_eq!(launch.node, node);
        assert!(launch.isolate_node_options);
        launch
    };

    host_env(None);
    assert_eq!(
        handed(&shipped()).await,
        "UNSET|UNSET",
        "an inherited carry never survives"
    );
    host_env(Some("--inspect-brk=0"));
    assert_eq!(
        handed(&shipped()).await,
        "UNSET|UNSET",
        "an inspector request is never carried"
    );
    host_env(Some("--trace-warnings"));
    assert_eq!(handed(&shipped()).await, "--trace-warnings|UNSET");

    // Any other runtime reads NODE_OPTIONS itself, and still never gets an inherited carry.
    host_env(Some("--trace-warnings"));
    let plain = HelperLaunch::new(node.clone(), Path::new(&entry));
    assert_eq!(handed(&plain).await, "UNSET|--trace-warnings");
}
