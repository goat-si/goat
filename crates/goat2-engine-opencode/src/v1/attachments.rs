//! Prompt text and native file parts.

use serde_json::{Value, json};

use crate::seam::Input;

/// Port of `apps/engine-helper/src/engines/opencode/attachments.ts:7-25`.
pub(super) fn prompt_parts(inputs: &[Input], preamble: Option<&str>) -> Vec<Value> {
    let mut text = Vec::new();
    if let Some(preamble) = preamble.filter(|value| !value.is_empty()) {
        text.push(preamble.to_owned());
    }
    let message = inputs
        .iter()
        .map(|input| input.text.as_str())
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if !message.is_empty() {
        text.push(message);
    }
    let mut files = Vec::new();
    for (attachment, path) in inputs.iter().flat_map(|input| &input.attachments) {
        let path = path.as_ref().filter(|path| path.is_absolute());
        let kind = serde_json::to_value(&attachment.kind)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        match path {
            Some(path) => {
                text.push(format!("[Attached {kind} \"{}\" is saved at: {}]", attachment.name, path.display()));
                let mime = attachment.mime_type.trim().to_ascii_lowercase();
                if attachment.size_bytes <= 20 * 1024 * 1024
                    && matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "text/plain" | "application/pdf")
                    && let Ok(url) = url::Url::from_file_path(path)
                {
                    files.push(json!({"type": "file", "mime": attachment.mime_type, "filename": attachment.name, "url": url.as_str()}));
                }
            }
            None => text.push(format!("[Attached {kind} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]", attachment.name, attachment.id)),
        }
    }
    let joined = text.join("\n\n");
    let value = joined.trim();
    if !value.is_empty() {
        files.insert(0, json!({"type": "text", "text": value}));
    }
    files
}

#[cfg(all(test, unix))]
#[path = "attachments_tests.rs"]
mod tests;
