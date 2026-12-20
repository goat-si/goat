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
/// Cumulative raw media budget for inline audio and video in one prompt (24 MiB raw is 32 MiB
/// once base64-encoded). Images are inlined first and count toward it, but are bounded by their
/// own per-image and per-message caps; audio or video that would exceed it stays path-only without
/// aborting the turn. Advertised as `max_total_bytes` of the model's audio and video input.
pub const ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES: u64 = 24 * 1024 * 1024;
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

pub(crate) fn model_accepts_audio(model: Option<(&str, Option<&str>)>) -> bool {
    model_accepts_video(model)
}

const ANTIGRAVITY_NATIVE_AUDIO_MIME_TYPES: [&str; 7] = [
    "audio/wav",
    "audio/mpeg",
    "audio/mp4",
    "audio/webm",
    "audio/ogg",
    "audio/flac",
    "audio/aac",
];

pub(crate) fn audio_input_capabilities(
    prompt_audio: bool,
    model: Option<(&str, Option<&str>)>,
) -> Option<goat2_contracts::AudioInputCapabilities> {
    (prompt_audio && model_accepts_audio(model)).then(|| goat2_contracts::AudioInputCapabilities {
        max_bytes: ANTIGRAVITY_MAX_AUDIO_ATTACHMENT_BYTES,
        max_total_bytes: ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES,
        mime_types: ANTIGRAVITY_NATIVE_AUDIO_MIME_TYPES
            .map(str::to_owned)
            .into(),
    })
}

#[derive(Clone, Copy)]
enum Kind {
    Image,
    Audio(&'static str),
    Video(&'static str),
    Pdf,
    LinkedVideo,
    Text,
}

fn read_bounded(path: &Path, limit: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(limit)
        .read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Admit images, then audio, then video. Slots retain attachment order even when the
/// original input placed lower priority media first.
pub fn attachment_blocks(
    init: &InitializeInfo,
    current_model: Option<(&str, Option<&str>)>,
    attachments: &[PromptAttachment<'_>],
    windows: bool,
) -> Result<Vec<Value>, String> {
    use goat2_engine_api::audio::{canonical_audio_mime, is_valid_audio_header};
    let legacy = is_qualified_release(init.agent_version.as_deref());
    let video_ok = model_accepts_video(current_model);
    let audio_ok = init.prompt_audio && model_accepts_audio(current_model);
    let mut slots = vec![None; attachments.len()];
    let mut plan = Vec::new();
    for (index, PromptAttachment { attachment, path }) in attachments.iter().enumerate() {
        let name = attachment.name.as_str();
        let path = path.ok_or_else(|| format!("Invalid attachment '{name}'."))?;
        let unreadable = || format!("Could not read attachment '{name}'.");
        let info = std::fs::metadata(path).map_err(|_| unreadable())?;
        if !info.is_file() {
            return Err(unreadable());
        }
        let mime = normalized_mime(&attachment.mime_type);
        let kind = match attachment.kind {
            ChatAttachmentType::Image
                if init.prompt_image && IMAGE_MIME_TYPES.contains(&mime.as_str()) =>
            {
                Kind::Image
            }
            ChatAttachmentType::File => {
                if let Some(video) = canonical_video_mime(&mime, name) {
                    if legacy && !windows && video_ok && mime == "video/mp4" {
                        Kind::LinkedVideo
                    } else if !legacy && init.prompt_embedded_context && video_ok {
                        Kind::Video(video)
                    } else {
                        continue;
                    }
                } else if let Some(audio) = canonical_audio_mime(&mime, name, true)
                    .filter(|m| ANTIGRAVITY_NATIVE_AUDIO_MIME_TYPES.contains(m))
                {
                    if !audio_ok {
                        continue;
                    }
                    Kind::Audio(audio)
                } else if !init.prompt_embedded_context {
                    continue;
                } else if matches!(mime.as_str(), "application/pdf" | "application/x-pdf")
                    || GENERIC_BINARY_MIME_TYPES.contains(&mime.as_str())
                        && extension(name) == ".pdf"
                {
                    Kind::Pdf
                } else if mime.starts_with("text/")
                    || TEXT_MIME_TYPES.contains(&mime.as_str())
                    || TEXT_FILE_EXTENSIONS.contains(&extension(name).as_str())
                {
                    Kind::Text
                } else {
                    continue;
                }
            }
            _ => continue,
        };
        plan.push((index, kind, name, path, mime, info.len()));
    }
    plan.sort_by_key(|(_, kind, ..)| match kind {
        Kind::Image => 0,
        Kind::Audio(_) => 1,
        Kind::Video(_) => 2,
        _ => 3,
    });
    let mut total = 0;
    let mut inline_media_bytes = 0;
    for (index, kind, name, path, mime, size) in plan {
        let unreadable = || format!("Could not read attachment '{name}'.");
        let uri = || {
            url::Url::from_file_path(path)
                .map(|url| url.to_string())
                .map_err(|_| format!("Invalid attachment '{name}'."))
        };
        let limit = match kind {
            Kind::Image => PROVIDER_SEND_TURN_MAX_IMAGE_BYTES,
            Kind::Audio(_) => ANTIGRAVITY_MAX_AUDIO_ATTACHMENT_BYTES,
            Kind::Video(_) | Kind::LinkedVideo => ANTIGRAVITY_MAX_VIDEO_ATTACHMENT_BYTES,
            Kind::Pdf => MAX_TOTAL_ATTACHMENT_BYTES,
            Kind::Text => ANTIGRAVITY_MAX_TEXT_ATTACHMENT_BYTES,
        };
        if size > limit || total + size > MAX_TOTAL_ATTACHMENT_BYTES {
            if matches!(kind, Kind::Image) {
                return Err(format!(
                    "Image '{name}' is too large. Antigravity accepts images up to 10 MiB and 50 MiB of native attachments per message."
                ));
            }
            continue;
        }
        let block = match kind {
            Kind::Pdf => {
                let header = read_bounded(path, 1024).map_err(|_| unreadable())?;
                if !header.windows(5).any(|w| w == b"%PDF-") {
                    continue;
                }
                let canonical = std::fs::canonicalize(path).map_err(|_| unreadable())?;
                let uri = url::Url::from_file_path(canonical).map_err(|_| unreadable())?;
                total += size;
                json!({"type":"resource_link","uri":uri.as_str(),"name":name,"mimeType":"application/pdf","size":size})
            }
            Kind::LinkedVideo => {
                total += size;
                json!({"type":"resource_link","uri":uri()?,"name":name,"mimeType":mime,"size":size})
            }
            _ => {
                let limited = matches!(kind, Kind::Audio(_) | Kind::Video(_));
                let fits = |len| {
                    len > 0
                        && len <= limit
                        && inline_media_bytes + len <= ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES
                        && total + len <= MAX_TOTAL_ATTACHMENT_BYTES
                };
                if limited && !fits(size) {
                    continue;
                }
                let bytes = read_bounded(path, limit + 1).map_err(|_| unreadable())?;
                let len = bytes.len() as u64;
                if limited && (len != size || !fits(len)) {
                    continue;
                }
                if len > limit || total + len > MAX_TOTAL_ATTACHMENT_BYTES {
                    return Err(format!(
                        "Attachment '{name}' changed while being read and is too large."
                    ));
                }
                let data = || base64::engine::general_purpose::STANDARD.encode(&bytes);
                let block = match kind {
                    Kind::Image => json!({"type":"image","data":data(),"mimeType":mime}),
                    Kind::Audio(audio) if is_valid_audio_header(audio, &bytes) => {
                        json!({"type":"audio","data":data(),"mimeType":audio})
                    }
                    Kind::Video(video) if is_valid_video_container(video, &bytes) => {
                        json!({"type":"resource","resource":{"uri":uri()?,"mimeType":video,"blob":data()}})
                    }
                    Kind::Text => {
                        let Some(text) = decode_text(&bytes) else {
                            continue;
                        };
                        json!({"type":"resource","resource":{"uri":uri()?,"mimeType":mime,"text":text}})
                    }
                    _ => continue,
                };
                total += len;
                if !matches!(kind, Kind::Text) {
                    inline_media_bytes += len
                }
                block
            }
        };
        slots[index] = Some(block);
    }
    Ok(slots.into_iter().flatten().collect())
}

#[cfg(test)]
#[path = "antigravity_audio_tests.rs"]
mod audio_tests;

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
            duration_ms: None,
            width: None,
            height: None,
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
    fn video_inline_budget_respects_20mb_item_and_24mb_cumulative_cap() {
        const MIB: usize = 1024 * 1024;
        assert_eq!(ANTIGRAVITY_MAX_TOTAL_INLINE_MEDIA_BYTES, 24 * MIB as u64);
        let dir = tempfile::tempdir().unwrap();
        let vid1 = dir.path().join("a.mp4");
        let vid2 = dir.path().join("b.mp4");
        let big_img = dir.path().join("photo.png");

        // Images go first: 8 MiB image + 16 MiB MP4 = exactly 24 MiB inline; the second 16 MiB MP4
        // would bring the prompt to 40 MiB and stays path-only.
        let mut payload_16m = minimal_mp4();
        payload_16m.resize(16 * MIB, 0);
        std::fs::write(&vid1, &payload_16m).unwrap();
        std::fs::write(&vid2, &payload_16m).unwrap();

        let mut img_8m = vec![0x89, b'P', b'N', b'G'];
        img_8m.resize(8 * MIB, 0);
        std::fs::write(&big_img, &img_8m).unwrap();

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
        // photo.png (8 MiB) + a.mp4 (16 MiB) = 24 MiB; b.mp4 skipped cleanly.
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0]["type"], "resource");
        assert_eq!(blocks[1]["type"], "image");

        // One byte past 24 MiB: the video stays path-only, the image still goes inline, and the
        // turn is not aborted.
        let vid_over = dir.path().join("c.mp4");
        let mut payload_over_budget = minimal_mp4();
        payload_over_budget.resize(16 * MIB + 1, 0);
        std::fs::write(&vid_over, &payload_over_budget).unwrap();
        let a_over_budget = attachment(ChatAttachmentType::File, "c.mp4", "video/mp4");
        let over_budget = attachment_blocks(
            &init,
            Some(("gemini-4-neon", None)),
            &[
                PromptAttachment {
                    attachment: &a_over_budget,
                    path: Some(&vid_over),
                },
                PromptAttachment {
                    attachment: &img,
                    path: Some(&big_img),
                },
            ],
            false,
        )
        .unwrap();
        assert_eq!(over_budget.len(), 1);
        assert_eq!(over_budget[0]["type"], "image");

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
