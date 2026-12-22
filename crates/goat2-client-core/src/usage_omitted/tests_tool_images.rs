//! The one image list of a work item (`tool_images`).

use serde_json::{Value, json};

use super::tool_images::{
    ToolOutputImage, ToolOutputImageSource as Source, ToolOutputImageState as State,
};
use super::{
    HydratedTurnItemDetail, HydratedTurnItemStatus, ParsedTurnItemSummary,
    parse_get_turn_item_response_json, parse_turn_item_summary_json,
};

const PNG: &str = "iVBORw0KGgo=";

fn summary(item: &Value) -> ParsedTurnItemSummary {
    parse_turn_item_summary_json(&item.to_string()).expect("summary")
}

fn hydrate(item: &Value) -> HydratedTurnItemDetail {
    parse_get_turn_item_response_json(&json!({ "turnItem": item }).to_string(), None)
        .expect("hydrate")
}

fn tool(name: &str, fields: Value) -> Value {
    let mut item =
        json!({ "type": "dynamic_tool", "id": "i", "status": "completed", "toolName": name });
    item.as_object_mut()
        .expect("object")
        .extend(fields.as_object().expect("fields").clone());
    item
}

/// Source, state and whatever names the image.
fn facts(images: &[ToolOutputImage]) -> Vec<(Source, State, &str)> {
    images
        .iter()
        .map(|image| {
            let name = match image.source {
                Source::Attachment => image.attachment_id.as_deref(),
                Source::InlineBase64 => image.base64_data.as_deref(),
                Source::ViewedFile => image.viewed_image_path.as_deref(),
            };
            (image.source, image.state, name.expect("named"))
        })
        .collect()
}

#[test]
fn every_source_lands_in_one_ordered_list_in_both_parsers() {
    let item = tool(
        "browser.screenshot",
        json!({ "output": { "content": [
            { "type": "image", "mimeType": "image/png", "attachmentId": "timg_1", "sizeBytes": 9 },
            { "type": "text", "text": "captured" },
            { "type": "image_omitted", "mimeType": "image/png",
              "reason": "viewed_image_path_present", "viewedImagePath": "shots/page.webp" },
            { "type": "image", "source": { "type": "base64", "media_type": "image/jpeg", "data": PNG } },
            { "type": "inputImage", "imageUrl": format!("data:image/png;base64,{PNG}") },
            { "type": "image", "mimeType": "image/png", "attachmentId": "timg_1" },
            { "type": "image_omitted", "mimeType": "image/png", "viewedImagePath": "shots/page.webp" },
        ] } }),
    );
    let expected = vec![
        (Source::Attachment, State::Loadable, "timg_1"),
        (Source::ViewedFile, State::Loadable, "shots/page.webp"),
        (Source::InlineBase64, State::Loadable, PNG),
        (Source::InlineBase64, State::Loadable, PNG),
    ];
    let (line, full) = (summary(&item), hydrate(&item));
    assert_eq!(facts(&line.output_images), expected);
    assert_eq!(line.output_images, full.images);
    let numbers: Vec<u32> = full.images.iter().map(|image| image.index).collect();
    assert_eq!(numbers, [0, 1, 2, 3]);
    let mimes: Vec<&str> = full.images.iter().map(|i| i.mime_type.as_str()).collect();
    assert_eq!(
        mimes,
        ["image/png", "image/webp", "image/jpeg", "image/png"]
    );
    assert_eq!(line.output_text.as_deref(), Some("captured"));
    assert_eq!(full.output_text.as_deref(), Some("captured"));
}

#[test]
fn an_agent_viewed_image_is_shown_instead_of_its_json() {
    let item = tool(
        "view_image",
        json!({ "toolSummary": "/repo/shots/a.png", "output": [
            { "type": "image_omitted", "mimeType": "image/png",
              "reason": "viewed_image_path_present", "viewedImagePath": "/repo/shots/a.png" },
        ] }),
    );
    let full = hydrate(&item);
    assert_eq!(full.status, HydratedTurnItemStatus::Loaded);
    assert_eq!(full.output_text, None);
    assert_eq!(
        facts(&full.images),
        [(Source::ViewedFile, State::Loadable, "/repo/shots/a.png")]
    );
    // The path beside the blocks is not a reason to print the whole output as JSON either.
    let item = tool(
        "read",
        json!({ "output": { "viewedImagePath": "/repo/a.png", "content": [
            { "type": "text", "text": "Viewed image file successfully." },
        ] } }),
    );
    let line = summary(&item);
    assert_eq!(
        line.output_text.as_deref(),
        Some("Viewed image file successfully.")
    );
    assert_eq!(
        facts(&line.output_images),
        [(Source::ViewedFile, State::Loadable, "/repo/a.png")]
    );
}

#[test]
fn a_viewed_file_is_pending_until_the_tool_ran_and_its_output_was_fetched() {
    let running = tool(
        "read_file",
        json!({ "status": "running", "input": { "file_path": "out/b.JPG" } }),
    );
    assert_eq!(
        facts(&summary(&running).output_images),
        [(Source::ViewedFile, State::PendingTool, "out/b.JPG")]
    );

    let line = tool(
        "view_image",
        json!({ "input": null, "toolSummary": "/tmp/a.png", "outputOmitted": true }),
    );
    let parsed = summary(&line);
    assert!(parsed.needs_lazy_fetch);
    assert_eq!(
        facts(&parsed.output_images),
        [(Source::ViewedFile, State::PendingFetch, "/tmp/a.png")]
    );

    // The host kept the bytes: only the attachment is listed, although the call names a path.
    let kept = tool(
        "view_image",
        json!({ "toolSummary": "/tmp/a.png", "output": [
            { "type": "image", "mimeType": "image/png", "attachmentId": "timg_a" },
        ] }),
    );
    assert_eq!(
        facts(&hydrate(&kept).images),
        [(Source::Attachment, State::Loadable, "timg_a")]
    );
    // A reply without the output is the last word, so nothing waits for another fetch.
    assert_eq!(
        facts(&hydrate(&line).images),
        [(Source::ViewedFile, State::Loadable, "/tmp/a.png")]
    );
}

#[test]
fn calls_that_showed_no_image_list_none() {
    let read = |fields: Value| tool("mcp__fs__read_file", fields);
    let path = json!({ "path": "a.png" });
    for (why, item) in [
        ("failed", read(json!({ "status": "failed", "input": path }))),
        (
            "interrupted",
            read(json!({ "status": "interrupted", "input": path })),
        ),
        (
            "error result",
            read(json!({ "isError": true, "input": path })),
        ),
        (
            "error in outputMeta",
            read(json!({ "outputMeta": { "isError": true }, "input": path })),
        ),
        (
            "no image file",
            read(json!({ "input": { "path": "src/main.rs" } })),
        ),
        ("svg", read(json!({ "input": { "path": "logo.svg" } }))),
        (
            "extension only",
            read(json!({ "input": { "path": ".png" } })),
        ),
        (
            "control character",
            read(json!({ "input": { "path": "a\nb.png" } })),
        ),
        (
            "cut summary",
            tool("view_image", json!({ "toolSummary": "/tmp/very/long…" })),
        ),
        ("not a read", tool("write_file", json!({ "input": path }))),
        (
            "nothing kept",
            tool(
                "shot",
                json!({ "output": [
                { "type": "image_omitted", "mimeType": "image/png", "reason": "not_kept" },
            ] }),
            ),
        ),
    ] {
        assert_eq!(summary(&item).output_images, [], "{why}");
        assert_eq!(hydrate(&item).images, [], "{why}");
    }
}

#[test]
fn many_viewed_files_are_all_listed_up_to_the_bound() {
    let blocks = |count: usize| -> Vec<Value> {
        (0..count)
            .map(|i| json!({ "type": "image_omitted", "viewedImagePath": format!("p/{i}.png") }))
            .collect()
    };
    let listed = |count| {
        hydrate(&tool("shots", json!({ "output": blocks(count) })))
            .images
            .len()
    };
    assert_eq!(listed(20), 20);
    assert_eq!(listed(40), 32);
}
