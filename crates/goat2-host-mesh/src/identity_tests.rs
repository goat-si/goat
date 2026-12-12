//! identity_read / identity_set against a scripted Pen control socket and fixed probes.
//!
//! The scripted Pen listens on a tokio UnixListener, so the tests that use it run on Unix only. Production on
//! Windows reaches Pen through the same pen_call and goat2_mesh::pen::connect, whose AF_UNIX bridge and owner-only
//! check are tested on Windows in goat2-mesh (control_windows_tests.rs); the no-Pen test below runs everywhere.

use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;

#[cfg(unix)]
use goat2_contracts::{IdentityAccountMode, SharedNameReason, TailscaleState};
use goat2_fleet::naming::TailscaleRead;
#[cfg(unix)]
use serde_json::{Value, json};
#[cfg(unix)]
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

use super::*;

struct Fixed {
    tailscale: TailscaleRead,
    label: &'static str,
}

impl IdentityProbes for Fixed {
    fn tailscale(&self) -> TailscaleRead {
        self.tailscale.clone()
    }
    fn system_full_name(&self) -> Option<String> {
        Some("OS Person".into())
    }
    fn machine_label(&self) -> String {
        self.label.into()
    }
}

fn probes(tailscale: TailscaleRead, label: &'static str) -> Arc<dyn IdentityProbes> {
    Arc::new(Fixed { tailscale, label })
}

#[cfg(unix)]
fn tailnet(user: &str, peers: &[&str]) -> TailscaleRead {
    TailscaleRead {
        state: TailscaleState::Running,
        status_reason: goat2_fleet::naming::TailscaleStatusReason::Running,
        self_ipv4: None,
        magic_dns: None,
        https_serve_enabled: false,
        user_display_name: Some(user.into()),
        peer_host_names: peers.iter().map(|p| (*p).to_owned()).collect(),
        peers: Vec::new(),
    }
}

/// A Pen node with a name, an optional owner and other members; it records every op and applies "name" / "owner".
#[cfg(unix)]
struct FakePen {
    _dir: tempfile::TempDir,
    data: std::path::PathBuf,
    ops: Arc<Mutex<Vec<Value>>>,
}

#[cfg(unix)]
fn fake_pen(name: &str, owner: Option<&str>, others: &[&str], old: bool) -> FakePen {
    // A Unix socket path is short (SUN_LEN): this socket's folder is under /tmp (the AGENTS.md exception for sockets).
    let dir = tempfile::Builder::new()
        .prefix("p10id")
        .tempdir_in("/tmp")
        .unwrap();
    let data = std::fs::canonicalize(dir.path()).unwrap();
    std::fs::create_dir_all(data.join("pen")).unwrap();
    std::fs::write(data.join("pen/channel"), "release\n").unwrap();
    let listener = tokio::net::UnixListener::bind(data.join("pen/control.sock")).unwrap();
    let ops = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(Mutex::new((name.to_owned(), owner.map(str::to_owned))));
    let others: Vec<String> = others.iter().map(|s| (*s).to_owned()).collect();
    let seen = ops.clone();
    tokio::spawn(async move {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let (seen, state, others) = (seen.clone(), state.clone(), others.clone());
            tokio::spawn(async move {
                let mut r = BufReader::new(stream);
                let mut line = String::new();
                if r.read_line(&mut line).await.is_err() {
                    return;
                }
                let op: Value = serde_json::from_str(&line).unwrap();
                seen.lock().unwrap().push(op.clone());
                let status = |s: &(String, Option<String>)| {
                    let mut v = json!({"nodeId": "n1", "name": s.0, "members": 1 + others.len()});
                    if let Some(o) = &s.1 {
                        v["owner"] = json!({"ownerName": o, "updatedAt": 5});
                    }
                    v
                };
                let answer = match op["op"].as_str().unwrap() {
                    "status" => status(&state.lock().unwrap()),
                    "ls" => {
                        let me = state.lock().unwrap().0.clone();
                        let mut members = vec![json!({"nodeId": "n1", "name": me, "self": true})];
                        members.extend(others.iter().map(
                            |o| json!({"nodeId": format!("x-{o}"), "name": o, "self": false}),
                        ));
                        json!({"self": "n1", "members": members, "locked": true})
                    }
                    "name" if op["name"] == "refused-name" => {
                        json!({"error": "the mesh refused this name"})
                    }
                    "name" => {
                        let mut s = state.lock().unwrap();
                        s.0 = op["name"].as_str().unwrap().to_owned();
                        status(&s)
                    }
                    "owner" if old => json!({"error": "unknown op \"owner\""}),
                    "owner" => {
                        let mut s = state.lock().unwrap();
                        s.1 = Some(op["ownerName"].as_str().unwrap().to_owned());
                        status(&s)
                    }
                    other => json!({"error": format!("unknown op {other:?}")}),
                };
                let mut w = r.into_inner();
                let mut bytes = serde_json::to_vec(&answer).unwrap();
                bytes.push(b'\n');
                let _ = w.write_all(&bytes).await;
            });
        }
    });
    FakePen {
        _dir: dir,
        data,
        ops,
    }
}

#[cfg(unix)]
fn ops_named(pen: &FakePen, name: &str) -> Vec<Value> {
    pen.ops
        .lock()
        .unwrap()
        .iter()
        .filter(|o| o["op"] == name)
        .cloned()
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn a_fresh_machine_needs_confirmation_and_suggests_the_tailscale_name() {
    let pen = fake_pen("juns-macbook-pro", None, &["mac-studio"], false);
    let id = read(
        &pen.data,
        probes(tailnet("Jun Kim", &["mac-studio"]), "Jun's MacBook Pro"),
    )
    .await;
    assert_eq!(id.owner_name, None);
    assert_eq!(id.machine_name.as_deref(), Some("juns-macbook-pro"));
    assert_eq!(id.suggested_owner_name.as_deref(), Some("Jun Kim"));
    assert_eq!(id.shared_name, None);
    assert_eq!(id.suggested_machine_name, None);
    assert_eq!(id.account, IdentityAccountMode::Anonymous);
    assert_eq!(id.tailscale, TailscaleState::Running);
    assert_eq!(id.machines, 2);
    assert!(id.needs_confirmation);
}

#[cfg(unix)]
#[tokio::test]
async fn an_image_hostname_is_flagged_and_never_confirmed_silently() {
    // Cursor Cloud VMs: hostname and label are both "cursor", and another tailnet device is "cursor" too.
    let pen = fake_pen("cursor", Some("Jun"), &[], false);
    let id = read(&pen.data, probes(tailnet("Jun Kim", &["cursor"]), "cursor")).await;
    assert_eq!(id.shared_name, Some(SharedNameReason::TailnetDuplicate));
    assert_eq!(
        id.suggested_machine_name, None,
        "no better name than the image's own"
    );
    assert!(
        id.needs_confirmation,
        "an owner exists but this machine never confirmed its name"
    );

    // A Mac whose hostname is generic but whose own label is not: suggest the label.
    let pen = fake_pen("localhost", None, &[], false);
    let id = read(&pen.data, probes(TailscaleRead::missing(), "Studio Mac")).await;
    assert_eq!(id.shared_name, Some(SharedNameReason::ImageHostname));
    assert_eq!(id.suggested_machine_name.as_deref(), Some("studio-mac"));
    assert_eq!(id.suggested_owner_name.as_deref(), Some("OS Person"));
    assert_eq!(id.tailscale, TailscaleState::Missing);
}

#[cfg(unix)]
#[tokio::test]
async fn an_ec2_hostname_cut_by_pen_is_flagged_and_the_computer_label_is_suggested() {
    // #5611: an EC2 Mac's hostname ip-172-16-255-2.us-west-2.compute.internal reached Pen cut at 32 bytes; the
    // identity step kept it silently. Its label ("Apple Virtual Machine 1") is the name a person knows.
    for name in [
        "ip-172-16-255-2.us-west-2.comput",
        "ip-172-16-255-2.us-west-2",
    ] {
        let pen = fake_pen(name, None, &[], false);
        let id = read(
            &pen.data,
            probes(TailscaleRead::missing(), "Apple Virtual Machine 1"),
        )
        .await;
        assert_eq!(id.machine_name.as_deref(), Some(name));
        assert_eq!(
            id.shared_name,
            Some(SharedNameReason::ImageHostname),
            "{name}"
        );
        assert_eq!(
            id.suggested_machine_name.as_deref(),
            Some("apple-virtual-machine-1"),
            "{name}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn set_signs_the_owner_renames_the_machine_and_confirms_once() {
    let pen = fake_pen("cursor", None, &["mac-studio"], false);
    let p = probes(TailscaleRead::missing(), "cursor");
    let id = set(
        &pen.data,
        p.clone(),
        Some("  병준 ".into()),
        Some("cc-11".into()),
    )
    .await
    .unwrap();
    assert_eq!(id.owner_name.as_deref(), Some("병준"));
    assert_eq!(id.machine_name.as_deref(), Some("cc-11"));
    assert_eq!(id.shared_name, None);
    assert!(!id.needs_confirmation);
    assert_eq!(
        ops_named(&pen, "owner"),
        vec![json!({"op": "owner", "ownerName": "병준"})]
    );
    assert_eq!(
        ops_named(&pen, "name"),
        vec![json!({"op": "name", "name": "cc-11"})]
    );
    assert!(pen.data.join(CONFIRMED_FILE).is_file());

    // Confirming the same names again writes nothing to the mesh.
    set(&pen.data, p, Some("병준".into()), Some("cc-11".into()))
        .await
        .unwrap();
    assert_eq!(ops_named(&pen, "owner").len(), 1);
    assert_eq!(ops_named(&pen, "name").len(), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn set_refuses_a_name_another_machine_has_before_writing_anything() {
    let pen = fake_pen("cursor", None, &["Mac-Studio"], false);
    let err = set(
        &pen.data,
        probes(TailscaleRead::missing(), "cursor"),
        Some("Jun".into()),
        Some("mac-studio".into()),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&err, IdentityError::Invalid(m) if m.contains("already called")),
        "{err:?}"
    );
    assert!(ops_named(&pen, "name").is_empty() && ops_named(&pen, "owner").is_empty());
    assert!(!pen.data.join(CONFIRMED_FILE).exists());
}

#[cfg(unix)]
#[tokio::test]
async fn set_refuses_bad_names_and_a_missing_owner() {
    let pen = fake_pen("home", None, &[], false);
    let p = probes(TailscaleRead::missing(), "home");
    for (owner, machine) in [
        (Some("a\u{7}b".to_owned()), None),
        (Some("   ".to_owned()), None),
        (Some("x".repeat(65)), None),
        (Some("Jun".to_owned()), Some("Home Mac".to_owned())),
        (None, Some("home".to_owned())),
    ] {
        let err = set(&pen.data, p.clone(), owner.clone(), machine.clone())
            .await
            .unwrap_err();
        assert!(
            matches!(err, IdentityError::Invalid(_)),
            "{owner:?} {machine:?}: {err:?}"
        );
    }
    assert!(ops_named(&pen, "owner").is_empty() && ops_named(&pen, "name").is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn an_old_pen_says_it_is_too_old() {
    let pen = fake_pen("home", None, &[], true);
    let err = set(
        &pen.data,
        probes(TailscaleRead::missing(), "home"),
        Some("Jun".into()),
        None,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&err, IdentityError::Unavailable(m) if m.contains("too old")),
        "{err:?}"
    );
}

#[tokio::test]
async fn no_pen_blocks_nothing() {
    let empty = tempfile::tempdir().unwrap();
    let id = read(empty.path(), probes(TailscaleRead::missing(), "home")).await;
    assert_eq!(id.machine_name, None);
    assert_eq!(id.machines, 0);
    assert!(
        !id.needs_confirmation,
        "without Pen, first run cannot save, so it never blocks the app"
    );
    let err = set(
        empty.path(),
        probes(TailscaleRead::missing(), "home"),
        Some("Jun".into()),
        None,
    )
    .await
    .unwrap_err();
    assert!(matches!(err, IdentityError::Unavailable(_)));
}

/// Review P2: the owner name is signed first; a rename refused after it says which half took, and nothing is confirmed.
#[cfg(unix)]
#[tokio::test]
async fn a_rename_refused_after_the_owner_was_signed_says_so() {
    let pen = fake_pen("cursor", None, &[], false);
    let err = set(
        &pen.data,
        probes(TailscaleRead::missing(), "cursor"),
        Some("Jun".into()),
        Some("refused-name".into()),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&err, IdentityError::Invalid(m) if m.starts_with("Your owner name was saved, but this machine was not renamed:")),
        "{err:?}"
    );
    assert_eq!(ops_named(&pen, "owner").len(), 1);
    assert!(!pen.data.join(CONFIRMED_FILE).exists());
    // An older Pen refuses the owner name before any rename is written.
    let old = fake_pen("cursor", None, &[], true);
    let err = set(
        &old.data,
        probes(TailscaleRead::missing(), "cursor"),
        Some("Jun".into()),
        Some("cc-11".into()),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, IdentityError::Unavailable(_)));
    assert!(
        ops_named(&old, "name").is_empty(),
        "nothing renamed on an older Pen"
    );
}

/// #5795: a Pen read that started before another one never overwrites the later answer, an unanswered read changes
/// nothing, and only a change reports a change (each change wakes the fleet feeds).
#[test]
fn a_later_pen_read_names_the_fleet_row() {
    let chosen = ChosenMachineName::default();
    let os_label = || MachineRef {
        node_id: "dev-1".into(),
        name: "devin-box".into(),
    };
    assert_eq!(chosen.name(os_label()).name, "devin-box");
    let startup = chosen.ticket();
    let set = chosen.ticket();
    assert!(chosen.apply(set, Some(Some("nightly-maple-qa".into()))));
    assert!(!chosen.apply(startup, Some(Some("nightly-cedar-qa".into()))));
    assert_eq!(chosen.name(os_label()).name, "nightly-maple-qa");
    assert_eq!(chosen.name(os_label()).node_id, "dev-1");
    assert!(!chosen.apply(chosen.ticket(), None), "Pen did not answer");
    assert!(!chosen.apply(chosen.ticket(), Some(Some("nightly-maple-qa".into()))));
    assert!(
        chosen.apply(chosen.ticket(), Some(None)),
        "an unconfirmed name shows the OS label again"
    );
    assert_eq!(chosen.name(os_label()).name, "devin-box");
}

/// #5795: the host's start keeps reading until its Pen answers (bounded), so a Pen that comes up after the host
/// still names the fleet row; a Pen that never answers ends the reads.
#[cfg(unix)]
#[tokio::test]
async fn the_start_read_waits_for_a_pen_that_comes_up_later() {
    let pen = fake_pen("nightly-maple-qa", Some("Jun"), &[], false);
    std::fs::write(pen.data.join(CONFIRMED_FILE), "{}").unwrap();
    let socket = pen.data.join("pen/control.sock");
    let hidden = pen.data.join("pen/control.sock.hidden");
    std::fs::rename(&socket, &hidden).unwrap();
    assert_eq!(
        confirmed_machine_name_once_up(&pen.data, &[Duration::from_millis(10); 2]).await,
        None,
        "a Pen that never answers ends the reads"
    );
    let reveal = tokio::spawn({
        let (hidden, socket) = (hidden.clone(), socket.clone());
        async move {
            // discipline-allow: test-fixed-sleep the Pen comes up late on purpose (no child process)
            tokio::time::sleep(Duration::from_millis(300)).await;
            std::fs::rename(hidden, socket).unwrap();
        }
    });
    let chosen =
        confirmed_machine_name_once_up(&pen.data, &[Duration::from_millis(100); 100]).await;
    reveal.await.unwrap();
    assert_eq!(chosen, Some(Some("nightly-maple-qa".into())));
}
