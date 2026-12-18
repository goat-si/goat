//! Gate G3 full-stack Go-vs-Rust differential parity: spawns the Go `goat2-pen relay serve` binary and the Rust
//! `serve_on` + `CoreRelayFactory` with identical flags/settings and asserts identical wire/HTTP/WebSocket/close
//! behavior across:
//! - `/v2/ws-ticket` + `/v2/tunnel/<nodeId>` subprotocol echo, single-use tickets, multiplexed streams
//! - Entitlement enforcement, cross-tenant zero-presence-oracle 4404, in-band uplink auth renewal (`auth-refresh`)
//! - Admin listener (`/entitlement/observe`, `/revocations/push`, `/revocations/stream` NDJSON + cursor resume,
//!   `/owner-slot*`) and live revocation kicks across uplinks, clients, tunnels and account rooms
//! - `/v1/account-room/<acct>` challenge auth, broadcast, snapshot replay, wrong-account 403, revocation 4403
//! - `/v1/push/*` (disabled 404 + `no-store`) and metering over-cap `4430` + sibling room kick + control channel
#![cfg(unix)]

mod g3_support;
mod p3a_support;

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ed25519_dalek::{Signer as _, SigningKey};
use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::wire;
use goat2_pen_relay::Config;
use goat2_pen_relay::accounting::Meter;
use goat2_pen_relay::extensions::account_room::account_room_challenge_message;
use goat2_pen_relay::policy::Token;
use goat2_pen_relay::serve::server::{EntitlementOptions, ServeOptions, TlsMode};
use tokio::io::AsyncWriteExt as _;
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use g3_support::{
    FullRelay, connect_uplink, free_loopback_addr, http_req, make_ent, next_close_code,
    read_until_contains, setup_keys, spawn_go_relay, spawn_rust_relay,
};
use p3a_support::{go_binary, within};

async fn run_v2_tunnel_scenario(relay: &FullRelay, seed: &[u8; 32]) -> Vec<String> {
    let mut out = Vec::new();
    let node = PenIdentity::from_seeds([11; 32], [12; 32]).unwrap();
    let up_tok = make_ent(
        seed,
        "acct-v2",
        &node.node_id(),
        "j-up-1",
        &["uplink"],
        false,
        600,
    );
    let mut uplink = connect_uplink(&relay.pub_addr, &node, Some(&up_tok)).await;
    // Expect auth-refresh capability text after uplink authenticates.
    let cap = within("auth-refresh cap", uplink.next())
        .await
        .unwrap()
        .unwrap();
    out.push(format!("uplink-cap:{cap:?}"));

    // 1. Negative: missing browserWorkspace claim -> 403
    let no_bw = make_ent(
        seed,
        "acct-v2",
        "",
        "j-cli-nobw",
        &["client", "tunnel"],
        false,
        600,
    );
    let body = format!(r#"{{"nodeId":"{}"}}"#, node.node_id());
    let (st, _, resp) = http_req(
        &relay.pub_addr,
        "POST",
        "/v2/ws-ticket",
        &[
            ("Origin", "https://app.example.test"),
            ("Authorization", &format!("Bearer {no_bw}")),
            ("Content-Type", "application/json"),
        ],
        body.as_bytes(),
    )
    .await;
    out.push(format!("nobw:{st}:{}", resp.trim()));

    // 2. Negative: disallowed origin -> 403
    let bw_tok = make_ent(
        seed,
        "acct-v2",
        "",
        "j-cli-bw",
        &["client", "tunnel"],
        true,
        600,
    );
    let (st, _, resp) = http_req(
        &relay.pub_addr,
        "POST",
        "/v2/ws-ticket",
        &[
            ("Origin", "https://evil.example.test"),
            ("Authorization", &format!("Bearer {bw_tok}")),
            ("Content-Type", "application/json"),
        ],
        body.as_bytes(),
    )
    .await;
    out.push(format!("badorigin:{st}:{}", resp.trim()));

    // 3. Mint single-use WS ticket -> 200
    let (st, _, resp) = http_req(
        &relay.pub_addr,
        "POST",
        "/v2/ws-ticket",
        &[
            ("Origin", "https://app.example.test"),
            ("Authorization", &format!("Bearer {bw_tok}")),
            ("Content-Type", "application/json"),
        ],
        body.as_bytes(),
    )
    .await;
    assert_eq!(st, 200, "mint ticket failed: {resp}");
    let parsed: serde_json::Value = serde_json::from_str(&resp).unwrap();
    let ticket = parsed["ticket"].as_str().unwrap().to_owned();
    assert!(!ticket.is_empty());
    out.push(format!("mint:{st}:has_ticket={}", !ticket.is_empty()));

    // 4. Connect /v2/tunnel/<nodeId> offering pen-v2 + pen-ticket.<tok>; server echoes ONLY pen-v2!
    let t_url = format!("ws://{}/v2/tunnel/{}", relay.pub_addr, node.node_id());
    let mut t_req = t_url.clone().into_client_request().unwrap();
    t_req
        .headers_mut()
        .insert("origin", "https://app.example.test".parse().unwrap());
    t_req.headers_mut().insert(
        "sec-websocket-protocol",
        format!("pen-v2, pen-ticket.{ticket}").parse().unwrap(),
    );
    let (mut tunnel, t_resp) = within("connect tunnel", tokio_tungstenite::connect_async(t_req))
        .await
        .unwrap();
    let echoed = t_resp
        .headers()
        .get("sec-websocket-protocol")
        .map(|v| v.to_str().unwrap().to_owned());
    out.push(format!("tunnel-subproto:{echoed:?}"));

    // 5. Reusing the same single-use ticket fails with 4403.
    let mut reuse_req = t_url.into_client_request().unwrap();
    reuse_req
        .headers_mut()
        .insert("origin", "https://app.example.test".parse().unwrap());
    reuse_req.headers_mut().insert(
        "sec-websocket-protocol",
        format!("pen-v2, pen-ticket.{ticket}").parse().unwrap(),
    );
    let (mut reuse_ws, _) = within("connect reuse", tokio_tungstenite::connect_async(reuse_req))
        .await
        .unwrap();
    out.push(format!(
        "reuse-close:{:?}",
        next_close_code(&mut reuse_ws).await
    ));

    // 6. Multiplex 2 logical streams (client SIDs 10 and 20) over the tunnel.
    for csid in [10u32, 20u32] {
        tunnel
            .send(Message::Binary(wire::MuxFrame::open(csid).encode().into()))
            .await
            .unwrap();
    }
    let mut room_sids = Vec::new();
    for _ in 0..2 {
        let msg = within("uplink open", uplink.next()).await.unwrap().unwrap();
        let f = wire::MuxFrame::decode(&msg.into_data()).unwrap();
        assert_eq!(f.frame_type, wire::FRAME_OPEN);
        room_sids.push(f.sid);
    }
    out.push(format!("opened:{}", room_sids.len()));

    // Send data on stream 10 -> node receives on room_sids[0] -> node replies -> tunnel receives on client SID 10.
    tunnel
        .send(Message::Binary(
            wire::MuxFrame::data(10, b"ping-10".to_vec())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let up_data = within("uplink data 10", uplink.next())
        .await
        .unwrap()
        .unwrap();
    let f = wire::MuxFrame::decode(&up_data.into_data()).unwrap();
    assert_eq!(f.frame_type, wire::FRAME_DATA);
    assert_eq!(f.sid, room_sids[0]);
    assert_eq!(f.payload, b"ping-10");

    uplink
        .send(Message::Binary(
            wire::MuxFrame::data(room_sids[0], b"pong-10".to_vec())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let t_data = within("tunnel data 10", tunnel.next())
        .await
        .unwrap()
        .unwrap();
    let tf = wire::MuxFrame::decode(&t_data.into_data()).unwrap();
    out.push(format!(
        "stream10-reply:{}:{}:{}",
        tf.frame_type,
        tf.sid,
        String::from_utf8_lossy(&tf.payload)
    ));

    // Node closes stream 20 -> tunnel gets CLOSE(20, 4001), stream 10 stays alive.
    uplink
        .send(Message::Binary(
            wire::MuxFrame::close(room_sids[1], 4001).encode().into(),
        ))
        .await
        .unwrap();
    let t_close = within("tunnel close 20", tunnel.next())
        .await
        .unwrap()
        .unwrap();
    let cf = wire::MuxFrame::decode(&t_close.into_data()).unwrap();
    out.push(format!(
        "stream20-close:{}:{}:{:?}",
        cf.frame_type,
        cf.sid,
        cf.close_code()
    ));

    // Client closes stream 10 -> uplink gets CLOSE(room_sids[0], 4002).
    tunnel
        .send(Message::Binary(
            wire::MuxFrame::close(10, 4002).encode().into(),
        ))
        .await
        .unwrap();
    let u_close = within("uplink close 10", uplink.next())
        .await
        .unwrap()
        .unwrap();
    let ucf = wire::MuxFrame::decode(&u_close.into_data()).unwrap();
    out.push(format!(
        "stream10-up-close:{}:same_sid={}:{:?}",
        ucf.frame_type,
        ucf.sid == room_sids[0],
        ucf.close_code()
    ));

    out
}

#[tokio::test]
async fn g3_v2_tunnel_ws_ticket_multiplex_parity_with_go() {
    let seed = [31u8; 32];
    let (key_flag, keys) = setup_keys(&seed);

    let go = spawn_go_relay(
        go_binary(),
        &[
            "--enable-v2-tunnel".into(),
            "--entitlement-key".into(),
            key_flag.clone(),
            "--require-entitlement".into(),
            "--ws-ticket-allowed-origins".into(),
            "https://app.example.test".into(),
            "--require-browser-workspace-claim=true".into(),
        ],
        None,
    );

    let mut cfg = Config::default();
    cfg.tunnel.enable_v2 = true;
    cfg.policy.require_entitlement = true;
    cfg.policy.require_browser_workspace_claim = true;
    cfg.policy.ws_ticket_allowed_origins = vec!["https://app.example.test".into()];
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.config = cfg;
    opts.entitlement = Some(EntitlementOptions {
        keys,
        key_flags: vec![key_flag],
        ..EntitlementOptions::default()
    });
    let rust = spawn_rust_relay(opts).await;

    let go_t = run_v2_tunnel_scenario(&go, &seed).await;
    let rust_t = run_v2_tunnel_scenario(&rust, &seed).await;
    assert_eq!(
        rust_t, go_t,
        "Rust v2 tunnel / ws-ticket transcript diverged from Go"
    );
}

async fn run_entitlement_revocation_account_room_scenario(
    relay: &FullRelay,
    seed: &[u8; 32],
) -> Vec<String> {
    let mut out = Vec::new();
    let admin = relay.admin_addr.as_deref().unwrap();
    let node = PenIdentity::from_seeds([21; 32], [22; 32]).unwrap();

    // 1. Anonymous client refused 4401 (and counted in /entitlement/observe).
    let cli_url = format!("ws://{}/v1/client/{}", relay.pub_addr, node.node_id());
    let (mut anon_ws, _) = within("connect anon", tokio_tungstenite::connect_async(&cli_url))
        .await
        .unwrap();
    out.push(format!(
        "anon-cli-close:{:?}",
        next_close_code(&mut anon_ws).await
    ));

    let (st, _, obs) = http_req(
        admin,
        "GET",
        "/entitlement/observe",
        &[("Authorization", "Bearer adm-tok")],
        b"",
    )
    .await;
    assert_eq!(st, 200);
    let obs_v: serde_json::Value = serde_json::from_str(&obs).unwrap();
    out.push(format!(
        "observe-refused-clients:{}",
        obs_v["refusedClients"]
    ));

    // 2. Uplink for acct-a authenticates and receives `auth-refresh`.
    let up_tok1 = make_ent(
        seed,
        "acct-a",
        &node.node_id(),
        "j-up-a1",
        &["uplink"],
        false,
        600,
    );
    let mut uplink = connect_uplink(&relay.pub_addr, &node, Some(&up_tok1)).await;
    let cap = within("cap", uplink.next()).await.unwrap().unwrap();
    out.push(format!("cap:{cap:?}"));

    // 3. Cross-tenant client (acct-b) gets 4404 (zero presence oracle).
    let foreign_tok = make_ent(seed, "acct-b", "", "j-cli-b", &["client"], false, 600);
    let mut f_req = cli_url.clone().into_client_request().unwrap();
    f_req.headers_mut().insert(
        "authorization",
        format!("Bearer {foreign_tok}").parse().unwrap(),
    );
    let (mut f_ws, _) = within("connect foreign", tokio_tungstenite::connect_async(f_req))
        .await
        .unwrap();
    out.push(format!(
        "foreign-close:{:?}",
        next_close_code(&mut f_ws).await
    ));

    // 4. In-band uplink auth renewal with later expiry succeeds (`auth-ok:1:<exp>`).
    let up_tok2 = make_ent(
        seed,
        "acct-a",
        &node.node_id(),
        "j-up-a2",
        &["uplink"],
        false,
        1200,
    );
    uplink
        .send(Message::Text(format!("auth:1:{up_tok2}").into()))
        .await
        .unwrap();
    let renew_ok = within("renew ok", uplink.next()).await.unwrap().unwrap();
    let renew_text = renew_ok.into_text().unwrap();
    out.push(format!(
        "renew1-ok:{}",
        renew_text.starts_with("auth-ok:1:")
    ));

    // Immediate second attempt is rate-limited (`auth-no:2:too soon`).
    uplink
        .send(Message::Text(format!("auth:2:{up_tok2}").into()))
        .await
        .unwrap();
    let renew_no = within("renew no", uplink.next()).await.unwrap().unwrap();
    out.push(format!("renew2:{}", renew_no.into_text().unwrap()));

    // 5. Account room: wrong account -> 403; right account -> challenge + broadcast + snapshot replay.
    let ar_url = format!("ws://{}/v1/account-room/acct-a", relay.pub_addr);
    let (st, _, body) = http_req(
        &relay.pub_addr,
        "GET",
        "/v1/account-room/acct-a",
        &[("Authorization", &format!("Bearer {foreign_tok}"))],
        b"",
    )
    .await;
    out.push(format!("ar-wrong-acct:{st}:{}", body.trim()));

    let ar_tok = make_ent(
        seed,
        "acct-a",
        "",
        "j-ar-1",
        &["relay", "account_room"],
        false,
        600,
    );
    let mut ar1_req = ar_url.clone().into_client_request().unwrap();
    ar1_req
        .headers_mut()
        .insert("authorization", format!("Bearer {ar_tok}").parse().unwrap());
    let (mut ar1, _) = within("connect ar1", tokio_tungstenite::connect_async(ar1_req))
        .await
        .unwrap();
    let ch1 = within("ar1 challenge", ar1.next())
        .await
        .unwrap()
        .unwrap()
        .into_data();
    let sk1 = SigningKey::from_bytes(&[41u8; 32]);
    let room_tag = [77u8; 32];
    let msg1 = account_room_challenge_message(&format!("ws://{}", relay.pub_addr), "acct-a", &ch1);
    let sig1 = sk1.sign(&msg1);
    let mut ans1 = Vec::with_capacity(128);
    ans1.extend_from_slice(&sk1.verifying_key().to_bytes());
    ans1.extend_from_slice(&sig1.to_bytes());
    ans1.extend_from_slice(&room_tag);
    ar1.send(Message::Binary(ans1.into())).await.unwrap();
    // Publish a presence frame from ar1, then ping/pong so the frame is guaranteed cached before ar2 joins.
    ar1.send(Message::Binary(b"presence-from-1".to_vec().into()))
        .await
        .unwrap();
    ar1.send(Message::Text("ping".into())).await.unwrap();
    let ar1_pong = within("ar1 pong", ar1.next()).await.unwrap().unwrap();
    assert_eq!(ar1_pong, Message::Text("pong".into()));

    // Second member joins the same account room and receives cached snapshot replay.
    let mut ar2_req = ar_url.into_client_request().unwrap();
    ar2_req
        .headers_mut()
        .insert("authorization", format!("Bearer {ar_tok}").parse().unwrap());
    let (mut ar2, _) = within("connect ar2", tokio_tungstenite::connect_async(ar2_req))
        .await
        .unwrap();
    let ch2 = within("ar2 challenge", ar2.next())
        .await
        .unwrap()
        .unwrap()
        .into_data();
    let sk2 = SigningKey::from_bytes(&[42u8; 32]);
    let msg2 = account_room_challenge_message(&format!("ws://{}", relay.pub_addr), "acct-a", &ch2);
    let sig2 = sk2.sign(&msg2);
    let mut ans2 = Vec::with_capacity(128);
    ans2.extend_from_slice(&sk2.verifying_key().to_bytes());
    ans2.extend_from_slice(&sig2.to_bytes());
    ans2.extend_from_slice(&room_tag);
    ar2.send(Message::Binary(ans2.into())).await.unwrap();
    let replay = within("ar2 replay", ar2.next())
        .await
        .unwrap()
        .unwrap()
        .into_data();
    out.push(format!("ar-replay:{}", String::from_utf8_lossy(&replay)));

    // 6. Push endpoint disabled -> 404 + cache-control: no-store.
    let (st, head, body) = http_req(&relay.pub_addr, "POST", "/v1/push/notify", &[], b"{}").await;
    out.push(format!(
        "push-off:{st}:no-store={}:{}",
        head.to_ascii_lowercase()
            .contains("cache-control: no-store"),
        body.trim()
    ));

    // 7. Open GET /revocations/stream on admin listener, read synced marker, then POST /revocations/push for j-ar-1 & j-up-a2!
    let mut stream_conn = within("connect rev stream", TcpStream::connect(admin))
        .await
        .unwrap();
    let sreq = format!(
        "GET /revocations/stream HTTP/1.1\r\nHost: {admin}\r\nAuthorization: Bearer str-tok\r\n\r\n"
    );
    stream_conn.write_all(sreq.as_bytes()).await.unwrap();
    let mut stream_acc = String::new();
    read_until_contains(&mut stream_conn, &mut stream_acc, "\"type\":\"synced\"").await;
    out.push(format!(
        "stream-synced:{}",
        stream_acc.contains("\"type\":\"synced\"")
    ));

    // Push revocation for j-ar-1 (kicks both ar1 and ar2 with 4403).
    let (st, _, body) = http_req(
        admin,
        "POST",
        "/revocations/push",
        &[("Authorization", "Bearer adm-tok")],
        br#"{"jti":"j-ar-1","reason":"compromised"}"#,
    )
    .await;
    assert_eq!(st, 200, "revocation push failed: {body}");
    let pv: serde_json::Value = serde_json::from_str(&body).unwrap();
    out.push(format!("rev-ar-kicked:{}", pv["kicked"]));
    out.push(format!("ar1-close:{:?}", next_close_code(&mut ar1).await));
    out.push(format!("ar2-close:{:?}", next_close_code(&mut ar2).await));

    // Stream receives the live revocation event for j-ar-1!
    read_until_contains(&mut stream_conn, &mut stream_acc, "\"jti\":\"j-ar-1\"").await;
    out.push(format!(
        "stream-got-jti:{}",
        stream_acc.contains("\"jti\":\"j-ar-1\"")
    ));

    // Push revocation for renewed uplink jti j-up-a2 (proves in-band renewal swap updated kick table!).
    let (st, _, body) = http_req(
        admin,
        "POST",
        "/revocations/push",
        &[("Authorization", "Bearer adm-tok")],
        br#"{"jti":"j-up-a2","reason":"rotated"}"#,
    )
    .await;
    assert_eq!(st, 200);
    let pv2: serde_json::Value = serde_json::from_str(&body).unwrap();
    out.push(format!("rev-up-kicked:{}", pv2["kicked"]));
    out.push(format!("up-close:{:?}", next_close_code(&mut uplink).await));

    out
}

#[tokio::test]
async fn g3_entitlement_renewal_revocation_and_account_room_parity_with_go() {
    let seed = [51u8; 32];
    let (key_flag, keys) = setup_keys(&seed);

    let go_admin = free_loopback_addr();
    let go = spawn_go_relay(
        go_binary(),
        &[
            "--entitlement-key".into(),
            key_flag.clone(),
            "--require-entitlement".into(),
            "--admin-listen".into(),
            go_admin.clone(),
            "--admin-token".into(),
            "adm-tok".into(),
            "--admin-stream-token".into(),
            "str-tok".into(),
        ],
        Some(go_admin),
    );

    let mut cfg = Config::default();
    cfg.policy.require_entitlement = true;
    cfg.policy.revocation_admin_token = Token::new("adm-tok".into());
    cfg.policy.revocation_stream_token = Token::new("str-tok".into());
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.config = cfg;
    opts.admin_listen = "127.0.0.1:0".into();
    opts.entitlement = Some(EntitlementOptions {
        keys,
        key_flags: vec![key_flag],
        ..EntitlementOptions::default()
    });
    let rust = spawn_rust_relay(opts).await;

    let go_t = run_entitlement_revocation_account_room_scenario(&go, &seed).await;
    let rust_t = run_entitlement_revocation_account_room_scenario(&rust, &seed).await;
    assert_eq!(
        rust_t, go_t,
        "Rust entitlement/renewal/revocation/account-room transcript diverged from Go"
    );
}

async fn run_metering_over_cap_scenario(relay: &FullRelay) -> Vec<String> {
    let mut out = Vec::new();
    let node = PenIdentity::from_seeds([61; 32], [62; 32]).unwrap();
    let mut uplink = connect_uplink(&relay.pub_addr, &node, None).await;

    // Connect 1 metered client and 1 control client (?channel=control) to the same node.
    let metered_url = format!("ws://{}/v1/client/{}", relay.pub_addr, node.node_id());
    let control_url = format!(
        "ws://{}/v1/client/{}?channel=control",
        relay.pub_addr,
        node.node_id()
    );
    let (mut metered, _) = within(
        "connect metered",
        tokio_tungstenite::connect_async(&metered_url),
    )
    .await
    .unwrap();
    let open1 = wire::MuxFrame::decode(
        &within("open metered", uplink.next())
            .await
            .unwrap()
            .unwrap()
            .into_data(),
    )
    .unwrap();
    let (mut control, _) = within(
        "connect control",
        tokio_tungstenite::connect_async(&control_url),
    )
    .await
    .unwrap();
    let open2 = wire::MuxFrame::decode(
        &within("open control", uplink.next())
            .await
            .unwrap()
            .unwrap()
            .into_data(),
    )
    .unwrap();

    // Node answers both sessions so they become active.
    uplink
        .send(Message::Binary(
            wire::MuxFrame::data(open1.sid, b"ok1".to_vec())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let _ = within("metered ok1", metered.next())
        .await
        .unwrap()
        .unwrap();
    uplink
        .send(Message::Binary(
            wire::MuxFrame::data(open2.sid, b"ok2".to_vec())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let _ = within("control ok2", control.next())
        .await
        .unwrap()
        .unwrap();

    // Exceed the 1 MiB metered cap by sending 2 x 600 KiB from the node to the metered client.
    let chunk = vec![0x5a; 600 * 1024];
    uplink
        .send(Message::Binary(
            wire::MuxFrame::data(open1.sid, chunk.clone())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let got1 = within("metered chunk 1", metered.next())
        .await
        .unwrap()
        .unwrap();
    out.push(format!("chunk1-len:{}", got1.into_data().len()));
    // Send cumulative ACK so socket window never interferes.
    metered
        .send(Message::Text(format!("a:{}", 3 + chunk.len()).into()))
        .await
        .unwrap();

    uplink
        .send(Message::Binary(
            wire::MuxFrame::data(open1.sid, chunk.clone())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    // Second 600 KiB crosses 1 MiB cap -> metered client receives it (or closes 4430), and metered ends 4430!
    let metered_close = next_close_code(&mut metered).await;
    out.push(format!("metered-over-cap-close:{metered_close:?}"));

    // New metered client is immediately refused 4430.
    let (mut metered2, _) = within(
        "connect metered2",
        tokio_tungstenite::connect_async(&metered_url),
    )
    .await
    .unwrap();
    out.push(format!(
        "metered2-close:{:?}",
        next_close_code(&mut metered2).await
    ));

    // Control client STILL works over cap!
    control
        .send(Message::Binary(b"ctrl-still-alive".to_vec().into()))
        .await
        .unwrap();
    loop {
        let m = within("uplink read ctrl", uplink.next())
            .await
            .unwrap()
            .unwrap();
        let f = wire::MuxFrame::decode(&m.into_data()).unwrap();
        if f.frame_type == wire::FRAME_DATA && f.sid == open2.sid {
            out.push(format!(
                "ctrl-alive:{}",
                String::from_utf8_lossy(&f.payload)
            ));
            break;
        }
    }

    out
}

#[tokio::test]
async fn g3_metering_over_cap_and_control_channel_parity_with_go() {
    let go = spawn_go_relay(go_binary(), &["--metered-cap-mib".into(), "1".into()], None);

    let mut cfg = Config::default();
    cfg.accounting.meter = Meter {
        cap: 1 << 20,
        ..Meter::default()
    };
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.config = cfg;
    let rust = spawn_rust_relay(opts).await;

    let go_t = run_metering_over_cap_scenario(&go).await;
    let rust_t = run_metering_over_cap_scenario(&rust).await;
    assert_eq!(
        rust_t, go_t,
        "Rust metering over-cap / control-channel transcript diverged from Go"
    );
}

async fn run_owner_slots_and_revocation_resync_scenario(relay: &FullRelay) -> Vec<String> {
    let mut out = Vec::new();
    let admin = relay.admin_addr.as_deref().unwrap();
    let adm = [("Authorization", "Bearer adm-tok")];

    // 1. Owner slot claim -> get -> conflict -> transfer.
    let (st, _, body) = http_req(
        admin,
        "POST",
        "/owner-slot/claim",
        &adm,
        br#"{"accountId":"acct-slot","lineageId":"lin-1","generation":1,"leaseSeconds":60}"#,
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    out.push(format!("claim:{st}:{}:{}", v["ok"], v["slot"]["lineageId"]));

    let (st, _, body) = http_req(admin, "GET", "/owner-slot?accountId=acct-slot", &adm, b"").await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    out.push(format!("get:{st}:{}:{}", v["ok"], v["slot"]["generation"]));

    let (st, _, body) = http_req(
        admin,
        "POST",
        "/owner-slot/claim",
        &adm,
        br#"{"accountId":"acct-slot","lineageId":"lin-2","generation":2,"leaseSeconds":60}"#,
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    out.push(format!("conflict:{st}:{}", v["ok"]));

    let (st, _, body) = http_req(
        admin,
        "POST",
        "/owner-slot/transfer",
        &adm,
        br#"{"accountId":"acct-slot","fromLineageId":"lin-1","next":{"accountId":"acct-slot","lineageId":"lin-2","generation":2,"leaseSeconds":60}}"#,
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&body).unwrap();
    out.push(format!(
        "transfer:{st}:{}:{}",
        v["ok"], v["slot"]["lineageId"]
    ));

    // 2. Push two revocation events, then verify stale-epoch resync + Last-Event-ID cursor resume.
    let mut last_epoch = String::new();
    let mut last_id = 0u64;
    for jti in ["j-resync-1", "j-resync-2"] {
        let (st, _, body) = http_req(
            admin,
            "POST",
            "/revocations/push",
            &adm,
            format!(r#"{{"jti":"{jti}","reason":"test"}}"#).as_bytes(),
        )
        .await;
        assert_eq!(st, 200);
        let pv: serde_json::Value = serde_json::from_str(&body).unwrap();
        last_epoch = pv["event"]["epoch"].as_str().unwrap().to_owned();
        last_id = pv["event"]["eventId"].as_u64().unwrap();
    }

    // Wrong epoch cursor triggers full catch-up snapshot containing both events + synced.
    let mut s1 = within("connect resync stream", TcpStream::connect(admin))
        .await
        .unwrap();
    let req1 = format!(
        "GET /revocations/stream?after=stale-epoch:999 HTTP/1.1\r\nHost: {admin}\r\nAuthorization: Bearer str-tok\r\n\r\n"
    );
    s1.write_all(req1.as_bytes()).await.unwrap();
    let mut acc1 = String::new();
    read_until_contains(&mut s1, &mut acc1, "\"type\":\"synced\"").await;
    out.push(format!(
        "resync-has-both:{}:{}",
        acc1.contains("\"jti\":\"j-resync-1\""),
        acc1.contains("\"jti\":\"j-resync-2\"")
    ));
    drop(s1);

    // Exact Last-Event-ID resumes with 0 replayed events before synced.
    let mut s2 = within("connect resume stream", TcpStream::connect(admin))
        .await
        .unwrap();
    let req2 = format!(
        "GET /revocations/stream HTTP/1.1\r\nHost: {admin}\r\nAuthorization: Bearer str-tok\r\nLast-Event-ID: {last_epoch}:{last_id}\r\n\r\n"
    );
    s2.write_all(req2.as_bytes()).await.unwrap();
    let mut acc2 = String::new();
    read_until_contains(&mut s2, &mut acc2, "\"type\":\"synced\"").await;
    out.push(format!(
        "resume-no-dups:{}:{}",
        !acc2.contains("\"jti\":\"j-resync-1\""),
        !acc2.contains("\"jti\":\"j-resync-2\"")
    ));

    out
}

#[tokio::test]
async fn g3_owner_slots_and_revocation_resync_parity_with_go() {
    let go_admin = free_loopback_addr();
    let go = spawn_go_relay(
        go_binary(),
        &[
            "--admin-listen".into(),
            go_admin.clone(),
            "--admin-token".into(),
            "adm-tok".into(),
            "--admin-stream-token".into(),
            "str-tok".into(),
        ],
        Some(go_admin),
    );

    let mut cfg = Config::default();
    cfg.policy.revocation_admin_token = Token::new("adm-tok".into());
    cfg.policy.revocation_stream_token = Token::new("str-tok".into());
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.config = cfg;
    opts.admin_listen = "127.0.0.1:0".into();
    let rust = spawn_rust_relay(opts).await;

    let go_t = run_owner_slots_and_revocation_resync_scenario(&go).await;
    let rust_t = run_owner_slots_and_revocation_resync_scenario(&rust).await;
    assert_eq!(
        rust_t, go_t,
        "Rust owner-slot / revocation resync transcript diverged from Go"
    );
}

#[tokio::test]
async fn g3_push_notifications_end_to_end_through_wired_relay() {
    use futures_util::future::BoxFuture;
    use goat2_pen_relay::extensions::push::http::{
        PushNotifyRequest, push_register_message, push_unregister_message,
    };
    use goat2_pen_relay::extensions::push::service::{PushConfig, PushNotifyResult, PushService};
    use goat2_pen_relay::extensions::push::{
        PushMessage, PushOutcome, PushProvider, PushProviderError, PushTarget,
    };
    use goat2_pen_relay::policy::verifier::EntitlementVerifier;
    use goat2_pen_relay::{Relay, Wiring};
    use std::collections::HashMap;
    use tokio::sync::mpsc;

    struct Recorder(mpsc::UnboundedSender<(PushTarget, PushMessage)>);
    impl PushProvider for Recorder {
        fn send<'a>(
            &'a self,
            target: &'a PushTarget,
            message: &'a PushMessage,
        ) -> BoxFuture<'a, Result<PushOutcome, PushProviderError>> {
            let _ = self.0.send((target.clone(), message.clone()));
            Box::pin(async { Ok(PushOutcome::Delivered) })
        }
    }

    let seed = [81u8; 32];
    let pk = SigningKey::from_bytes(&seed).verifying_key().to_bytes();
    let verifier = Arc::new(EntitlementVerifier {
        keys: HashMap::from([("k1".to_owned(), pk.to_vec())]),
        ..EntitlementVerifier::default()
    });
    let (tx, mut rx) = mpsc::unbounded_channel();
    let mut providers: HashMap<String, Arc<dyn PushProvider>> = HashMap::new();
    providers.insert("ios".into(), Arc::new(Recorder(tx)));
    let push = Arc::new(
        PushService::new(PushConfig {
            providers,
            ..PushConfig::default()
        })
        .unwrap(),
    );

    let mut cfg = Config::default();
    cfg.policy.require_entitlement = true;
    let relay = Relay::new(
        cfg,
        Wiring {
            entitlements: Some(verifier),
            push: Some(Arc::clone(&push)),
            ..Wiring::default()
        },
    )
    .unwrap();
    let served = p3a_support::serve_with(relay, false, None).await;
    let addr = served.target.addr();

    // Register a phone device via PUT /v1/push/devices/dev-1.
    let phone = PenIdentity::from_seeds([82u8; 32], [85u8; 32]).unwrap();
    let phone_tok = make_ent(
        &seed,
        "acct-p",
        "",
        "j-phone",
        &["client", "push:register"],
        false,
        600,
    );
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let apns_tok = "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4";
    let reg_msg = push_register_message("dev-1", "acct-p", "ios", apns_tok, "production", ts);
    let reg_sig = encode_b64url(&phone.sign_ed25519(&reg_msg).unwrap());
    let reg_body = format!(
        r#"{{"deviceId":"dev-1","accountId":"acct-p","platform":"ios","pushToken":"{apns_tok}","environment":"production","signPub":"{}","noisePub":"{}","ts":{ts},"proof":"{reg_sig}"}}"#,
        phone.sign_pub_b64(),
        phone.noise_pub_b64(),
    );
    let (st, _, resp) = http_req(
        &addr,
        "PUT",
        "/v1/push/devices/dev-1",
        &[
            ("Authorization", &format!("Bearer {phone_tok}")),
            ("Content-Type", "application/json"),
        ],
        reg_body.as_bytes(),
    )
    .await;
    assert_eq!(st, 200, "register failed: {resp}");

    // Ring the doorbell via POST /v1/push/notify signed by a host with matching nodeId entitlement.
    let host = PenIdentity::from_seeds([83u8; 32], [84u8; 32]).unwrap();
    let host_tok = make_ent(
        &seed,
        "acct-p",
        &host.node_id(),
        "j-host",
        &["uplink", "push:notify"],
        false,
        600,
    );
    let notify_ts = ts + 1;
    let mut notify_req = PushNotifyRequest {
        account_id: "acct-p".into(),
        event_id: "evt-1".into(),
        kind: "needs_you".into(),
        ts_ms: notify_ts,
        pub_key: host.sign_pub_b64(),
        ..PushNotifyRequest::default()
    };
    notify_req.signature = encode_b64url(&host.sign_ed25519(&notify_req.signed_message()).unwrap());
    let (st, _, resp) = http_req(
        &addr,
        "POST",
        "/v1/push/notify",
        &[
            ("Authorization", &format!("Bearer {host_tok}")),
            ("Content-Type", "application/json"),
        ],
        &notify_req.to_json(),
    )
    .await;
    assert_eq!(st, 202, "notify failed: {resp}");
    assert_eq!(
        PushNotifyResult::from_json(resp.as_bytes())
            .unwrap()
            .accepted,
        1
    );
    let (target, msg) = within("push delivered", rx.recv()).await.unwrap();
    assert_eq!(target.token, apns_tok);
    assert_eq!(msg.event_id, "evt-1");

    // Unregister via DELETE /v1/push/devices/dev-1.
    let unreg_ts = notify_ts + 1;
    let unreg_msg = push_unregister_message("dev-1", "acct-p", unreg_ts);
    let unreg_sig = encode_b64url(&phone.sign_ed25519(&unreg_msg).unwrap());
    let (st, _, resp) = http_req(
        &addr,
        "DELETE",
        "/v1/push/devices/dev-1",
        &[
            ("Authorization", &format!("Bearer {phone_tok}")),
            ("X-Pen-Account-Id", "acct-p"),
            ("X-Pen-Sign-Pub", &phone.sign_pub_b64()),
            ("X-Pen-Timestamp", &unreg_ts.to_string()),
            ("X-Pen-Signature", &unreg_sig),
        ],
        b"",
    )
    .await;
    assert_eq!(st, 204, "unregister failed: {resp}");
    let _ = push.close().await;
}
