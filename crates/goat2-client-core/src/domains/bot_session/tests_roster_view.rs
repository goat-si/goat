//! The Bots tab as a phone reads it from the store: badges, colors, keys, pins and shared rooms.

use serde_json::{Value, json};

use super::*;

const NOW: i64 = 1_800_000_000_000;

fn host(store: &mut BotSessionStore, id: &str, is_online: bool) {
    store.set_host_connection_state(HostRosterConnectionState {
        environment_id: id.to_owned(),
        machine_label: id.to_uppercase(),
        is_online,
        auth_expired: false,
        can_operate: true,
        can_manage_routines: true,
        is_remote_hub: false,
        pool_owner_node_id: None,
    });
}

fn ingest(store: &mut BotSessionStore, id: &str, frame: &Value) {
    store
        .ingest_host_frame_json(id, &frame.to_string(), NOW)
        .expect("frame");
}

fn bot(store: &mut BotSessionStore, env: &str, id: &str, role: &str, color: &str) {
    let frame = json!({ "type": "bot_changed", "bot": {
        "botId": id, "name": id, "role": role, "sessionThreadId": format!("{id}-main"),
        "face": { "shape": "cat", "color": color, "goat": false },
        "chatTabs": [
            { "id": "t1", "threadId": format!("{id}-tab"), "title": "Tab" },
            { "id": "t2", "threadId": format!("{id}-old"), "title": "Old", "closedAt": "2026-12-01T00:00:00Z" },
        ],
    } });
    ingest(store, env, &frame);
}

fn card(store: &mut BotSessionStore, env: &str, id: &str, fields: Value) {
    let mut card = json!({ "id": id, "status": "idle" });
    card.as_object_mut()
        .expect("card")
        .extend(fields.as_object().expect("fields").clone());
    ingest(store, env, &json!({ "type": "card_changed", "card": card }));
}

/// The machine "mac" with its main bot and two members.
fn mac() -> BotSessionStore {
    let mut store = BotSessionStore::new();
    host(&mut store, "mac", true);
    bot(&mut store, "mac", "goat", "main", "zinc");
    bot(&mut store, "mac", "ada", "member", "wheat");
    bot(&mut store, "mac", "bo", "member", "#12ab34");
    store
}

fn entry<'a>(roster: &'a BotRosterSnapshot, key: &str) -> &'a BotRosterEntryProjection {
    roster
        .entries
        .iter()
        .find(|entry| entry.key == key)
        .unwrap_or_else(|| panic!("{key} is in the roster"))
}

#[test]
fn a_bot_id_on_two_machines_is_keyed_by_machine() {
    let mut store = mac();
    host(&mut store, "pc", true);
    host(&mut store, "nas", false);
    bot(&mut store, "pc", "goat", "main", "dusk");
    let all = store.project_roster("__all__", NOW);
    let keys: Vec<&str> = all.entries.iter().map(|entry| entry.key.as_str()).collect();
    assert_eq!(keys, ["mac::goat", "pc::goat", "ada", "bo"]);
    assert_eq!(
        all.machines,
        BotMachineSummary {
            online: 2,
            total: 3
        }
    );
    let one = store.project_roster("pc", NOW);
    assert_eq!(one.entries[0].key, "goat");
    assert_eq!(
        one.machines,
        BotMachineSummary {
            online: 1,
            total: 1
        }
    );
}

/// The roster the owner reported: the bot that replied last was the lowest one.
fn reported() -> BotSessionStore {
    let mut store = BotSessionStore::new();
    host(&mut store, "mac", true);
    bot(&mut store, "mac", "goat", "main", "zinc");
    for (id, at) in [
        ("a-new-bot", "2026-12-16T09:00:00Z"),
        ("b-new-bot-2", "2026-12-14T09:00:00Z"),
        ("c-shuffle", "2026-12-23T09:00:00Z"),
        ("d-irene", "2026-12-24T13:34:00Z"),
    ] {
        bot(&mut store, "mac", id, "member", "zinc");
        card(
            &mut store,
            "mac",
            &format!("{id}-main"),
            json!({ "lastActivityAt": at, "updatedAt": "2026-12-24T12:00:00Z" }),
        );
    }
    store
}

fn unpinned(store: &BotSessionStore, style: BotRosterStyle) -> String {
    let request = BotRosterViewRequest {
        style,
        pinned_keys: Some(vec!["goat".into()]),
        ..BotRosterViewRequest::default()
    };
    let view = store.project_roster_view(&request, NOW);
    assert_eq!(view.sections.pinned_keys, ["goat"]);
    view.sections.unpinned_keys.join(" ")
}

#[test]
fn a_roster_saved_by_an_older_version_loads_without_times() {
    let saved: CachedHotShellBot =
        serde_json::from_value(json!({ "id": "ada", "environmentId": "mac", "name": "Ada" }))
            .expect("saved bot");
    assert_eq!(saved.last_activity_at_ms, None);
}

#[test]
fn a_saved_roster_keeps_its_order_while_the_machine_is_away() {
    let mut store = reported();
    ingest(&mut store, "mac", &json!({ "type": "cards_caught_up" }));
    host(&mut store, "mac", false);
    assert_eq!(
        unpinned(&store, BotRosterStyle::Phone),
        "d-irene c-shuffle a-new-bot b-new-bot-2"
    );
}

#[test]
fn silent_bot_card_does_not_displace_an_earlier_answer_or_create_unread() {
    let mut store = mac();
    card(
        &mut store,
        "mac",
        "ada-main",
        json!({
            "createdAtMs":1, "lastActivityAtMs":10, "latestAnswerExcerpt":"Earlier"
        }),
    );
    card(
        &mut store,
        "mac",
        "ada-main",
        json!({
            "createdAtMs":1, "lastActivityAtMs":20, "lastMessagePreview":"**HEARTBEAT_OK**", "unread":true
        }),
    );
    let roster = store.project_roster("mac", NOW);
    let row = entry(&roster, "ada");
    assert_eq!(row.latest_answer.as_deref(), Some("Earlier"));
    assert_eq!(row.last_activity_at_ms, Some(10));
    assert_eq!(row.unread_count, 0);
    card(
        &mut store,
        "mac",
        "ada-main",
        json!({
            "createdAtMs":2, "latestAnswerExcerpt":"NO_REPLY", "openAsks":2
        }),
    );
    let roster = store.project_roster("mac", NOW);
    let row = entry(&roster, "ada");
    assert!(row.latest_answer.is_none());
    assert_eq!(row.unread_count, 2);
}
