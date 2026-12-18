//! G2b for lane P2-H, the flows beside admission, on a daemon in this process with the sessions and clients lanes:
//! temporary web grants (`temp_web.go`: every check, single use, reconnect, durable revocation, the ops), account
//! phone admission (`phone_account_admit.go`: the queued reply bound to the handshake, pending, watch, approve, deny),
//! the account room key ops (`account_room_key.go`: mint, rotate, a revoked phone refused, the 0600 state file), and
//! the revocation ops (`revoke_jwt`, `revocation_status`) with a revoked node refused at admission.
#![cfg(unix)]

#[path = "p2h_support.rs"]
mod support;

use goat2_pen_net::conn::{Link as _, pipe};
use goat2_pen_node::clients::grant::{TEMP_WEB_SCOPE, transcript};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::login::TempWebGrantV1;
use goat2_pen_proto::noise::{KIND_ACCOUNT, KIND_SESSION, SessionPayload, pair_code, pair_sas};
use serde_json::{Value, json};
use support::*;

fn grant(
    h: &H,
    phone: &PenIdentity,
    browser: &PenIdentity,
    session: &str,
    nonce: &str,
) -> TempWebGrantV1 {
    let now = u64::try_from(now_ms()).unwrap();
    let mut g = TempWebGrantV1 {
        v: 1,
        grant_id: format!("g-{session}-{nonce}"),
        account_id: ACCOUNT.into(),
        mesh_id: h.node.mesh_id(),
        target_node_id: h.node.core.keys().node_id.clone(),
        session_id: session.into(),
        nonce: nonce.into(),
        origin: "https://app.trygoat.ai".into(),
        web_sign_pub: browser.sign_pub_b64(),
        web_noise_pub: browser.noise_pub_b64(),
        scope: TEMP_WEB_SCOPE.into(),
        issued_at_ms: now,
        expires_at_ms: now + 3_600_000,
        idle_timeout_ms: 300_000,
        approver_phone_id: H::entry(phone).id,
        approver_sign_pub: phone.sign_pub_b64(),
        browser_label: "Firefox".into(),
        ..TempWebGrantV1::default()
    };
    g.sig = encode_b64url(&phone.sign_ed25519(&transcript(&g).unwrap()).unwrap());
    g
}

fn with_grant(g: TempWebGrantV1) -> SessionPayload {
    let mut p = SessionPayload::service("goat2", true);
    p.temp_web_grant = Some(g);
    p
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn temporary_web_grants_are_checked_spent_and_revoked() {
    let h = H::start().await;
    let (phone, browser) = (
        PenIdentity::generate().unwrap(),
        PenIdentity::generate().unwrap(),
    );
    h.regs.list(vec![H::entry(&phone)]);
    let (conn, _peer) = pipe();
    let admit = |p: &SessionPayload, who: &PenIdentity| {
        h.clients.admit_client(who.noise_pub(), p, &conn).map(drop)
    };
    let g = grant(&h, &phone, &browser, "s1", "n1");
    admit(&with_grant(g.clone()), &browser).unwrap();
    admit(&with_grant(g.clone()), &browser).expect("a reconnect of the live session");
    assert!(
        admit(
            &with_grant(grant(&h, &phone, &browser, "s2", "n1")),
            &browser
        )
        .is_err(),
        "nonce spent"
    );
    let thief = PenIdentity::generate().unwrap();
    assert!(
        admit(&with_grant(g.clone()), &thief).is_err(),
        "the grant names another browser key"
    );
    let mut forged = g.clone();
    forged.idle_timeout_ms = 600_000;
    assert!(
        admit(&with_grant(forged), &browser).is_err(),
        "the signature covers every field"
    );
    let mut wrong_target = grant(&h, &phone, &browser, "s3", "n3");
    wrong_target.target_node_id = "x".repeat(26);
    assert!(admit(&with_grant(wrong_target), &browser).is_err());
    let stranger = PenIdentity::generate().unwrap();
    assert!(
        admit(
            &with_grant(grant(&h, &stranger, &browser, "s4", "n4")),
            &browser
        )
        .is_err(),
        "approver not listed"
    );
    let mut long = grant(&h, &phone, &browser, "s5", "n5");
    long.expires_at_ms = long.issued_at_ms + 5 * 3_600_000;
    long.sig = encode_b64url(&phone.sign_ed25519(&transcript(&long).unwrap()).unwrap());
    assert!(
        admit(&with_grant(long), &browser).is_err(),
        "at most four hours"
    );

    let list = h.op(json!({"op": "temp_web.list"})).await;
    assert_eq!(list["sessions"].as_array().unwrap().len(), 1);
    assert_eq!(list["sessions"][0]["sessionId"], "s1");
    assert_eq!(list["sessions"][0]["browserLabel"], "Firefox");
    assert_eq!(
        h.op(json!({"op": "temp_web.revoke"})).await,
        json!({"error": "sessionId, grantId, or all=true is required"})
    );
    assert_eq!(
        h.op(json!({"op": "temp_web.revoke", "sessionId": "bad id"}))
            .await,
        json!({"error": "invalid sessionId"})
    );
    assert_eq!(
        h.op(json!({"op": "temp_web.revoke", "sessionId": "s1"}))
            .await,
        json!({"ok": true, "revoked": 1, "closed": 0})
    );
    assert!(admit(&with_grant(g), &browser).is_err(), "revoked for good");
    let file = std::fs::read_to_string(h.node.s.home.path("temp-web-revocations.json")).unwrap();
    assert!(file.contains("\"revokedSessions\"") && file.contains("\"s1\""));
    assert_eq!(
        h.op(json!({"op": "temp_web.list"})).await,
        json!({"sessions": []})
    );

    // End to end: admission reads a grant's line as Go reads it (devlog X-2 decision 8, P2-2b), so the desk's decision
    // above stands and the browser reaches the program with its temporary web identity line (`identityline.go:99-125`).
    let g = grant(&h, &phone, &browser, "s9", "n9");
    let s = h
        .open(&browser, KIND_SESSION, &with_grant(g), None)
        .await
        .expect("a temporary web session is admitted end to end");
    let j = h.program.line(0).await;
    assert_eq!(j["v"], 2, "{j}");
    assert_eq!(j["tempWeb"]["sessionId"], "s9");
    assert_eq!(j["tempWeb"]["noisePub"], browser.noise_pub_b64().as_str());
    assert_eq!(
        j["tempWeb"]["approverPhoneId"],
        H::entry(&phone).id.as_str()
    );
    assert_eq!(j["stream"], "goat2");
    s.send_data(b"ping").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"ping");
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_account_phone_is_queued_with_its_handshake_code_and_answered() {
    let h = H::start().await;
    let mut watch = h.watch(json!({"op": "phone.account.watch"})).await;
    assert_eq!(
        watch.json().await,
        json!({"requests": [], "t": "phone-account-admits"})
    );

    let phone = PenIdentity::generate().unwrap();
    let mut name = SessionPayload::service("x", false);
    name.stream = "account-phone".into();
    name.name = Some("Pixel 9".into());
    name.refusal = None;
    let s = h.open(&phone, KIND_ACCOUNT, &name, None).await.unwrap();
    let req = json!({
        "t": "phone-admit",
        "assertion": serde_json::from_str::<Value>(&h.login.assertion_json(phone.noise_pub(), &phone.sign_pub_b64())).unwrap(),
        "deviceName": " Pixel\u{7} 9 ",
        "platform": "Android",
    });
    s.send_raw(req.to_string().as_bytes()).await.unwrap();
    let rep: Value = serde_json::from_slice(&s.recv_raw().await.unwrap()).unwrap();
    let code = pair_code(&pair_sas(&s.handshake_hash));
    assert_eq!(rep["t"], "queued");
    assert_eq!(rep["code"], code.as_str(), "bound to this handshake");
    assert_eq!(rep["nodeId"], h.node.core.keys().node_id.as_str());
    assert_eq!(rep["machineName"], "node-a");
    s.conn.close(1000).await;
    let line = watch.json().await;
    assert_eq!(line["requests"][0]["deviceName"], "Pixel 9");
    assert_eq!(line["requests"][0]["platform"], "android");
    assert_eq!(line["requests"][0]["code"], code.as_str());
    let pending = h.op(json!({"op": "phone.account.pending"})).await;
    let id = pending["requests"][0]["id"].as_str().unwrap().to_owned();
    assert!(
        pending["requests"][0].get("signPub").is_none(),
        "the signing key is never shown"
    );
    let ans = h
        .op(json!({"op": "phone.account.answer", "id": id, "accept": true}))
        .await;
    assert_eq!(ans["state"], "approved");
    assert_eq!(ans["noisePub"], phone.noise_pub_b64().as_str());
    assert_eq!(ans["accountId"], ACCOUNT);
    assert_eq!(ans["acctGen"], 1);
    assert_eq!(
        h.op(json!({"op": "phone.account.answer", "id": id, "accept": true}))
            .await,
        json!({"id": id, "state": "absent", "acctGen": 0})
    );

    // Denied: the signing key enters the cooldown and the next ask is refused 4401.
    let s = h.open(&phone, KIND_ACCOUNT, &name, None).await.unwrap();
    s.send_raw(req.to_string().as_bytes()).await.unwrap();
    s.recv_raw().await.unwrap();
    let id = h.op(json!({"op": "phone.account.pending"})).await["requests"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        h.op(json!({"op": "phone.account.answer", "id": id})).await["state"],
        "denied"
    );
    assert!(
        h.account
            .denied
            .lock()
            .unwrap()
            .contains(&phone.sign_pub_b64())
    );
    let s = h.open(&phone, KIND_ACCOUNT, &name, None).await.unwrap();
    s.send_raw(req.to_string().as_bytes()).await.unwrap();
    assert_eq!(s.closed().await, 4401);

    // Review round 1, P1 5: the assertion is checked from its own bytes, so a repeated member inside it is refused as
    // Go's strict reader refuses it, never folded into the last value.
    let dup_phone = PenIdentity::generate().unwrap();
    let a = h
        .login
        .assertion_json(dup_phone.noise_pub(), &dup_phone.sign_pub_b64());
    let sig = a
        .split("\"sig\":")
        .nth(1)
        .unwrap()
        .trim_end_matches('}')
        .to_owned();
    let dup = format!("{},\"sig\":{sig}}}", a.trim_end_matches('}'));
    let raw = format!(
        "{{\"t\":\"phone-admit\",\"assertion\":{dup},\"deviceName\":\"d\",\"platform\":\"ios\"}}"
    );
    let s = h.open(&dup_phone, KIND_ACCOUNT, &name, None).await.unwrap();
    s.send_raw(raw.as_bytes()).await.unwrap();
    assert_eq!(s.closed().await, 4401);
    assert!(
        h.op(json!({"op": "phone.account.pending"})).await["requests"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    // An assertion for another key, or a malformed request.
    let other = PenIdentity::generate().unwrap();
    let s = h.open(&other, KIND_ACCOUNT, &name, None).await.unwrap();
    s.send_raw(req.to_string().as_bytes()).await.unwrap();
    assert_eq!(s.closed().await, 4401);
    let s = h.open(&other, KIND_ACCOUNT, &name, None).await.unwrap();
    s.send_raw(b"{\"t\":\"other\"}").await.unwrap();
    assert_eq!(s.closed().await, 4400);
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_room_key_is_minted_rotated_and_refused_to_a_revoked_phone() {
    let h = H::start().await;
    let phone = PenIdentity::generate().unwrap();
    let paired = "2026-01-01T00:00:00Z";
    let k1 = h.op(json!({"op": "account.room.key", "callerNoisePub": phone.noise_pub_b64(), "callerPairedAt": paired})).await;
    assert_eq!(
        (k1["epoch"].as_u64(), k1["accountId"].as_str()),
        (Some(1), Some(ACCOUNT))
    );
    assert_eq!(k1["meshId"], h.node.mesh_id().as_str());
    let path = h.node.s.home.path("account-room-state.json");
    use std::os::unix::fs::PermissionsExt as _;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let again = h
        .op(json!({"op": "account.room.key", "callerNoisePub": phone.noise_pub_b64()}))
        .await;
    assert_eq!(again["roomKey"], k1["roomKey"]);
    let removed = now_ms() - 1000;
    let rot = h
        .op(json!({"op": "account.room.rotate", "revokePhones": {phone.noise_pub_b64(): removed}}))
        .await;
    assert_eq!(rot, json!({"rotated": true, "epoch": 2}));
    assert_eq!(
        h.op(json!({"op": "account.room.key", "callerNoisePub": phone.noise_pub_b64(), "callerPairedAt": paired})).await,
        json!({"error": "phone_revoked"})
    );
    let later = chrono::DateTime::from_timestamp_millis(now_ms() + 1000)
        .unwrap()
        .to_rfc3339();
    let k2 = h.op(json!({"op": "account.room.key", "callerNoisePub": phone.noise_pub_b64(), "callerPairedAt": later})).await;
    assert_eq!(k2["epoch"], 2, "paired again after the removal");
    assert_ne!(k2["roomKey"], k1["roomKey"]);
    assert_eq!(
        h.op(json!({"op": "account.room.key", "callerNoisePub": "x"}))
            .await,
        json!({"error": "caller phone key required"})
    );
    h.account.sign_in.lock().unwrap().signed_in = false;
    assert_eq!(
        h.op(json!({"op": "account.room.key", "callerNoisePub": phone.noise_pub_b64()}))
            .await,
        json!({"error": "not signed in"})
    );
    assert_eq!(
        h.op(json!({"op": "account.room.rotate"})).await,
        json!({"rotated": false})
    );
    h.node.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_node_is_refused_at_admission() {
    let h = H::start().await;
    let peer = PenIdentity::generate().unwrap();
    let (card, signer) = p2d::forged_card(
        &h.node.mesh_id(),
        &h.node.core.keys().node_id,
        peer.noise_pub(),
        "peer",
    );
    h.node.admit(card);
    let tcp = SessionPayload::tcp(9);
    let s = h
        .open(&peer, KIND_SESSION, &tcp, None)
        .await
        .expect("a member before the revocation");
    s.conn.close(1000).await;
    assert_eq!(
        h.op(json!({"op": "revoke_jwt"})).await,
        json!({"error": "daemon: revocation event requires at least one of jti, sub, or nodeId"})
    );
    let r = h.op(json!({"op": "revoke_jwt", "nodeId": signer.node_id(), "reason": "lost\nlaptop", "ttlMs": 60000})).await;
    assert_eq!(
        (r["ok"].as_bool(), r["kicked"].as_i64()),
        (Some(true), Some(0))
    );
    assert_eq!(r["event"]["nodeId"], signer.node_id().as_str());
    assert_eq!(r["event"]["reason"], "lostlaptop");
    assert_eq!(
        h.open(&peer, KIND_SESSION, &tcp, None).await.err(),
        Some(Refused::Code(4401))
    );
    let st = h.op(json!({"op": "revocation_status"})).await;
    assert_eq!(
        st,
        json!({"entries": 1, "maxEntries": 65536, "totalRecorded": 1, "totalEvicted": 0, "totalKicked": 0})
    );
    h.node.stop().await;
}
