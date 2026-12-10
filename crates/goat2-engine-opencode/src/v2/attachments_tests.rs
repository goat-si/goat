use super::prompt;
use crate::seam::Input;
use goat2_contracts::{ChatAttachment, ChatAttachmentType, InputId};
use goat2_engine_api::EngineInputKind;

#[tokio::test]
async fn only_existing_local_images_become_native_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("image space.png");
    std::fs::write(&path, b"image").unwrap();
    let input = Input {
        input_id: InputId::from("input"),
        text: "hello".into(),
        kind: EngineInputKind::Prompt,
        attachments: vec![(
            ChatAttachment {
                kind: ChatAttachmentType::Image,
                id: "a".into(),
                name: "photo".into(),
                mime_type: "IMAGE/PNG".into(),
                size_bytes: 5,
                blob: None,
            },
            Some(path),
        )],
    };
    let local = prompt(std::slice::from_ref(&input), Some("context"), false).await;
    assert_eq!(local["files"].as_array().unwrap().len(), 1);
    assert!(
        local["files"][0]["uri"]
            .as_str()
            .unwrap()
            .contains("image%20space.png")
    );
    assert!(
        local["text"]
            .as_str()
            .unwrap()
            .starts_with("context\n\nhello")
    );
    let remote = prompt(&[input], None, true).await;
    assert_eq!(remote["files"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn unresolved_path_is_described_without_a_native_file() {
    let input = Input {
        input_id: InputId::from("input"),
        text: String::new(),
        kind: EngineInputKind::Prompt,
        attachments: vec![(
            ChatAttachment {
                kind: ChatAttachmentType::File,
                id: "missing".into(),
                name: "doc".into(),
                mime_type: "text/plain".into(),
                size_bytes: 0,
                blob: None,
            },
            None,
        )],
    };
    let result = prompt(&[input], None, false).await;
    assert_eq!(
        result["text"],
        "[Attached file \"doc\" is unavailable: could not resolve a saved path for attachment 'missing'.]"
    );
    assert_eq!(result["files"].as_array().unwrap().len(), 0);
}
