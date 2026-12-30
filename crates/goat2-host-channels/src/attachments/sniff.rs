//! Magic-byte sniffer, MIME/extension blocklist, and filename sanitization for channel attachments.

use super::ChannelAttachmentError;

const BLOCKED_MIME_TYPES: &[&str] = &[
    "text/html",
    "application/xhtml+xml",
    "image/svg+xml",
    "text/javascript",
    "application/javascript",
    "application/ecmascript",
    "application/x-executable",
    "application/x-msdownload",
    "application/x-msdos-program",
    "application/x-dosexec",
    "application/vnd.microsoft.portable-executable",
    "application/x-mach-binary",
    "application/x-elf",
    "application/x-sharedlib",
    "application/x-apple-diskimage",
    "application/x-msi",
    "application/x-sh",
    "application/x-shellscript",
    "application/x-csh",
    "application/x-bat",
    "application/x-powershell",
    "text/x-shellscript",
    "application/java-archive",
    "application/x-java-archive",
    "application/hta",
    "application/x-ms-shortcut",
    "application/x-iso9660-image",
    "application/vnd.ms-cab-compressed",
];

const BLOCKED_EXTENSIONS: &[&str] = &[
    ".html", ".htm", ".xhtml", ".svg", ".svgz", ".exe", ".dll", ".com", ".scr", ".pif", ".dmg",
    ".pkg", ".mpkg", ".app", ".sh", ".bash", ".zsh", ".csh", ".ksh", ".bat", ".cmd", ".ps1",
    ".psm1", ".msi", ".msp", ".vbs", ".vbe", ".wsf", ".wsh", ".hta", ".jar", ".war", ".ear",
    ".lnk", ".iso", ".cab", ".deb", ".rpm", ".apk", ".ipa", ".elf", ".so", ".dylib", ".sys",
    ".drv", ".reg",
];

const SAFE_TEXT_MIME_TYPES: &[&str] = &[
    "text/plain",
    "text/markdown",
    "text/x-markdown",
    "text/csv",
    "text/tab-separated-values",
    "text/yaml",
    "text/x-yaml",
    "text/css",
    "text/x-log",
    "text/x-diff",
    "text/x-patch",
    "text/x-python",
    "text/x-rust",
    "text/x-typescript",
    "text/x-go",
    "text/x-c",
    "text/x-c++",
    "text/x-java-source",
    "text/x-sql",
    "application/json",
    "application/yaml",
    "application/x-yaml",
    "application/toml",
    "application/x-toml",
    "application/sql",
];

pub(super) fn normalize_mime(raw: Option<&str>) -> String {
    raw.unwrap_or_default()
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

pub(super) fn file_extension_lower(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Sanitizes an untrusted attachment filename (strips path traversal, control/bidi chars, `..`).
pub fn sanitize_attachment_filename(raw: Option<&str>, fallback_id: Option<&str>) -> String {
    crate::slack_native::attachments::sanitize_slack_filename(raw, fallback_id)
}

pub(super) fn is_blocked_mime(mime: &str) -> bool {
    !mime.is_empty() && BLOCKED_MIME_TYPES.contains(&mime)
}

pub(super) fn is_blocked_extension(filename: &str) -> bool {
    let ext = file_extension_lower(filename);
    !ext.is_empty() && BLOCKED_EXTENSIONS.contains(&ext.as_str())
}

fn is_macho_magic(buf: &[u8]) -> bool {
    buf.len() >= 4
        && matches!(
            &buf[..4],
            [0xfe, 0xed, 0xfa, 0xce]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
                | [0xca, 0xfe, 0xba, 0xbf]
                | [0xbf, 0xba, 0xfe, 0xca]
        )
}

fn is_pe_executable(buf: &[u8]) -> bool {
    if buf.len() < 2 || &buf[..2] != b"MZ" {
        return false;
    }
    if buf.len() >= 64 {
        let pe = u32::from_le_bytes([buf[60], buf[61], buf[62], buf[63]]) as usize;
        if pe + 4 <= buf.len() && &buf[pe..pe + 4] == b"PE\0\0" {
            return true;
        }
    }
    buf.iter()
        .take(64)
        .any(|&b| b == 0 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r')))
}

fn looks_like_html_or_svg(buf: &[u8]) -> Option<&'static str> {
    let body = buf.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(buf);
    let start = body
        .iter()
        .position(|b| !matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .unwrap_or(body.len());
    let lower_head: String = body[start..body.len().min(start + 512)]
        .iter()
        .map(|b| (*b as char).to_ascii_lowercase())
        .collect();
    if lower_head.starts_with("<svg") {
        return Some("image/svg+xml");
    }
    const HTML_PREFIXES: &[&str] = &[
        "<!doctype html",
        "<html",
        "<head",
        "<body",
        "<script",
        "<iframe",
        "<object",
        "<embed",
        "<meta",
        "<title",
    ];
    if HTML_PREFIXES.iter().any(|p| lower_head.starts_with(p)) {
        return Some("text/html");
    }
    if lower_head.starts_with("<?xml") {
        let scan: String = body[start..body.len().min(start + 4096)]
            .iter()
            .map(|b| (*b as char).to_ascii_lowercase())
            .collect();
        if scan.contains("<svg") {
            return Some("image/svg+xml");
        }
        if scan.contains("<html") || scan.contains("<!doctype html") {
            return Some("application/xhtml+xml");
        }
    }
    None
}

fn looks_like_utf8_text(buf: &[u8]) -> bool {
    let valid = match std::str::from_utf8(buf) {
        Ok(s) => s.as_bytes(),
        Err(err) if err.error_len().is_none() => &buf[..err.valid_up_to()],
        Err(_) => return false,
    };
    !valid.is_empty()
        && !valid
            .iter()
            .any(|&b| b == 0 || (b < 0x20 && !matches!(b, b'\t' | b'\n' | b'\r' | 0x0c)))
}

/// Sniffs magic bytes, rejecting HTML, SVG, and executables (ELF, PE/MZ, Mach-O/FAT) regardless
/// of declared headers or filenames.
pub fn sniff_and_validate_mime(
    buf: &[u8],
    response_mime: &str,
    declared_mime: &str,
) -> Result<String, ChannelAttachmentError> {
    if is_blocked_mime(response_mime) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            response_mime.to_owned(),
        ));
    }
    if is_blocked_mime(declared_mime) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            declared_mime.to_owned(),
        ));
    }
    if buf.starts_with(b"\x7fELF") {
        return Err(ChannelAttachmentError::BlockedMediaType(
            "application/x-elf".into(),
        ));
    }
    if is_macho_magic(buf) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            "application/x-mach-binary".into(),
        ));
    }
    if is_pe_executable(buf) {
        return Err(ChannelAttachmentError::BlockedMediaType(
            "application/x-msdownload".into(),
        ));
    }
    if let Some(blocked) = looks_like_html_or_svg(buf) {
        return Err(ChannelAttachmentError::BlockedMediaType(blocked.into()));
    }
    let detected = if buf.starts_with(&[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]) {
        Some("image/png")
    } else if buf.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if buf.starts_with(b"GIF87a") || buf.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if buf.len() >= 12 && &buf[0..4] == b"RIFF" {
        match &buf[8..12] {
            b"WEBP" => Some("image/webp"),
            b"WAVE" => Some("audio/wav"),
            b"AVI " => Some("video/x-msvideo"),
            _ => None,
        }
    } else if buf.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else if buf.starts_with(b"OggS") {
        Some("audio/ogg")
    } else if buf.starts_with(b"fLaC") {
        Some("audio/flac")
    } else if buf.starts_with(b"ID3")
        || (buf.len() >= 2 && buf[0] == 0xff && (buf[1] & 0xe0) == 0xe0)
    {
        Some("audio/mpeg")
    } else if buf.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some("video/webm")
    } else if buf.len() >= 12 && &buf[4..8] == b"ftyp" {
        Some(match &buf[8..12] {
            b"M4A " | b"M4B " => "audio/mp4",
            b"avif" | b"avis" => "image/avif",
            b"qt  " => "video/quicktime",
            _ => "video/mp4",
        })
    } else {
        None
    };
    if let Some(mime) = detected {
        return Ok(mime.into());
    }
    if looks_like_utf8_text(buf) {
        if SAFE_TEXT_MIME_TYPES.contains(&response_mime) {
            return Ok(response_mime.to_owned());
        }
        if SAFE_TEXT_MIME_TYPES.contains(&declared_mime) {
            return Ok(declared_mime.to_owned());
        }
        return Ok("text/plain".into());
    }
    Ok("application/octet-stream".into())
}
