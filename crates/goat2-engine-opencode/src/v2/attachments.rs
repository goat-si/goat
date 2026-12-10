//! OpenCode 2 prompt text and native image attachments.

use goat2_contracts::ChatAttachmentType;
use serde_json::{Value, json};

use crate::seam::Input;

/// Port of `apps/engine-helper/src/engines/opencode2/attachments.ts:17-43`.
/// External servers receive only the textual attachment description, never a local file URI.
pub(super) async fn prompt(inputs: &[Input], preamble: Option<&str>, external: bool) -> Value {
    let message = inputs
        .iter()
        .map(|input| input.text.as_str())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    let mut text = Vec::new();
    if let Some(preamble) = preamble.filter(|text| !text.is_empty()) {
        text.push(preamble.to_owned());
    }
    if !message.is_empty() {
        text.push(message);
    }
    let mut files = Vec::new();
    for input in inputs {
        for (attachment, path) in &input.attachments {
            let absolute = path.as_ref().filter(|path| path.is_absolute());
            if let Some(path) = absolute {
                text.push(format!(
                    "[Attached {} \"{}\" is saved at: {}]",
                    attachment.kind.as_str(),
                    attachment.name,
                    path.to_string_lossy()
                ));
            } else {
                text.push(format!("[Attached {} \"{}\" is unavailable: could not resolve a saved path for attachment '{}'.]", attachment.kind.as_str(), attachment.name, attachment.id));
            }
            if external
                || attachment.kind != ChatAttachmentType::Image
                || !["image/gif", "image/jpeg", "image/png", "image/webp"]
                    .contains(&attachment.mime_type.to_lowercase().as_str())
            {
                continue;
            }
            if let Some(path) = absolute
                && tokio::fs::metadata(path).await.is_ok()
                && let Ok(uri) = url::Url::from_file_path(path)
            {
                files.push(json!({"uri":uri.as_str(),"name":attachment.name}));
            }
        }
    }
    json!({"text":text.join("\n\n").trim(),"files":files})
}

#[cfg(test)]
#[path = "attachments_tests.rs"]
mod tests;
