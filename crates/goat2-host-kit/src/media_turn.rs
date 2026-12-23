//! Shared validation and projection helpers for media-only turns (empty/whitespace prompt text
//! paired with validated attachments).

use goat2_contracts::{ChatAttachment, InputAccepted};

/// Standard validation message when a turn has neither non-blank text nor attachments.
pub const EMPTY_TURN_ERROR: &str = "message text or at least one attachment is required";

/// Returns `true` when an incoming turn carries at least one non-blank text character,
/// attachment, or composer context record.
pub fn has_turn_content(text: &str, has_attachments: bool, has_context_records: bool) -> bool {
    !text.trim().is_empty() || has_attachments || has_context_records
}

/// Validates that an incoming turn has non-blank text, at least one attachment, or context.
pub fn validate_turn_content(
    text: &str,
    has_attachments: bool,
    has_context_records: bool,
) -> Result<(), &'static str> {
    has_turn_content(text, has_attachments, has_context_records)
        .then_some(())
        .ok_or(EMPTY_TURN_ERROR)
}

/// Returns the turn's effective summary from an accepted input (`text` or `[Attachments: ...]`).
pub fn input_summary(input: &InputAccepted) -> String {
    effective_turn_summary(&input.text, &input.attachments)
}

/// Formats a container duration in milliseconds into a compact human-readable token
/// (`450ms`, `12s`, `12.5s`, `2m05s`, `1h01m01s`).
pub fn format_duration_compact(duration_ms: u64) -> String {
    if duration_ms < 1_000 {
        return format!("{duration_ms}ms");
    }
    if duration_ms < 60_000 {
        let secs = duration_ms / 1_000;
        let tenths = (duration_ms % 1_000) / 100;
        if tenths == 0 {
            return format!("{secs}s");
        }
        return format!("{secs}.{tenths}s");
    }
    let total_secs = duration_ms / 1_000;
    let hours = total_secs / 3_600;
    let mins = (total_secs % 3_600) / 60;
    let secs = total_secs % 60;
    if hours > 0 {
        format!("{hours}h{mins:02}m{secs:02}s")
    } else {
        format!("{mins}m{secs:02}s")
    }
}

/// Formats a single attachment for title, digest, and turn summary projections.
///
/// Attachments without sniffed video dimensions or duration render as their plain `name` so
/// existing title-context formatting remains unchanged; when video metadata (`width`, `height`,
/// `duration_ms`) is present, it is appended compactly in parentheses.
pub fn format_attachment_descriptor(attachment: &ChatAttachment) -> String {
    let mut meta = Vec::new();
    match (attachment.width, attachment.height) {
        (Some(w), Some(h)) => meta.push(format!("{w}x{h}")),
        (Some(w), None) => meta.push(format!("{w}w")),
        (None, Some(h)) => meta.push(format!("{h}h")),
        (None, None) => {}
    }
    if let Some(duration_ms) = attachment.duration_ms {
        meta.push(format_duration_compact(duration_ms));
    }
    if meta.is_empty() {
        attachment.name.clone()
    } else {
        format!("{} ({})", attachment.name, meta.join(", "))
    }
}

/// Formats a non-empty attachment slice into a compact `[Attachments: ...]` summary line.
/// Returns an empty string when `attachments` is empty.
pub fn format_media_turn_summary(attachments: &[ChatAttachment]) -> String {
    if attachments.is_empty() {
        return String::new();
    }
    let items: Vec<String> = attachments
        .iter()
        .map(format_attachment_descriptor)
        .collect();
    format!("[Attachments: {}]", items.join(", "))
}

/// Returns the turn's text when non-blank, otherwise falls back to the attachment summary for
/// media-only turns.
pub fn effective_turn_summary(text: &str, attachments: &[ChatAttachment]) -> String {
    if !text.trim().is_empty() {
        text.to_owned()
    } else {
        format_media_turn_summary(attachments)
    }
}

/// Computes an initial card title seed from the first non-blank line of `text`, falling back for a
/// media-only turn to a readable name of its files ([media_title]), or `"New thread"`. The seed is
/// provisional: the automatic title replaces it ([is_media_title_seed]).
pub fn first_line_or_media_title(text: &str, attachments: &[ChatAttachment]) -> String {
    let seed = text
        .lines()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_owned())
        .or_else(|| media_title(attachments))
        .unwrap_or_else(|| "New thread".to_owned());
    goat2_contracts::text::clamp_chars(&seed, 80)
}

/// Whether `title` is the seed [first_line_or_media_title] made for this media-only turn, and so may
/// still be replaced by the automatic title.
pub fn is_media_title_seed(title: &str, text: &str, attachments: &[ChatAttachment]) -> bool {
    text.trim().is_empty()
        && !attachments.is_empty()
        && title.trim() == first_line_or_media_title(text, attachments).trim()
}

/// The first file's name, with `+N` for N more files. None without files.
fn media_title(attachments: &[ChatAttachment]) -> Option<String> {
    let (first, more) = attachments.split_first()?;
    let name = readable_name(first);
    Some(if more.is_empty() {
        name
    } else {
        format!("{name} +{}", more.len())
    })
}

/// The file's name on one line, or its kind when the name says nothing: a blank one, or a UUID as
/// phone photo pickers write.
fn readable_name(attachment: &ChatAttachment) -> String {
    let name = attachment
        .name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let stem = name
        .rsplit_once('.')
        .map_or(name.as_str(), |(stem, _)| stem);
    if !name.is_empty() && uuid::Uuid::try_parse(stem).is_err() {
        return name;
    }
    let mime = attachment.mime_type.to_ascii_lowercase();
    let kind = match mime.split('/').next() {
        Some("image") => "Photo",
        Some("video") => "Video",
        Some("audio") => "Audio",
        _ => "File",
    };
    kind.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::ChatAttachmentType;

    fn sample_attachment(
        name: &str,
        mime_type: &str,
        duration_ms: Option<u64>,
        width: Option<u32>,
        height: Option<u32>,
    ) -> ChatAttachment {
        ChatAttachment {
            kind: ChatAttachmentType::File,
            id: "att_1".into(),
            name: name.into(),
            mime_type: mime_type.into(),
            size_bytes: 1024,
            blob: None,
            duration_ms,
            width,
            height,
        }
    }

    #[test]
    fn has_turn_content_rejects_empty_and_accepts_media_only() {
        assert!(!has_turn_content("", false, false));
        assert!(!has_turn_content("   \n\t  ", false, false));
        assert!(has_turn_content("hello", false, false));
        assert!(has_turn_content("", true, false));
        assert!(has_turn_content("   ", true, false));
        assert!(has_turn_content("", false, true));
    }

    #[test]
    fn format_attachment_descriptor_surfaces_video_metadata_and_preserves_plain_names() {
        let png = sample_attachment("screen.png", "image/png", None, None, None);
        assert_eq!(format_attachment_descriptor(&png), "screen.png");

        let video = sample_attachment(
            "demo.mp4",
            "video/mp4",
            Some(12_500),
            Some(1920),
            Some(1080),
        );
        assert_eq!(
            format_attachment_descriptor(&video),
            "demo.mp4 (1920x1080, 12.5s)"
        );

        let short_video = sample_attachment("clip.webm", "video/webm", Some(450), None, None);
        assert_eq!(
            format_attachment_descriptor(&short_video),
            "clip.webm (450ms)"
        );

        let long_video = sample_attachment(
            "walk.mov",
            "video/quicktime",
            Some(125_000),
            Some(1280),
            Some(720),
        );
        assert_eq!(
            format_attachment_descriptor(&long_video),
            "walk.mov (1280x720, 2m05s)"
        );
    }

    #[test]
    fn media_only_turn_summary_and_title_seed_align() {
        let video = sample_attachment(
            "demo.mp4",
            "video/mp4",
            Some(42_000),
            Some(1920),
            Some(1080),
        );
        let summary = effective_turn_summary("   ", std::slice::from_ref(&video));
        assert_eq!(summary, "[Attachments: demo.mp4 (1920x1080, 42s)]");
        // The title a person sees until the automatic one arrives never shows that internal line.
        let title = first_line_or_media_title("   ", std::slice::from_ref(&video));
        assert_eq!(title, "demo.mp4");
        // It is still a seed, so the automatic title fires; another title or a turn with words is not.
        let files = std::slice::from_ref(&video);
        assert!(is_media_title_seed(&title, "   ", files));
        assert!(!is_media_title_seed("Release demo", "   ", files));
        assert!(!is_media_title_seed(&title, "words", files));
        assert!(!is_media_title_seed("New thread", "", &[]));
        assert_eq!(first_line_or_media_title("   ", &[]), "New thread");
    }

    #[test]
    fn a_media_only_first_message_gets_a_readable_provisional_title() {
        let named = |name: &str, mime: &str| sample_attachment(name, mime, None, None, None);
        let title = |attachments: &[ChatAttachment]| first_line_or_media_title("", attachments);
        assert_eq!(title(&[named("IMG_2041.png", "image/png")]), "IMG_2041.png");
        // Phone photo pickers name their files with a UUID, which tells a person nothing.
        let uuid = "7B1F0C52-9D0E-4E0B-8F39-2C1D5A6E7F80";
        for (name, mime, expected) in [
            (format!("{uuid}.png"), "image/png", "Photo"),
            (uuid.to_lowercase().replace('-', ""), "image/jpeg", "Photo"),
            (format!("{uuid}.mov"), "video/quicktime", "Video"),
            (format!("{uuid}.m4a"), "audio/mp4", "Audio"),
            (format!("{uuid}.pdf"), "application/pdf", "File"),
            ("  ".into(), "image/png", "Photo"),
        ] {
            assert_eq!(title(&[named(&name, mime)]), expected, "{name:?}");
        }
        assert_eq!(
            title(&[
                named("notes.pdf", "application/pdf"),
                named("a.png", "image/png"),
                named("b.png", "image/png"),
            ]),
            "notes.pdf +2"
        );
        // One line, at most 80 characters.
        assert_eq!(
            title(&[named(
                "a
 b.png",
                "image/png"
            )]),
            "a b.png"
        );
        let long = title(&[
            named(&"x".repeat(200), "image/png"),
            named("b", "image/png"),
        ]);
        assert_eq!(long.chars().count(), 80);
        // Words still win over the files.
        assert_eq!(
            first_line_or_media_title(
                "
Look at this",
                &[named("a.png", "image/png")]
            ),
            "Look at this"
        );
    }
}
