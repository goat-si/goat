//! Tool output kept in the item's blob (owner 2026-12-01: 262/262 omitted outputs in Jun's Dev
//! showed "Output isn't available any more"). The fake engine cannot re-read items (read_item
//! unset = Unsupported, as every engine but Codex), so these reads come from the blob alone.

use super::*;
use goat2_contracts::{EngineItemLocator, ItemId, TurnItemBody};
use goat2_host::engine::{EngineEvent, fake::assistant_item};

const KNOWN: &str = "mcp-known-value-7f3a91";

fn tool_items(id: &ThreadId, turn: &str) -> Vec<goat2_contracts::TurnItem> {
    let mut command = assistant_item(id, &ItemId::new("cmd-1"), turn, "x");
    command.body = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "make",
        "output": format!("built\nAuthorization: Bearer abc.def.ghi\nheader={KNOWN}\n")
    }))
    .unwrap();
    let mut dynamic = assistant_item(id, &ItemId::new("dyn-1"), turn, "x");
    dynamic.body = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "linear.search", "input": {"q": "bug"},
        "output": {"result": format!("ok {KNOWN}"), "password": "hunter2", "items": [1, 2]}
    }))
    .unwrap();
    vec![command, dynamic]
}

/// Emit both tool items on the thread's running turn, each with an engine locator the engine
/// cannot read, and wait until they are stored.
async fn emit_tools(t: &T, id: &ThreadId) {
    let turn = t.fake.active_turn(id).unwrap();
    for item in tool_items(id, &turn) {
        let native = item.id.to_string();
        assert!(t.fake.emit(
            id,
            EngineEvent::ItemCompleted {
                turn_id: turn.clone(),
                item: Box::new(item),
                locator: Some(EngineItemLocator {
                    turn_id: turn.clone(),
                    item_id: native,
                }),
            },
        ));
    }
    eventually("tool items stored", || count(t, id, "item.completed") >= 2).await;
}

async fn read(t: &T, id: &ThreadId, item: &str, key: &str) -> goat2_contracts::TurnItem {
    t.host
        .command(ClientFrame::GetTurnItem {
            machine: None,
            req_id: format!("r-{key}"),
            client_request_id: key.into(),
            thread_id: id.clone(),
            item_id: item.into(),
            run_id: None,
        })
        .await
        .unwrap_or_else(|e| panic!("{item}: {e:?}"))
        .turn_item
        .map(|item| *item)
        .unwrap()
}

/// Both outputs read back, redacted (the shared ruleset and the live MCP value), with no engine.
async fn assert_kept(t: &T, id: &ThreadId, key: &str) {
    let command = read(t, id, "cmd-1", &format!("{key}-cmd")).await;
    assert!(
        matches!(&command.body,
            TurnItemBody::CommandExecution { output: Some(o), output_omitted: None, .. }
                if o == "built\nAuthorization: [REDACTED]\nheader=[REDACTED]\n"),
        "{:?}",
        command.body
    );
    let dynamic = read(t, id, "dyn-1", &format!("{key}-dyn")).await;
    let TurnItemBody::DynamicTool {
        output: Some(output),
        output_omitted: None,
        input,
        ..
    } = &dynamic.body
    else {
        panic!("{:?}", dynamic.body)
    };
    assert_eq!(
        output,
        &serde_json::json!({"result": "ok [REDACTED]", "password": "[REDACTED]", "items": [1, 2]})
    );
    assert_eq!(input, &serde_json::json!({"q": "bug"}));
}

/// Nothing secret, on the line or in a blob, on disk.
fn assert_no_secret_on_disk(path: &std::path::Path, id: &ThreadId) {
    let dir = path.join("threads").join(id.as_str());
    let mut files = vec![dir.join("goat.jsonl")];
    files.extend(
        std::fs::read_dir(dir.join("blobs"))
            .unwrap()
            .map(|e| e.unwrap().path()),
    );
    assert!(files.len() >= 3, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for secret in [KNOWN, "abc.def.ghi", "hunter2"] {
            assert!(!text.contains(secret), "{secret} in {file:?}");
        }
    }
}

#[tokio::test]
async fn kept_tool_output_is_read_after_the_session_ended() {
    let t = setup_with(manual(), |o| o.idle_stop = Duration::from_millis(150)).await;
    // A live MCP secret, as a session's resolved server headers register it.
    let _live = t.host.register_approval_value(KNOWN).unwrap();
    let id = start_user_thread(&t, "tool-out", Some("go")).await;
    eventually("running", || running(&t, &id)).await;
    emit_tools(&t, &id).await;
    t.fake.finish_turn(&id, "done");
    eventually("idle stop", || shut_down(&t, &id)).await;
    assert_kept(&t, &id, "ended").await;
    assert_no_secret_on_disk(t._dir.as_ref().unwrap().path(), &id);
}

#[test]
fn kept_tool_output_is_read_after_a_host_restart() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let id = first_generation(path.clone(), move |t| {
        Box::pin(async move {
            let live = t.host.register_approval_value(KNOWN).unwrap();
            let id = start_user_thread(&t, "tool-restart", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            emit_tools(&t, &id).await;
            drop(live);
            id
        })
    });
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
        assert_kept(&t, &id, "restarted").await;
    });
    assert_no_secret_on_disk(&path, &id);
}

/// Build a valid PNG whose encoded size exceeds 256 KiB (`TOOL_OUTPUT_BLOB_MAX_BYTES`) by attaching
/// a large benign tEXt/iTXt/ancillary chunk before IEND so it is both a valid PNG header and larger
/// than the text-output cap.
fn large_valid_png_bytes(min_bytes: usize) -> Vec<u8> {
    // 1x1 transparent PNG
    let mut png: Vec<u8> = vec![
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, // signature
        0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D', b'R', // IHDR
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15,
        0xC4, 0x89, // IHDR data + crc
        0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
        0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, // IDAT
    ];
    let pad_len = min_bytes.saturating_sub(png.len() + 12);
    if pad_len > 0 {
        let len_u32 = u32::try_from(pad_len).unwrap();
        png.extend_from_slice(&len_u32.to_be_bytes());
        png.extend_from_slice(b"tEXt");
        png.extend(std::iter::repeat_n(b'A', pad_len));
        png.extend_from_slice(&[0u8; 4]);
    }
    png.extend_from_slice(&[
        0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ]);
    png
}

#[test]
fn kept_tool_image_outputs_survive_256kib_cap_and_host_restart() {
    use base64::Engine as _;

    let png_bytes = large_valid_png_bytes(300 * 1024);
    let png_b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();

    let id = first_generation(path.clone(), move |t| {
        let png_b64 = png_b64.clone();
        Box::pin(async move {
            let id = start_user_thread(&t, "tool-img-restart", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            let turn = t.fake.active_turn(&id).unwrap();
            let mut img_tool = assistant_item(&id, &ItemId::new("img-1"), &turn, "x");
            img_tool.body = serde_json::from_value(serde_json::json!({
                "type": "dynamic_tool",
                "toolName": "view_image",
                "input": null,
                "toolSummary": "/tmp/after-list.png",
                "output": [
                    {"type": "image", "mimeType": "image/png", "data": png_b64},
                    {"type": "text", "text": "caption Authorization: Bearer img-secret.tok.999"}
                ]
            }))
            .unwrap();
            assert!(t.fake.emit(
                &id,
                EngineEvent::ItemCompleted {
                    turn_id: turn.clone(),
                    item: Box::new(img_tool),
                    locator: Some(EngineItemLocator {
                        turn_id: turn,
                        item_id: "img-1".into(),
                    }),
                },
            ));
            eventually("image item stored", || {
                count(&t, &id, "item.completed") >= 1
            })
            .await;
            id
        })
    });

    // Restart host (no live engine session) and verify get_turn_item + create_asset_url + blobs/.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
        let item = read(&t, &id, "img-1", "img-after-restart").await;
        let TurnItemBody::DynamicTool {
            output: Some(output),
            output_omitted: None,
            ..
        } = &item.body
        else {
            panic!(
                "expected DynamicTool output after restart, got {:?}",
                item.body
            );
        };
        let blocks = output
            .as_array()
            .unwrap_or_else(|| panic!("expected structured JSON array output, got {output}"));
        assert_eq!(blocks.len(), 2, "expected image + text blocks: {blocks:?}");
        assert_eq!(blocks[0]["type"], "image");
        assert_eq!(blocks[0]["mimeType"], "image/png");
        assert!(
            blocks[0].get("data").is_none(),
            "inline base64 data must be externalized to blobs/: {:?}",
            blocks[0]
        );
        let attachment_id = blocks[0]["attachmentId"]
            .as_str()
            .expect("image block must carry attachmentId");
        assert_eq!(
            blocks[1]["text"],
            "caption Authorization: Bearer [REDACTED]"
        );
        assert!(
            !blocks[1]["text"]
                .as_str()
                .unwrap()
                .contains("img-secret.tok.999")
        );

        // Verify the image blob exists as a .png file under threads/<id>/blobs/.
        let blobs_dir = path.join("threads").join(id.as_str()).join("blobs");
        let png_files: Vec<_> = std::fs::read_dir(&blobs_dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("png"))
            .collect();
        assert_eq!(
            png_files.len(),
            1,
            "expected one .png blob file in {blobs_dir:?}"
        );
        assert_eq!(std::fs::read(&png_files[0]).unwrap(), png_bytes);

        // Verify create_asset_url mints a working URL serving the exact PNG bytes.
        let minted = t
            .host
            .command(ClientFrame::CreateAssetUrl {
                machine: None,
                req_id: "r-img-url".into(),
                client_request_id: "c-img-url".into(),
                thread_id: id.clone(),
                attachment_id: attachment_id.to_string(),
            })
            .await
            .expect("create_asset_url must succeed")
            .asset_url
            .expect("assetUrl present");
        let token = minted
            .relative_url
            .strip_prefix("/api/assets/")
            .and_then(|rest| rest.split('/').next())
            .expect("valid /api/assets/{token}/{name} URL");
        let served = t
            .host
            .assets()
            .expect("host assets")
            .serve(token)
            .expect("serve image blob");
        assert_eq!(served.content_type, "image/png");
        assert_eq!(served.bytes, png_bytes);
    });
}

#[test]
fn kept_file_change_patch_reads_mid_turn_and_after_restart_without_secrets() {
    let keep = tempfile::tempdir().unwrap();
    let path = keep.path().to_path_buf();
    let patch = format!(
        "diff --git a/950_live.md b/950_live.md\n\
         new file mode 100644\n\
         --- /dev/null\n\
         +++ b/950_live.md\n\
         @@ -0,0 +1,3 @@\n\
         +# Created Mid-Turn\n\
         +Authorization: Bearer abc.def.ghi\n\
         +header={KNOWN}\n"
    );
    let expected = concat!(
        "diff --git a/950_live.md b/950_live.md\n",
        "new file mode 100644\n",
        "--- /dev/null\n",
        "+++ b/950_live.md\n",
        "@@ -0,0 +1,3 @@\n",
        "+# Created Mid-Turn\n",
        "+Authorization: [REDACTED]\n",
        "+header=[REDACTED]\n",
    );

    let id = first_generation(path.clone(), move |t| {
        let patch = patch.clone();
        Box::pin(async move {
            let live = t.host.register_approval_value(KNOWN).unwrap();
            let id = start_user_thread(&t, "fc-live-blob", Some("go")).await;
            eventually("running", || running(&t, &id)).await;
            let turn = t.fake.active_turn(&id).unwrap();
            let mut fc = assistant_item(&id, &ItemId::new("fc-1"), &turn, "x");
            fc.body = TurnItemBody::FileChange {
                file_name: "950_live.md".into(),
                additions: Some(3),
                deletions: Some(0),
                diff_str: None,
                patch: Some(patch),
                patch_omitted: None,
                changes: None,
            };
            // Note: locator: None (exact ACP/Antigravity/Claude/SDK emission) and turn stays RUNNING!
            assert!(t.fake.emit(
                &id,
                EngineEvent::ItemCompleted {
                    turn_id: turn.clone(),
                    item: Box::new(fc),
                    locator: None,
                },
            ));
            eventually("file_change stored", || {
                count(&t, &id, "item.completed") >= 1
            })
            .await;

            // Mid-turn read BEFORE finish_turn / BEFORE any checkpoint exists!
            let mid_turn = read(&t, &id, "fc-1", "mid-turn").await;
            assert!(
                matches!(
                    &mid_turn.body,
                    TurnItemBody::FileChange {
                        patch: Some(p),
                        patch_omitted: None,
                        ..
                    } if p == expected
                ),
                "mid-turn FileChange.patch mismatch: {:?}",
                mid_turn.body
            );
            drop(live);
            id
        })
    });

    // Also readable after full host restart with zero live session.
    let rt = tokio::runtime::Runtime::new().unwrap();
    rt.block_on(async {
        let t = open_at(&path, None, FakeEngine::new(manual()), 2).await;
        let restarted = read(&t, &id, "fc-1", "restarted").await;
        assert!(
            matches!(
                &restarted.body,
                TurnItemBody::FileChange {
                    patch: Some(p),
                    patch_omitted: None,
                    ..
                } if p == expected
            ),
            "post-restart FileChange.patch mismatch: {:?}",
            restarted.body
        );
    });

    // Verify zero secrets anywhere on disk (goat.jsonl + blobs/).
    let dir = path.join("threads").join(id.as_str());
    let mut files = vec![dir.join("goat.jsonl")];
    files.extend(
        std::fs::read_dir(dir.join("blobs"))
            .unwrap()
            .map(|e| e.unwrap().path()),
    );
    assert!(files.len() >= 2, "{files:?}");
    for file in files {
        let text = std::fs::read_to_string(&file).unwrap();
        for secret in [KNOWN, "abc.def.ghi"] {
            assert!(!text.contains(secret), "{secret} leaked in {file:?}");
        }
    }
}
