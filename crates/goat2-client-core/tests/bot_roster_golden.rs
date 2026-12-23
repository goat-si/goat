//! Replays the desktop roster shared with the web (`tests/fixtures/bot-roster.json`, also run through
//! `packages/goat2-client/src/botRoster.ts` in `packages/goat2-client/src/botRosterGolden.test.ts`), and the phone roster
//! and shared rooms (`tests/fixtures/bot-roster-native.json`), which only the native apps show.

use goat2_client_core::domains::bot_session::{
    BotRosterLayoutInput, BotRosterStyle, layout_bot_roster, project_bot_rooms,
};
use goat2_client_core::mobile_ui_contracts::resolve_bot_color;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;

fn layout_input(input: &Value, style: BotRosterStyle) -> BotRosterLayoutInput {
    let input = serde_json::from_value(input.clone()).expect("layout input");
    BotRosterLayoutInput { style, ..input }
}

fn desktop(input: &Value) -> Value {
    let sections = layout_bot_roster(&layout_input(input, BotRosterStyle::Desktop));
    json!({
        "pinnedKeys": sections.pinned_keys,
        "foldedPinnedCount": sections.folded_pinned_count,
        "unpinnedKeys": sections.unpinned_keys,
    })
}

fn phone(input: &Value) -> Value {
    json!(layout_bot_roster(&layout_input(
        input,
        BotRosterStyle::Phone
    )))
}

/// Each face's color must be the resolved color of the stored face. The fixture leaves it out.
fn rooms(input: &Value) -> Value {
    let rooms = project_bot_rooms(&serde_json::from_value(input.clone()).expect("rooms input"));
    let mut answer = json!(rooms);
    for room in answer.as_array_mut().expect("rooms") {
        for face in room["faces"].as_array_mut().expect("faces") {
            let stored = face["face"]["color"].as_str().unwrap_or_default();
            assert_eq!(face["color"], json!(resolve_bot_color(stored)));
            face.as_object_mut().expect("face").remove("color");
        }
    }
    answer
}

#[test]
fn rust_lays_the_desktop_roster_out_as_the_web_does() {
    golden::replay(
        include_str!("fixtures/bot-roster.json"),
        &[("desktop", desktop)],
    );
}

#[test]
fn phone_rosters_and_rooms_answer_the_checked_cases() {
    golden::replay(
        include_str!("fixtures/bot-roster-native.json"),
        &[("phone", phone), ("rooms", rooms)],
    );
}
