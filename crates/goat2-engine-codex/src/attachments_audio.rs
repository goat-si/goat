use super::*;
use crate::probe::{
    CODEX_AUDIO_MIME_TYPES, CODEX_MAX_AUDIO_ATTACHMENT_BYTES, CODEX_MAX_INLINE_AUDIO_URL_BYTES,
};
use goat2_engine_api::audio::{AUDIO_HEADER_BYTES, canonical_audio_mime, is_valid_audio_header};
use std::io::Read;

fn candidates(inputs: &[EngineInput]) -> impl Iterator<Item = (&ChatAttachment, &'static str)> {
    inputs
        .iter()
        .flat_map(|i| &i.attachments)
        .filter(|a| a.kind == ChatAttachmentType::File)
        .filter_map(|a| {
            canonical_audio_mime(&a.mime_type, &a.name, true)
                .filter(|mime| CODEX_AUDIO_MIME_TYPES.contains(mime))
                .map(|mime| (a, mime))
        })
}

pub(crate) fn has_audio_candidate(inputs: &[EngineInput]) -> bool {
    candidates(inputs).next().is_some()
}

/// The text already names every path. Charge only items actually admitted.
pub(crate) fn append_codex_audio_inputs(
    thread: &ThreadId,
    inputs: &[EngineInput],
    resolver: Option<&AttachmentResolver>,
    items: &mut Vec<UserInput>,
) -> Result<(), String> {
    let mut remaining = CODEX_MAX_AUDIO_ATTACHMENT_BYTES;
    for (attachment, mime) in candidates(inputs) {
        let unreadable = || format!("Failed to read attachment '{}'.", attachment.id);
        let path = resolver
            .and_then(|r| r(thread, attachment, false))
            .filter(|r| r.path.is_absolute())
            .ok_or_else(unreadable)?
            .path;
        let mut file = std::fs::File::open(&path).map_err(|_| unreadable())?;
        let info = file.metadata().map_err(|_| unreadable())?;
        if !info.is_file() {
            return Err(unreadable());
        }
        let size = info.len();
        if size == 0 || size > remaining {
            continue;
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(AUDIO_HEADER_BYTES as u64)
            .read_to_end(&mut bytes)
            .map_err(|_| unreadable())?;
        if !is_valid_audio_header(mime, &bytes) {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if matches!(ext.as_str(), "wav" | "mp3" | "m4a" | "webm" | "ogg") {
            items.push(UserInput::LocalAudio { path });
            remaining -= size;
        } else if size <= CODEX_MAX_INLINE_AUDIO_URL_BYTES {
            use std::io::Seek;
            file.rewind().map_err(|_| unreadable())?;
            bytes.clear();
            file.take(size + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| unreadable())?;
            let len = bytes.len() as u64;
            if len == 0
                || len > size
                || len > remaining
                || len > CODEX_MAX_INLINE_AUDIO_URL_BYTES
                || !is_valid_audio_header(mime, &bytes)
            {
                continue;
            }
            items.push(UserInput::Audio {
                url: format!("data:{mime};base64,{}", base64(&bytes)),
            });
            remaining -= len;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn audio_alias_bounds_headers_and_budget() {
        let dir = std::env::temp_dir().join(format!("codex-audio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let base = dir.clone();
        let resolver: AttachmentResolver = Arc::new(move |_, a, _| {
            Some(ResolvedAttachment {
                path: base.join(&a.name),
                bytes: None,
            })
        });
        let mut input = EngineInput {
            input_id: goat2_contracts::InputId::new("a"),
            kind: goat2_engine_api::EngineInputKind::Prompt,
            text: "".into(),
            authored_text: None,
            authored_range: None,
            source_range: None,
            native_skills: None,
            attachments: vec![],
        };
        let mib = 1024 * 1024;
        let webm = &b"\x1a\x45\xdf\xa312345678webm"[..];
        for (name, header, size) in [
            ("a.weba", webm, 16),
            ("large.weba", webm, 8 * mib + 1),
            ("empty.wav", b"", 0),
            ("bad.wav", b"text", 48 * mib),
            ("huge.wav", b"RIFF1234WAVE", 51 * mib),
            ("alias.oga", b"OggS", 8 * mib),
            ("ok.wav", b"RIFF1234WAVE", 41 * mib),
            ("over.mp3", b"ID3", mib),
            ("ignored.flac", b"fLaC", 4),
        ] {
            let path = dir.join(name);
            std::fs::write(&path, header).unwrap();
            std::fs::OpenOptions::new()
                .write(true)
                .open(path)
                .unwrap()
                .set_len(size)
                .unwrap();
            input.attachments.push(ChatAttachment {
                kind: ChatAttachmentType::File,
                id: "test".into(),
                name: name.into(),
                mime_type: "application/octet-stream".into(),
                size_bytes: 0,
                blob: None,
                duration_ms: None,
                width: None,
                height: None,
            });
        }
        let mut items = vec![];
        let thread = ThreadId::new("test");
        append_codex_audio_inputs(
            &thread,
            std::slice::from_ref(&input),
            Some(&resolver),
            &mut items,
        )
        .unwrap();
        assert_eq!(items.len(), 3);
        assert_eq!(
            serde_json::to_value(&items[0]).unwrap(),
            json!({"type":"audio","url":format!("data:audio/webm;base64,{}",base64(webm))})
        );
        assert!(
            matches!(&items[1],UserInput::Audio{url} if url.starts_with("data:audio/ogg;base64,"))
        );
        assert_eq!(
            serde_json::to_value(&items[2]).unwrap(),
            json!({"type":"localAudio","path":dir.join("ok.wav")})
        );
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(
            append_codex_audio_inputs(&thread, &[input], Some(&resolver), &mut items).unwrap_err(),
            "Failed to read attachment 'test'."
        );
    }
}
