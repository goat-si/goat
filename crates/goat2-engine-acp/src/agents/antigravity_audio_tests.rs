use super::*;
use goat2_contracts::ChatAttachment;

fn render(model: Option<&str>, files: &[(&str, &str, &[u8], u64)]) -> Result<Vec<Value>, String> {
    let dir = tempfile::tempdir().unwrap();
    let mut paths = vec![];
    let mut items = vec![];
    for &(name, mime, bytes, len) in files {
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        if len > 0 {
            std::fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(len)
                .unwrap();
        }
        paths.push(path);
        items.push(ChatAttachment {
            kind: if mime.starts_with("image/") {
                ChatAttachmentType::Image
            } else {
                ChatAttachmentType::File
            },
            name: name.into(),
            id: name.into(),
            mime_type: mime.into(),
            size_bytes: len,
            blob: None,
            duration_ms: None,
            width: None,
            height: None,
        });
    }
    let args = items
        .iter()
        .zip(&paths)
        .map(|(attachment, path)| PromptAttachment {
            attachment,
            path: Some(path),
        })
        .collect::<Vec<_>>();
    attachment_blocks(
        &InitializeInfo {
            prompt_audio: true,
            prompt_image: true,
            prompt_embedded_context: true,
            ..Default::default()
        },
        model.map(|id| (id, None)),
        &args,
        false,
    )
}

const GEMINI: Option<&str> = Some("gemini-4-neon");
const WEBM: &[u8] = b"\x1a\x45\xdf\xa312345678webm";
const MIB: u64 = 1024 * 1024;
#[test]
fn native_audio_requires_gemini_and_routes_generic_webm_as_video() {
    let files = &[
        ("a.webm", "", WEBM, 0),
        ("b.weba", "application/octet-stream", WEBM, 0),
        ("c.ogg", "audio/opus", b"OggS", 0),
        ("d.wav", "audio/wav", b"text", 0),
        ("e.wav", "audio/wav", b"", 0),
    ];
    for model in [None, Some("claude-sonnet")] {
        assert!(render(model, files).unwrap().is_empty());
    }
    let blocks = render(GEMINI, files).unwrap();
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0]["resource"]["mimeType"], "video/webm");
    assert_eq!(blocks[1]["mimeType"], "audio/webm");
    assert_eq!(blocks[2]["mimeType"], "audio/ogg");
}

#[test]
fn native_audio_priority_and_budget_preserve_output_order() {
    let blocks = render(
        GEMINI,
        &[
            ("large.webm", "video/webm", WEBM, 16 * MIB),
            ("small.webm", "video/webm", WEBM, 4 * MIB),
            ("bad.mp3", "audio/mpeg", b"bad", 20 * MIB),
            ("huge.mp3", "audio/mpeg", b"ID3", 21 * MIB),
            ("song.mp3", "audio/mp3", b"ID3", 16 * MIB),
            ("next.mp3", "audio/mp3", b"ID3", 5 * MIB),
            ("pic.png", "image/png", b"png", 10 * MIB),
        ],
    )
    .unwrap();
    let kinds: Vec<_> = blocks.iter().map(|b| b["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["resource", "audio", "image"]);
    assert!(
        blocks[0]["resource"]["uri"]
            .as_str()
            .unwrap()
            .ends_with("small.webm")
    );
}

#[test]
fn images_retain_their_own_total_limit() {
    let files = [
        ("1.png", "image/png", &b"png"[..], 8 * MIB),
        ("2.png", "image/png", b"png", 8 * MIB),
        ("3.png", "image/png", b"png", 8 * MIB),
        ("4.png", "image/png", b"png", 8 * MIB),
    ];
    assert_eq!(render(GEMINI, &files).unwrap().len(), 4);
}
