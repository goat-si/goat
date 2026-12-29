//! The text and images of an agent's message, in the order the agent sent them.
//!
//! An image that comes only as a URI is shown when that is safe, and is otherwise left out without a
//! trace of the URI. A `data:` raster is an image like any other. An `https:` URL becomes a Markdown image,
//! which the clients load as they load one the agent wrote in its text: GOAT's host never requests it.
//! Nothing else is followed, least of all a local path.

use base64::Engine as _;
use goat2_engine_api::tool_media;
use serde_json::{Value, json};
use url::{Host, Url};

use super::ToolState;
use super::body::inline_result_images;
use super::projector::content_block_text;
use crate::tool_redaction::ToolRedaction;

/// The tool an image of a message is shown as, Codex's name for the images it makes: once a turn is
/// folded, clients still show the images of the tools they know as image makers.
pub(crate) const REPLY_IMAGE_TOOL: &str = "image_gen.imagegen";

/// Longest image URL shown.
const MAX_IMAGE_URL_BYTES: usize = 2048;

/// Names that are, or are commonly used, for this machine, its network or a private one.
const LOCAL_DOMAINS: &[&str] = &[
    "localhost",
    "local",
    "localdomain",
    "internal",
    "intranet",
    "private",
    "corp",
    "home",
    "lan",
    "home.arpa",
    "ts.net",
    "test",
    "invalid",
    "onion",
];

#[derive(Debug, PartialEq)]
pub(crate) enum ReplyPart {
    Text(String),
    /// Images that came one after the other, as the blocks of a tool's output and within its bounds.
    Images(Vec<Value>),
    /// The Markdown of an image at a public URL.
    Link(String),
}

/// The parts of an ACP content block or array of content blocks. Texts next to each other are joined by a
/// line break.
pub(crate) fn reply_parts(
    content: Option<&Value>,
    redaction: Option<&ToolRedaction>,
) -> Vec<ReplyPart> {
    let blocks = match content {
        Some(Value::Array(blocks)) => blocks.as_slice(),
        Some(block) => std::slice::from_ref(block),
        None => &[],
    };
    let mut parts: Vec<ReplyPart> = Vec::new();
    for block in blocks {
        let part = if let Some(text) = content_block_text(block) {
            ReplyPart::Text(text)
        } else if let Some(image) = tool_media::inline_image_block(block) {
            ReplyPart::Images(vec![image])
        } else if let Some(part) = uri_image(block, redaction) {
            part
        } else {
            continue;
        };
        match (parts.last_mut(), part) {
            (Some(ReplyPart::Text(before)), ReplyPart::Text(text)) => {
                before.push('\n');
                before.push_str(&text);
            }
            (Some(ReplyPart::Images(before)), ReplyPart::Images(images)) => before.extend(images),
            (_, part) => parts.push(part),
        }
    }
    for part in &mut parts {
        if let ReplyPart::Images(images) = part {
            *images = inline_result_images(&ToolState {
                raw_output: Some(Value::Array(std::mem::take(images))),
                ..ToolState::default()
            });
        }
    }
    parts
}

/// An ACP image block that has only a `uri`, when the URI is safe to show.
fn uri_image(block: &Value, redaction: Option<&ToolRedaction>) -> Option<ReplyPart> {
    if block.get("type").and_then(Value::as_str) != Some("image") {
        return None;
    }
    let mime = tool_media::raster_mime(block.get("mimeType").and_then(Value::as_str)?)?;
    let uri = block.get("uri").and_then(Value::as_str)?;
    if uri.get(..5)?.eq_ignore_ascii_case("data:") {
        return data_image(mime, &uri[5..]).map(|image| ReplyPart::Images(vec![image]));
    }
    public_image_url(uri, redaction).map(|url| ReplyPart::Link(format!("![Image]({url})")))
}

/// The image in a `data:` URI (`rest` is what follows the scheme), when it is what it says it is.
fn data_image(mime: &str, rest: &str) -> Option<Value> {
    let (declared, data) = rest.split_once(";base64,")?;
    if tool_media::raster_mime(declared) != Some(mime) || data.len() > tool_media::MAX_BASE64_CHARS
    {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .ok()?;
    (tool_media::sniff_image(&bytes) == Some(mime))
        .then(|| json!({"type": "image", "mimeType": mime, "data": data}))
}

/// An `https:` URL at a public name, ready for a Markdown destination. A URL with a sign-in, a port or a
/// secret in it is not shown, nor is one that names an address. A public name can still lead to a private
/// address, as in any Markdown image: only the client's own request finds that out.
fn public_image_url(uri: &str, redaction: Option<&ToolRedaction>) -> Option<String> {
    // The parser drops line breaks and tabs in silence.
    if uri.len() > MAX_IMAGE_URL_BYTES
        || uri.contains(|c: char| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let url = Url::parse(uri).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let Some(Host::Domain(host)) = url.host() else {
        return None;
    };
    let host = host.to_ascii_lowercase();
    let is_local = LOCAL_DOMAINS.iter().any(|local| {
        (host.strip_suffix(local)).is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
    });
    // A trailing dot or an empty label would pass by the names above.
    if is_local || !host.contains('.') || host.split('.').any(str::is_empty) {
        return None;
    }
    let shown = url.as_str();
    let decoded = percent_decoded(shown);
    for text in [uri, shown, decoded.as_str()] {
        let scrubbed = match redaction {
            Some(redaction) => redaction.scrub_text(text),
            None => goat2_secret_redaction::redact_text(text),
        };
        if scrubbed != text {
            return None;
        }
    }
    // What would end or escape a Markdown destination.
    Some(
        shown
            .replace('(', "%28")
            .replace(')', "%29")
            .replace('\\', "%5C"),
    )
}

fn percent_decoded(text: &str) -> String {
    let hex = |byte: Option<&u8>| byte.and_then(|b| char::from(*b).to_digit(16));
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let (Some(high), Some(low)) = (hex(bytes.get(index + 1)), hex(bytes.get(index + 2)))
        {
            decoded.push((high * 16 + low) as u8);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}
