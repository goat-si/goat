use super::*;
use goat2_contracts::{ChatAttachment, ChatAttachmentType, InputId};

#[test]
fn includes_text_and_available_supported_attachments() {
    let attachment = ChatAttachment {
        kind: ChatAttachmentType::File,
        id: "a".into(),
        name: "hello.txt".into(),
        mime_type: "text/plain".into(),
        size_bytes: 12,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let input = Input {
        input_id: InputId::from("i"),
        text: "hello".into(),
        attachments: vec![(attachment, Some("/tmp/a b.txt".into()))],
    };
    let parts = prompt_parts(&[input], Some("system"));
    assert_eq!(
        parts[0],
        json!({"type": "text", "text": "system\n\nhello\n\n[Attached file \"hello.txt\" is saved at: /tmp/a b.txt]"})
    );
    assert_eq!(
        parts[1],
        json!({"type": "file", "mime": "text/plain", "filename": "hello.txt", "url": "file:///tmp/a%20b.txt"})
    );
}

#[test]
fn rejects_relative_paths_and_oversized_native_files() {
    let attachment = ChatAttachment {
        kind: ChatAttachmentType::File,
        id: "a".into(),
        name: "a".into(),
        mime_type: "text/plain".into(),
        size_bytes: 20 * 1024 * 1024 + 1,
        blob: None,
        duration_ms: None,
        width: None,
        height: None,
    };
    let input = Input {
        input_id: InputId::from("i"),
        text: String::new(),
        attachments: vec![
            (attachment.clone(), Some("relative".into())),
            (attachment, Some("/tmp/a".into())),
        ],
    };
    let parts = prompt_parts(&[input], None);
    assert_eq!(parts.len(), 1);
    assert_eq!(
        parts[0],
        json!({"type":"text", "text":"[Attached file \"a\" is unavailable: could not resolve a saved path for attachment 'a'.]\n\n[Attached file \"a\" is saved at: /tmp/a]"})
    );
}
