//! Replays the shared bot colors (`tests/fixtures/bot-colors.json`). The same file runs through
//! `packages/bot-face/src/engine/colors.ts` in `packages/bot-face/src/engine/colorsGolden.test.ts`.

use goat2_client_core::mobile_ui_contracts::{BOT_PALETTE, derive_bot_face, resolve_bot_color};
use serde_json::{Value, json};

#[path = "support/golden.rs"]
mod golden;

fn palette(_: &Value) -> Value {
    BOT_PALETTE
        .iter()
        .map(|color| json!({ "id": color.id, "label": color.label, "hex": color.hex }))
        .collect()
}

fn resolve(input: &Value) -> Value {
    let color = resolve_bot_color(golden::text(input, "color"));
    json!({ "paletteId": color.palette_id, "hex": color.hex, "neutral": color.neutral, "source": color.source })
}

fn derived_face(input: &Value) -> Value {
    let face = derive_bot_face(golden::text(input, "botId"));
    json!({ "shape": face.shape, "color": face.palette_id })
}

#[test]
fn rust_reads_bot_colors_as_the_web_does() {
    golden::replay(
        include_str!("fixtures/bot-colors.json"),
        &[
            ("palette", palette),
            ("resolve", resolve),
            ("derivedFace", derived_face),
        ],
    );
}
