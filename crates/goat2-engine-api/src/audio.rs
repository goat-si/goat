//! Audio attachment routing and bounded container checks shared by engine drivers.

pub fn canonical_audio_mime(
    raw_mime: &str,
    name: &str,
    allow_generic_ext_fallback: bool,
) -> Option<&'static str> {
    let mime = raw_mime.split(';').next()?.trim().to_ascii_lowercase();
    Some(match mime.as_str() {
        "audio/wav" | "audio/x-wav" | "audio/wave" => "audio/wav",
        "audio/mpeg" | "audio/mp3" => "audio/mpeg",
        "audio/mp4" | "audio/m4a" | "audio/x-m4a" => "audio/mp4",
        "audio/webm" => "audio/webm",
        "audio/ogg" | "audio/opus" => "audio/ogg",
        "audio/flac" | "audio/x-flac" => "audio/flac",
        "audio/aac" | "audio/x-aac" => "audio/aac",
        "audio/aiff" | "audio/x-aiff" => "audio/aiff",
        "" | "application/octet-stream" | "binary/octet-stream" | "application/unknown"
            if allow_generic_ext_fallback =>
        {
            match std::path::Path::new(name)
                .extension()?
                .to_str()?
                .to_ascii_lowercase()
                .as_str()
            {
                "wav" => "audio/wav",
                "mp3" => "audio/mpeg",
                "m4a" => "audio/mp4",
                // Generic .webm belongs to video.
                "weba" => "audio/webm",
                "ogg" | "oga" | "opus" => "audio/ogg",
                "flac" => "audio/flac",
                "aac" => "audio/aac",
                "aiff" | "aif" => "audio/aiff",
                _ => return None,
            }
        }
        _ => return None,
    })
}

pub const AUDIO_HEADER_BYTES: usize = 256;

/// Check container signatures only. This does not decode the stream.
pub fn is_valid_audio_header(canonical_mime: &str, prefix: &[u8]) -> bool {
    let p = &prefix[..prefix.len().min(AUDIO_HEADER_BYTES)];
    match canonical_mime {
        "audio/wav" => p.starts_with(b"RIFF") && p.get(8..12) == Some(b"WAVE"),
        "audio/mpeg" => {
            p.starts_with(b"ID3")
                || matches!(p, [0xff, b, c, ..] if
                    b & 0xe0 == 0xe0
                    && (b >> 3) & 3 != 1 // reserved version
                    && (b >> 1) & 3 != 0 // reserved layer
                    && c >> 4 != 15 // invalid bitrate
                    && (c >> 2) & 3 != 3 // reserved sample rate
                )
        }
        "audio/mp4" => is_bmff(p),
        "audio/webm" => {
            p.len() >= 16
                && p.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
                && p.windows(4).any(|w| w.eq_ignore_ascii_case(b"webm"))
        }
        "audio/ogg" => p.starts_with(b"OggS"),
        "audio/flac" => p.starts_with(b"fLaC") || p.starts_with(b"ID3"),
        "audio/aac" => {
            p.starts_with(b"ID3")
                || p.starts_with(b"ADIF")
                || matches!(p, [0xff, b, ..] if b & 0xf6 == 0xf0)
                || is_bmff(p)
        }
        "audio/aiff" => p.starts_with(b"FORM") && matches!(p.get(8..12), Some(b"AIFF" | b"AIFC")),
        _ => false,
    }
}

fn is_bmff(mut bytes: &[u8]) -> bool {
    for _ in 0..16 {
        let Some((size, rest)) = bytes.split_first_chunk::<4>() else {
            return false;
        };
        let Some((kind, rest)) = rest.split_first_chunk::<4>() else {
            return false;
        };
        let len = match u32::from_be_bytes(*size) {
            0 => bytes.len(),
            1 => {
                let Some(ext) = rest.first_chunk::<8>() else {
                    return false;
                };
                let Ok(len) = usize::try_from(u64::from_be_bytes(*ext)) else {
                    return false;
                };
                if len < 16 {
                    return false;
                }
                len
            }
            2..=7 => return false,
            n => n as usize,
        };
        match kind {
            b"ftyp" | b"moov" => return true,
            b"wide" | b"free" | b"skip" | b"mdat" | b"pnot" | b"uuid" | b"meta" => {}
            _ => return false,
        }
        let Some(next) = bytes.get(len..) else {
            return false;
        };
        bytes = next;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_and_generic_fallback_are_disjoint_from_video() {
        for (aliases, extensions, canonical) in [
            ("wav x-wav wave", "wav", "audio/wav"),
            ("mpeg mp3", "mp3", "audio/mpeg"),
            ("mp4 m4a x-m4a", "m4a", "audio/mp4"),
            ("webm", "weba", "audio/webm"),
            ("ogg opus", "ogg oga opus", "audio/ogg"),
            ("flac x-flac", "flac", "audio/flac"),
            ("aac x-aac", "aac", "audio/aac"),
            ("aiff x-aiff", "aiff aif", "audio/aiff"),
        ] {
            for alias in aliases.split_whitespace() {
                assert_eq!(
                    canonical_audio_mime(
                        &format!(" Audio/{} ; codecs=x", alias.to_uppercase()),
                        "clip.webm",
                        false
                    ),
                    Some(canonical)
                );
            }
            for ext in extensions.split_whitespace() {
                let name = format!("test.{}", ext.to_uppercase());
                for mime in [
                    "",
                    "application/octet-stream",
                    "binary/octet-stream",
                    "Application/Unknown; x=y",
                ] {
                    assert_eq!(canonical_audio_mime(mime, &name, true), Some(canonical));
                    assert_eq!(canonical_audio_mime(mime, &name, false), None);
                }
                assert_eq!(canonical_audio_mime("video/webm", &name, true), None);
            }
        }
        assert_eq!(canonical_audio_mime("", "x.webm", true), None);
    }

    #[test]
    fn validates_bounded_container_prefixes() {
        for (mime, header) in [
            ("audio/wav", &b"RIFF1234WAVE"[..]),
            ("audio/mpeg", b"ID3"),
            ("audio/mpeg", b"\xff\xfb\x90"),
            ("audio/mp4", b"\0\0\0\x08free\0\0\0\x08moov"),
            ("audio/mp4", b"\0\0\0\x01ftyp\0\0\0\0\0\0\0\x10"),
            ("audio/webm", b"\x1a\x45\xdf\xa312345678WeBm"),
            ("audio/ogg", b"OggS"),
            ("audio/flac", b"fLaC"),
            ("audio/flac", b"ID3"),
            ("audio/aac", b"ID3"),
            ("audio/aac", b"ADIF"),
            ("audio/aac", b"\xff\xf1"),
            ("audio/aac", b"\0\0\0\x10ftyp"),
            ("audio/aiff", b"FORM1234AIFF"),
            ("audio/aiff", b"FORM1234AIFC"),
        ] {
            assert!(is_valid_audio_header(mime, header), "{mime}");
            for bad in [b"plain text", &header[..header.len() - 1], b""] {
                assert!(!is_valid_audio_header(mime, bad), "{mime}");
            }
        }
        for frame in [
            b"\xff\xeb\x90",
            b"\xff\xf1\x90",
            b"\xff\xfb\xf0",
            b"\xff\xfb\x0c",
        ] {
            assert!(!is_valid_audio_header("audio/mpeg", frame));
        }
        let mut late = b"\x1a\x45\xdf\xa3".to_vec();
        late.resize(256, 0);
        late.extend(b"webm");
        assert!(!is_valid_audio_header("audio/webm", &late));
        assert!(!is_valid_audio_header(
            "audio/mp4",
            b"\0\0\0\x08junk\0\0\0\x08moov"
        ));
    }
}
