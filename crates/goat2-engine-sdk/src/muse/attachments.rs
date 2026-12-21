//! Muse turn input construction, ported from `engines/muse/attachments.ts:167-270`.

use crate::attachments::AttachmentResolver;
use goat2_contracts::{ChatAttachmentType, ThreadId};
use goat2_engine_api::EngineInput;
use serde_json::{Value, json};
use std::{fs::OpenOptions, io::Read, path::Path};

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
            images.push(json!({"type":"image","base64Data":base64(&bytes),"mediaType":mime}));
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

/// Open the final component without following a symlink, inspect the handle, and bound the read.
fn read_image(path: &Path, cap: u64) -> Result<Vec<u8>, &'static str> {
    if cap == 0 {
        return Err(LARGE);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    } // FILE_FLAG_OPEN_REPARSE_POINT
    let file = options.open(path).map_err(|_| UNREADABLE)?;
    let metadata = file.metadata().map_err(|_| UNREADABLE)?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(UNREADABLE);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(UNREADABLE);
        }
    }
    if metadata.len() > cap {
        return Err(LARGE);
    }
    let mut bytes = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| UNREADABLE)?;
    if bytes.len() as u64 > cap {
        return Err(LARGE);
    }
    if bytes.is_empty() {
        return Err(UNREADABLE);
    }
    Ok(bytes)
}
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        result.push(char::from(ALPHABET[((n >> 18) & 63) as usize]));
        result.push(char::from(ALPHABET[((n >> 12) & 63) as usize]));
        result.push(if chunk.len() > 1 {
            char::from(ALPHABET[((n >> 6) & 63) as usize])
        } else {
            '='
        });
        result.push(if chunk.len() > 2 {
            char::from(ALPHABET[(n & 63) as usize])
        } else {
            '='
        });
    }
    result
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
    fn relative_paths_and_base64_padding() {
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
        assert_eq!(base64(&[0]), "AA==");
        assert_eq!(base64(&[0, 1]), "AAE=");
        assert_eq!(base64(&[0, 1, 2]), "AAEC");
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
