//! Which machines the fleet updater (Update dialog, `fleet_update_check`) offers.
//!
//! Default targets are this machine and the Pen mesh's bound members, one per Pen node. Hosts
//! that only exist in `~/.ssh/config` join only when a caller names them in `hosts`.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::Arc;

use goat2_contracts::fleet_update::FleetServerKind;
use goat2_host::service::fleet_updater::{
    FleetBackend, FleetTarget, LiveFleetBackend, RemotePeersFn, is_valid_ssh_host_alias,
    pen_member_target,
};

/// The Pen protocol tag of the channel a host on `data_dir` uses, as `Host::open` reads it.
fn pen_proto(data_dir: &str) -> &'static str {
    goat2_host::pen_service::pen_channel(Path::new(data_dir)).proto()
}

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
    pen_member_target(pen_proto("/home/u/.goat2"), node_id, device_id, name)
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

#[tokio::test]
async fn naming_a_pen_host_never_selects_an_ssh_host_with_the_bare_name() {
    let dir = tempfile::tempdir().expect("tempdir");
    // `oracle` is an SSH-only host; no Pen member is called oracle.
    let backend = backend(
        &dir,
        vec![pen_member("node-studio", "dev-studio", "macstudio")],
    );

    for pen_name in ["pen-oracle", "goat2-pen-oracle"] {
        let pen_name = [pen_name.to_owned()];
        assert!(backend.discover_targets(Some(&pen_name)).await.is_empty());
    }

    let both = ["pen-macstudio".to_owned(), "oracle".to_owned()];
    let targets = backend.discover_targets(Some(&both)).await;
    assert_eq!(hosts(&targets), ["goat2-pen-macstudio", "oracle"]);
}

/// Pen 2 writes `goat2-pen-<name>` (Dev: `goat2-dev-pen-<name>`) SSH hosts; `pen-<name>` is v1 Pen's.
#[tokio::test]
async fn pen_members_are_dialed_through_the_pen_2_ssh_alias_of_this_hosts_channel() {
    let release = pen_proto("/home/u/.goat2");
    let named = pen_member_target(release, "n_cc01", "dev-cc01", "cc-01");
    assert_eq!(named.host, "goat2-pen-cc-01");
    assert_eq!(named.machine_label, "cc-01");
    assert!(is_valid_ssh_host_alias(&named.host));
    let stable = pen_member_target(pen_proto("/home/u/.goat2-release"), "n_cc01", "d", "cc-01");
    assert_eq!(stable.host, "goat2-pen-cc-01");
    let dev = pen_member_target(pen_proto("/home/u/.goat2-dev"), "n_cc01", "d", "cc-01");
    assert_eq!(dev.host, "goat2-dev-pen-cc-01");
    let unnamed = pen_member_target(release, "n_cc01", "dev-cc01", "  ");
    assert_eq!(unnamed.host, "goat2-pen-n_cc01");
    assert_eq!(unnamed.machine_label, "dev-cc01");

    // A caller naming the member by its v1 alias, its Pen 2 alias or its ids still finds it.
    let peers: RemotePeersFn = Arc::new(move || vec![named.clone()]);
    let backend = LiveFleetBackend::new("This machine", "0.9.0", None, peers);
    let backend = backend.with_ssh_config_path(None);
    for query in [
        "pen-cc-01",
        "cc-01",
        "goat2-pen-cc-01",
        "goat2-pen-n_cc01",
        "pen-n_cc01",
        "dev-cc01",
    ] {
        let found = backend.discover_targets(Some(&[query.to_owned()])).await;
        assert_eq!(hosts(&found), ["goat2-pen-cc-01"], "{query}");
    }
}

/// The local desktop row is the GOAT 2 app the host was given, with its Info.plist version.
#[tokio::test]
async fn the_local_desktop_row_reports_the_installed_goat_2_app_and_its_version() {
    let apps = tempfile::tempdir().expect("tempdir");
    let dev = apps.path().join("GOAT 2 (Dev).app");
    std::fs::create_dir_all(dev.join("Contents")).expect("bundle");
    let plist = "<dict><key>CFBundleShortVersionString</key><string>0.4.2</string></dict>";
    std::fs::write(dev.join("Contents/Info.plist"), plist).expect("plist");

    let local = FleetTarget {
        id: "local".into(),
        host: "local".into(),
        machine_label: "This machine".into(),
        is_local: true,
        platform: "linux-x64".into(),
        aliases: vec!["local".into()],
    };
    let desktop_row = |app| {
        let backend = LiveFleetBackend::new("This machine", "0.9.0", None, Arc::new(Vec::new));
        let backend = backend
            .with_ssh_config_path(None)
            .with_desktop_app_path(app);
        let local = local.clone();
        async move {
            let snaps = backend.probe_server(&local).await.expect("local probe");
            snaps
                .into_iter()
                .find(|s| s.kind == FleetServerKind::DesktopApp)
        }
    };
    let row = desktop_row(Some(dev))
        .await
        .expect("GOAT 2 (Dev).app is reported");
    assert_eq!(row.current_version.as_deref(), Some("0.4.2"));
    assert!(!row.selectable);
    let missing = apps.path().join("GOAT 2 (Nightly).app");
    assert!(
        desktop_row(Some(missing)).await.is_none(),
        "an absent app has no row"
    );
}
