//! What a session/prompt carries, and how each transport takes its images.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::errors::AsideError;
use crate::media::{Image, ImageBudget};

const LOOK_AT_FILES: &str =
    "Open the attached files named above with your file reader, then answer.";

#[derive(Debug, Default)]
pub(crate) struct ExtractedPrompt {
    pub(crate) text: String,
    pub(crate) images: Vec<Image>,
    /// The person sent files and no words.
    only_attachments: bool,
}

/// The prompt of one aside CLI run. The files lent to it are removed on drop.
pub(crate) struct CliPrompt {
    pub(crate) text: String,
    _lent: Option<TempDir>,
}

impl ExtractedPrompt {
    /// The text and images of a prompt. An image that cannot be passed on is named in the text, and an
    /// error when nothing else is left.
    pub(crate) fn from_params(params: &Value) -> Result<Self, AsideError> {
        let Some(blocks) = params.get("prompt").and_then(Value::as_array) else {
            let text = params.get("text").and_then(Value::as_str);
            return Self::new(text.into_iter().collect(), Vec::new(), Vec::new());
        };
        let mut texts = Vec::new();
        let mut images = Vec::new();
        let mut refused = Vec::new();
        let mut budget = ImageBudget::default();
        let mut number = 0;
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => texts.extend(block.get("text").and_then(Value::as_str)),
                Some("resource") => {
                    texts.extend(block.pointer("/resource/text").and_then(Value::as_str));
                }
                Some("image") => {
                    number += 1;
                    match budget.take(block) {
                        Ok(image) => images.push(image),
                        Err(error) => refused.push(format!(
                            "[Image {number} of this message was not passed on: {error}.]"
                        )),
                    }
                }
                _ => {}
            }
        }
        Self::new(texts, images, refused)
    }

    fn new(texts: Vec<&str>, images: Vec<Image>, refused: Vec<String>) -> Result<Self, AsideError> {
        let mut text = texts.join("\n");
        let no_words = text.trim().is_empty();
        if no_words && images.is_empty() {
            let reason = if refused.is_empty() {
                "Empty prompt".to_owned()
            } else {
                refused.join("\n")
            };
            return Err(AsideError::invalid_selection(reason));
        }
        let only_attachments = no_words || texts.iter().any(|text| only_notes(text));
        for note in refused {
            append(&mut text, "\n", &note);
        }
        Ok(Self {
            text,
            images,
            only_attachments,
        })
    }

    /// The prompt as the conversation summary keeps it.
    pub(crate) fn summary(&self) -> String {
        if self.text.trim().is_empty() {
            format!("[{} attached images]", self.images.len())
        } else {
            self.text.clone()
        }
    }

    /// The same prompt with `text`, which is what a command in front of it leaves.
    pub(crate) fn with_text(self, text: String) -> Self {
        Self {
            only_attachments: self.only_attachments || text.is_empty() || only_notes(&text),
            text,
            images: self.images,
        }
    }

    /// The prompt for the CLI, which takes text only: an image no note names a saved file of is lent to
    /// it as a private file.
    pub(crate) fn for_cli(&self, on_this_machine: bool) -> Result<CliPrompt, AsideError> {
        let mut text = self.text.clone();
        let unsaved = self.images_without_a_file();
        let mut lent = None;
        if !unsaved.is_empty() && !on_this_machine {
            let note = format!(
                "[{} attached images were not passed on: Aside runs on another machine.]",
                unsaved.len()
            );
            if text.trim().is_empty() {
                return Err(AsideError::invalid_selection(note));
            }
            append(&mut text, "\n\n", &note);
        } else if !unsaved.is_empty() {
            let (folder, paths) = lend(&unsaved).map_err(|error| {
                AsideError::internal(format!("failed saving an attached image: {error}"))
            })?;
            for path in paths {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let note = format!(
                    "[Attached image \"{name}\" is saved at: {}]",
                    path.display()
                );
                append(&mut text, "\n\n", &note);
            }
            lent = Some(folder);
        }
        if lent.is_some() || self.only_attachments {
            append(&mut text, "\n\n", LOOK_AT_FILES);
        }
        Ok(CliPrompt { text, _lent: lent })
    }

    /// Images without a note of a file that holds them. GOAT writes such a note for each image it sends.
    fn images_without_a_file(&self) -> Vec<&Image> {
        let mut noted: Vec<&Path> = self.text.lines().filter_map(noted_path).collect();
        self.images
            .iter()
            .filter(|image| {
                let found = noted.iter().position(|path| holds(path, &image.bytes));
                found.map(|index| noted.swap_remove(index)).is_none()
            })
            .collect()
    }
}

/// The content of the message a Remote Control turn submits.
pub(crate) fn remote_content(text: &str, images: &[Image]) -> Vec<Value> {
    let words = (!text.trim().is_empty()).then(|| json!({ "type": "text", "text": text }));
    words
        .into_iter()
        .chain(images.iter().map(Image::block))
        .collect()
}

fn append(text: &mut String, separator: &str, more: &str) {
    if !text.is_empty() {
        text.push_str(separator);
    }
    text.push_str(more);
}

/// The path in a line [Attached image "x" is saved at: path], as goat2-engine-acp writes it
/// (engine/shared_prompt.rs).
fn noted_path(line: &str) -> Option<&Path> {
    let note = line.trim().strip_prefix("[Attached ")?.strip_suffix(']')?;
    if !(note.starts_with("image \"") || note.starts_with("file \"")) {
        return None;
    }
    let (_, path) = note.rsplit_once("\" is saved at: ")?;
    Some(Path::new(path))
}

fn holds(path: &Path, bytes: &[u8]) -> bool {
    let size = bytes.len() as u64;
    let same_size = |file: std::fs::Metadata| file.is_file() && file.len() == size;
    if !std::fs::metadata(path).is_ok_and(same_size) {
        return false;
    }
    let mut saved = Vec::with_capacity(bytes.len());
    std::fs::File::open(path)
        .and_then(|file| file.take(size + 1).read_to_end(&mut saved))
        .is_ok()
        && saved == bytes
}

fn only_notes(text: &str) -> bool {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    let mut notes = 0;
    lines.all(|line| {
        notes += 1;
        noted_path(line).is_some()
    }) && notes > 0
}

fn lend(images: &[&Image]) -> std::io::Result<(TempDir, Vec<PathBuf>)> {
    let folder = tempfile::Builder::new().prefix("aside-acp-").tempdir()?;
    let mut paths = Vec::new();
    for (index, image) in images.iter().enumerate() {
        let name = format!("image-{}.{}", index + 1, image.extension());
        let path = folder.path().join(name);
        goat2_engine_api::private_fs::create_private_file(&path)?.write_all(&image.bytes)?;
        paths.push(path);
    }
    Ok((folder, paths))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lend_writes_owner_only_private_image_files() {
        let png = b"\x89PNG\r\n\x1a\n0000IHDR".to_vec();
        let image = Image::from_bytes(png.clone()).unwrap();
        let (_folder, paths) = lend(&[&image]).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(std::fs::read(&paths[0]).unwrap(), png);
        assert!(goat2_engine_api::private_fs::is_private(&paths[0]).unwrap());
    }
}
