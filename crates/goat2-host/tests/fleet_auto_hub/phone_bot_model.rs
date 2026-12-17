//! A paired phone changes a Pool-mapped bot's model on the Hub through a secondary
//! (`goat2_host::ws::phone::relay_hub_bot_model`, the phone WebSocket's path, and the Hub's
//! checks in `serve_model`). Stale, unmapped, unauthorized, forged and revoked requests change
//! nothing on the Hub.
use super::*;
use goat2_contracts::{BotId, CommandError, ModelSelection};
use goat2_host::ws::phone::{HubBotModelChange, relay_hub_bot_model};
use goat2_host_peer::peer::PHONE_BOT_MODEL_REQUEST_PREFIX;

fn model(name: &str) -> ModelSelection {
    serde_json::from_value(json!({"instanceId": "codex", "model": name})).unwrap()
}

fn expected(owner: &PoolOwner) -> ExpectedPoolOwner {
    ExpectedPoolOwner {
        cluster_id: owner.cluster_id.clone(),
        generation: owner.generation,
        roster_revision: owner.roster_revision,
        node_id: owner.node_id.clone(),
    }
}

fn model_of(desktop: &Desktop, bot: &BotId) -> Option<String> {
    desktop
        .host
        .bot(bot)
        .map(|b| serde_json::to_value(&b.default_model_selection).unwrap()["model"].to_string())
}

async fn relay(
    secondary: &Desktop,
    hub: &MachineRef,
    bot: &BotId,
    name: &str,
    owner: &ExpectedPoolOwner,
    allowed: bool,
) -> Result<BotProfile, CommandError> {
    relay_hub_bot_model(
        Arc::new(secondary.host.clone()),
        HubBotModelChange {
            machine: hub.clone(),
            bot_id: bot.clone(),
            model: model(name),
            key: format!("phone-model-{name}-{allowed}-{}", owner.generation),
        },
        owner,
        move || allowed,
    )
    .await
}

fn update(req_id: String, bot: &BotId, hub: &MachineRef, name: &str) -> ClientFrame {
    serde_json::from_value(json!({
        "type": "update_bot", "reqId": req_id, "clientRequestId": format!("forged-{name}"),
        "botId": bot, "defaultModelSelection": {"instanceId": "codex", "model": name},
        "machine": hub,
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_changes_a_hub_bot_model_through_a_secondary_and_nothing_else_reaches_the_hub() {
    let a = Desktop::upgrade(A).await;
    let b = Desktop::upgrade(B).await;
    let (mut first, mut second) = pen::pair(&a, &b).await;
    // B is the Hub; A is the secondary a phone is paired to.
    let joined = assert_projection(&a, &b, B).await;
    let hub = b.host.this_machine().unwrap();
    let owner = expected(&joined);
    let main = b.main.bot_id.clone();
    let planner = b.planner.as_ref().unwrap().bot_id.clone();
    let before = model_of(&b, &main);
    let a_main_before = model_of(&a, &main);

    // The phone saw an older Pool generation: refused on the secondary, nothing sent.
    let stale = ExpectedPoolOwner {
        generation: owner.generation + 1,
        ..owner.clone()
    };
    let err = relay(&a, &hub, &main, "test-model-2", &stale, true)
        .await
        .unwrap_err();
    assert!(err.message.contains("changed or is unavailable"), "{err:?}");
    // A bot the Pool does not map is refused the same way.
    let err = relay(
        &a,
        &hub,
        &BotId::from("not-in-the-pool"),
        "test-model-2",
        &owner,
        true,
    )
    .await
    .unwrap_err();
    assert!(err.message.contains("changed or is unavailable"), "{err:?}");
    // The phone's grant is gone (revoked, narrowed or its session closed).
    let err = relay(&a, &hub, &main, "test-model-2", &owner, false)
        .await
        .unwrap_err();
    assert_eq!(err.reason, "not_authorized", "{err:?}");
    assert_eq!(model_of(&b, &main), before);

    // An authorized change lands on the Hub's bot, and the answer is the Hub's saved profile.
    let changed = relay(&a, &hub, &main, "test-model-2", &owner, true)
        .await
        .expect("phone model change through the secondary");
    assert_eq!(changed.bot_id, main);
    assert_eq!(
        serde_json::to_value(&changed.default_model_selection).unwrap(),
        json!({"instanceId": "codex", "model": "test-model-2"})
    );
    assert_eq!(model_of(&b, &main).as_deref(), Some("\"test-model-2\""));
    // The secondary's own same-id bot (if it has one) keeps its model.
    assert_eq!(model_of(&a, &main), a_main_before);
    // A member bot of the Pool works the same way.
    relay(&a, &hub, &planner, "test-model-3", &owner, true)
        .await
        .expect("member bot model change");
    assert_eq!(model_of(&b, &planner).as_deref(), Some("\"test-model-3\""));

    // A forged relay (right prefix, wrong digest) is refused by the Hub.
    let forged = update(
        format!("{PHONE_BOT_MODEL_REQUEST_PREFIX}{}", "0".repeat(64)),
        &main,
        &hub,
        "test-model-9",
    );
    let err = a.host.remote_settings_rpc(&hub, forged).await.unwrap_err();
    assert_eq!(err.reason, "not_authorized", "{err:?}");
    // A relay that changes anything but the model is refused before its digest is even checked.
    let mut renamed = update(
        format!("{PHONE_BOT_MODEL_REQUEST_PREFIX}{}", "1".repeat(64)),
        &main,
        &hub,
        "test-model-9",
    );
    if let ClientFrame::UpdateBot { name, .. } = &mut renamed {
        *name = Some("Renamed".into());
    }
    let err = a.host.remote_settings_rpc(&hub, renamed).await.unwrap_err();
    assert_eq!(err.reason, "not_authorized", "{err:?}");
    // An expected owner outside the phone relay is never accepted and ignored.
    let mut fenced = update("plain".into(), &main, &hub, "test-model-9");
    if let ClientFrame::UpdateBot {
        expected_pool_owner,
        ..
    } = &mut fenced
    {
        *expected_pool_owner = Some(Box::new(owner.clone()));
    }
    let err = a.host.remote_settings_rpc(&hub, fenced).await.unwrap_err();
    assert!(err.message.contains("expectedPoolOwner"), "{err:?}");
    assert_eq!(model_of(&b, &main).as_deref(), Some("\"test-model-2\""));
    assert_eq!(b.host.bot(&main).unwrap().name, b.main.name);

    // The Hub no longer trusts the secondary: the relay fails closed.
    second.access.revoke_member(first.access.self_id());
    assert!(
        relay(&a, &hub, &main, "test-model-4", &owner, true)
            .await
            .is_err()
    );
    assert_eq!(model_of(&b, &main).as_deref(), Some("\"test-model-2\""));
    first.assert_running();
    second.assert_running();
    tokio::join!(a.host.shutdown(), b.host.shutdown());
}
