//! Which machines the fleet updater (Update dialog, `fleet_update_check`) offers.
//!
//! Default targets are this machine and the Pen mesh's bound members, one per Pen node. Hosts
//! that only exist in `~/.ssh/config` join only when a caller names them in `hosts`.

use std::sync::Arc;

use goat2_host::service::fleet_updater::{
    FleetBackend, FleetTarget, LiveFleetBackend, RemotePeersFn, pen_member_target,
};

const SSH_CONFIG: &str = "\
Host *
  ServerAliveInterval 30
Host ocx-ci oracle
  User ci
Host parkjs-win subin-mba
Host mac-studio
  HostName 192.0.2.10
Host pen-macstudio
  ProxyCommand pen ssh-proxy %h
";

/// The Pen peers `Host::open` hands a Release-channel updater (`core/mod.rs`).
fn pen_member(node_id: &str, device_id: &str, name: &str) -> FleetTarget {
    pen_member_target("goat2-pen-", node_id, device_id, name)
}

fn backend(dir: &tempfile::TempDir, peers: Vec<FleetTarget>) -> LiveFleetBackend {
    let path = dir.path().join("ssh_config");
    std::fs::write(&path, SSH_CONFIG).expect("write fixture ssh config");
    let peers: RemotePeersFn = Arc::new(move || peers.clone());
    LiveFleetBackend::new("This machine", "0.9.0", None, peers).with_ssh_config_path(Some(path))
}

fn hosts(targets: &[FleetTarget]) -> Vec<&str> {
    targets.iter().map(|t| t.host.as_str()).collect()
}

#[tokio::test]
async fn default_targets_are_this_machine_and_connected_pen_members_only() {
    let dir = tempfile::tempdir().expect("tempdir");
    let peers = vec![
        pen_member("node-studio", "dev-studio", "macstudio"),
        pen_member("node-lidge", "dev-lidge", "lidge"),
    ];
    let targets = backend(&dir, peers).discover_targets(None).await;

    assert_eq!(
        hosts(&targets),
        ["local", "goat2-pen-lidge", "goat2-pen-macstudio"]
    );
    for ssh_only in ["ocx-ci", "oracle", "parkjs-win", "subin-mba", "mac-studio"] {
        assert!(
            targets
                .iter()
                .all(|t| !t.aliases.iter().any(|a| a == ssh_only)),
            "SSH-only host {ssh_only} must not be an update target: {targets:?}"
        );
    }
}

#[tokio::test]
async fn one_pen_node_is_one_target_even_when_listed_twice_or_named_by_its_ssh_alias() {
    let dir = tempfile::tempdir().expect("tempdir");
    let peers = vec![
        pen_member("node-studio", "dev-studio", "macstudio"),
        pen_member("node-studio", "dev-studio", "macstudio"),
    ];
    let backend = backend(&dir, peers);

    let all = backend.discover_targets(None).await;
    assert_eq!(hosts(&all), ["local", "goat2-pen-macstudio"]);

    let named = ["pen-macstudio".to_owned()];
    let targets = backend.discover_targets(Some(&named)).await;
    assert_eq!(hosts(&targets), ["goat2-pen-macstudio"]);
    assert_eq!(targets[0].id, "dev-studio");
}

#[tokio::test]
async fn an_ssh_only_host_joins_only_when_the_caller_names_it() {
    let dir = tempfile::tempdir().expect("tempdir");
    let backend = backend(
        &dir,
        vec![pen_member("node-studio", "dev-studio", "macstudio")],
    );

    let named = ["oracle".to_owned()];
    let targets = backend.discover_targets(Some(&named)).await;
    assert_eq!(hosts(&targets), ["oracle"]);

    let unknown = ["not-in-config".to_owned()];
    assert!(backend.discover_targets(Some(&unknown)).await.is_empty());
}
