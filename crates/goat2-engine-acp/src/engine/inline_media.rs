//! Reads an attachment that is sent inside the prompt, within its size limit.

use goat2_contracts::ChatAttachment;

pub(super) fn read_inline_media(
    attachment: &ChatAttachment,
    path: Option<std::path::PathBuf>,
    limit: u64,
    audio: Option<&str>,
) -> Result<(std::path::PathBuf, Vec<u8>), String> {
    use std::io::Read as _;
    let path = path.ok_or_else(|| format!("Invalid attachment id '{}'", attachment.id))?;
    let unreadable = || format!("Failed to read attachment '{}'", attachment.id);
    let meta = std::fs::metadata(&path).map_err(|_| unreadable())?;
    let validate_size = |len: u64| {
        if !meta.is_file() || len == 0 {
            return Err(format!(
                "Attachment '{}' is empty or unreadable.",
                attachment.name
            ));
        }
        if len > limit {
            return Err(format!(
                "Attachment '{}' exceeds the inline media size limit.",
                attachment.name
            ));
        }
        Ok(())
    };
    validate_size(meta.len())?;
    let mut bytes = Vec::new();
    std::fs::File::open(&path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(|_| unreadable())?;
    validate_size(bytes.len() as u64)?;
    if audio.is_some_and(|mime| !goat2_engine_api::audio::is_valid_audio_header(mime, &bytes)) {
        return Err(format!(
            "Attachment '{}' is not a valid audio file.",
            attachment.name
        ));
    }
    Ok((path, bytes))
}
