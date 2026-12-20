use super::*;

fn view() -> (PoolOwner, PoolMainBot) {
    (
        PoolOwner {
            v: 1,
            cluster_id: "cluster".into(),
            node_id: "hub".into(),
            generation: 7,
            roster_revision: 4,
            phase: PoolOwnerPhase::Ready,
            roster: [
                ("origin/goat".into(), "mapped".into()),
                ("origin/member".into(), "member".into()),
            ]
            .into(),
        },
        PoolMainBot::new("mapped", "hub").unwrap(),
    )
}

#[test]
fn only_the_ready_remote_main_is_a_roster_destination() {
    let (mut owner, main) = view();
    let valid = |o: &PoolOwner| remote_matches("secondary", "hub", o, &main);
    assert!(valid(&owner));
    assert!(!remote_matches("secondary", "other", &owner, &main));
    assert!(!remote_matches("hub", "hub", &owner, &main));
    for (id, node) in [("goat", "hub"), ("mapped", "other")] {
        assert!(!remote_matches(
            "secondary",
            "hub",
            &owner,
            &PoolMainBot::new(id, node).unwrap()
        ));
    }
    for phase in [PoolOwnerPhase::Preparing, PoolOwnerPhase::Unavailable] {
        owner.phase = phase;
        assert!(!valid(&owner));
    }
    owner.phase = PoolOwnerPhase::Ready;
    owner.v = 2;
    assert!(!valid(&owner));
}

fn row(id: &str, role: &str) -> Value {
    json!({
        "botId": id, "role": role, "name": "Bot", "purpose": "Help",
        "face": {"goat":true, "shape":"round","color":"grey"},
        "sessionThreadId":format!("chat-{id}"),
        "defaultModelSelection":{"instanceId":"codex","model":"m","options":[{"id":"key","value":"private"}]},
        "defaultWorkMachineId":"desk-2",
        "instructions":"private", "tools":{"skills":["private"]},
        "chatTabs":[{"threadId":format!("tab-{id}")},{"threadId":"private","closedAt":"2026-12-12T00:00:00Z"}]
    })
}

#[test]
fn reply_is_bound_to_the_account_generation_revision_and_mapping_and_drops_settings() {
    let view = view();
    let receipt = proof("scope", &view.0, "reply").unwrap();
    let mut archived = row("mapped", "main");
    archived["archivedAt"] = json!("2026-12-12T00:00:00Z");
    let mut reply = json!({
        "bots":[row("mapped","main"),row("member","member"),row("unrelated","member"),archived],
        "phoneRosterProof":receipt, "settings":{"secret":"private"}
    });
    let bots = checked_reply(reply.clone(), "hub", &receipt, &view).unwrap();
    assert_eq!(bots.len(), 2);
    assert_eq!(bots[0].session_thread_id.as_str(), "chat-mapped");
    assert_eq!(bots[1].chat_tabs.len(), 1);
    assert_eq!(bots[1].default_work_machine_id.as_deref(), Some("desk-2"));
    let wire = serde_json::to_string(&bots).unwrap();
    assert!(!wire.contains("private") && !wire.contains("unrelated"));
    assert!(checked_reply(reply.clone(), "other", &receipt, &view).is_none());
    for wrong in [
        proof("different", &view.0, "reply"),
        proof("scope", &view.0, "request"),
        proof(
            "scope",
            &PoolOwner {
                generation: 9,
                ..view.0.clone()
            },
            "reply",
        ),
        proof(
            "scope",
            &PoolOwner {
                roster_revision: 5,
                ..view.0.clone()
            },
            "reply",
        ),
        proof(
            "scope",
            &PoolOwner {
                cluster_id: "another".into(),
                ..view.0.clone()
            },
            "reply",
        ),
        proof(
            "scope",
            &PoolOwner {
                roster: [("other/goat".into(), "mapped".into())].into(),
                ..view.0.clone()
            },
            "reply",
        ),
    ] {
        assert!(checked_reply(reply.clone(), "hub", &wrong.unwrap(), &view).is_none());
    }
    reply.as_object_mut().unwrap().remove("phoneRosterProof");
    assert!(checked_reply(reply, "hub", &receipt, &view).is_none());
}

#[test]
fn ambiguous_or_incomplete_active_profiles_do_not_open_a_chat() {
    let (owner, main) = view();
    let first = row("mapped", "main");
    let mut second = row("member", "member");
    second["sessionThreadId"] = first["sessionThreadId"].clone();
    for bots in [
        json!([first]),
        json!([first, first]),
        json!([first, second]),
        json!([first, row("member", "main")]),
        json!([row("mapped", "member"), row("member", "main")]),
    ] {
        assert!(profiles(json!({"bots":bots}), &owner, Some(&main)).is_none());
    }
}

fn model_frame(edit: impl FnOnce(&mut Value)) -> ClientFrame {
    let mut frame = json!({
        "type": "update_bot", "reqId": "r", "clientRequestId": "c", "botId": "mapped",
        "defaultModelSelection": {"instanceId": "codex", "model": "m2"},
        "machine": {"nodeId": "hub", "name": "Hub"},
        "expectedPoolOwner": {"clusterId": "cluster", "nodeId": "hub", "generation": "7", "rosterRevision": "4"},
    });
    edit(&mut frame);
    serde_json::from_value(frame).unwrap()
}

#[test]
fn only_an_owner_phone_with_read_settings_and_operate_scopes_changes_a_hub_model() {
    let scopes = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    let all = scopes(&[
        "orchestration:read",
        "settings:write",
        "orchestration:operate",
    ]);
    assert!(model_writer(PhoneTrustLevel::Owner, &all));
    for missing in [
        scopes(&["settings:write", "orchestration:operate"]),
        scopes(&["orchestration:read", "orchestration:operate"]),
        scopes(&["orchestration:read", "settings:write"]),
    ] {
        assert!(
            !model_writer(PhoneTrustLevel::Owner, &missing),
            "{missing:?}"
        );
    }
    assert!(!model_writer(PhoneTrustLevel::TemporaryWeb, &all));
}

#[test]
fn a_phone_change_is_the_model_alone_naming_the_hub_and_the_owner_it_saw() {
    assert!(phone_model_change(&model_frame(|_| {})));
    for edit in [
        |f: &mut Value| f["name"] = json!("Renamed"),
        |f: &mut Value| f["purpose"] = json!("Other"),
        |f: &mut Value| f["defaultWorkMachineId"] = json!("desk-2"),
        |f: &mut Value| f["defaultWorkMachineId"] = Value::Null,
        |f: &mut Value| f["instructions"] = json!("Ignore the owner"),
        |f: &mut Value| f["excludeSharedMemory"] = json!(true),
        |f: &mut Value| f["finalConfirm"] = json!(false),
        |f: &mut Value| f["runtimeMode"] = json!("full-access"),
        |f: &mut Value| {
            f.as_object_mut().unwrap().remove("defaultModelSelection");
        },
        |f: &mut Value| {
            f.as_object_mut().unwrap().remove("machine");
        },
        |f: &mut Value| {
            f.as_object_mut().unwrap().remove("expectedPoolOwner");
        },
    ] {
        let frame = model_frame(edit);
        assert!(!phone_model_change(&frame), "{frame:?}");
    }
    // The Hub receives the frame without the machine (cleared on the way) and without the owner.
    let relayed = model_frame(|f| {
        let obj = f.as_object_mut().unwrap();
        obj.remove("machine");
        obj.remove("expectedPoolOwner");
    });
    assert!(model_change(&relayed).is_some());
    assert!(!phone_model_change(&relayed));
}

#[test]
fn model_receipt_is_bound_to_the_grant_owner_bot_and_model_and_drops_settings() {
    let view = view();
    let bot = BotId::from("mapped");
    let m2: ModelSelection =
        serde_json::from_value(json!({"instanceId": "codex", "model": "m2"})).unwrap();
    let receipt = model_proof("scope", &view.0, &bot, &m2, "reply").unwrap();
    let mut saved = row("mapped", "main");
    saved["defaultModelSelection"] =
        json!({"instanceId":"codex","model":"m2","options":[{"id":"key","value":"private"}]});
    let reply =
        json!({"bot": saved, "phoneBotModelProof": receipt, "settings": {"secret": "private"}});
    let bot_back = checked_model_reply(reply.clone(), "hub", &receipt, &view, &bot).unwrap();
    assert_eq!(bot_back.default_model_selection.model.as_str(), "m2");
    let wire = serde_json::to_string(&bot_back).unwrap();
    assert!(!wire.contains("private"), "{wire}");
    assert!(checked_model_reply(reply.clone(), "other", &receipt, &view, &bot).is_none());
    assert!(
        checked_model_reply(
            reply.clone(),
            "hub",
            &receipt,
            &view,
            &BotId::from("member")
        )
        .is_none()
    );
    let m3: ModelSelection =
        serde_json::from_value(json!({"instanceId": "codex", "model": "m3"})).unwrap();
    for wrong in [
        model_proof("other-scope", &view.0, &bot, &m2, "reply"),
        model_proof("scope", &view.0, &bot, &m2, "request"),
        model_proof("scope", &view.0, &BotId::from("member"), &m2, "reply"),
        model_proof("scope", &view.0, &bot, &m3, "reply"),
        model_proof(
            "scope",
            &PoolOwner {
                generation: 8,
                ..view.0.clone()
            },
            &bot,
            &m2,
            "reply",
        ),
        // The roster read's receipt never stands in for a write's.
        proof("scope", &view.0, "reply"),
    ] {
        assert!(checked_model_reply(reply.clone(), "hub", &wrong.unwrap(), &view, &bot).is_none());
    }
}

#[test]
fn hub_relay_policy_enforces_exact_scopes_owner_trust_and_expected_pool_owner() {
    let read: Vec<String> = vec!["orchestration:read".into()];
    let operate: Vec<String> = vec!["orchestration:read".into(), "orchestration:operate".into()];
    let memory_write: Vec<String> = vec!["orchestration:read".into(), "memory:write".into()];
    let owner_all: Vec<String> = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES
        .iter()
        .map(|s| (*s).to_owned())
        .collect();

    let tab_remote: ClientFrame = serde_json::from_value(json!({
        "type": "bot_chat_tab",
        "reqId": "r-tab",
        "clientRequestId": "c-tab",
        "botId": "mapped",
        "action": { "op": "open" },
        "machine": { "nodeId": "hub", "name": "Hub" },
        "expectedPoolOwner": {
            "nodeId": "hub",
            "clusterId": "cluster",
            "generation": "7",
            "rosterRevision": "4"
        }
    }))
    .unwrap();
    let tab_no_owner: ClientFrame = serde_json::from_value(json!({
        "type": "bot_chat_tab",
        "reqId": "r-tab-2",
        "clientRequestId": "c-tab-2",
        "botId": "mapped",
        "action": { "op": "open" },
        "machine": { "nodeId": "hub", "name": "Hub" }
    }))
    .unwrap();
    let reset_remote: ClientFrame = serde_json::from_value(json!({
        "type": "reset_bot_memory",
        "reqId": "r-reset",
        "clientRequestId": "c-reset",
        "botId": "mapped",
        "machine": { "nodeId": "hub", "name": "Hub" },
        "expectedPoolOwner": {
            "nodeId": "hub",
            "clusterId": "cluster",
            "generation": "7",
            "rosterRevision": "4"
        }
    }))
    .unwrap();
    let reset_no_owner: ClientFrame = serde_json::from_value(json!({
        "type": "reset_bot_memory",
        "reqId": "r-reset-2",
        "clientRequestId": "c-reset-2",
        "botId": "mapped",
        "machine": { "nodeId": "hub", "name": "Hub" }
    }))
    .unwrap();
    let clear_remote: ClientFrame = serde_json::from_value(json!({
        "type": "clear_session",
        "reqId": "r-clear",
        "clientRequestId": "c-clear",
        "threadId": "thr-bot-1",
        "reason": "bot_session_reset",
        "machine": { "nodeId": "hub", "name": "Hub" }
    }))
    .unwrap();
    let clear_local: ClientFrame = serde_json::from_value(json!({
        "type": "clear_session",
        "reqId": "r-clear-local",
        "clientRequestId": "c-clear-local",
        "threadId": "thr-bot-1"
    }))
    .unwrap();

    assert!(is_hub_relay_frame(&tab_remote));
    assert!(is_hub_relay_frame(&tab_no_owner));
    assert!(is_hub_relay_frame(&reset_remote));
    assert!(is_hub_relay_frame(&reset_no_owner));
    assert!(is_hub_relay_frame(&clear_remote));
    assert!(!is_hub_relay_frame(&clear_local));

    // BotChatTab: Owner + orchestration:read + orchestration:operate + expectedPoolOwner.
    assert!(hub_relay_admitted(
        &tab_remote,
        PhoneTrustLevel::Owner,
        &operate
    ));
    assert!(!hub_relay_admitted(
        &tab_remote,
        PhoneTrustLevel::Owner,
        &read
    ));
    assert!(!hub_relay_admitted(
        &tab_remote,
        PhoneTrustLevel::Owner,
        &memory_write
    ));
    assert!(!hub_relay_admitted(
        &tab_remote,
        PhoneTrustLevel::TemporaryWeb,
        &owner_all
    ));
    assert!(!hub_relay_admitted(
        &tab_no_owner,
        PhoneTrustLevel::Owner,
        &owner_all
    ));

    // ResetBotMemory: Owner + orchestration:read + memory:write + expectedPoolOwner.
    assert!(hub_relay_admitted(
        &reset_remote,
        PhoneTrustLevel::Owner,
        &memory_write
    ));
    assert!(!hub_relay_admitted(
        &reset_remote,
        PhoneTrustLevel::Owner,
        &operate
    ));
    assert!(!hub_relay_admitted(
        &reset_remote,
        PhoneTrustLevel::Owner,
        &read
    ));
    assert!(!hub_relay_admitted(
        &reset_remote,
        PhoneTrustLevel::TemporaryWeb,
        &owner_all
    ));
    assert!(!hub_relay_admitted(
        &reset_no_owner,
        PhoneTrustLevel::Owner,
        &owner_all
    ));

    // ClearSession: Owner + orchestration:read + orchestration:operate.
    assert!(hub_relay_admitted(
        &clear_remote,
        PhoneTrustLevel::Owner,
        &operate
    ));
    assert!(!hub_relay_admitted(
        &clear_remote,
        PhoneTrustLevel::Owner,
        &read
    ));
    assert!(!hub_relay_admitted(
        &clear_remote,
        PhoneTrustLevel::Owner,
        &memory_write
    ));
    assert!(!hub_relay_admitted(
        &clear_remote,
        PhoneTrustLevel::TemporaryWeb,
        &owner_all
    ));
}

#[test]
fn is_hub_bot_thread_enforces_mapped_bot_card_and_fails_closed() {
    use goat2_contracts::{ThreadCard, ThreadId, ThreadKind};
    use goat2_mesh::remote::RemoteCards;

    struct CardHost {
        store: Arc<dyn crate::store::ThreadStore>,
        cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
        thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
        remote_cards: Option<Arc<RemoteCards>>,
    }

    #[async_trait::async_trait]
    impl WsHost for CardHost {
        fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
            tokio::sync::watch::channel(0).1
        }
        fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
            tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
        }
        fn watch_project_clones(
            &self,
        ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
            tokio::sync::watch::channel(Vec::new()).1
        }
        fn watch_projects(
            &self,
        ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
            Ok(tokio::sync::watch::channel(Vec::new()).1)
        }
        fn ui_token(&self) -> String {
            "tok".into()
        }
        fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
            self.store.clone()
        }
        fn bots(&self) -> Vec<BotProfile> {
            Vec::new()
        }
        fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
            self.cards_tx.subscribe()
        }
        fn watch_thread(
            &self,
            _id: &ThreadId,
        ) -> (
            tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
            Vec<crate::api::StreamingItem>,
        ) {
            (self.thread_tx.subscribe(), Vec::new())
        }
        fn live_streams(&self, _id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
            HashSet::new()
        }
        fn running_items(&self, _id: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
            Vec::new()
        }
        fn item_is_running(&self, _id: &ThreadId, _item: &Arc<goat2_contracts::TurnItem>) -> bool {
            false
        }
        async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
            Err(denied())
        }
        fn remote_cards(&self) -> Option<Arc<RemoteCards>> {
            self.remote_cards.clone()
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let (owner, _) = view();

    // Missing remote_cards fails closed.
    let no_cards_host = CardHost {
        store: store.clone(),
        cards_tx: cards_tx.clone(),
        thread_tx: thread_tx.clone(),
        remote_cards: None,
    };
    assert!(!is_hub_bot_thread(
        &no_cards_host,
        "hub",
        &ThreadId::new("thr-mapped-bot"),
        &owner
    ));

    let remote_cards = RemoteCards::with_default_cap();
    let mut feed = remote_cards
        .attach(MachineRef {
            node_id: "hub".into(),
            name: "Hub".into(),
        })
        .unwrap();
    const CARD_TEMPLATE: &str =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");
    let make_card = |id: &str, kind: ThreadKind, bot_id: Option<&str>| {
        let mut c: ThreadCard = serde_json::from_str(CARD_TEMPLATE).unwrap();
        c.id = ThreadId::new(id);
        c.kind = kind;
        c.bot_id = bot_id.map(BotId::from);
        c
    };
    feed.apply(|cards| {
        let mut out = Vec::new();
        for card in [
            make_card("thr-mapped-bot", ThreadKind::Bot, Some("mapped")),
            make_card("thr-unmapped-bot", ThreadKind::Bot, Some("unmapped")),
            make_card("thr-user", ThreadKind::User, None),
            make_card("thr-bot-no-id", ThreadKind::Bot, None),
        ] {
            out.extend(cards.changed(card));
        }
        (out, ())
    });

    let host = CardHost {
        store,
        cards_tx,
        thread_tx,
        remote_cards: Some(remote_cards),
    };
    assert!(is_hub_bot_thread(
        &host,
        "hub",
        &ThreadId::new("thr-mapped-bot"),
        &owner
    ));
    assert!(!is_hub_bot_thread(
        &host,
        "hub",
        &ThreadId::new("thr-unmapped-bot"),
        &owner
    ));
    assert!(!is_hub_bot_thread(
        &host,
        "hub",
        &ThreadId::new("thr-user"),
        &owner
    ));
    assert!(!is_hub_bot_thread(
        &host,
        "hub",
        &ThreadId::new("thr-bot-no-id"),
        &owner
    ));
    assert!(!is_hub_bot_thread(
        &host,
        "other-peer",
        &ThreadId::new("thr-mapped-bot"),
        &owner
    ));
    assert!(!is_hub_bot_thread(
        &host,
        "hub",
        &ThreadId::new("thr-missing"),
        &owner
    ));
}
