//! Gate G3 Go-vs-Rust differential parity for metering over-cap `4430`, shared-account sibling-room eviction,
//! unaffected third-account isolation, and `?channel=control` exemption.
#![cfg(unix)]

mod g3_support;
mod p3a_support;
mod recorded;

use futures_util::{SinkExt as _, StreamExt as _};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::wire;
use goat2_pen_relay::Config;
use goat2_pen_relay::accounting::Meter;
use goat2_pen_relay::serve::server::{EntitlementOptions, ServeOptions, TlsMode};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use g3_support::{
    FullRelay, connect_uplink, make_ent, next_close_code, setup_keys, spawn_go_relay,
    spawn_rust_relay,
};
use p3a_support::{go_binary, within};

async fn run_metering_over_cap_scenario(relay: &FullRelay, seed: &[u8; 32]) -> Vec<String> {
    let mut out = Vec::new();
    let node1 = PenIdentity::from_seeds([61; 32], [62; 32]).unwrap();
    let node2 = PenIdentity::from_seeds([63; 32], [64; 32]).unwrap();
    let node_other = PenIdentity::from_seeds([65; 32], [66; 32]).unwrap();

    // Two sibling nodes share metered account `acct-m`; a third node belongs to unrelated `acct-other`.
    let up1_tok = make_ent(
        seed,
        "acct-m",
        &node1.node_id(),
        "jm-up1",
        &["uplink"],
        false,
        600,
    );
    let up2_tok = make_ent(
        seed,
        "acct-m",
        &node2.node_id(),
        "jm-up2",
        &["uplink"],
        false,
        600,
    );
    let up3_tok = make_ent(
        seed,
        "acct-other",
        &node_other.node_id(),
        "jm-up3",
        &["uplink"],
        false,
        600,
    );
    let cli_m_tok = make_ent(
        seed,
        "acct-m",
        "",
        "jm-cli",
        &["client", "control"],
        false,
        600,
    );
    let cli_other_tok = make_ent(seed, "acct-other", "", "jm-other", &["client"], false, 600);

    let mut uplink = connect_uplink(&relay.pub_addr, &node1, Some(&up1_tok)).await;
    let _ = within("up1 cap", uplink.next()).await.unwrap().unwrap();
    let mut uplink2 = connect_uplink(&relay.pub_addr, &node2, Some(&up2_tok)).await;
    let _ = within("up2 cap", uplink2.next()).await.unwrap().unwrap();
    let mut uplink3 = connect_uplink(&relay.pub_addr, &node_other, Some(&up3_tok)).await;
    let _ = within("up3 cap", uplink3.next()).await.unwrap().unwrap();

    let connect_authed_client = |url: String, tok: String| async move {
        let mut req = url.into_client_request().unwrap();
        req.headers_mut()
            .insert("authorization", format!("Bearer {tok}").parse().unwrap());
        within("connect client", tokio_tungstenite::connect_async(req))
            .await
            .unwrap()
            .0
    };

    // Connect metered + control clients on node1, sibling metered client on node2, and unrelated metered client on node3.
    let metered_url = format!("ws://{}/v1/client/{}", relay.pub_addr, node1.node_id());
    let control_url = format!(
        "ws://{}/v1/client/{}?channel=control",
        relay.pub_addr,
        node1.node_id()
    );
    let sib_url = format!("ws://{}/v1/client/{}", relay.pub_addr, node2.node_id());
    let other_url = format!("ws://{}/v1/client/{}", relay.pub_addr, node_other.node_id());

    let mut metered = connect_authed_client(metered_url.clone(), cli_m_tok.clone()).await;
    let open1 = wire::MuxFrame::decode(
        &within("open metered", uplink.next())
            .await
            .unwrap()
            .unwrap()
            .into_data(),
    )
    .unwrap();
    let mut control = connect_authed_client(control_url, cli_m_tok.clone()).await;
    let open2 = wire::MuxFrame::decode(
        &within("open control", uplink.next())
            .await
            .unwrap()
            .unwrap()
            .into_data(),
    )
    .unwrap();
    let mut sib_cli = connect_authed_client(sib_url, cli_m_tok.clone()).await;
    let open_sib = wire::MuxFrame::decode(
        &within("open sib", uplink2.next())
            .await
            .unwrap()
            .unwrap()
            .into_data(),
    )
    .unwrap();
    let mut other_cli = connect_authed_client(other_url, cli_other_tok).await;
    let open_other = wire::MuxFrame::decode(
        &within("open other", uplink3.next())
            .await
            .unwrap()
            .unwrap()
            .into_data(),
    )
    .unwrap();

    // Answer all four sessions so they become active.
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
    uplink2
        .send(Message::Binary(
            wire::MuxFrame::data(open_sib.sid, b"oksib".to_vec())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let _ = within("sib ok", sib_cli.next()).await.unwrap().unwrap();
    uplink3
        .send(Message::Binary(
            wire::MuxFrame::data(open_other.sid, b"ok3".to_vec())
                .encode()
                .into(),
        ))
        .await
        .unwrap();
    let _ = within("other ok", other_cli.next()).await.unwrap().unwrap();

    // Exceed acct-m's 1 MiB metered cap by sending 2 x 600 KiB on node1.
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
    // Both node1's metered client AND sibling node2's metered client are evicted with 4430!
    out.push(format!(
        "metered-over-cap-close:{:?}",
        next_close_code(&mut metered).await
    ));
    out.push(format!(
        "sibling-over-cap-close:{:?}",
        next_close_code(&mut sib_cli).await
    ));

    // New metered client on acct-m is immediately refused 4430.
    let mut metered2 = connect_authed_client(metered_url, cli_m_tok).await;
    out.push(format!(
        "metered2-close:{:?}",
        next_close_code(&mut metered2).await
    ));

    // Control client on acct-m STILL works over cap!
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

    // Unrelated acct-other client on node3 is completely unaffected!
    other_cli
        .send(Message::Binary(b"other-unaffected".to_vec().into()))
        .await
        .unwrap();
    loop {
        let m = within("uplink3 read other", uplink3.next())
            .await
            .unwrap()
            .unwrap();
        let f = wire::MuxFrame::decode(&m.into_data()).unwrap();
        if f.frame_type == wire::FRAME_DATA && f.sid == open_other.sid {
            out.push(format!(
                "other-alive:{}",
                String::from_utf8_lossy(&f.payload)
            ));
            break;
        }
    }

    out
}

#[tokio::test]
async fn g3_metering_over_cap_and_control_channel_parity_with_go() {
    let seed = [67u8; 32];
    let (key_flag, keys) = setup_keys(&seed);

    let go_flags: &[String] = &[
        "--metered-cap-mib".into(),
        "1".into(),
        "--entitlement-key".into(),
        key_flag.clone(),
        "--require-entitlement".into(),
    ];
    let go = spawn_go_relay(go_binary(), go_flags, None);

    let mut cfg = Config::default();
    cfg.policy.require_entitlement = true;
    cfg.accounting.meter = Meter {
        cap: 1 << 20,
        ..Meter::default()
    };
    let mut opts = ServeOptions::new("127.0.0.1:0", TlsMode::Plain);
    opts.config = cfg;
    opts.entitlement = Some(EntitlementOptions {
        keys,
        key_flags: vec![key_flag],
        ..EntitlementOptions::default()
    });
    let rust = spawn_rust_relay(opts).await;

    let go_t = run_metering_over_cap_scenario(&go, &seed).await;
    recorded::record(
        "g3_metering_parity",
        "metering_over_cap",
        serde_json::json!(go_flags),
        serde_json::json!(go_t),
    );
    let rust_t = run_metering_over_cap_scenario(&rust, &seed).await;
    assert_eq!(
        rust_t, go_t,
        "Rust metering over-cap / sibling / control-channel transcript diverged from Go"
    );
}
