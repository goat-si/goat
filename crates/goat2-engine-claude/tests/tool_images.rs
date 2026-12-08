//! Claude tool rows show the images a tool result block carries (lane ENG-MEDIA): Claude Code keeps
//! a Read image's bytes as `{"type": "image", "file": {"base64"}}` in `tool_use_result`, which no client
//! reads, and an MCP tool with structured output keeps that object while its image sits in the
//! result block. Shapes from Claude Code 2.1.281 transcripts; run against the fake Claude.

mod support;

use goat2_contracts::{RuntimeMode, TurnItemBody};
use goat2_engine_api::{EngineEvent, EngineInput, TurnStartResult};
use serde_json::Value;
use support::*;

const MODEL: &str = "claude-sonnet-5-5";
const PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGOQk7sDRAwQCgAbtgRhi9/FKQAAAABJRU5ErkJggg==";

fn images_of(output: &Value) -> Vec<Value> {
    let blocks = match output {
        Value::Array(blocks) => blocks.clone(),
        Value::Object(map) => map
            .get("content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    blocks
        .into_iter()
        .filter(|b| b["type"] == "image")
        .collect()
}

/// The image's base64, in either block shape the host reads.
fn data_of(image: &Value) -> &str {
    image["data"]
        .as_str()
        .or_else(|| image["source"]["data"].as_str())
        .unwrap_or_default()
}

#[tokio::test]
async fn read_and_mcp_rows_show_the_result_block_image() {
    let run = Run::new("wire/tool_result_images.ndjson");
    let mut handle = run.start(MODEL, RuntimeMode::FullAccess, None).await;
    let input = vec![EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: goat2_contracts::InputId::from("input-1"),
        text: "Look at the pictures.".into(),
        attachments: Vec::new(),
    }];
    let started = handle
        .session
        .start_turn(input, &settings(MODEL, RuntimeMode::FullAccess))
        .await;
    assert!(
        matches!(started, TurnStartResult::Accepted { .. }),
        "{started:?}"
    );
    let events = until_finished(&mut handle).await;
    let rows: Vec<(String, Value)> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::ItemCompleted { item, .. } => match &item.body {
                TurnItemBody::DynamicTool {
                    tool_name, output, ..
                } => Some((
                    tool_name.clone().unwrap_or_default(),
                    output.clone().unwrap_or(Value::Null),
                )),
                _ => None,
            },
            _ => None,
        })
        .collect();
    let row = |name: &str| {
        rows.iter()
            .find(|(n, _)| n == name)
            .map(|(_, output)| output.clone())
            .unwrap_or_else(|| panic!("{name} in {rows:#?}"))
    };

    // Read: the image block replaces the bytes kept in the structured result; the rest stays.
    let read = row("Read");
    let images = images_of(&read);
    assert_eq!(images.len(), 1, "{read:#}");
    assert_eq!(images[0]["mimeType"], "image/png");
    assert_eq!(data_of(&images[0]), PNG_B64);
    assert_eq!(
        read["structuredContent"]["file"]["dimensions"]["originalWidth"], 2,
        "{read:#}"
    );
    assert!(
        read["structuredContent"]["file"].get("base64").is_none(),
        "the bytes travel once: {read:#}"
    );

    // MCP with structured output: the structured object stays, the image joins it.
    let snap = row("mcp__snap__snap");
    let images = images_of(&snap);
    assert_eq!(images.len(), 1, "{snap:#}");
    assert_eq!(data_of(&images[0]), PNG_B64);
    assert_eq!(
        snap["structuredContent"]["label"], "snapshot taken",
        "{snap:#}"
    );

    // MCP whose stored output already holds the image: unchanged, one image.
    let shot = row("mcp__snap__shot");
    let images = images_of(&shot);
    assert_eq!(images.len(), 1, "{shot:#}");
    assert_eq!(data_of(&images[0]), PNG_B64);
    assert_eq!(shot[1]["text"], "Screenshot size: 2x2", "{shot:#}");

    // A screen cell keeps its own output rules: its screenshot is not attached (review R1).
    let screen = row("mcp__goat__goat_screen_run");
    assert!(images_of(&screen).is_empty(), "{screen:#}");

    handle.session.shutdown().await;
    run.assert_replayed(1);
}
