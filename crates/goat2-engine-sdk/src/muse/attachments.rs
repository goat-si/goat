//! Muse turn input construction, ported from `engines/muse/attachments.ts:167-270`.

use crate::attachments::AttachmentResolver;
use goat2_contracts::{ChatAttachmentType, ThreadId};
use goat2_engine_api::EngineInput;
use goat2_engine_api::tool_media::{encode_base64_standard, read_regular_capped_no_follow};
use serde_json::{Value, json};
use std::{io::ErrorKind, path::Path};

const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_TOTAL_IMAGE_BYTES: u64 = 80 * 1024 * 1024;
const LARGE: &str = "Muse image attachment is too large";
const TOTAL: &str = "Muse image attachments exceed the total size limit";
const UNREADABLE: &str = "Cannot read Muse image";

/// Port of `attachments.ts:169-184`; a preamble alone is not user input.
pub(crate) fn build_text_parts(
    inputs: &[EngineInput],
    preamble: Option<&str>,
) -> Result<Vec<Value>, String> {
    let mut parts = Vec::new();
    if let Some(p) = preamble.filter(|p| !p.is_empty()) {
        parts.push(json!({"type":"text","text":p}));
    }
    let prefix = parts.len();
    for input in inputs {
        if !input.text.is_empty() {
            parts.push(json!({"type":"text","text":input.text}));
        }
    }
    if parts.len() == prefix {
        return Err("Muse needs text or an image".into());
    }
    Ok(parts)
}

/// Port of `attachments.ts:194-270` and helper `session.rs:138-179`.
pub(crate) fn build_input_parts(
    inputs: &[EngineInput],
    thread: &ThreadId,
    resolver: Option<&AttachmentResolver>,
    preamble: Option<&str>,
) -> Result<Vec<Value>, String> {
    // The Rust helper rejects unknown attachment kinds before it calls Muse.
    for attachment in inputs.iter().flat_map(|i| &i.attachments) {
        if let ChatAttachmentType::Unknown(kind) = &attachment.kind {
            return Err(format!("Unsupported attachment type: {kind}"));
        }
    }
    let mut parts = Vec::new();
    if let Some(p) = preamble.filter(|p| !p.is_empty()) {
        parts.push(json!({"type":"text","text":p}));
    }
    let prefix = parts.len();
    let (mut declared, mut actual) = (0_u64, 0_u64);
    for input in inputs {
        let mut text = input.text.clone();
        let mut images = Vec::new();
        for attachment in &input.attachments {
            if attachment.kind != ChatAttachmentType::Image {
                return Err("Muse only supports image attachments".into());
            }
            let mime = attachment.mime_type.trim().to_lowercase();
            if !["image/png", "image/jpeg", "image/gif", "image/webp"].contains(&mime.as_str()) {
                return Err("Muse only supports PNG, JPEG, GIF, and WebP images".into());
            }
            if attachment.size_bytes > MAX_IMAGE_BYTES {
                return Err(LARGE.into());
            }
            declared = declared.saturating_add(attachment.size_bytes);
            if declared > MAX_TOTAL_IMAGE_BYTES
                || actual.saturating_add(attachment.size_bytes) > MAX_TOTAL_IMAGE_BYTES
            {
                return Err(TOTAL.into());
            }
            let path = resolver
                .and_then(|r| r(thread, attachment))
                .filter(|p| p.is_absolute())
                .ok_or("Muse image attachment is missing")?;
            let cap = MAX_IMAGE_BYTES.min(MAX_TOTAL_IMAGE_BYTES - actual);
            let bytes = read_image(&path, cap).map_err(|reason| {
                if reason == LARGE && cap < MAX_IMAGE_BYTES {
                    TOTAL
                } else {
                    reason
                }
            })?;
            actual += bytes.len() as u64;
            let context = format!(
                "[Attached image \"{}\" is saved at: {}]",
                attachment.name,
                path.to_string_lossy()
            );
            if !text.is_empty() {
                text.push_str("\n\n");
            }
            text.push_str(&context);
            images.push(json!({"type":"image","base64Data":encode_base64_standard(&bytes),"mediaType":mime}));
        }
        if !text.is_empty() {
            parts.push(json!({"type":"text","text":text}));
        }
        parts.extend(images);
    }
    if parts.len() == prefix {
        return Err("Muse needs text or an image".into());
    }
    Ok(parts)
}

/// The image's bytes ([read_regular_capped_no_follow]); an empty file is no image.
fn read_image(path: &Path, cap: u64) -> Result<Vec<u8>, &'static str> {
    if cap == 0 {
        return Err(LARGE);
    }
    match read_regular_capped_no_follow(path, cap) {
        Ok(bytes) if !bytes.is_empty() => Ok(bytes),
        Err(error) if error.kind() == ErrorKind::FileTooLarge => Err(LARGE),
        _ => Err(UNREADABLE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{ChatAttachment, InputId};
    use goat2_engine_api::EngineInputKind;
    use std::sync::Arc;
    fn input(text: &str, attachments: Vec<ChatAttachment>) -> EngineInput {
        EngineInput {
            kind: EngineInputKind::Prompt,
            input_id: InputId::from("i"),
            text: text.into(),
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            attachments,
        }
    }
    fn attachment(kind: ChatAttachmentType, mime: &str, size: u64) -> ChatAttachment {
        ChatAttachment {
            kind,
            id: "a".into(),
            name: "a.png".into(),
            mime_type: mime.into(),
            size_bytes: size,
            blob: None,
            duration_ms: None,
            width: None,
            height: None,
        }
    }
    #[test]
    fn text_and_attachment_rejections_match_helper() {
        let thread = ThreadId::from("t");
        assert_eq!(
            build_text_parts(&[input("", vec![])], Some("p")),
            Err("Muse needs text or an image".into())
        );
        assert_eq!(
            build_text_parts(&[input("hello", vec![])], Some("p")),
            Ok(vec![
                json!({"type":"text","text":"p"}),
                json!({"type":"text","text":"hello"})
            ])
        );
        assert_eq!(
            build_input_parts(
                &[input(
                    "",
                    vec![attachment(ChatAttachmentType::File, "text/plain", 4)]
                )],
                &thread,
                None,
                None
            ),
            Err("Muse only supports image attachments".into())
        );
        assert_eq!(
            build_input_parts(
                &[input(
                    "",
                    vec![attachment(ChatAttachmentType::Image, "image/svg+xml", 4)]
                )],
                &thread,
                None,
                None
            ),
            Err("Muse only supports PNG, JPEG, GIF, and WebP images".into())
        );
        assert_eq!(
            build_input_parts(
                &[input(
                    "",
                    vec![attachment(
                        ChatAttachmentType::Image,
                        "image/png",
                        MAX_IMAGE_BYTES + 1
                    )]
                )],
                &thread,
                None,
                None
            ),
            Err(LARGE.into())
        );
        assert_eq!(
            build_input_parts(
                &[input(
                    "",
                    vec![attachment(ChatAttachmentType::Image, "image/png", 4)]
                )],
                &thread,
                None,
                None
            ),
            Err("Muse image attachment is missing".into())
        );
    }
    #[test]
    fn relative_paths_are_refused() {
        let thread = ThreadId::from("t");
        let relative: AttachmentResolver = Arc::new(|_, _| Some("relative/a.png".into()));
        assert_eq!(
            build_input_parts(
                &[input(
                    "",
                    vec![attachment(ChatAttachmentType::Image, "image/png", 4)]
                )],
                &thread,
                Some(&relative),
                None
            ),
            Err("Muse image attachment is missing".into())
        );
    }

    #[test]
    fn encodes_image_and_rejects_non_files() -> Result<(), Box<dyn std::error::Error>> {
        let dir = std::env::temp_dir().join(format!("goat-muse-attachment-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let image = dir.join("image.png");
        std::fs::write(&image, [0x89, 0x50, 0x4e, 0x47])?;
        let path = image.clone();
        let resolver: AttachmentResolver = Arc::new(move |_, _| Some(path.clone()));
        let result = build_input_parts(
            &[input(
                "Inspect",
                vec![attachment(ChatAttachmentType::Image, " IMAGE/PNG ", 4)],
            )],
            &ThreadId::from("t"),
            Some(&resolver),
            Some("p"),
        );
        assert_eq!(
            result,
            Ok(vec![
                json!({"type":"text","text":"p"}),
                json!({"type":"text","text":format!("Inspect\n\n[Attached image \"a.png\" is saved at: {}]", image.display())}),
                json!({"type":"image","base64Data":"iVBORw==","mediaType":"image/png"})
            ])
        );
        let many = vec![attachment(ChatAttachmentType::Image, "image/png", MAX_IMAGE_BYTES); 5];
        assert_eq!(
            build_input_parts(
                &[input("", many)],
                &ThreadId::from("t"),
                Some(&resolver),
                None
            ),
            Err(TOTAL.into())
        );
        assert_eq!(read_image(&image, 3), Err(LARGE));
        assert_eq!(read_image(&image, 0), Err(LARGE));
        let empty = dir.join("empty.png");
        std::fs::write(&empty, [])?;
        assert_eq!(read_image(&empty, 100), Err(UNREADABLE));
        assert_eq!(read_image(&dir, 100), Err(UNREADABLE));
        #[cfg(unix)]
        {
            let link = dir.join("link");
            std::os::unix::fs::symlink(&image, &link)?;
            assert_eq!(read_image(&link, 100), Err(UNREADABLE));
        }
        std::fs::remove_dir_all(dir)?;
        Ok(())
    }
}
