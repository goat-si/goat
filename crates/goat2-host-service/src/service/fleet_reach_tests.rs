//! What the Update dialog says when a machine cannot be reached over SSH (owner report 2026-12-05:
//! "Connection closed by UNKNOWN port 65535" for two machines that were off on Pen, and "No ED25519
//! host key is known for goat2-pen-desktop-7ita50e" for a Windows PC that publishes no SSH host key
//! to Pen). Nothing here runs ssh: the sentences come from fixture stderr, and the presence check
//! refuses before any command starts.

use std::sync::Arc;

use super::*;
use crate::service::fleet_updater::{
    FleetBackend, FleetTarget, LiveFleetBackend, RemotePeersFn, pen_member_target,
};

fn member(name: &str) -> FleetTarget {
    pen_member_target(
        "goat2-pen",
        &format!("node-{name}"),
        &format!("dev-{name}"),
        name,
    )
}

fn plain(alias: &str) -> FleetTarget {
    FleetTarget {
        id: alias.to_owned(),
        host: alias.to_owned(),
        machine_label: alias.to_owned(),
        is_local: false,
        platform: "unknown".to_owned(),
        aliases: vec![alias.to_owned()],
    }
}

#[test]
fn a_pen_member_pen_cannot_reach_is_named_with_what_to_do() {
    let words = ssh_unreachable(
        &member("desktop-win"),
        Some(255),
        "Connection closed by UNKNOWN port 65535\r\n",
    )
    .expect("a Pen pipe that closed at once is a reachability failure");
    assert!(words.contains("Pen could not reach desktop-win"), "{words}");
    assert!(words.contains("goat2-pen up"), "{words}");
    assert!(!words.contains("65535"), "{words}");
}

#[test]
fn a_pen_member_without_a_published_host_key_says_where_to_look() {
    let words = ssh_unreachable(
        &member("desktop-7ita50e"),
        Some(255),
        "No ED25519 host key is known for goat2-pen-desktop-7ita50e and you have requested strict checking.\r\nHost key verification failed.\r\n",
    )
    .expect("an unknown host key is a reachability failure");
    assert!(
        words.contains("desktop-7ita50e has not published an SSH host key to Pen"),
        "{words}"
    );
    assert!(words.contains("goat2-pen ls"), "{words}");
}

#[test]
fn an_ssh_host_whose_key_is_not_trusted_points_at_adding_it_once() {
    let words = ssh_unreachable(
        &plain("devbox"),
        Some(255),
        "No ED25519 host key is known for devbox and you have requested strict checking.\nHost key verification failed.\n",
    )
    .expect("an unknown host key is a reachability failure");
    assert!(
        words.contains("devbox's SSH host key is not trusted"),
        "{words}"
    );
}

#[test]
fn a_refused_key_and_a_silent_host_are_told_apart() {
    let refused = ssh_unreachable(
        &member("lidge"),
        Some(255),
        "jun@goat2-pen-lidge: Permission denied (publickey).\n",
    )
    .unwrap();
    assert!(
        refused.contains("lidge refused this machine's SSH key"),
        "{refused}"
    );
    let silent = ssh_unreachable(
        &plain("devbox"),
        Some(255),
        "ssh: connect to host 192.0.2.7 port 22: Operation timed out\n",
    )
    .unwrap();
    assert!(silent.contains("devbox did not answer on SSH"), "{silent}");
}

#[test]
fn a_command_that_ran_and_failed_is_not_a_reachability_failure() {
    let target = member("cc-01");
    assert_eq!(
        ssh_unreachable(&target, Some(127), "sh: goat2-host: not found\n"),
        None
    );
    assert_eq!(ssh_unreachable(&target, Some(0), ""), None);
    assert_eq!(
        ssh_unreachable(&target, Some(255), "some tool failed on its own\n"),
        None
    );
    // A remote command may exit 255 too; its own lines that carry an ssh-like phrase keep its
    // failure (only ssh's own diagnostic lines count, as whole lines).
    assert_eq!(
        ssh_unreachable(
            &target,
            Some(255),
            "deploy: db: Connection closed by peer; Host key verification failed. (retrying)\n",
        ),
        None
    );
}

/// Review R1 P1: OpenSSH prints the changed-key warning together with the generic
/// "Host key verification failed."; a changed key must never read as a missing one.
#[test]
fn a_changed_host_key_is_never_reported_as_a_missing_one() {
    let changed = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@\r\n\
Offending ED25519 key in /home/u/.ssh/goat2-pen/known_hosts:3\r\n\
Host key for goat2-pen-lidge has changed and you have requested strict checking.\r\n\
Host key verification failed.\r\n";
    let words = ssh_unreachable(&member("lidge"), Some(255), changed).unwrap();
    assert!(words.contains("lidge's SSH host key changed"), "{words}");
    assert!(!words.contains("published"), "{words}");

    // The generic line alone proves neither a missing nor a changed key.
    let generic = ssh_unreachable(
        &member("lidge"),
        Some(255),
        "Host key verification failed.\n",
    )
    .unwrap();
    assert!(
        generic.contains("could not verify lidge's SSH host key"),
        "{generic}"
    );
    assert!(!generic.contains("published"), "{generic}");
}

/// A target whose alias ssh would refuse: a check that got past the presence test fails on the
/// alias before anything starts, so no test here ever spawns ssh.
fn unreachable_member(name: &str) -> FleetTarget {
    FleetTarget {
        host: format!("goat2-pen-{name} not-an-alias"),
        ..member(name)
    }
}

fn backend_with_presence(online: Option<bool>) -> LiveFleetBackend {
    let peers: RemotePeersFn = Arc::new(Vec::new);
    LiveFleetBackend::new("This machine", "0.9.0", None, peers)
        .with_ssh_config_path(None)
        .with_pen_presence(Arc::new(move |device_id: &str| {
            (device_id == "dev-desktop-win").then_some(online).flatten()
        }))
}

#[tokio::test]
async fn a_member_offline_on_pen_is_reported_offline_without_trying_ssh() {
    let backend = backend_with_presence(Some(false));
    let target = unreachable_member("desktop-win");
    let server = backend.probe_server(&target).await.unwrap_err();
    assert!(server.contains("desktop-win is offline on Pen"), "{server}");
    let runtimes = backend.probe_runtimes(&target).await.unwrap_err();
    assert!(
        runtimes.contains("desktop-win is offline on Pen"),
        "{runtimes}"
    );
}

#[tokio::test]
async fn a_member_online_or_unknown_on_pen_is_tried_over_ssh() {
    for online in [Some(true), None] {
        let backend = backend_with_presence(online);
        let target = unreachable_member("desktop-win");
        let server = backend.probe_server(&target).await.unwrap_err();
        assert!(
            server.contains("invalid SSH host alias"),
            "{online:?}: {server}"
        );
    }
}
