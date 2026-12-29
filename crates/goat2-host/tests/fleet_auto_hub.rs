//! Rolling desktop upgrades over the production Fleet Hub RPC and Raft services.
//! The fixture uses private Unix control sockets and loopback Pen deliveries.
#![cfg(unix)]

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_contracts::{
    BotProfile, BotRole, ClientFrame, ExpectedPoolOwner, LogEvent, MachineRef, PoolOwner,
    PoolOwnerPhase,
};
use goat2_host::api::WsHost;
use goat2_host::control_plane::SetHubRequest;
use goat2_host::core::Host;
use goat2_host::mcp::remote_dispatch::fleet_hub_rpc;
use goat2_host::ws::peer::PeerRole;
use goat2_host_testkit as _;
use serde_json::{Value, json};
use tokio::time::{interval, timeout};

#[path = "support/desktop_pair.rs"]
mod desktop_pair;
#[path = "fleet_auto_hub/phone_bot_model.rs"]
mod phone_bot_model;
#[path = "fleet_auto_hub/ready.rs"]
mod ready;
#[path = "fleet_auto_hub/replace_device.rs"]
mod replace_device;

use desktop_pair::*;

async fn describe(from: &Desktop, to: &str) -> Result<Value, String> {
    fleet_hub_rpc(&from.host, to, json!({"kind":"describe"}))
        .await
        .map(|(value, _)| value)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn earlier_founder_joins_richer_desktop_over_proved_pen_deliveries() {
    let a = Desktop::upgrade(A).await;
    let b = Desktop::upgrade(B).await;
    assert_ne!(a.solo.cluster_id, b.solo.cluster_id);
    let (mut first, mut second) = pen::pair(&a, &b).await;
    let report = describe(&a, B)
        .await
        .expect("authorized Fleet Hub discovery");
    assert_eq!(report["cluster"], b.solo.cluster_id);
    assert_eq!(report["rank"]["members"], 1);
    assert!(report["rank"]["latest"].as_u64().unwrap() > 0);
    assert!(report.get("roster").is_none());
    assert!(report.get("bots").is_none());
    first.wrong_noise.store(true, Ordering::SeqCst);
    assert!(describe(&a, B).await.is_err());
    first.wrong_noise.store(false, Ordering::SeqCst);
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Worker);
    assert!(describe(&a, B).await.is_err());
    second
        .access
        .set_member_role(first.access.self_id(), PeerRole::Peer);
    first.access.set_fleet_hub_mesh(None);
    assert!(describe(&a, B).await.is_err());
    first.access.set_fleet_hub_mesh(Some(&first.mesh));
    assert!(describe(&a, B).await.is_ok());

    let joined = assert_projection(&a, &b, B).await;
    assert_eq!(joined.cluster_id, b.solo.cluster_id);
    assert_eq!(joined.roster, b.solo.roster);
    let listed = a.list_on(&b).await;
    assert_eq!(listed.len(), 2);
    for bot in [&b.main, b.planner.as_ref().unwrap()] {
        assert!(listed.iter().any(|p| p.bot_id == bot.bot_id
            && p.session_thread_id == bot.session_thread_id
            && p.archived_at.is_none()));
    }
    a.history(&a.main, "Old plan");
    assert!(a.host.bot(&a.main.bot_id).unwrap().archived_at.is_some());

    wait("verified copy eligible for online switch", || {
        b.host
            .fleet()
            .and_then(|result| result.expect("read Fleet").control_plane)
            .and_then(|cp| cp.switchable_node_ids)
            .is_some_and(|ids| ids.iter().any(|id| id == A))
    })
    .await;
    // Even on a valid, fully authorized route a stale selection cannot move Home.
    let stale = json!({"kind":"switch", "cluster":joined.cluster_id,
        "generation":joined.generation + 1, "target":A, "takeover":false});
    assert_eq!(
        fleet_hub_rpc(&a.host, B, stale).await.unwrap_err(),
        "Fleet Hub request declined"
    );
    assert_eq!(
        b.host.host_status_for_feed(true).await.unwrap().pool_owner,
        Some(joined.clone())
    );
    let change = a
        .host
        .bot_runtime()
        .switch_hub(
            &a.host,
            SetHubRequest {
                node_id: A.into(),
                confirm_switch: true,
                confirm_takeover: false,
            },
        )
        .await
        .expect("learner requests online switch over Fleet Hub RPC");
    assert!(change.handover_pending);
    let moved = assert_projection(&b, &a, A).await;
    assert_eq!(moved.cluster_id, joined.cluster_id);
    assert!(moved.generation > joined.generation);
    assert!(moved.roster.keys().eq(joined.roster.keys()));
    let listed = b.list_on(&a).await;
    assert_eq!(listed.len(), 2);
    let main = listed.iter().find(|bot| bot.role == BotRole::Main).unwrap();
    assert_ne!(main.session_thread_id, a.main.session_thread_id);
    a.history(main, "Current plan");
    a.history(
        listed.iter().find(|bot| bot.name == "Planner").unwrap(),
        "Latest plan",
    );
    a.history(&a.main, "Old plan");
    ready::check_owner(&a, &moved, "moved").await;
    second.access.revoke_member(first.access.self_id());
    assert!(describe(&a, B).await.is_err());
    assert!(describe(&b, A).await.is_err());
    first.assert_running();
    second.assert_running();
    tokio::join!(a.host.shutdown(), b.host.shutdown());
}

#[path = "fleet_auto_hub/bot_settings.rs"]
mod bot_settings;
#[path = "fleet_auto_hub/chat_tabs.rs"]
mod chat_tabs;
mod remote_settings_support;
