//! R-D phones slice 3b: create_phone_invite through the command path. The QR goes to the first call only; a resend
//! with the same clientRequestId, while the first still waits on the Pen node or after it, gets the fixed
//! invite_already_created refusal and never the QR (lane C P1 on bf038bb855c).

use std::sync::Arc;

use goat2_mesh::pen::{PenChannel, ServiceKey, register_on};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};

use crate::api::{Command, WsHost};
use crate::core::Host;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::phones::{NodeInfo, Phones};

fn open_host(dir: &std::path::Path) -> Host {
    let (store, _) = crate::store::LaneAStore::open_unsynced(dir).unwrap();
    Host::open(
        crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

/// A Pen node stand-in that answers service.clients at once and each service.invite only when the test says so.
async fn node(
    release: tokio::sync::mpsc::UnboundedReceiver<()>,
) -> (
    Arc<goat2_mesh::pen::Registration>,
    tokio::sync::mpsc::UnboundedReceiver<serde_json::Value>,
) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let (seen, lines) = tokio::sync::mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut release = release;
        let mut r = BufReader::new(b);
        let mut line = String::new();
        r.read_line(&mut line).await.unwrap();
        r.get_mut()
            .write_all(b"{\"t\":\"registered\",\"id\":\"r1\",\"name\":\"goat2\",\"port\":1}\n")
            .await
            .unwrap();
        loop {
            let mut op = String::new();
            if r.read_line(&mut op).await.unwrap_or(0) == 0 {
                return;
            }
            let v: serde_json::Value = serde_json::from_str(&op).unwrap();
            if v["op"] == "service.clients.vouch" {
                // Pen v1.8's vouch after each list: taken, kept out of what the tests read
                let answer = goat2_mesh::pen::taken_list_answer(&v);
                r.get_mut()
                    .write_all(format!("{answer}\n").as_bytes())
                    .await
                    .unwrap();
                continue;
            }
            let _ = seen.send(v.clone());
            let answer = if v["op"] == "service.invite" {
                release.recv().await;
                serde_json::json!({"t": "invite", "id": v["id"]})
            } else {
                serde_json::json!({"t": "clients", "gen": v["gen"]})
            };
            r.get_mut()
                .write_all(format!("{answer}\n").as_bytes())
                .await
                .unwrap();
        }
    });
    let reg = register_on(a, "goat2", 1, &ServiceKey::random())
        .await
        .unwrap();
    (Arc::new(reg), lines)
}

fn invite(req: &str, key: &str) -> Command {
    Command::CreatePhoneInvite {
        req_id: req.into(),
        client_request_id: key.into(),
    }
}

#[tokio::test]
async fn a_same_key_invite_never_gets_the_qr_while_running_or_after() {
    let dir = tempfile::tempdir().unwrap();
    let host = open_host(dir.path());
    let phones = Arc::new(Phones::in_memory());
    assert!(host.inner.mesh.phones().set(phones.clone()).is_ok());
    let (release, released) = tokio::sync::mpsc::unbounded_channel();
    let (reg, mut lines) = node(released).await;
    phones.attach(reg).await;
    lines.recv().await.unwrap();
    phones.set_node(Some(NodeInfo {
        channel: PenChannel::Release,
        node_id: "cc5gqlek2e2rhfy6rnliqgvlrm".into(),
        noise_pub: [7; 32],
        relays: vec!["https://goat2-pen-relay.pos090001.workers.dev".into()],
    }));

    let first = tokio::spawn({
        let host = host.clone();
        async move { host.command(invite("one", "k1")).await }
    });
    // the first call is at the node now (its invite op arrived), its answer held
    assert_eq!(lines.recv().await.unwrap()["op"], "service.invite");
    let resend = host.command(invite("two", "k1")).await.unwrap_err();
    assert_eq!(resend.reason, "invite_already_created");
    assert!(!format!("{resend:?}").contains("pair?pen="));

    release.send(()).unwrap();
    let made = first.await.unwrap().unwrap();
    let qr = made
        .phone_invite
        .expect("the first call gets the invite")
        .qr;
    assert!(qr.starts_with("goat2://pair?pen="));

    let later = host.command(invite("three", "k1")).await.unwrap_err();
    assert_eq!(later.reason, "invite_already_created");
    assert!(lines.try_recv().is_err(), "no second invite was made");

    // a new key makes a fresh invite
    release.send(()).unwrap();
    let fresh = host.command(invite("four", "k2")).await.unwrap();
    assert_ne!(fresh.phone_invite.unwrap().qr, qr);
}
