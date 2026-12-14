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
