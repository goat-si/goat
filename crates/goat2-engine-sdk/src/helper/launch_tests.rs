//! The helper's Node runtime: the Node shipped next to the helper (desktop app and server install), or
//! the app's own binary in run-as-node mode, and what each one is handed.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use super::{HELPER_CHILD_NODE_OPTIONS, HelperLaunch};

/// A scratch folder removed on drop.
struct Dir(PathBuf);
impl Dir {
    fn path(&self) -> &Path {
        &self.0
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A fake app resources folder: <root>/engine-helper/dist/main.js and, if asked, <root>/node.
fn resources(with_node: bool) -> (Dir, PathBuf, PathBuf) {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = Dir(std::env::temp_dir().join(format!(
        "goat2-helper-runtime-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )));
    let _ = std::fs::remove_dir_all(dir.path());
    let entry = dir
        .path()
        .join("engine-helper")
        .join("dist")
        .join("main.js");
    std::fs::create_dir_all(entry.parent().unwrap()).unwrap();
    std::fs::write(&entry, "// helper").unwrap();
    let node = if cfg!(windows) {
        dir.path().join("node").join("node.exe")
    } else {
        dir.path().join("node").join("bin").join("node")
    };
    if with_node {
        std::fs::create_dir_all(node.parent().unwrap()).unwrap();
        std::fs::write(&node, "node").unwrap();
    }
    (dir, entry, node)
}

fn env_value<'a>(env: &'a [(OsString, OsString)], name: &str) -> Option<&'a OsString> {
    env.iter().rev().find(|(n, _)| n == name).map(|(_, v)| v)
}

#[test]
fn a_named_entry_finds_the_node_shipped_beside_it() {
    let (_dir, entry, node) = resources(true);
    let launch = HelperLaunch::from_parts(Some(entry.clone().into()), None, None, None).unwrap();
    assert_eq!(launch.node, node);
    assert!(
        launch.env.is_empty(),
        "no ELECTRON_RUN_AS_NODE on a real Node"
    );
    assert!(launch.isolate_node_options);
}

#[test]
fn the_app_naming_its_shipped_node_needs_no_run_as_node() {
    let (_dir, entry, node) = resources(true);
    let launch = HelperLaunch::from_parts(
        Some(entry.clone().into()),
        Some(node.clone().into()),
        None,
        None,
    )
    .unwrap();
    assert_eq!(launch.node, node);
    assert!(launch.env.is_empty());
    assert!(launch.isolate_node_options);
    assert_eq!(
        launch.node_args,
        vec![OsString::from("--max-old-space-size=1024")]
    );
}

#[test]
fn without_a_shipped_node_a_named_entry_keeps_the_machines_node() {
    let (_dir, entry, _node) = resources(false);
    let launch = HelperLaunch::from_parts(Some(entry.into()), None, None, None).unwrap();
    assert_eq!(launch.node, PathBuf::from("node"));
    assert!(!launch.isolate_node_options);
}

#[test]
fn run_as_node_keeps_the_named_binary_and_never_looks_for_a_shipped_node() {
    let (_dir, entry, _node) = resources(true);
    let launch = HelperLaunch::from_parts(
        Some(entry.into()),
        Some("/app/GOAT 2".into()),
        Some("1".into()),
        None,
    )
    .unwrap();
    assert_eq!(launch.node, PathBuf::from("/app/GOAT 2"));
    assert_eq!(
        launch.env,
        vec![("ELECTRON_RUN_AS_NODE".into(), "1".into())]
    );
    assert!(!launch.isolate_node_options);
}

#[test]
fn a_server_install_keeps_node_options_for_its_helper() {
    // Headless: nothing names the entry; the Node beside the host reads NODE_OPTIONS as before.
    let (dir, entry, node) = resources(true);
    let launch = HelperLaunch::from_parts(None, None, None, Some(dir.path())).unwrap();
    assert_eq!((launch.entry, launch.node), (entry, node));
    assert!(!launch.isolate_node_options);
}

#[test]
fn the_command_runs_the_entry_under_the_heap_ceiling() {
    let (_dir, entry, node) = resources(true);
    let launch = HelperLaunch::from_parts(Some(entry.clone().into()), None, None, None).unwrap();
    let command = launch.command_with(None, false);
    assert_eq!(command.program, node);
    assert_eq!(
        command.args,
        vec![
            OsString::from("--max-old-space-size=1024"),
            entry.into_os_string()
        ]
    );
    assert!(
        command
            .env_remove
            .iter()
            .any(|n| n == "ELECTRON_RUN_AS_NODE")
    );
}

#[test]
fn a_shipped_node_never_reads_node_options_and_its_children_still_get_them() {
    let (_dir, entry, _node) = resources(true);
    let launch = HelperLaunch::from_parts(Some(entry.into()), None, None, None).unwrap();
    let command = launch.command_with(Some("--use-system-ca".into()), false);
    assert!(command.env_remove.iter().any(|n| n == "NODE_OPTIONS"));
    assert_eq!(env_value(&command.env_set, "NODE_OPTIONS"), None);
    assert_eq!(
        env_value(&command.env_set, HELPER_CHILD_NODE_OPTIONS),
        Some(&OsString::from("--use-system-ca"))
    );
    // An inspector request is never carried, unless the app allows an inspector.
    let refused = launch.command_with(Some("--inspect-brk=0".into()), false);
    assert_eq!(env_value(&refused.env_set, HELPER_CHILD_NODE_OPTIONS), None);
    let allowed = launch.command_with(Some("--inspect-brk=0".into()), true);
    assert_eq!(
        env_value(&allowed.env_set, HELPER_CHILD_NODE_OPTIONS),
        Some(&OsString::from("--inspect-brk=0"))
    );
}

#[test]
fn other_runtimes_pass_node_options_through_untouched() {
    for launch in [
        HelperLaunch::new("node", "/opt/engine-helper/dist/main.js"),
        HelperLaunch::from_parts(
            Some("/app/engine-helper/dist/main.js".into()),
            Some("/app/GOAT 2".into()),
            Some("1".into()),
            None,
        )
        .unwrap(),
    ] {
        let command = launch.command_with(Some("--use-system-ca".into()), false);
        assert!(!command.env_remove.iter().any(|n| n == "NODE_OPTIONS"));
        assert_eq!(env_value(&command.env_set, HELPER_CHILD_NODE_OPTIONS), None);
    }
}

#[test]
fn explicit_helper_variables_win_over_the_carried_options() {
    let (_dir, entry, _node) = resources(true);
    let launch = HelperLaunch::from_parts(Some(entry.into()), None, None, None)
        .unwrap()
        .with_env("NODE_OPTIONS", "--trace-warnings");
    let command = launch.command_with(Some("--use-system-ca".into()), false);
    assert_eq!(
        env_value(&command.env_set, "NODE_OPTIONS"),
        Some(&OsString::from("--trace-warnings"))
    );
}

#[test]
fn every_helper_launch_drops_an_inherited_carry() {
    let (_dir, entry, _node) = resources(true);
    for launch in [
        HelperLaunch::from_parts(Some(entry.clone().into()), None, None, None).unwrap(),
        HelperLaunch::new("node", "/opt/engine-helper/dist/main.js"),
    ] {
        let command = launch.command_with(None, false);
        assert!(
            command
                .env_remove
                .iter()
                .any(|n| n == HELPER_CHILD_NODE_OPTIONS)
        );
        assert_eq!(env_value(&command.env_set, HELPER_CHILD_NODE_OPTIONS), None);
    }
    assert!(goat2_engine_api::process::is_host_runtime_env_key(
        HELPER_CHILD_NODE_OPTIONS
    ));
}
