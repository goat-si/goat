//! C5-36: attachment upload URL request and answer (P5-U2; v1 assets.ts:110-148).
use goat2_contracts::*;
use serde_json::json;

fn frame(attachment: serde_json::Value) -> serde_json::Value {
    json!({"type":"create_attachment_upload_url","reqId":"r","clientRequestId":"c","threadId":"t1","attachment":attachment})
}

/// serde trims the name and a file's MIME type, then counts UTF-16 units.
#[test]
fn names_are_trimmed_and_counted_in_utf16() {
    let f: ClientFrame = serde_json::from_value(frame(
        json!({"type":"file","name":"  notes.txt  ","mimeType":" text/plain ","sizeBytes":1}),
    ))
    .unwrap();
    let ClientFrame::CreateAttachmentUploadUrl { attachment, .. } = f else {
        panic!()
    };
    assert_eq!(
        attachment,
        AttachmentUploadRequest::File {
            name: "notes.txt".into(),
            mime_type: "text/plain".into(),
            size_bytes: 1
        }
    );
    // 128 emoji = 256 UTF-16 units: over 255, refused although it is only 128 code points.
    let long = "\u{1F600}".repeat(128);
    assert!(
        serde_json::from_value::<ClientFrame>(frame(
            json!({"type":"image","name":long,"mimeType":"image/png","sizeBytes":1}),
        ))
        .is_err()
    );
}

/// A refused frame never echoes what it was given.
#[test]
fn a_refusal_never_echoes_input() {
    let err = serde_json::from_value::<ClientFrame>(frame(
        json!({"type":"image","name":"SECRET-NAME","mimeType":"image/svg+xml","sizeBytes":1}),
    ))
    .unwrap_err()
    .to_string();
    assert!(
        !err.contains("SECRET-NAME") && !err.contains("svg"),
        "{err}"
    );
}

/// The size caps are v1's, per type.
#[test]
fn the_size_caps_are_per_type() {
    let ok = |t: &str, mime: &str, n: u64| {
        serde_json::from_value::<ClientFrame>(frame(
            json!({"type":t,"name":"a","mimeType":mime,"sizeBytes":n}),
        ))
        .is_ok()
    };
    assert!(ok(
        "image",
        "image/webp",
        limits::ATTACHMENT_IMAGE_MAX_BYTES
    ));
    assert!(!ok(
        "image",
        "image/webp",
        limits::ATTACHMENT_IMAGE_MAX_BYTES + 1
    ));
    assert!(ok(
        "file",
        "application/pdf",
        limits::ATTACHMENT_FILE_MAX_BYTES
    ));
    assert!(!ok(
        "file",
        "application/pdf",
        limits::ATTACHMENT_FILE_MAX_BYTES + 1
    ));
    assert!(ok(
        "file",
        "application/pdf",
        limits::ATTACHMENT_IMAGE_MAX_BYTES + 1
    ));
}

#[test]
fn the_upload_path_rule_is_v1s() {
    use goat2_contracts::attachment_upload::valid_upload_path;
    assert!(valid_upload_path("/api/attachments/upload/tok_ABC-1.x"));
    for bad in [
        "/api/attachments/upload/",
        "/api/attachments/upload/..",
        "/api/attachments/upload/.",
        "/api/attachments/upload/a/b",
        "/api/assets/t/n",
        "/api/attachments/upload/a b",
    ] {
        assert!(!valid_upload_path(bad), "{bad}");
    }
}

/// The host cannot write an upload URL its own reader refuses; ids count UTF-16 units (the
/// schema counts code points, so 129 supplementary characters pass it but not serde).
#[test]
fn upload_urls_are_checked_on_write_and_ids_count_utf16() {
    let ok = AttachmentUploadUrl {
        attachment_id: "att".into(),
        relative_url: "/api/attachments/upload/t".into(),
        expires_at: 1,
    };
    assert!(serde_json::to_string(&ok).is_ok());
    for (id, url) in [
        ("", "/api/attachments/upload/t"),
        ("att", "/api/attachments/upload/.."),
        ("att", "/x"),
    ] {
        let bad = AttachmentUploadUrl {
            attachment_id: id.into(),
            relative_url: url.into(),
            expires_at: 1,
        };
        assert!(serde_json::to_string(&bad).is_err(), "{id} {url}");
    }
    let read = |id: String| {
        serde_json::from_value::<AttachmentUploadUrl>(
            json!({"attachmentId": id, "relativeUrl": "/api/attachments/upload/t", "expiresAt": 1}),
        )
        .is_ok()
    };
    assert!(read("\u{1F600}".repeat(128)));
    assert!(!read("\u{1F600}".repeat(129)));
}

#[test]
fn per_input_limits_are_v1s() {
    assert_eq!(limits::ATTACHMENTS_PER_INPUT_MAX, 100);
    assert_eq!(
        limits::ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX,
        80 * 1024 * 1024
    );
}

/// A new-thread draft mints without a thread; null is still refused.
#[test]
fn a_draft_upload_names_no_thread() {
    let f: ClientFrame = serde_json::from_value(
        json!({"type":"create_attachment_upload_url","reqId":"r","clientRequestId":"c",
        "attachment":{"type":"image","name":"a.png","mimeType":"image/png","sizeBytes":1}}),
    )
    .unwrap();
    let ClientFrame::CreateAttachmentUploadUrl { thread_id, .. } = &f else {
        panic!()
    };
    assert!(thread_id.is_none());
    assert!(!serde_json::to_string(&f).unwrap().contains("threadId"));
}
