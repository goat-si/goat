//! Zero-dependency RFC 7578 `multipart/form-data` builder (Discord / Telegram direct outbound uploads).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartField<'a> {
    pub name: &'a str,
    pub value: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartFile<'a> {
    pub field_name: &'a str,
    pub filename: &'a str,
    pub content_type: &'a str,
    pub bytes: &'a [u8],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipartBody {
    pub content_type: String,
    pub boundary: String,
    pub bytes: Vec<u8>,
}

fn escape_header_param(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\r' | '\n' | '\0' => {}
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_header_value(raw: &str) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !matches!(*c, '\r' | '\n' | '\0'))
        .collect();
    if clean.trim().is_empty() {
        "application/octet-stream".to_owned()
    } else {
        clean.trim().to_owned()
    }
}

/// Builds an RFC 7578 `multipart/form-data` body with zero external dependencies.
pub fn build_multipart_form_data(
    fields: &[MultipartField<'_>],
    files: &[MultipartFile<'_>],
) -> MultipartBody {
    let has = |hay: &[u8], n: &[u8]| !n.is_empty() && hay.windows(n.len()).any(|w| w == n);
    let boundary = loop {
        let candidate = format!("----goat2-boundary-{}", uuid::Uuid::new_v4().simple());
        let n = candidate.as_bytes();
        if !fields.iter().any(|f| has(f.value.as_bytes(), n))
            && !files.iter().any(|f| has(f.bytes, n))
        {
            break candidate;
        }
    };
    let mut bytes =
        Vec::with_capacity(128 + files.iter().map(|f| f.bytes.len() + 192).sum::<usize>());
    for f in fields {
        bytes.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{}\r\n",
                escape_header_param(f.name),
                f.value
            )
            .as_bytes(),
        );
    }
    for f in files {
        bytes.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: {}\r\n\r\n",
                escape_header_param(f.field_name),
                escape_header_param(f.filename),
                sanitize_header_value(f.content_type)
            )
            .as_bytes(),
        );
        bytes.extend_from_slice(f.bytes);
        bytes.extend_from_slice(b"\r\n");
    }
    bytes.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    MultipartBody {
        content_type: format!("multipart/form-data; boundary={boundary}"),
        boundary,
        bytes,
    }
}
