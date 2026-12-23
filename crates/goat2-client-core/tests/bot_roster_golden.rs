//! Replays the shared roster layouts and rooms (`tests/fixtures/bot-roster.json`). The same file runs through
//! `packages/goat2-client/src/botRoster.ts` and `botRooms.ts` in `packages/goat2-client/src/botRosterGolden.test.ts`.

use goat2_client_core::domains::bot_session::{layout_bot_roster, project_bot_rooms};
use goat2_client_core::mobile_ui_contracts::resolve_bot_color;
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;

fn layout(input: &Value) -> Value {
    json!(layout_bot_roster(
        &serde_json::from_value(input.clone()).expect("layout input")
    ))
}

/// Rust also resolves each face's color. It must be the color of the stored face, and is left out of the comparison.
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
fn rust_lays_out_bots_and_rooms_as_the_typescript_client_does() {
    golden::replay(
        include_str!("fixtures/bot-roster.json"),
        &[("layout", layout), ("rooms", rooms)],
    );
}
