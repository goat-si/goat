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
fn named_and_hex_colors_reach_the_roster_as_rrggbb() {
    let roster = mac().project_roster("", NOW);
    let hex = |key| entry(&roster, key).color.hex.clone();
    assert_eq!(
        (hex("goat"), hex("ada"), hex("bo")),
        ("#18181B".into(), "#D6A23F".into(), "#12AB34".into())
    );
    assert!(entry(&roster, "goat").color.neutral);
}

#[test]
fn unread_and_activity_cover_the_session_and_open_tabs() {
    let mut store = mac();
    card(&mut store, "mac", "ada-main", json!({ "unread": true }));
    card(
        &mut store,
        "mac",
        "ada-tab",
        json!({ "openAsks": 3, "unread": true, "activeRunId": "r1", "activeRunStartedAtMs": 70 }),
    );
    card(
        &mut store,
        "mac",
        "ada-old",
        json!({ "unread": true, "activeRunId": "r2" }),
    );
    card(
        &mut store,
        "mac",
        "bo-main",
        json!({ "unread": true, "archivedAt": "2026-12-01T00:00:00Z", "status": "needs_you" }),
    );
    card(
        &mut store,
        "mac",
        "goat-tab",
        json!({ "status": "needs_you" }),
    );
    let roster = store.project_roster("mac", NOW);
    let shown = |key| {
        let entry = entry(&roster, key);
        (entry.activity, entry.unread_count, entry.session_archived)
    };
    assert_eq!(shown("ada"), (BotActivity::Working, 4, false));
    assert_eq!(entry(&roster, "ada").started_at_ms, Some(70));
    assert_eq!(shown("bo"), (BotActivity::Idle, 0, true));
    assert_eq!(shown("goat"), (BotActivity::NeedsYou, 0, false));
}

#[test]
fn the_view_counts_badges_without_hidden_bots_or_the_chat_on_screen() {
    let mut store = mac();
    card(&mut store, "mac", "goat-main", json!({ "unread": true }));
    card(&mut store, "mac", "ada-tab", json!({ "openAsks": 2 }));
    card(
        &mut store,
        "mac",
        "bo-main",
        json!({ "unread": true, "status": "needs_you" }),
    );
    let mut request = BotRosterViewRequest::default();
    let badges = |store: &BotSessionStore, request: &BotRosterViewRequest| {
        let view = store.project_roster_view(request, NOW);
        (
            view.unread_count,
            view.needs_you_count,
            view.has_working_bot,
        )
    };
    assert_eq!(badges(&store, &request), (4, 1, false));
    request.on_screen = Some(BotOnScreenThread {
        environment_id: "mac".to_owned(),
        thread_id: "mac::ada-main".to_owned(),
    });
    assert_eq!(
        badges(&store, &request),
        (4, 1, false),
        "nothing is unread in Ada's main chat"
    );
    card(&mut store, "mac", "ada-main", json!({ "unread": true }));
    assert_eq!(
        badges(&store, &request),
        (4, 1, false),
        "her open tab still counts"
    );
    request.hidden_keys = vec!["bo".to_owned(), "goat".to_owned()];
    assert_eq!(
        badges(&store, &request),
        (3, 0, false),
        "the main bot cannot be hidden"
    );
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

#[test]
fn cached_bots_of_an_offline_machine_keep_their_color() {
    let mut store = mac();
    ingest(&mut store, "mac", &json!({ "type": "cards_caught_up" }));
    host(&mut store, "mac", false);
    let roster = store.project_roster("mac", NOW);
    let ada = entry(&roster, "ada");
    assert_eq!(
        (ada.activity, ada.color.hex.as_str()),
        (BotActivity::Offline, "#D6A23F")
    );
    assert_eq!(
        roster.machines,
        BotMachineSummary {
            online: 0,
            total: 1
        }
    );
}

#[test]
fn pin_changes_start_from_the_defaults_and_stop_at_six() {
    let mut store = mac();
    for id in ["b3", "b4", "b5", "b6", "b7"] {
        bot(&mut store, "mac", id, "member", "moss");
    }
    let mut request = BotRosterViewRequest::default();
    let mut change = |key: &str, pinned: bool| {
        let change = store.change_roster_pin(&request, key, pinned, NOW);
        if change.changed {
            request.pinned_keys = Some(change.pinned_keys.clone());
        }
        (change.changed, change.pinned_keys.join(" "))
    };
    assert_eq!(
        change("goat", false),
        (false, String::new()),
        "the main bot stays"
    );
    assert_eq!(change("ghost", true), (false, String::new()));
    assert_eq!(change("b4", true), (true, "goat ada b3 b4".into()));
    assert_eq!(change("b4", true), (false, "goat ada b3 b4".into()));
    assert_eq!(change("ada", false), (true, "goat b3 b4".into()));
    for key in ["b5", "b6", "b7"] {
        assert!(change(key, true).0);
    }
    assert_eq!(change("bo", true), (false, "goat b3 b4 b5 b6 b7".into()));

    request.hidden_keys = vec!["b3".to_owned(), "b4".to_owned()];
    let change = store.change_roster_pin(&request, "bo", true, NOW);
    assert_eq!(
        change.pinned_keys.join(" "),
        "goat b4 b5 b6 b7 bo",
        "a hidden bot gives its place up"
    );
}

#[test]
fn a_queued_chat_is_working_unless_its_workspace_failed() {
    let mut store = mac();
    for (id, preparation) in [("ada-main", "ready"), ("bo-main", "failed")] {
        let fields = json!({ "status": "queued", "workspace": { "preparation": preparation } });
        card(&mut store, "mac", id, fields);
    }
    let roster = store.project_roster("mac", NOW);
    assert_eq!(entry(&roster, "ada").activity, BotActivity::Working);
    assert_eq!(entry(&roster, "bo").activity, BotActivity::Idle);
}

#[test]
fn a_repeated_tab_is_counted_once() {
    let mut store = mac();
    let tab = json!({ "id": "t1", "threadId": "ada-tab", "title": "Tab" });
    let frame = json!({ "type": "bot_changed", "bot": {
        "botId": "ada", "name": "ada", "role": "member", "sessionThreadId": "ada-main", "chatTabs": [tab, tab],
    } });
    ingest(&mut store, "mac", &frame);
    card(&mut store, "mac", "ada-tab", json!({ "openAsks": 2 }));
    let roster = store.project_roster("mac", NOW);
    assert_eq!(entry(&roster, "ada").unread_count, 2);
}

#[test]
fn rooms_join_board_members_to_the_bots_of_the_store() {
    let mut store = mac();
    host(&mut store, "pc", false);
    card(
        &mut store,
        "mac",
        "worker",
        json!({ "botId": "bo", "activeRunId": "r1", "unread": true }),
    );
    let member = |thread: &str, origin: &str, seq: i64| {
        serde_json::from_value::<BotRoomMember>(json!({
            "memberId": "bmb_1", "threadKey": thread, "origin": origin, "membershipGeneration": 1,
            "joinedAtSeq": seq, "active": true, "lastReadSeq": 0, "trustPartition": "personal",
        }))
        .expect("a wire membership")
    };
    let board = BotRoomBoard {
        environment_id: "mac".to_owned(),
        board_id: "brd_1".to_owned(),
        owner_thread_id: Some("mac::ada-old".to_owned()),
        members: vec![
            member("worker", "implicit_child", 2),
            member("mac::ada-old", "owner", 1),
        ],
        ..BotRoomBoard::default()
    };
    let request = BotRoomsRequest {
        boards: vec![board],
        ..BotRoomsRequest::default()
    };
    let rooms = store.list_bot_rooms(&request, NOW).rooms;
    assert_eq!(rooms.len(), 1);
    let room = &rooms[0];
    assert_eq!(
        (room.title.as_str(), room.unread_count, room.activity),
        ("ada, bo", 1, BotActivity::Working)
    );
    assert_eq!(room.owner_thread_id.as_deref(), Some("ada-old"));
    let colors: Vec<&str> = room
        .faces
        .iter()
        .map(|face| face.color.hex.as_str())
        .collect();
    assert_eq!(colors, ["#D6A23F", "#12AB34"]);
    assert_eq!(
        room.machines,
        BotMachineSummary {
            online: 1,
            total: 1
        }
    );

    let elsewhere = BotRoomsRequest {
        scope_key: "pc".to_owned(),
        ..request
    };
    assert_eq!(store.list_bot_rooms(&elsewhere, NOW).rooms, []);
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
fn unpinned_bots_are_listed_newest_first_and_a_reply_moves_its_bot_to_the_top() {
    for style in [BotRosterStyle::Phone, BotRosterStyle::Desktop] {
        let mut store = reported();
        assert_eq!(
            unpinned(&store, style),
            "d-irene c-shuffle a-new-bot b-new-bot-2"
        );
        card(
            &mut store,
            "mac",
            "b-new-bot-2-main",
            json!({ "lastActivityAt": "2026-12-24T13:40:00Z" }),
        );
        assert_eq!(
            unpinned(&store, style),
            "b-new-bot-2 d-irene c-shuffle a-new-bot"
        );
    }
}

#[test]
fn only_messages_and_runs_of_open_chats_move_a_bot() {
    let mut store = reported();
    let before = unpinned(&store, BotRosterStyle::Phone);
    // A rename moves updatedAt alone. Closed tabs and archived chats do not count.
    card(
        &mut store,
        "mac",
        "b-new-bot-2-main",
        json!({ "title": "Renamed", "lastActivityAt": "2026-12-14T09:00:00Z", "updatedAt": "2026-12-24T14:00:00Z" }),
    );
    card(
        &mut store,
        "mac",
        "b-new-bot-2-old",
        json!({ "lastActivityAt": "2026-12-24T14:00:00Z" }),
    );
    let tab = |fields: Value| {
        let mut tab = json!({ "lastActivityAt": "2026-12-24T14:00:00Z" });
        tab.as_object_mut()
            .expect("tab")
            .extend(fields.as_object().expect("fields").clone());
        tab
    };
    card(
        &mut store,
        "mac",
        "b-new-bot-2-tab",
        tab(json!({ "archivedAt": "2026-12-24T14:00:01Z" })),
    );
    assert_eq!(unpinned(&store, BotRosterStyle::Phone), before);
    card(&mut store, "mac", "b-new-bot-2-tab", tab(json!({})));
    assert_eq!(
        unpinned(&store, BotRosterStyle::Phone),
        "b-new-bot-2 d-irene c-shuffle a-new-bot"
    );
    // A card of an older host has updatedAt alone.
    card(
        &mut store,
        "mac",
        "a-new-bot-main",
        json!({ "updatedAt": "2026-12-24T15:00:00Z" }),
    );
    assert_eq!(
        unpinned(&store, BotRosterStyle::Phone),
        "a-new-bot b-new-bot-2 d-irene c-shuffle"
    );
}

#[test]
fn a_bot_nobody_wrote_to_is_listed_by_when_it_was_made() {
    let mut store = reported();
    // A new model moves updatedAt of a chat that was never used. An empty tab is no message.
    let created = |at: &str| json!({ "createdAt": at, "updatedAt": "2026-12-24T15:00:00Z" });
    card(
        &mut store,
        "mac",
        "b-new-bot-2-main",
        created("2026-12-20T09:00:00Z"),
    );
    card(
        &mut store,
        "mac",
        "b-new-bot-2-tab",
        created("2026-12-24T14:00:00Z"),
    );
    assert_eq!(
        unpinned(&store, BotRosterStyle::Phone),
        "d-irene c-shuffle b-new-bot-2 a-new-bot"
    );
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
