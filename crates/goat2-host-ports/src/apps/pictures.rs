//! Pictures in what an app answers an agent. A model sees a picture only as an image of the answer. As base64 in the text
//! it is a row of letters that crowds out the rest.

use std::sync::{Mutex, PoisonError};

use goat2_host_kit::primitives::sha256_hex;
use serde_json::{Value, json};

use crate::core::tool_images::decode_bounded_base64;
use crate::screen::app_port::AppImage;
use crate::screen::image_ingest::{ImageDetail, IngestOptions, ingest};
use crate::util::new_id;

/// As many as a code cell hands back. One that cannot be shown counts as well, for reading it takes as long.
const MOST: usize = 6;
/// What the composer makes pictures fit as well. Claude refuses long sides once a request holds more than 20 pictures, and
/// those of earlier turns count, so one of them would end the thread.
const LONG_EDGE: u32 = 2000;
/// The least that Claude takes for one picture, on Amazon Bedrock, is 5 MB of base64. That is a third more than the bytes.
const MAX_BYTES: usize = 3_700_000;
/// An outside client gets 8 MiB in one answer, base64 and text together.
const MAX_BYTES_OF_ALL: usize = 5_500_000;

const UNREADABLE: &str =
    "Only a PNG, JPEG or WebP of up to 10 MB and 64 megapixels can be shown here.";
const TOO_LARGE: &str = "Too large for a model. Ask the app for a smaller picture.";
const TOO_MANY: &str = "GOAT shows up to 6 pictures of one answer, 5.5 MB together. Ask for the others in another call.";

/// A large picture takes hundreds of megabytes while it is read, so only one is read at a time.
static READING: Mutex<()> = Mutex::new(());

/// Takes the pictures out of `answer` and leaves a line about each in its place, in the same order. A picture is a value
/// that is a data URL, or the base64 beside its type as in the blocks of MCP. An SVG is no picture to a model and stays.
pub(super) fn take(answer: &mut Value) -> Vec<AppImage> {
    take_up_to(MAX_BYTES, MAX_BYTES_OF_ALL, answer)
}

fn take_up_to(each: usize, together: usize, answer: &mut Value) -> Vec<AppImage> {
    let mut pictures = Pictures {
        each,
        together,
        taken: Vec::new(),
        lines: Vec::new(),
        is_in_text: false,
    };
    pictures.walk(answer);
    pictures.taken
}

struct Pictures {
    each: usize,
    together: usize,
    taken: Vec<AppImage>,
    /// What stands for each picture that was looked at, by the hash of its base64.
    lines: Vec<(String, Value)>,
    is_in_text: bool,
}

impl Pictures {
    /// Whether a picture was found in `value`.
    fn walk(&mut self, value: &mut Value) -> bool {
        match value {
            Value::String(text) => {
                let url = text.strip_prefix("data:");
                let url = url.and_then(|url| url.split_once(";base64,"));
                let line = match url {
                    Some((mime, base64)) if is_picture(mime) => Some(self.line(base64)),
                    _ => self.in_text(text),
                };
                let Some(line) = line else { return false };
                *value = line;
                true
            }
            Value::Array(items) => {
                (items.iter_mut()).fold(false, |found, item| self.walk(item) | found)
            }
            Value::Object(fields) => {
                let mime = fields.get("mimeType").or_else(|| fields.get("media_type"));
                let holds_one = mime.and_then(Value::as_str).is_some_and(is_picture);
                let mut found = false;
                for (name, field) in fields {
                    let is_one = holds_one && (name == "data" || name == "blob");
                    let base64 = field.as_str().filter(|text| is_one && is_base64(text));
                    if let Some(base64) = base64 {
                        *field = self.line(base64);
                        found = true;
                    } else {
                        found |= self.walk(field);
                    }
                }
                found
            }
            _ => false,
        }
    }

    /// A server of MCP repeats its structured answer as JSON in a text.
    fn in_text(&mut self, text: &str) -> Option<Value> {
        let may_hold_one = text.trim_start().starts_with(['{', '[']) && text.contains("image/");
        if self.is_in_text || !may_hold_one {
            return None;
        }
        let mut json: Value = serde_json::from_str(text).ok()?;
        self.is_in_text = true;
        let found = self.walk(&mut json);
        self.is_in_text = false;
        found.then(|| json.to_string().into())
    }

    /// What stands in the place of a picture. The same picture again gets the same line and no second image.
    fn line(&mut self, base64: &str) -> Value {
        let hash = sha256_hex(base64.as_bytes());
        if let Some((_, line)) = self.lines.iter().find(|(known, _)| *known == hash) {
            return line.clone();
        }
        let omitted = |why| json!({ "type": "image_omitted", "reason": why });
        if self.lines.len() == MOST {
            return omitted(TOO_MANY);
        }
        let line = self.attach(base64).unwrap_or_else(omitted);
        self.lines.push((hash, line.clone()));
        line
    }

    fn attach(&mut self, base64: &str) -> Result<Value, &'static str> {
        let options = IngestOptions {
            detail: ImageDetail::High,
            max_edge: Some(LONG_EDGE),
            always_encode: true,
            ..IngestOptions::default()
        };
        let bytes = decode_bounded_base64(base64).ok_or(UNREADABLE)?;
        let picture = {
            let _alone = READING.lock().unwrap_or_else(PoisonError::into_inner);
            ingest(&bytes, &options).map_err(|_| UNREADABLE)?
        };
        let taken: usize = self.taken.iter().map(|image| image.bytes.len()).sum();
        if picture.bytes.len() > self.each {
            return Err(TOO_LARGE);
        }
        if taken + picture.bytes.len() > self.together {
            return Err(TOO_MANY);
        }
        let image_ref = new_id("app-picture");
        let mut line = json!({
            "type": "image", "imageRef": image_ref, "mimeType": picture.mime_type,
            "width": picture.width, "height": picture.height,
        });
        let original = (picture.source_width, picture.source_height);
        if original != (picture.width, picture.height) {
            line["originalWidth"] = json!(original.0);
            line["originalHeight"] = json!(original.1);
        }
        self.taken.push(AppImage {
            image_ref,
            mime_type: picture.mime_type,
            bytes: picture.bytes,
        });
        Ok(line)
    }
}

fn is_picture(mime: &str) -> bool {
    mime.starts_with("image/") && !mime.starts_with("image/svg")
}

/// A link or a name in the same field is something else and stays. The smallest PNG has 67 bytes (90 base64
/// letters), and the smallest WebP has 26 bytes (36 letters) whose first 12 bytes are `RIFF....WEBP`.
fn is_base64(text: &str) -> bool {
    let fits = |b: u8| b.is_ascii_alphanumeric() || b.is_ascii_whitespace() || b"+/=".contains(&b);
    if !text.bytes().all(fits) {
        return false;
    }
    let mut non_ws = 0usize;
    let mut head = [0u8; 16];
    for b in text.bytes().filter(|b| !b.is_ascii_whitespace()) {
        if non_ws < head.len() {
            head[non_ws] = b;
        }
        non_ws += 1;
        if non_ws >= 90 {
            return true;
        }
    }
    if non_ws < 36 {
        return false;
    }
    let mut decoded = [0u8; 12];
    base64::Engine::decode_slice(
        &base64::engine::general_purpose::STANDARD,
        head,
        &mut decoded,
    )
    .is_ok_and(|n| n == 12 && &decoded[0..4] == b"RIFF" && &decoded[8..12] == b"WEBP")
}

#[cfg(test)]
#[path = "pictures_tests.rs"]
mod tests;
