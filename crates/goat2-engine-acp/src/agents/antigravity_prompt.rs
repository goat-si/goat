//! What Antigravity receives for a turn's attachments.
//!
//! Images, audio, text files, and supported videos are sent inline when the runtime advertises the
//! matching ACP prompt capability (`image`, `audio`, `embeddedContext`); PDFs (and MP4 on the
//! legacy 1.4.5 runtime with a Gemini model) stay `resource_link`, and everything else stays
//! path-only (the turn text already names the saved path). The shared driver puts the text block
//! first.

use std::io::Read;
use std::path::Path;

use base64::Engine as _;
use goat2_contracts::{ChatAttachmentType, VideoInputCapabilities};
use serde_json::{Value, json};

use crate::flavor::PromptAttachment;
use crate::wire::InitializeInfo;

/// v1 `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES` (contracts chatAttachment.ts:15).
pub const PROVIDER_SEND_TURN_MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// v1 `PROVIDER_SEND_TURN_MAX_FILE_BYTES` (contracts chatAttachment.ts:17).
pub const PROVIDER_SEND_TURN_MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const ANTIGRAVITY_MAX_AUDIO_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;
pub const ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;
/// Cumulative raw decoded media cap enforced when inlining video attachments in one prompt.
pub const ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES: u64 = 30 * 1024 * 1024;
const ANTIGRAVITY_MAX_TEXT_ATTACHMENT_BYTES: u64 = 1024 * 1024;
const MAX_TOTAL_ATTACHMENT_BYTES: u64 = PROVIDER_SEND_TURN_MAX_FILE_BYTES;

const IMAGE_MIME_TYPES: [&str; 4] = ["image/bmp", "image/jpeg", "image/png", "image/webp"];
/// Canonical video MIME types supported natively via inline ACP `resource` blobs and aligned with
/// GOAT's shared video media registry.
pub const NATIVE_VIDEO_MIME_TYPES: [&str; 4] = [
    "video/mp4",
    "video/quicktime",
    "video/webm",
    "video/x-msvideo",
];
/// Video MIME types supported on the legacy 1.4.5 `resource_link` path.
pub const LEGACY_LINKED_VIDEO_MIME_TYPES: [&str; 1] = ["video/mp4"];
const GENERIC_BINARY_MIME_TYPES: [&str; 4] = [
    "",
    "application/octet-stream",
    "binary/octet-stream",
    "application/unknown",
];
const AUDIO_MIME_TYPES: [&str; 11] = [
    "audio/aac",
    "audio/flac",
    "audio/mp3",
    "audio/mpeg",
    "audio/mp4",
    "audio/m4a",
    "audio/x-m4a",
    "audio/ogg",
    "audio/wav",
    "audio/x-wav",
    "audio/webm",
];
const TEXT_MIME_TYPES: [&str; 8] = [
    "application/json",
    "application/ld+json",
    "application/javascript",
    "application/typescript",
    "application/xml",
    "application/yaml",
    "application/x-yaml",
    "application/x-sh",
];
const TEXT_FILE_EXTENSIONS: [&str; 47] = [
    ".txt", ".md", ".mdx", ".json", ".jsonl", ".yaml", ".yml", ".toml", ".xml", ".csv", ".tsv",
    ".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".html", ".css", ".scss", ".less", ".py", ".rs",
    ".go", ".java", ".kt", ".swift", ".c", ".h", ".cc", ".cpp", ".hpp", ".cs", ".rb", ".php",
    ".sh", ".bash", ".zsh", ".sql", ".graphql", ".svelte", ".vue", ".log", ".diff", ".patch",
    ".ini", ".conf",
];

/// v1 `isQualifiedAntigravityRelease` (:92-98): the release GOAT qualified for native range reads
/// and legacy linked video.
pub fn is_qualified_release(version: Option<&str>) -> bool {
    version.is_some_and(|v| v.trim() == "1.4.5")
}

/// v1 `antigravityModelAcceptsVideo` (:374-382): only Gemini takes video.
pub(crate) fn model_accepts_video(model: Option<(&str, Option<&str>)>) -> bool {
    model.is_some_and(|(id, name)| {
        id.to_ascii_lowercase().starts_with("gemini-")
            || name.is_some_and(|n| {
                let lower = n.to_ascii_lowercase();
                lower == "gemini"
                    || lower.starts_with("gemini")
                        && !lower[6..].starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
            })
    })
}

/// Video input capabilities for one model on an observed Antigravity runtime.
pub(crate) fn video_input_capabilities(
    agent_version: Option<&str>,
    prompt_embedded_context: bool,
    model: Option<(&str, Option<&str>)>,
    windows: bool,
) -> Option<VideoInputCapabilities> {
    if !model_accepts_video(model) {
        return None;
    }
    if is_qualified_release(agent_version) {
        if windows {
            return None;
        }
        return Some(VideoInputCapabilities {
            max_bytes: ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES,
            max_total_bytes: MAX_TOTAL_ATTACHMENT_BYTES,
            mime_types: LEGACY_LINKED_VIDEO_MIME_TYPES
                .iter()
                .map(|m| (*m).to_owned())
                .collect(),
        });
    }
    if !prompt_embedded_context {
        return None;
    }
    Some(VideoInputCapabilities {
        max_bytes: ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES,
        max_total_bytes: ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES,
        mime_types: NATIVE_VIDEO_MIME_TYPES
            .iter()
            .map(|m| (*m).to_owned())
            .collect(),
    })
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy().to_ascii_lowercase()))
        .unwrap_or_default()
}

fn canonical_video_mime(mime: &str, name: &str) -> Option<&'static str> {
    match mime {
        "video/mp4" | "video/x-m4v" => Some("video/mp4"),
        "video/quicktime" | "video/mov" => Some("video/quicktime"),
        "video/webm" => Some("video/webm"),
        "video/x-msvideo" | "video/avi" => Some("video/x-msvideo"),
        other if GENERIC_BINARY_MIME_TYPES.contains(&other) => match extension(name).as_str() {
            ".mp4" | ".m4v" => Some("video/mp4"),
            ".mov" => Some("video/quicktime"),
            ".webm" => Some("video/webm"),
            ".avi" => Some("video/x-msvideo"),
            _ => None,
        },
        _ => None,
    }
}

/// Basic ISO BMFF / QuickTime container header check: walks leading top-level boxes so QuickTime
/// files starting with `wide` or `free` before `ftyp`/`moov` pass while corrupt/text files fail.
fn is_valid_isobmff(bytes: &[u8]) -> bool {
    const LEADING_BOXES: [&[u8; 4]; 7] = [
        b"wide", b"free", b"skip", b"mdat", b"pnot", b"uuid", b"meta",
    ];
    let mut offset = 0usize;
    for _ in 0..16 {
        let Some(header) = bytes.get(offset..offset + 8) else {
            return false;
        };
        let size32 = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
        let box_type: [u8; 4] = [header[4], header[5], header[6], header[7]];
        if !box_type.iter().all(|b| (0x20..=0x7e).contains(b)) {
            return false;
        }
        let box_len: usize = if size32 == 0 {
            bytes.len() - offset
        } else if size32 == 1 {
            let Some(ext) = bytes.get(offset + 8..offset + 16) else {
                return false;
            };
            let ext_len = u64::from_be_bytes([
                ext[0], ext[1], ext[2], ext[3], ext[4], ext[5], ext[6], ext[7],
            ]);
            if ext_len < 16 {
                return false;
            }
            usize::try_from(ext_len).unwrap_or(usize::MAX)
        } else {
            if size32 < 8 {
                return false;
            }
            size32 as usize
        };
        if &box_type == b"ftyp" || &box_type == b"moov" {
            return true;
        }
        if !LEADING_BOXES.contains(&&box_type) {
            return false;
        }
        let Some(next) = offset.checked_add(box_len) else {
            return false;
        };
        if next >= bytes.len() {
            return false;
        }
        offset = next;
    }
    false
}

fn is_valid_webm(bytes: &[u8]) -> bool {
    if bytes.len() < 16 || bytes[..4] != [0x1A, 0x45, 0xDF, 0xA3] {
        return false;
    }
    let window = &bytes[..bytes.len().min(256)];
    window.windows(4).any(|w| w.eq_ignore_ascii_case(b"webm"))
}

fn is_valid_avi(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"AVI "
}

fn is_valid_video_container(mime: &str, bytes: &[u8]) -> bool {
    match mime {
        "video/mp4" | "video/quicktime" => is_valid_isobmff(bytes),
        "video/webm" => is_valid_webm(bytes),
        "video/x-msvideo" => is_valid_avi(bytes),
        _ => false,
    }
}

/// v1 TextDecoder with a BOM-chosen encoding (:574-587); None for other encodings or binary.
fn decode_text(bytes: &[u8]) -> Option<String> {
    let utf16 = |rest: &[u8], little: bool| -> Option<String> {
        if !rest.len().is_multiple_of(2) {
            return None;
        }
        let units = rest.chunks(2).map(|pair| {
            if little {
                u16::from_le_bytes([pair[0], pair[1]])
            } else {
                u16::from_be_bytes([pair[0], pair[1]])
            }
        });
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .ok()
    };
    let text = match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, true)?,
        [0xfe, 0xff, rest @ ..] => utf16(rest, false)?,
        _ => {
            let text = std::str::from_utf8(bytes).ok()?;
            text.strip_prefix('\u{feff}').unwrap_or(text).to_owned()
        }
    };
    (!text.contains('\0')).then_some(text)
}

fn normalized_mime(raw: &str) -> String {
    raw.split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// Sum raw bytes of eligible inline images and audio in this prompt so video budget checks never
/// push total inline media past `ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES` regardless of order.
fn reserved_non_video_inline_media_bytes(
    init: &InitializeInfo,
    attachments: &[PromptAttachment<'_>],
) -> u64 {
    let mut reserved = 0u64;
    for PromptAttachment { attachment, path } in attachments {
        let Some(path) = path else {
            continue;
        };
        let Ok(info) = std::fs::metadata(path) else {
            continue;
        };
        if !info.is_file() {
            continue;
        }
        let mime = normalized_mime(&attachment.mime_type);
        let inline_image = attachment.kind == ChatAttachmentType::Image
            && init.prompt_image
            && IMAGE_MIME_TYPES.contains(&mime.as_str())
            && info.len() <= PROVIDER_SEND_TURN_MAX_IMAGE_BYTES;
        let inline_audio = attachment.kind == ChatAttachmentType::File
            && init.prompt_audio
            && AUDIO_MIME_TYPES.contains(&mime.as_str())
            && info.len() <= ANTIGRAVITY_MAX_AUDIO_ATTACHMENT_BYTES;
        if inline_image || inline_audio {
            reserved = reserved.saturating_add(info.len());
        }
    }
    reserved
}

/// The content blocks after the text for `attachments`.
/// `current_model` is the session's model id and display name; `windows` keeps legacy 1.4.5 linked
/// video path-only (modern inline video blobs work on every OS).
pub fn attachment_blocks(
    init: &InitializeInfo,
    current_model: Option<(&str, Option<&str>)>,
    attachments: &[PromptAttachment<'_>],
    windows: bool,
) -> Result<Vec<Value>, String> {
    let mut blocks = Vec::new();
    let mut total: u64 = 0;
    let legacy_release = is_qualified_release(init.agent_version.as_deref());
    let model_takes_video = model_accepts_video(current_model);
    let reserved_inline_media = reserved_non_video_inline_media_bytes(init, attachments);
    let mut inline_video_bytes: u64 = 0;
    for PromptAttachment { attachment, path } in attachments {
        let name = attachment.name.as_str();
        let mime = normalized_mime(&attachment.mime_type);
        let is_file = attachment.kind == ChatAttachmentType::File;
        let image = attachment.kind == ChatAttachmentType::Image
            && IMAGE_MIME_TYPES.contains(&mime.as_str());
        let audio = is_file && AUDIO_MIME_TYPES.contains(&mime.as_str());
        let pdf = is_file
            && (matches!(mime.as_str(), "application/pdf" | "application/x-pdf")
                || GENERIC_BINARY_MIME_TYPES.contains(&mime.as_str()) && extension(name) == ".pdf");
        let text_file = is_file
            && !audio
            && !pdf
            && (mime.starts_with("text/")
                || TEXT_MIME_TYPES.contains(&mime.as_str())
                || TEXT_FILE_EXTENSIONS.contains(&extension(name).as_str()));
        let video_mime = if is_file && !audio && !pdf && !text_file {
            canonical_video_mime(&mime, name)
        } else {
            None
        };
        let legacy_video_link =
            legacy_release && !windows && model_takes_video && is_file && mime == "video/mp4";
        let inline_video = if !legacy_release && init.prompt_embedded_context && model_takes_video {
            video_mime
        } else {
            None
        };
        let path_only = (attachment.kind == ChatAttachmentType::Image
            && (!image || !init.prompt_image))
            || (is_file
                && if audio {
                    !init.prompt_audio
                } else if pdf || text_file {
                    !init.prompt_embedded_context
                } else {
                    !legacy_video_link && inline_video.is_none()
                });
        let Some(path) = path else {
            return Err(format!("Invalid attachment '{name}'."));
        };
        let unreadable = || format!("Could not read attachment '{name}'.");
        let info = std::fs::metadata(path).map_err(|_| unreadable())?;
        if !info.is_file() {
            return Err(unreadable());
        }
        if path_only {
            continue;
        }
        let size = info.len();
        if let Some(video_mime) = inline_video {
            if size == 0
                || size > ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES
                || reserved_inline_media
                    .saturating_add(inline_video_bytes)
                    .saturating_add(size)
                    > ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES
                || total.saturating_add(size) > MAX_TOTAL_ATTACHMENT_BYTES
            {
                continue;
            }
            let uri = url::Url::from_file_path(path)
                .map_err(|_| format!("Invalid attachment '{name}'."))?
                .to_string();
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .and_then(|file| {
                    file.take(ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES + 1)
                        .read_to_end(&mut bytes)
                })
                .map_err(|_| unreadable())?;
            let read_len = bytes.len() as u64;
            if read_len == 0
                || read_len > ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES
                || reserved_inline_media
                    .saturating_add(inline_video_bytes)
                    .saturating_add(read_len)
                    > ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES
                || total.saturating_add(read_len) > MAX_TOTAL_ATTACHMENT_BYTES
            {
                continue;
            }
            if !is_valid_video_container(video_mime, &bytes) {
                continue;
            }
            total += read_len;
            inline_video_bytes += read_len;
            let blob = base64::engine::general_purpose::STANDARD.encode(&bytes);
            blocks.push(json!({
                "type": "resource",
                "resource": {
                    "uri": uri,
                    "mimeType": video_mime,
                    "blob": blob,
                }
            }));
            continue;
        }
        let limit = if image {
            PROVIDER_SEND_TURN_MAX_IMAGE_BYTES
        } else if audio {
            ANTIGRAVITY_MAX_AUDIO_ATTACHMENT_BYTES
        } else if pdf {
            MAX_TOTAL_ATTACHMENT_BYTES
        } else if legacy_video_link {
            ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES
        } else {
            ANTIGRAVITY_MAX_TEXT_ATTACHMENT_BYTES
        };
        if is_file && (size > limit || total + size > MAX_TOTAL_ATTACHMENT_BYTES) {
            continue;
        }
        if pdf {
            let mut header = Vec::new();
            std::fs::File::open(path)
                .and_then(|file| file.take(1024).read_to_end(&mut header))
                .map_err(|_| unreadable())?;
            if !header.windows(5).any(|window| window == b"%PDF-") {
                continue;
            }
            let canonical = std::fs::canonicalize(path).map_err(|_| unreadable())?;
            let uri = url::Url::from_file_path(canonical).map_err(|_| unreadable())?;
            total += size;
            blocks.push(json!({"type": "resource_link", "uri": uri.as_str(), "name": name, "mimeType": "application/pdf", "size": size}));
            continue;
        }
        total += size;
        if size > limit || total > MAX_TOTAL_ATTACHMENT_BYTES {
            return Err(format!(
                "Image '{name}' is too large. Antigravity accepts images up to 10 MiB and 50 MiB of native attachments per message."
            ));
        }
        let uri = url::Url::from_file_path(path)
            .map_err(|_| format!("Invalid attachment '{name}'."))?
            .to_string();
        if legacy_video_link {
            blocks.push(json!({"type": "resource_link", "uri": uri, "name": name, "mimeType": mime, "size": size}));
            continue;
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
            .map_err(|_| unreadable())?;
        total = total + bytes.len() as u64 - size;
        if bytes.len() as u64 > limit || total > MAX_TOTAL_ATTACHMENT_BYTES {
            return Err(format!(
                "Attachment '{name}' changed while being read and is too large."
            ));
        }
        let data = || base64::engine::general_purpose::STANDARD.encode(&bytes);
        if image {
            blocks.push(json!({"type": "image", "data": data(), "mimeType": mime}));
        } else if audio {
            blocks.push(json!({"type": "audio", "data": data(), "mimeType": mime}));
        } else {
            // Other encodings and binary data stay path-only; the agent reads them itself.
            let Some(text) = decode_text(&bytes) else {
                total -= bytes.len() as u64;
                continue;
            };
            blocks.push(json!({"type": "resource", "resource": {"uri": uri, "mimeType": mime, "text": text}}));
        }
    }
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ChatAttachment;

    fn attachment(kind: ChatAttachmentType, name: &str, mime: &str) -> ChatAttachment {
        ChatAttachment {
            kind,
            id: name.into(),
            name: name.into(),
            mime_type: mime.into(),
            size_bytes: 0,
            blob: None,
        }
    }

    fn pdf_blocks(name: &str, mime: &str, path: &Path) -> Result<Vec<Value>, String> {
        let init = InitializeInfo {
            prompt_embedded_context: true,
            ..Default::default()
        };
        let item = attachment(ChatAttachmentType::File, name, mime);
        attachment_blocks(
            &init,
            None,
            &[PromptAttachment {
                attachment: &item,
                path: Some(path),
            }],
            false,
        )
    }

    #[test]
    fn pdf_generic_binary_mime_is_linked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Report.PDF");
        std::fs::write(&path, b"prefix%PDF-1.7\n").unwrap();
        for mime in [
            "",
            "application/octet-stream",
            "binary/octet-stream",
            "application/unknown",
        ] {
            let blocks = pdf_blocks("Report.PDF", mime, &path).unwrap();
            assert_eq!(blocks.len(), 1, "mime: {mime}");
            assert_eq!(blocks[0]["type"], "resource_link");
            assert_eq!(blocks[0]["mimeType"], "application/pdf");
        }
    }

    #[cfg(unix)]
    #[test]
    fn pdf_link_uri_is_canonical() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target");
        std::fs::create_dir(&target).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let path = link.join("doc.pdf");
        std::fs::write(&path, b"%PDF-1.7\n").unwrap();
        let blocks = pdf_blocks("doc.pdf", "application/pdf", &path).unwrap();
        let uri = blocks[0]["uri"].as_str().unwrap();
        assert!(uri.starts_with("file://"));
        assert_eq!(
            uri,
            url::Url::from_file_path(std::fs::canonicalize(&path).unwrap())
                .unwrap()
                .as_str()
        );
    }

    #[test]
    fn pdf_invalid_signature_is_path_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.pdf");
        std::fs::write(&path, b"not a pdf").unwrap();
        assert!(
            pdf_blocks("x.pdf", "application/pdf", &path)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn pdf_signature_must_fit_in_first_1024_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.pdf");
        let mut bytes = vec![b'x'; 1019];
        bytes.extend_from_slice(b"%PDF-");
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(
            pdf_blocks("doc.pdf", "application/pdf", &path)
                .unwrap()
                .len(),
            1
        );
        bytes.insert(0, b'x');
        std::fs::write(&path, &bytes).unwrap();
        assert!(
            pdf_blocks("doc.pdf", "application/pdf", &path)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn pdf_missing_file_fails_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.pdf");
        assert_eq!(
            pdf_blocks("doc.pdf", "application/pdf", &path).unwrap_err(),
            "Could not read attachment 'doc.pdf'."
        );
    }

    #[test]
    fn pdf_x_pdf_mime_is_linked() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("doc.pdf");
        std::fs::write(&path, b"%PDF-1.7\n").unwrap();
        let blocks = pdf_blocks("doc.pdf", " Application/X-PDF; charset=binary", &path).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["mimeType"], "application/pdf");
    }

    #[test]
    fn inline_what_the_agent_takes_and_link_pdfs() {
        let dir = tempfile::tempdir().unwrap();
        let png = dir.path().join("a.png");
        std::fs::write(&png, [1u8, 2, 3]).unwrap();
        let notes = dir.path().join("notes.md");
        std::fs::write(&notes, "# hi").unwrap();
        let pdf = dir.path().join("doc.pdf");
        std::fs::write(&pdf, b"%PDF-1.7\n").unwrap();
        let gif = dir.path().join("a.gif");
        std::fs::write(&gif, b"GIF").unwrap();
        let bin = dir.path().join("blob.txt");
        std::fs::write(&bin, [0u8, 1]).unwrap();
        let init = InitializeInfo {
            prompt_image: true,
            prompt_audio: true,
            prompt_embedded_context: true,
            ..Default::default()
        };
        let items = [
            attachment(ChatAttachmentType::Image, "a.png", "image/png"),
            attachment(
                ChatAttachmentType::File,
                "notes.md",
                "application/octet-stream",
            ),
            attachment(ChatAttachmentType::File, "doc.pdf", "application/pdf"),
            attachment(ChatAttachmentType::Image, "a.gif", "image/gif"),
            attachment(ChatAttachmentType::File, "blob.txt", "text/plain"),
        ];
        let paths = [&png, &notes, &pdf, &gif, &bin];
        let list: Vec<PromptAttachment<'_>> = items
            .iter()
            .zip(paths)
            .map(|(attachment, path)| PromptAttachment {
                attachment,
                path: Some(path.as_path()),
            })
            .collect();
        let blocks = attachment_blocks(&init, None, &list, false).unwrap();
        let kinds: Vec<&str> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["image", "resource", "resource_link"]);
        assert_eq!(blocks[0]["data"], "AQID");
        assert_eq!(blocks[1]["resource"]["text"], "# hi");
        assert!(blocks[2]["uri"].as_str().unwrap().starts_with("file://"));

        let no_embed = InitializeInfo {
            prompt_image: true,
            ..Default::default()
        };
        assert_eq!(
            attachment_blocks(&no_embed, None, &list[1..3], false).unwrap(),
            Vec::<Value>::new()
        );
        let missing = [PromptAttachment {
            attachment: &items[0],
            path: None,
        }];
        assert_eq!(
            attachment_blocks(&init, None, &missing, false).unwrap_err(),
            "Invalid attachment 'a.png'."
        );
    }

    #[test]
    fn video_needs_the_qualified_runtime_and_gemini() {
        assert!(model_accepts_video(Some(("gemini-3.8-pro", None))));
        assert!(model_accepts_video(Some(("agy-model", Some("Gemini 3.8")))));
        assert!(!model_accepts_video(Some(("agy-model", Some("Claude")))));
        assert!(!model_accepts_video(Some(("agy-model", Some("Geminix")))));
        assert!(is_qualified_release(Some(" 1.4.5 ")));
        assert!(!is_qualified_release(Some("1.5.0")));
    }

    fn minimal_mp4() -> Vec<u8> {
        let mut out = Vec::new();
        // 20-byte ftyp box (isom)
        out.extend_from_slice(&20u32.to_be_bytes());
        out.extend_from_slice(b"ftypisom");
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(b"isom");
        // 8-byte moov box
        out.extend_from_slice(&8u32.to_be_bytes());
        out.extend_from_slice(b"moov");
        out
    }

    fn minimal_mov_with_leading_wide() -> Vec<u8> {
        let mut out = Vec::new();
        // 8-byte wide box before moov (common in QuickTime exports)
        out.extend_from_slice(&8u32.to_be_bytes());
        out.extend_from_slice(b"wide");
        out.extend_from_slice(&8u32.to_be_bytes());
        out.extend_from_slice(b"moov");
        out
    }

    fn minimal_webm() -> Vec<u8> {
        let mut out = vec![0x1A, 0x45, 0xDF, 0xA3, 0x9F, 0x42, 0x82, 0x84];
        out.extend_from_slice(b"webm");
        out.extend_from_slice(&[0x42, 0x87, 0x81, 0x04, 0x42, 0x85, 0x81, 0x02]);
        out
    }

    fn minimal_avi() -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&12u32.to_le_bytes());
        out.extend_from_slice(b"AVI LIST");
        out
    }

    #[test]
    fn native_inline_video_emits_acp_blob_resource_for_supported_containers() {
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("clip.mp4");
        let mov = dir.path().join("iphone.mov");
        let webm = dir.path().join("screen.webm");
        let avi = dir.path().join("capture.avi");
        let generic_mp4 = dir.path().join("unnamed.mp4");
        let mkv = dir.path().join("unsupported.mkv");
        let audio_webm = dir.path().join("voice.webm");

        std::fs::write(&mp4, minimal_mp4()).unwrap();
        std::fs::write(&mov, minimal_mov_with_leading_wide()).unwrap();
        std::fs::write(&webm, minimal_webm()).unwrap();
        std::fs::write(&avi, minimal_avi()).unwrap();
        std::fs::write(&generic_mp4, minimal_mp4()).unwrap();
        std::fs::write(&mkv, minimal_webm()).unwrap();
        std::fs::write(&audio_webm, minimal_webm()).unwrap();

        let init = InitializeInfo {
            agent_version: Some("1.6.0".into()),
            prompt_image: true,
            prompt_audio: true,
            prompt_embedded_context: true,
            ..Default::default()
        };
        let items = [
            attachment(ChatAttachmentType::File, "clip.mp4", "video/mp4"),
            attachment(ChatAttachmentType::File, "iphone.mov", "video/quicktime"),
            attachment(ChatAttachmentType::File, "screen.webm", "video/webm"),
            attachment(ChatAttachmentType::File, "capture.avi", "video/avi"),
            attachment(
                ChatAttachmentType::File,
                "unnamed.mp4",
                "application/octet-stream",
            ),
            attachment(
                ChatAttachmentType::File,
                "unsupported.mkv",
                "video/x-matroska",
            ),
            attachment(ChatAttachmentType::File, "voice.webm", "audio/webm"),
        ];
        let paths = [&mp4, &mov, &webm, &avi, &generic_mp4, &mkv, &audio_webm];
        let list: Vec<PromptAttachment<'_>> = items
            .iter()
            .zip(paths)
            .map(|(attachment, path)| PromptAttachment {
                attachment,
                path: Some(path.as_path()),
            })
            .collect();

        // Works identically on Windows (`windows = true`) because bytes are inlined.
        let blocks = attachment_blocks(&init, Some(("gemini-4-neon", None)), &list, true).unwrap();
        assert_eq!(blocks.len(), 6);
        for block in &blocks {
            serde_json::from_value::<agent_client_protocol::v1::schema::ContentBlock>(
                block.clone(),
            )
            .expect("every emitted block must deserialize into ACP ContentBlock");
        }
        assert_eq!(blocks[0]["type"], "resource");
        assert_eq!(blocks[0]["resource"]["mimeType"], "video/mp4");
        assert_eq!(
            blocks[0]["resource"]["blob"],
            base64::engine::general_purpose::STANDARD.encode(minimal_mp4())
        );
        assert_eq!(blocks[1]["resource"]["mimeType"], "video/quicktime");
        assert_eq!(blocks[2]["resource"]["mimeType"], "video/webm");
        assert_eq!(blocks[3]["resource"]["mimeType"], "video/x-msvideo");
        assert_eq!(blocks[4]["resource"]["mimeType"], "video/mp4");
        // audio/webm stays audio, mkv stayed path-only (skipped).
        assert_eq!(blocks[5]["type"], "audio");
        assert_eq!(blocks[5]["mimeType"], "audio/webm");
    }

    #[test]
    fn video_guards_fail_closed_to_path_only_without_breaking_turn() {
        let dir = tempfile::tempdir().unwrap();
        let corrupt = dir.path().join("corrupt.mp4");
        let empty = dir.path().join("empty.mp4");
        let valid = dir.path().join("valid.mp4");
        std::fs::write(&corrupt, b"not an mp4 file at all").unwrap();
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&valid, minimal_mp4()).unwrap();

        let init = InitializeInfo {
            agent_version: Some("1.6.0".into()),
            prompt_image: true,
            prompt_embedded_context: true,
            ..Default::default()
        };
        let items = [
            attachment(ChatAttachmentType::File, "corrupt.mp4", "video/mp4"),
            attachment(ChatAttachmentType::File, "empty.mp4", "video/mp4"),
            attachment(ChatAttachmentType::File, "valid.mp4", "video/mp4"),
        ];
        let paths = [&corrupt, &empty, &valid];
        let list: Vec<PromptAttachment<'_>> = items
            .iter()
            .zip(paths)
            .map(|(attachment, path)| PromptAttachment {
                attachment,
                path: Some(path.as_path()),
            })
            .collect();

        let blocks = attachment_blocks(&init, Some(("gemini-4-neon", None)), &list, false).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0]["type"], "resource");
        assert_eq!(blocks[0]["resource"]["mimeType"], "video/mp4");

        // Non-Gemini model -> path-only.
        let non_gemini =
            attachment_blocks(&init, Some(("claude-opus", Some("Claude"))), &list, false).unwrap();
        assert!(non_gemini.is_empty());

        // Missing embeddedContext -> path-only.
        let no_embed = InitializeInfo {
            agent_version: Some("1.6.0".into()),
            prompt_embedded_context: false,
            ..Default::default()
        };
        assert!(
            attachment_blocks(&no_embed, Some(("gemini-4-neon", None)), &list, false)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn video_inline_budget_respects_20mb_item_and_30mb_cumulative_cap() {
        let dir = tempfile::tempdir().unwrap();
        let vid1 = dir.path().join("a.mp4");
        let vid2 = dir.path().join("b.mp4");
        let big_img = dir.path().join("photo.png");

        // 16 MiB valid MP4 + 16 MiB valid MP4 => first inlined, second exceeds 30 MiB cumulative.
        let mut payload_16m = minimal_mp4();
        payload_16m.resize(16 * 1024 * 1024, 0);
        std::fs::write(&vid1, &payload_16m).unwrap();
        std::fs::write(&vid2, &payload_16m).unwrap();

        // 9 MiB image after video: 16 + 9 = 25 MiB <= 30 MiB, both pass; with a 22 MiB video + 9 MiB image, video skips.
        let mut img_9m = vec![0x89, b'P', b'N', b'G'];
        img_9m.resize(9 * 1024 * 1024, 0);
        std::fs::write(&big_img, &img_9m).unwrap();

        let init = InitializeInfo {
            agent_version: Some("1.6.0".into()),
            prompt_image: true,
            prompt_embedded_context: true,
            ..Default::default()
        };
        let a1 = attachment(ChatAttachmentType::File, "a.mp4", "video/mp4");
        let a2 = attachment(ChatAttachmentType::File, "b.mp4", "video/mp4");
        let img = attachment(ChatAttachmentType::Image, "photo.png", "image/png");
        let list = [
            PromptAttachment {
                attachment: &a1,
                path: Some(&vid1),
            },
            PromptAttachment {
                attachment: &a2,
                path: Some(&vid2),
            },
            PromptAttachment {
                attachment: &img,
                path: Some(&big_img),
            },
        ];
        let blocks = attachment_blocks(&init, Some(("gemini-4-neon", None)), &list, false).unwrap();
        // a.mp4 (16 MiB) + photo.png (9 MiB) = 25 MiB <= 30 MiB; b.mp4 skipped cleanly.
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], "resource");
        assert_eq!(blocks[1]["type"], "image");

        // Single video > 20 MiB fails closed to path-only without aborting the turn.
        let oversized = dir.path().join("over20m.mp4");
        let mut payload_over = minimal_mp4();
        payload_over.resize(ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES as usize + 1, 0);
        std::fs::write(&oversized, &payload_over).unwrap();
        let a_over = attachment(ChatAttachmentType::File, "over20m.mp4", "video/mp4");
        let over_blocks = attachment_blocks(
            &init,
            Some(("gemini-4-neon", None)),
            &[PromptAttachment {
                attachment: &a_over,
                path: Some(&oversized),
            }],
            false,
        )
        .unwrap();
        assert!(over_blocks.is_empty());
    }

    #[test]
    fn legacy_1_4_5_keeps_resource_link_for_mp4_off_windows() {
        let dir = tempfile::tempdir().unwrap();
        let mp4 = dir.path().join("clip.mp4");
        std::fs::write(&mp4, minimal_mp4()).unwrap();
        let init = InitializeInfo {
            agent_version: Some("1.4.5".into()),
            prompt_embedded_context: true,
            ..Default::default()
        };
        let a = attachment(ChatAttachmentType::File, "clip.mp4", "video/mp4");
        let list = [PromptAttachment {
            attachment: &a,
            path: Some(&mp4),
        }];
        let mac = attachment_blocks(&init, Some(("gemini-3.8-pro", None)), &list, false).unwrap();
        assert_eq!(mac.len(), 1);
        assert_eq!(mac[0]["type"], "resource_link");
        let win = attachment_blocks(&init, Some(("gemini-3.8-pro", None)), &list, true).unwrap();
        assert!(win.is_empty());
    }
}
