//! Ported from `apps/engine-helper/test/opencode2-attachments.test.ts`. The TS injects an
//! `exists` check; here the files are real (a temporary folder), and a path below a regular file
//! stands in for an existence check that fails with an I/O error.

use std::path::{Path, PathBuf};

use super::prompt;
use crate::seam::Input;
use goat2_contracts::{ChatAttachment, ChatAttachmentType, InputId};
use serde_json::{Value, json};

fn attachment(
    id: &str,
    kind: ChatAttachmentType,
    mime: &str,
    path: Option<PathBuf>,
) -> (ChatAttachment, Option<PathBuf>) {
    (
        ChatAttachment {
            kind,
            id: id.into(),
            name: format!("{id}.dat"),
            mime_type: mime.into(),
            size_bytes: 1,
            blob: None,
            duration_ms: None,
            width: None,
            height: None,
        },
        path,
    )
}

fn with(id: &str, text: &str, attachments: Vec<(ChatAttachment, Option<PathBuf>)>) -> Input {
    Input {
        input_id: InputId::from(id),
        text: text.into(),
        attachments,
    }
}

fn uri(path: &Path) -> String {
    url::Url::from_file_path(path).unwrap().to_string()
}

fn saved(kind: &str, name: &str, path: &Path) -> String {
    format!(
        "[Attached {kind} \"{name}\" is saved at: {}]",
        path.to_string_lossy()
    )
}

fn unavailable(id: &str) -> String {
    format!(
        "[Attached image \"{id}.dat\" is unavailable: could not resolve a saved path for attachment '{id}'.]"
    )
}

/// "start builds text and native files at the fake prompt boundary" and its "steer" twin: start
/// passes the preamble, steer passes none; everything else is the same payload.
#[tokio::test]
async fn start_and_steer_build_text_and_native_files_at_the_prompt_boundary() {
    let temp = tempfile::tempdir().unwrap();
    let existing = temp.path().join("has space.png");
    std::fs::write(&existing, b"image").unwrap();
    let missing = temp.path().join("missing.jpg");
    let file_image = temp.path().join("file.png");
    std::fs::write(&file_image, b"image").unwrap();
    let vector = temp.path().join("vector.svg");
    std::fs::write(&vector, b"<svg/>").unwrap();
    let inputs = vec![
        with(
            "one",
            "hello",
            vec![
                attachment(
                    "existing",
                    ChatAttachmentType::Image,
                    "IMAGE/PNG",
                    Some(existing.clone()),
                ),
                attachment(
                    "missing",
                    ChatAttachmentType::Image,
                    "image/jpeg",
                    Some(missing.clone()),
                ),
                attachment("null", ChatAttachmentType::Image, "image/gif", None),
                attachment(
                    "relative",
                    ChatAttachmentType::Image,
                    "image/png",
                    Some("relative.png".into()),
                ),
                attachment(
                    "empty",
                    ChatAttachmentType::Image,
                    "image/png",
                    Some(PathBuf::new()),
                ),
                attachment(
                    "file-image",
                    ChatAttachmentType::File,
                    "image/png",
                    Some(file_image.clone()),
                ),
                attachment(
                    "unsupported",
                    ChatAttachmentType::Image,
                    "image/svg+xml",
                    Some(vector.clone()),
                ),
            ],
        ),
        with("two", "second", Vec::new()),
    ];
    for preamble in [Some("preamble"), None] {
        let built = prompt(&inputs, preamble, false).await;
        let notices = [
            saved("image", "existing.dat", &existing),
            saved("image", "missing.dat", &missing),
            unavailable("null"),
            unavailable("relative"),
            unavailable("empty"),
            saved("file", "file-image.dat", &file_image),
            saved("image", "unsupported.dat", &vector),
        ]
        .join("\n\n");
        let lead = if preamble.is_some() {
            "preamble\n\n"
        } else {
            ""
        };
        assert_eq!(
            built,
            json!({
                "text": format!("{lead}hello\nsecond\n\n{notices}"),
                "files": [{"uri": uri(&existing), "name": "existing.dat"}],
            })
        );
    }
}

#[tokio::test]
async fn an_external_server_keeps_notices_without_sending_local_files() {
    let temp = tempfile::tempdir().unwrap();
    let image = temp.path().join("image.webp");
    std::fs::write(&image, b"image").unwrap();
    let inputs = [with(
        "i",
        "",
        vec![attachment(
            "remote",
            ChatAttachmentType::Image,
            "image/webp",
            Some(image.clone()),
        )],
    )];
    assert_eq!(
        prompt(&inputs, None, true).await,
        json!({"text": saved("image", "remote.dat", &image), "files": []})
    );
}

#[tokio::test]
async fn failed_existence_checks_omit_files_and_keep_text_and_all_four_mime_types_work() {
    let temp = tempfile::tempdir().unwrap();
    let mimes = ["image/gif", "image/jpeg", "image/png", "image/webp"];
    let mut attachments = Vec::new();
    let mut paths = Vec::new();
    for (index, mime) in mimes.iter().enumerate() {
        let path = temp.path().join(index.to_string());
        std::fs::write(&path, b"image").unwrap();
        attachments.push(attachment(
            &format!("image{index}"),
            ChatAttachmentType::Image,
            mime,
            Some(path.clone()),
        ));
        paths.push(path);
    }
    // A path below a regular file: checking it fails with an I/O error, not "absent".
    let blocker = temp.path().join("blocker");
    std::fs::write(&blocker, b"file").unwrap();
    let error = blocker.join("error");
    attachments.push(attachment(
        "error",
        ChatAttachmentType::Image,
        "image/png",
        Some(error.clone()),
    ));
    let whitespace = temp.path().join("whitespace");
    std::fs::write(&whitespace, b"image").unwrap();
    attachments.push(attachment(
        "whitespace",
        ChatAttachmentType::Image,
        " image/png ",
        Some(whitespace),
    ));
    let built = prompt(&[with("i", "  inspect  ", attachments)], None, false).await;
    let expected: Vec<Value> = paths
        .iter()
        .enumerate()
        .map(|(index, path)| json!({"uri": uri(path), "name": format!("image{index}.dat")}))
        .collect();
    assert_eq!(built["files"], Value::Array(expected));
    let text = built["text"].as_str().unwrap();
    assert!(
        text.contains(&saved("image", "error.dat", &error)),
        "{text}"
    );
    assert!(text.starts_with("inspect  \n\n"), "{text}");
}

#[tokio::test]
async fn empty_inputs_produce_an_empty_prompt() {
    assert_eq!(
        prompt(&[], None, false).await,
        json!({"text": "", "files": []})
    );
}

#[tokio::test]
async fn only_existing_local_images_become_native_files() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("image space.png");
    std::fs::write(&path, b"image").unwrap();
    let input = Input {
        input_id: InputId::from("input"),
        text: "hello".into(),
        attachments: vec![(
            ChatAttachment {
                kind: ChatAttachmentType::Image,
                id: "a".into(),
                name: "photo".into(),
                mime_type: "IMAGE/PNG".into(),
                size_bytes: 5,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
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
        attachments: vec![(
            ChatAttachment {
                kind: ChatAttachmentType::File,
                id: "missing".into(),
                name: "doc".into(),
                mime_type: "text/plain".into(),
                size_bytes: 0,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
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
