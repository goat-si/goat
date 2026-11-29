//! No Node inspector in a child the host starts, whoever started the host (owner 2026-11-30):
//! Electron's fuse does not cover run-as-node mode, so a host started with NODE_OPTIONS=--inspect-brk
//! (an older app, or by hand) would otherwise start an engine helper that opens a debugger and
//! pauses before its own guard runs. Own test binary because it sets process environment variables.

use std::time::Duration;

use goat2_engine_sdk::process::{ChildProcess, Launch};
use tokio::io::AsyncBufReadExt;

fn host_started_with_an_inspector() {
    // SAFETY: this test binary only; set before any child is spawned, same values in every test.
    unsafe {
        std::env::set_var("NODE_OPTIONS", "--inspect-brk=127.0.0.1:0");
        std::env::remove_var("GOAT2_DEV_INSPECT");
        // Inherited, it would make every program count as Node: these tests name the runtime.
        std::env::remove_var("ELECTRON_RUN_AS_NODE");
    }
}

#[tokio::test]
async fn a_node_child_of_an_inspector_host_opens_no_debugger_and_does_not_pause() {
    host_started_with_an_inspector();
    // The argv form is dropped too (a launch that names an inspector flag before the script).
    // Node reads its options anywhere before the script: a harmless option first must not hide one.
    let launch = Launch::new("node")
        .arg("--no-warnings")
        .arg("--inspect-brk=127.0.0.1:0")
        .arg("-e")
        .arg("console.log(require('node:inspector').url() === undefined ? 'no-inspector' : 'inspector')")
        .without_host_identity();
    let mut child = ChildProcess::spawn(&launch).expect("node is on PATH on lane machines");
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    // A paused child prints nothing: the bound turns that into a failure instead of a hang.
    tokio::time::timeout(
        Duration::from_secs(20),
        tokio::io::BufReader::new(stdout).read_line(&mut line),
    )
    .await
    .expect("the child printed nothing: it paused on an inspector")
    .unwrap();
    child.shutdown().await;
    assert_eq!(line.trim_end(), "no-inspector");
    assert!(
        !child.stderr_tail().contains("Debugger listening"),
        "stderr: {}",
        child.stderr_tail()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn node_through_a_symlink_with_another_name_opens_no_debugger() {
    host_started_with_an_inspector();
    // The registry can name any executable: Node reached as `my-node` is still Node.
    let real = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("node is on PATH on lane machines");
    let real = String::from_utf8(real.stdout).unwrap();
    let dir = std::env::temp_dir().join(format!("goat2-my-node-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let link = dir.join("my-node");
    std::os::unix::fs::symlink(real.trim(), &link).unwrap();
    let launch = Launch::new(&link)
        .arg("--no-warnings")
        .arg("--inspect-brk=127.0.0.1:0")
        .arg("-e")
        .arg("console.log(require('node:inspector').url() === undefined ? 'no-inspector' : 'inspector')")
        .without_host_identity();
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    let read = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::io::BufReader::new(stdout).read_line(&mut line),
    )
    .await;
    child.shutdown().await;
    std::fs::remove_dir_all(&dir).ok();
    read.expect("the child printed nothing: it paused on an inspector")
        .unwrap();
    assert_eq!(line.trim_end(), "no-inspector");
    assert!(!child.stderr_tail().contains("Debugger listening"));
}

#[cfg(unix)]
#[tokio::test]
async fn node_through_a_relative_symlink_in_the_childs_directory_opens_no_debugger() {
    host_started_with_an_inspector();
    // ./my-node means the child's directory (it execs after its chdir), not the host's.
    let real = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("node is on PATH on lane machines");
    let real = String::from_utf8(real.stdout).unwrap();
    let dir = std::env::temp_dir().join(format!("goat2-rel-node-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::os::unix::fs::symlink(real.trim(), dir.join("my-node")).unwrap();
    let mut launch = Launch::new("./my-node")
        .arg("--inspect-brk=127.0.0.1:0")
        .arg("-e")
        .arg("console.log(require('node:inspector').url() === undefined ? 'no-inspector' : 'inspector')")
        .without_host_identity();
    launch.cwd = Some(dir.clone());
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    let read = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::io::BufReader::new(stdout).read_line(&mut line),
    )
    .await;
    child.shutdown().await;
    std::fs::remove_dir_all(&dir).ok();
    read.expect("the child printed nothing: it paused on an inspector")
        .unwrap();
    assert_eq!(line.trim_end(), "no-inspector");
}

#[cfg(unix)]
#[tokio::test]
async fn a_non_executable_earlier_path_entry_does_not_hide_node() {
    use std::os::unix::fs::PermissionsExt;
    host_started_with_an_inspector();
    // exec skips a non-executable match on PATH and runs the next one: the check must too.
    let real = std::process::Command::new("node")
        .args(["-p", "process.execPath"])
        .env_remove("NODE_OPTIONS")
        .output()
        .expect("node is on PATH on lane machines");
    let real = String::from_utf8(real.stdout).unwrap();
    let root = std::env::temp_dir().join(format!("goat2-path-node-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (first, second) = (root.join("a"), root.join("b"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    std::fs::write(first.join("my-node"), b"not a program").unwrap();
    std::fs::set_permissions(
        first.join("my-node"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    std::os::unix::fs::symlink(real.trim(), second.join("my-node")).unwrap();
    let path = std::env::join_paths([
        first.as_path(),
        second.as_path(),
        std::path::Path::new("/usr/bin"),
        std::path::Path::new("/bin"),
    ])
    .unwrap();
    let mut launch = Launch::new("my-node")
        .arg("--inspect-brk=127.0.0.1:0")
        .arg("-e")
        .arg("console.log(require('node:inspector').url() === undefined ? 'no-inspector' : 'inspector')")
        .without_host_identity();
    launch.env_set.push(("PATH".into(), path));
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    let read = tokio::time::timeout(
        Duration::from_secs(20),
        tokio::io::BufReader::new(stdout).read_line(&mut line),
    )
    .await;
    child.shutdown().await;
    std::fs::remove_dir_all(&root).ok();
    read.expect("the child printed nothing: it paused on an inspector")
        .unwrap();
    assert_eq!(line.trim_end(), "no-inspector");
}
