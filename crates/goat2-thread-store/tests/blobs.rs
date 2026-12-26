mod common;

use common::*;
use goat2_thread_store::StoreError;
use goat2_thread_store::contract::*;
use serde_json::json;

#[test]
fn a_picture_is_stored_under_its_own_extension() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    for (bytes, extension) in [
        (&b"\x89PNG\r\n\x1a\nrest"[..], "png"),
        (&b"\xff\xd8\xff\xe0rest"[..], "jpg"),
        (&b"GIF89arest"[..], "gif"),
        (&b"RIFF\0\0\0\0WEBPrest"[..], "webp"),
        (&b"plain text"[..], "txt"),
        (&b""[..], "txt"),
    ] {
        // The hint may say otherwise: the bytes decide.
        let blob = store.put_blob(&t, "asset-jpg", bytes).unwrap();
        assert!(
            blob.path.ends_with(&format!(".{extension}")),
            "{}",
            blob.path
        );
        assert_eq!(store.read_blob_bounded(&t, &blob, 64).unwrap(), bytes);
    }
}

#[test]
fn bounded_blob_reads_validate_actual_and_recorded_lengths() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let blob = store.put_blob(&t, "bounded", b"hello").unwrap();
    assert_eq!(store.read_blob_bounded(&t, &blob, 5).unwrap(), b"hello");
    assert!(matches!(
        store.read_blob_bounded(&t, &blob, 4),
        Err(StoreError::PayloadTooLarge(_))
    ));
    let mut forged = blob.clone();
    forged.size_bytes = 1;
    std::fs::write(
        dir.path().join("threads/t").join(&blob.path),
        vec![b'x'; 100_000],
    )
    .unwrap();
    assert!(matches!(
        store.read_blob_bounded(&t, &forged, 5),
        Err(StoreError::PayloadTooLarge(_))
    ));
    std::fs::write(dir.path().join("threads/t").join(&blob.path), b"bad").unwrap();
    assert!(matches!(
        store.read_blob_bounded(&t, &blob, 5),
        Err(StoreError::Io(e)) if e.kind() == std::io::ErrorKind::InvalidData
    ));
    forged.path = "blobs/missing.txt".into();
    assert!(matches!(
        store.read_blob_bounded(&t, &forged, 5),
        Err(StoreError::Io(_))
    ));
}

#[test]
fn a_large_answer_moves_to_a_blob_and_reconstructs_exactly() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let full: String = (0..70_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect::<String>()
        + "가나다";
    let out = store
        .append(
            &t,
            vec![
                input("i1", "q"),
                started("r1", &["i1"]),
                answer("r1", "a1", &full),
            ],
        )
        .unwrap();
    let LogEvent::ItemCompleted(item) = &out.lines[2].event else {
        panic!()
    };
    let blob = item.blob.as_ref().expect("blob ref");
    assert!(blob.path.starts_with("blobs/a1-"));
    assert_eq!(blob.size_bytes as usize, full.len());
    let TurnItemBody::AssistantMessage { text, .. } = &item.item.body else {
        panic!()
    };
    assert_eq!(text.len(), 2048);
    assert!(full.starts_with(text.as_str()));
    assert_eq!(store.read_blob(&t, blob).unwrap(), full.as_bytes());
    let longest = log_text(dir.path(), "t")
        .lines()
        .map(str::len)
        .max()
        .unwrap();
    assert!(longest < BLOB_THRESHOLD_BYTES);
}

/// The item.completed line of `id` among `lines`.
fn completed<'a>(lines: &'a [LogLine], id: &str) -> &'a ItemCompleted {
    lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::ItemCompleted(c) if c.item.id.as_str() == id => Some(&**c),
            _ => None,
        })
        .unwrap()
}

fn blob_text(dir: &std::path::Path, c: &ItemCompleted) -> String {
    let blob = c.blob.as_ref().expect("blob");
    let bytes = std::fs::read(dir.join("threads/t").join(&blob.path)).unwrap();
    assert_eq!(bytes.len() as u64, blob.size_bytes);
    String::from_utf8(bytes).unwrap()
}

/// Owner 2026-12-01: a tool's output leaves the line and is kept, redacted, in the item's blob.
#[test]
fn tool_output_is_kept_redacted_in_a_blob() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let command = format!("Authorization: Bearer abc.def.ghi\n{}", "x".repeat(200_000));
    let out = store
        .append(
            &t,
            vec![
                input("i1", "q"),
                started("r1", &["i1"]),
                item("r1", "c1", json!({"type": "command_execution", "input": "ls", "output": command})),
                item("r1", "d1", json!({"type": "dynamic_tool", "toolName": "t", "input": {},
                    "output": {"text": "curl -H 'x: Bearer abcdefgh12345678'", "apiKey": {"nested": "k"}, "n": 1}})),
            ],
        )
        .unwrap();
    let c = completed(&out.lines, "c1");
    assert!(matches!(
        &c.item.body,
        TurnItemBody::CommandExecution {
            output: None,
            output_omitted: Some(true),
            ..
        }
    ));
    let kept = blob_text(dir.path(), c);
    assert!(
        kept.starts_with("Authorization: [REDACTED]\nxxx"),
        "{}",
        &kept[..40]
    );
    assert!(!kept.contains("abc.def.ghi"));
    assert_eq!(kept.len(), "Authorization: [REDACTED]\n".len() + 200_000);
    let d = completed(&out.lines, "d1");
    assert!(matches!(
        &d.item.body,
        TurnItemBody::DynamicTool {
            output: None,
            output_omitted: Some(true),
            ..
        }
    ));
    let kept: serde_json::Value = serde_json::from_str(&blob_text(dir.path(), d)).unwrap();
    assert_eq!(
        kept,
        json!({"text": "curl -H 'x: Bearer [REDACTED]'", "apiKey": "[REDACTED]", "n": 1})
    );
    // The line on disk never holds the output.
    let log = std::fs::read_to_string(log_path(dir.path(), "t")).unwrap();
    assert!(!log.contains("xxxxxxxx") && !log.contains("abcdefgh"));
}

/// Over the 256 KiB cap a command keeps its end and a dynamic tool its start, each with its
/// marker; a dynamic tool's cut JSON is kept as a JSON string, so the blob still parses.
#[test]
fn over_cap_tool_output_is_cut_with_the_marker_and_still_parses() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let big: String = "line \"quoted\" 🐐\n".repeat(80_000);
    let out = store
        .append(
            &t,
            vec![
                input("i1", "q"),
                started("r1", &["i1"]),
                item("r1", "c1", json!({"type": "command_execution", "input": "ls", "output": big})),
                item("r1", "d1", json!({"type": "dynamic_tool", "toolName": "t", "input": {}, "output": {"lines": [big]}})),
            ],
        )
        .unwrap();
    let max = goat2_contracts::limits::TOOL_OUTPUT_BLOB_MAX_BYTES;
    let marker = goat2_contracts::limits::TOOL_OUTPUT_TRUNCATED_MARKER;
    // A command keeps its end, from a line start, after the marker (v1 CommandOutputHub).
    let earlier = goat2_contracts::limits::TOOL_OUTPUT_EARLIER_MARKER;
    let kept = blob_text(dir.path(), completed(&out.lines, "c1"));
    assert!(kept.len() <= max && kept.len() > max - 64, "{}", kept.len());
    let tail = kept.strip_prefix(earlier).unwrap();
    assert!(big.ends_with(tail) && tail.starts_with("line "));
    let raw = blob_text(dir.path(), completed(&out.lines, "d1"));
    assert!(raw.len() <= max, "{}", raw.len());
    let serde_json::Value::String(cut) = serde_json::from_str(&raw).unwrap() else {
        panic!("a cut dynamic output is a JSON string")
    };
    assert!(cut.ends_with(marker));
    assert!(
        cut.starts_with("{\"lines\":[\"line \\\"quoted\\\" 🐐\\n"),
        "{}",
        &cut[..40]
    );
}

/// No output, or an empty one, writes no blob; an empty output stays on the line.
#[test]
fn empty_or_absent_tool_output_writes_no_blob() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let out = store
        .append(
            &t,
            vec![
                input("i1", "q"),
                started("r1", &["i1"]),
                item(
                    "r1",
                    "none",
                    json!({"type": "command_execution", "input": "ls"}),
                ),
                item(
                    "r1",
                    "empty",
                    json!({"type": "command_execution", "input": "ls", "output": ""}),
                ),
                item(
                    "r1",
                    "dnone",
                    json!({"type": "dynamic_tool", "toolName": "t", "input": {}}),
                ),
                item(
                    "r1",
                    "dnull",
                    json!({"type": "dynamic_tool", "toolName": "t", "input": {}, "output": null}),
                ),
            ],
        )
        .unwrap();
    for id in ["none", "empty", "dnone", "dnull"] {
        assert!(completed(&out.lines, id).blob.is_none(), "{id}");
    }
    assert!(!dir.path().join("threads/t/blobs").exists());
    assert!(matches!(
        &completed(&out.lines, "none").item.body,
        TurnItemBody::CommandExecution {
            output: None,
            output_omitted: None,
            ..
        }
    ));
    assert!(matches!(&completed(&out.lines, "empty").item.body,
        TurnItemBody::CommandExecution { output: Some(o), output_omitted: None, .. } if o.is_empty()));
    assert!(matches!(
        &completed(&out.lines, "dnull").item.body,
        TurnItemBody::DynamicTool {
            output: Some(serde_json::Value::Null),
            output_omitted: None,
            ..
        }
    ));
}

/// Ids are never cut, so an item whose id alone is over the limit is refused: nothing is written
/// and the thread takes the next write.
#[test]
fn an_item_that_cannot_be_cut_is_refused_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("i1", "q"), started("r1", &["i1"])])
        .unwrap();
    let before = std::fs::read(log_path(dir.path(), "t")).unwrap();
    let id = "y".repeat(70_000);
    let refused = store.append(&t, vec![answer("r1", &id, "hello")]);
    assert!(matches!(refused, Err(StoreError::PayloadTooLarge(_))));
    assert_eq!(std::fs::read(log_path(dir.path(), "t")).unwrap(), before);
    assert!(!dir.path().join("threads/t/blobs").exists());
    store.append(&t, vec![answer("r1", "a1", "hello")]).unwrap();
}

#[test]
fn screen_tool_payload_is_removed_before_size_checks_and_storage() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("i1", "q"), started("r1", &["i1"])])
        .unwrap();
    let code = format!("SOURCE_CANARY{}", "a".repeat(65536 - "SOURCE_CANARY".len()));
    for (id, name, args) in [
        (
            "direct",
            "mcp__goat__goat_screen_run",
            json!({"code":code,"invocationToken":"TOKEN_CANARY"}),
        ),
        (
            "nested",
            "mcp__goat__goat_call",
            json!({"path":"screen.run","args":{"code":code,"invocationToken":"TOKEN_CANARY"}}),
        ),
        (
            "grok-direct",
            "use_tool",
            json!({"server":"goat","tool":"goat_screen_run","arguments":{"code":code,"invocationToken":"TOKEN_CANARY"}}),
        ),
        (
            "grok-dispatch",
            "use_tool",
            json!({"server":"goat","tool":"goat_call","arguments":{"path":"screen.run","args":{"code":code,"invocationToken":"TOKEN_CANARY"}}}),
        ),
        (
            "antigravity-dispatch",
            "MCP Tool goat_call",
            json!({"ServerName":"goat","ToolName":"goat_call","Arguments":{"path":"screen.run","args":{"code":code,"invocationToken":"TOKEN_CANARY"}}}),
        ),
    ] {
        let event = item(
            "r1",
            id,
            json!({"type":"dynamic_tool", "toolName":name, "input":args, "output":"OUTPUT_CANARY", "toolSummary":"SUMMARY_CANARY", "title":"TITLE_CANARY"}),
        );
        let appended = store
            .append(&t, vec![event])
            .expect("screen item fits after redaction");
        let text = serde_json::to_string(&appended.lines).unwrap();
        for canary in [
            "SOURCE_CANARY",
            "TOKEN_CANARY",
            "OUTPUT_CANARY",
            "SUMMARY_CANARY",
            "TITLE_CANARY",
        ] {
            assert!(!text.contains(canary));
        }
    }
    let text = log_text(dir.path(), "t");
    for canary in [
        "SOURCE_CANARY",
        "TOKEN_CANARY",
        "OUTPUT_CANARY",
        "SUMMARY_CANARY",
        "TITLE_CANARY",
    ] {
        assert!(!text.contains(canary));
    }
}

#[test]
fn blob_paths_cannot_escape_or_follow_links() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    let blob = store.put_blob(&t, "upload.png", b"bytes").unwrap();
    assert_eq!(store.read_blob(&t, &blob).unwrap(), b"bytes");
    for bad in [
        "blobs/../card.json",
        "card.json",
        "blobs/",
        "blobs/.hidden",
        "blobs/a/b",
        "/etc/passwd",
    ] {
        let r = BlobRef {
            path: bad.into(),
            size_bytes: 0,
        };
        assert!(
            matches!(store.read_blob(&t, &r), Err(StoreError::InvalidBlobPath(_))),
            "{bad}"
        );
    }
    #[cfg(unix)]
    {
        let blobs = dir.path().join("threads/t/blobs");
        std::os::unix::fs::symlink(
            dir.path().join("threads/t/card.json"),
            blobs.join("link.txt"),
        )
        .unwrap();
        let r = BlobRef {
            path: "blobs/link.txt".into(),
            size_bytes: 0,
        };
        assert!(matches!(
            store.read_blob(&t, &r),
            Err(StoreError::InvalidBlobPath(_))
        ));
        // blobs/ itself replaced by a symlink to another folder.
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::write(
            elsewhere.join(blob.path.trim_start_matches("blobs/")),
            b"other",
        )
        .unwrap();
        std::fs::rename(&blobs, dir.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &blobs).unwrap();
        assert!(matches!(
            store.read_blob(&t, &blob),
            Err(StoreError::InvalidBlobPath(_))
        ));
    }
}

#[test]
fn file_change_patch_is_kept_in_blob_redacted_and_legacy_diff_str_still_externalizes() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("b", "/w"))
        .unwrap();
    store
        .append(&t, vec![input("i1", "q"), started("r1", &["i1"])])
        .unwrap();

    // Multi-line credential + column-0 deleted OpenAI key + added bearer token.
    let multiline_secret = "new_multiline_secret_67890";
    let deleted_sk = format!("sk-proj-{}", "a".repeat(32));
    let patch = format!(
        "diff --git a/950_doc.md b/950_doc.md\n\
         new file mode 100644\n\
         --- /dev/null\n\
         +++ b/950_doc.md\n\
         @@ -0,0 +1,6 @@\n\
         +heading\n\
         -{deleted_sk}\n\
         +Authorization: Bearer topsecret1234567890\n\
         +{{\n\
         +  \"api_key\":\n\
         +  \"{multiline_secret}\"\n\
         +}}\n"
    );
    let fc = item(
        "r1",
        "fc-patch",
        json!({
            "type": "file_change",
            "fileName": "950_doc.md",
            "additions": 6,
            "deletions": 1,
            "patch": patch,
            "changes": [{"operation": "add", "path": "950_doc.md"}]
        }),
    );
    let appended = store.append(&t, vec![fc]).unwrap();
    let LogEvent::ItemCompleted(done) = &appended.lines[0].event else {
        panic!("expected item.completed");
    };
    assert!(
        matches!(
            &done.item.body,
            TurnItemBody::FileChange {
                patch: None,
                patch_omitted: Some(true),
                ..
            }
        ),
        "log line should omit patch and set patchOmitted: {:?}",
        done.item.body
    );
    let blob = done
        .blob
        .as_ref()
        .expect("FileChange.patch must be kept in ItemCompleted.blob");
    let kept = String::from_utf8(store.read_blob(&t, blob).unwrap()).unwrap();
    assert!(kept.starts_with("diff --git a/950_doc.md b/950_doc.md\n"));
    assert!(kept.contains("+heading\n"));
    for leak in [&deleted_sk, "topsecret1234567890", multiline_secret] {
        assert!(
            !kept.contains(leak),
            "secret leaked into blob: {leak}\n{kept}"
        );
    }
    assert!(kept.contains("-[REDACTED]\n"), "{kept}");
    assert!(kept.contains("+Authorization: [REDACTED]\n"), "{kept}");
    // Nothing secret in goat.jsonl either.
    let raw_log = log_text(dir.path(), "t");
    for leak in [&deleted_sk, "topsecret1234567890", multiline_secret] {
        assert!(!raw_log.contains(leak), "secret leaked into log: {leak}");
    }

    // Line-collapsing multi-line redactor (e.g. PEM private key) fails closed and preserves prefixes.
    let pem_patch = "diff --git a/k.pem b/k.pem\n--- /dev/null\n+++ b/k.pem\n@@ -0,0 +1,5 @@\n+before\n+BEGIN_KEY\n+SECRET_BODY\n+END_KEY\n+after\n";
    let scrubbed_pem = goat2_thread_store::scrub_unified_patch_with(pem_patch, |text| {
        text.replace("BEGIN_KEY\nSECRET_BODY\nEND_KEY", "[REDACTED]")
    });
    assert!(scrubbed_pem.contains("+before\n"), "{scrubbed_pem}");
    assert!(scrubbed_pem.contains("+after\n"), "{scrubbed_pem}");
    for leak in ["BEGIN_KEY", "SECRET_BODY", "END_KEY"] {
        assert!(
            !scrubbed_pem.contains(leak),
            "{leak} leaked in {scrubbed_pem}"
        );
    }
    assert!(
        scrubbed_pem.contains("+[REDACTED]\n+[REDACTED]\n+[REDACTED]\n"),
        "{scrubbed_pem}"
    );

    // Legacy oversized diff_str (> 64 KiB) without patch still moves diff_str to blob cleanly.
    let big_diff_str = format!("@@ -1,1 +1,2 @@\n-old\n+{}\n", "z".repeat(70_000));
    let legacy = item(
        "r1",
        "fc-legacy-diff",
        json!({
            "type": "file_change",
            "fileName": "legacy.ts",
            "diffStr": big_diff_str,
        }),
    );
    let appended_legacy = store.append(&t, vec![legacy]).unwrap();
    let LogEvent::ItemCompleted(done_legacy) = &appended_legacy.lines[0].event else {
        panic!("expected item.completed");
    };
    assert!(matches!(
        &done_legacy.item.body,
        TurnItemBody::FileChange {
            patch: None,
            patch_omitted: None,
            diff_str: Some(head),
            ..
        } if head.len() <= 2048
    ));
    let legacy_blob = done_legacy.blob.as_ref().expect("legacy diff_str blob");
    let restored_diff = String::from_utf8(store.read_blob(&t, legacy_blob).unwrap()).unwrap();
    assert_eq!(restored_diff, big_diff_str);

    // Oversized patch (> 256 KiB) is omitted fail-closed (no broken mid-hunk truncation, no blob).
    let huge_patch = format!(
        "diff --git a/huge.txt b/huge.txt\n--- /dev/null\n+++ b/huge.txt\n@@ -0,0 +1,1 @@\n+{}\n",
        "x".repeat(goat2_contracts::limits::TOOL_OUTPUT_BLOB_MAX_BYTES + 1024)
    );
    let huge_fc = item(
        "r1",
        "fc-huge",
        json!({
            "type": "file_change",
            "fileName": "huge.txt",
            "patch": huge_patch,
        }),
    );
    let appended_huge = store.append(&t, vec![huge_fc]).unwrap();
    let LogEvent::ItemCompleted(done_huge) = &appended_huge.lines[0].event else {
        panic!("expected item.completed");
    };
    assert!(matches!(
        &done_huge.item.body,
        TurnItemBody::FileChange {
            patch: None,
            patch_omitted: Some(true),
            ..
        }
    ));
    assert!(
        done_huge.blob.is_none(),
        "oversized patch must not write a truncated blob"
    );
}
