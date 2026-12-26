//! Pure Slack envelope attachment reference extraction, failure notice formatting, and staged
//! upload-request mapping (moved out of `goat2-host-core` so Layer 5 stays below its ratchet).

use goat2_contracts::attachment_upload::{AttachmentImageMimeType, AttachmentUploadRequest};
use goat2_contracts::limits::{
    ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS, ATTACHMENT_IMAGE_MAX_BYTES,
    ATTACHMENT_NAME_MAX_CHARS,
};
use serde_json::Value;

use std::collections::HashMap;
use std::path::Path;

use crate::attachments::{
    AttachmentStageSink, ChannelAttachmentError, ChannelAttachmentFailure, ChannelAttachmentRef,
    ChannelDownloadOptions, StagedChannelFile, download_channel_attachments_batch,
    sanitize_attachment_filename,
};
use crate::slack_agent::ReplyLine;
use crate::slack_native::attachments::parse_slack_files;
use goat2_contracts::{
    ChatAttachment, ItemId, LogEvent, LogLine, NotifyKind, RequestId, TurnItem, TurnItemBody,
};
use goat2_host_kit::inline_marks::strip_inline_marks;

/// Extracted attachment download references and pre-rejected notices from one Slack envelope.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SlackInboundAttachments {
    pub refs: Vec<ChannelAttachmentRef>,
    pub pre_rejected: Vec<ChannelAttachmentFailure>,
}

/// Extracts downloadable attachment references (`attachments` or raw `files`) and pre-rejected
/// notices (`rejectedAttachments`) from an inbound Slack envelope.
pub fn extract_slack_attachments(envelope: &Value) -> SlackInboundAttachments {
    let mut out = SlackInboundAttachments::default();
    if let Some(items) = envelope.get("attachments").and_then(Value::as_array) {
        for item in items {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let s = |k: &str| obj.get(k).and_then(Value::as_str).map(str::to_owned);
            let Some(download_url) = s("downloadUrl").filter(|v| !v.trim().is_empty()) else {
                continue;
            };
            let external_id = s("id")
                .filter(|v| !v.trim().is_empty())
                .unwrap_or_else(|| format!("att-{}", out.refs.len()));
            out.refs.push(ChannelAttachmentRef {
                channel_kind: "slack".to_owned(),
                external_id,
                download_url,
                filename: s("filename").or_else(|| s("title")),
                declared_mime_type: s("mimeType"),
                declared_size_bytes: obj.get("sizeBytes").and_then(Value::as_u64),
            });
        }
    } else if let Some(files) = envelope.get("files") {
        for file in parse_slack_files(files) {
            let Some(download_url) = file.url_private_download.or(file.url_private) else {
                continue;
            };
            if download_url.trim().is_empty() {
                continue;
            }
            out.refs.push(ChannelAttachmentRef {
                channel_kind: "slack".to_owned(),
                external_id: file.id,
                download_url,
                filename: file.name.or(file.title),
                declared_mime_type: file.mimetype,
                declared_size_bytes: file.size.and_then(|n| n.as_u64()),
            });
        }
    }

    if let Some(rejected) = envelope
        .get("rejectedAttachments")
        .and_then(Value::as_array)
    {
        for item in rejected {
            let Some(obj) = item.as_object() else {
                continue;
            };
            let id = obj
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned();
            let filename = sanitize_attachment_filename(
                obj.get("filename").and_then(Value::as_str),
                Some(&id),
            );
            let reason = obj
                .get("detail")
                .or_else(|| obj.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("attachment rejected")
                .to_owned();
            out.pre_rejected.push(ChannelAttachmentFailure {
                external_id: id,
                filename,
                reason,
            });
        }
    }
    out
}

/// Formats structured, sanitized single-line notices for attachments that were rejected or could
/// not be downloaded so inbound channel text is never silently dropped.
pub fn format_attachment_failure_notices(failures: &[ChannelAttachmentFailure]) -> String {
    let mut lines = Vec::with_capacity(failures.len());
    for failure in failures {
        let name = failure
            .filename
            .replace(['\r', '\n', '[', ']'], " ")
            .trim()
            .to_owned();
        let display_name = if name.is_empty() {
            "attachment"
        } else {
            name.as_str()
        };
        let reason = goat2_secret_redaction::redact_text(&failure.reason)
            .replace(['\r', '\n', '[', ']'], " ");
        lines.push(format!(
            "[Attachment unavailable: {display_name} ({})]",
            reason.trim()
        ));
    }
    lines.join("\n")
}

/// Appends formatted attachment failure notices to `text` without exceeding `max_bytes`.
pub fn append_failure_notices(
    mut text: String,
    failures: &[ChannelAttachmentFailure],
    max_bytes: usize,
) -> String {
    if failures.is_empty() {
        return text;
    }
    let notes = format_attachment_failure_notices(failures);
    if notes.is_empty() {
        return text;
    }
    let sep = if text.is_empty() { "" } else { "\n\n" };
    if text.len() + sep.len() + notes.len() <= max_bytes {
        text.push_str(sep);
        text.push_str(&notes);
    }
    text
}

fn clamp_utf16(raw: &str, max_units: usize) -> String {
    let mut units = 0usize;
    let mut end = 0usize;
    for (idx, ch) in raw.char_indices() {
        let len = ch.len_utf16();
        if units + len > max_units {
            break;
        }
        units += len;
        end = idx + ch.len_utf8();
    }
    raw[..end].trim().to_owned()
}

/// Maps a validated [`StagedChannelFile`] into a contract [`AttachmentUploadRequest`].
pub fn upload_request_for_staged(
    staged: &StagedChannelFile,
) -> Result<AttachmentUploadRequest, ChannelAttachmentError> {
    if staged.size_bytes == 0 {
        return Err(ChannelAttachmentError::EmptyFile);
    }
    if staged.size_bytes > ATTACHMENT_FILE_MAX_BYTES {
        return Err(ChannelAttachmentError::SizeExceeded {
            limit: ATTACHMENT_FILE_MAX_BYTES,
        });
    }
    let name = {
        let clamped = clamp_utf16(&staged.filename, ATTACHMENT_NAME_MAX_CHARS);
        if clamped.is_empty() {
            "attachment".to_owned()
        } else {
            clamped
        }
    };
    let mime = staged.mime_type.trim().to_ascii_lowercase();
    if staged.size_bytes <= ATTACHMENT_IMAGE_MAX_BYTES {
        let image_mime = match mime.as_str() {
            "image/png" => Some(AttachmentImageMimeType::Png),
            "image/jpeg" => Some(AttachmentImageMimeType::Jpeg),
            "image/gif" => Some(AttachmentImageMimeType::Gif),
            "image/webp" => Some(AttachmentImageMimeType::Webp),
            _ => None,
        };
        if let Some(mime_type) = image_mime {
            return Ok(AttachmentUploadRequest::Image {
                name,
                mime_type,
                size_bytes: staged.size_bytes,
            });
        }
    }
    let clamped_mime = {
        let c = clamp_utf16(&mime, ATTACHMENT_FILE_MIME_TYPE_MAX_CHARS);
        if c.is_empty() {
            "application/octet-stream".to_owned()
        } else {
            c
        }
    };
    Ok(AttachmentUploadRequest::File {
        name,
        mime_type: clamped_mime,
        size_bytes: staged.size_bytes,
    })
}

/// Runs direct zero-egress attachment downloads, merges failures with pre-rejected items, and
/// formats the combined text + failure notices within `max_bytes`.
pub async fn download_slack_attachments_with_text(
    inbound: SlackInboundAttachments,
    bot_token: Option<&str>,
    staging_dir: &Path,
    sink: &dyn AttachmentStageSink,
    framed_text: String,
    max_bytes: usize,
) -> (String, Vec<ChatAttachment>) {
    let opts = ChannelDownloadOptions {
        bearer_token: bot_token,
        max_bytes: None,
        staging_dir: Some(staging_dir),
        hop_timeout: None,
    };
    let batch = download_channel_attachments_batch(&inbound.refs, &opts, sink).await;
    let mut all_failures = inbound.pre_rejected;
    all_failures.extend(batch.failures);
    let text = append_failure_notices(framed_text, &all_failures, max_bytes);
    (text, batch.attachments)
}

/// Pure classification of Slack transport sidecar JSON events.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlackSidecarDirective {
    AgentSessionStopped,
    SurfaceOpened,
    Interaction,
    LeaseLost(Option<u64>),
    FatalError(String),
    Ignore,
}

pub fn classify_sidecar_event(event: &Value) -> SlackSidecarDirective {
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "agent_session_stopped" => SlackSidecarDirective::AgentSessionStopped,
        "surface_opened" => SlackSidecarDirective::SurfaceOpened,
        "interaction" => SlackSidecarDirective::Interaction,
        "lease_lost" => {
            SlackSidecarDirective::LeaseLost(event.get("leaseSeq").and_then(Value::as_u64))
        }
        "revocation" => SlackSidecarDirective::FatalError(
            event
                .get("kind")
                .and_then(Value::as_str)
                .unwrap_or("token_revoked")
                .to_owned(),
        ),
        "error" if event.get("retryable").and_then(Value::as_bool) == Some(false) => {
            SlackSidecarDirective::FatalError(
                event
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("Slack connection error")
                    .to_owned(),
            )
        }
        _ => SlackSidecarDirective::Ignore,
    }
}

/// Extracted outbound notifications, run status, and request cards from thread log lines.
#[derive(Debug, Default)]
pub struct SlackThreadScanItems {
    /// Without inline mark syntax: no channel draws it.
    pub replies: Vec<(u64, ReplyLine)>,
    pub resolved: Vec<RequestId>,
    pub filed: HashMap<ItemId, TurnItem>,
}

pub fn collect_slack_scan_items(lines: &[LogLine]) -> SlackThreadScanItems {
    let mut out = SlackThreadScanItems::default();
    for line in lines {
        match &line.event {
            LogEvent::UserNotified(n) => {
                let text = strip_inline_marks(&n.text);
                let Some(reply) = goat2_host_kit::push::silence::visible_bot_reply(&text) else {
                    continue;
                };
                out.replies.push((
                    line.seq,
                    ReplyLine {
                        text: reply.into_owned(),
                        is_result: n.kind == NotifyKind::Result,
                        run_id: n.run_id.as_ref().map(|r| r.as_str().to_owned()),
                    },
                ));
            }
            LogEvent::RequestResolved(r) => out.resolved.push(r.request_id.clone()),
            LogEvent::ItemCompleted(done)
                if matches!(
                    done.item.body,
                    TurnItemBody::UserInputRequest { .. } | TurnItemBody::ApprovalRequest { .. }
                ) =>
            {
                out.filed.insert(done.item.id.clone(), done.item.clone());
            }
            _ => {}
        }
    }
    out
}

pub fn staged_failure_notice(text: String, reason: &str, max_total_chars: usize) -> String {
    let f = ChannelAttachmentFailure {
        external_id: "staged".into(),
        filename: "attachments".into(),
        reason: reason.into(),
    };
    append_failure_notices(text, &[f], max_total_chars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn silent_bot_notices_advance_channel_cursor_without_delivery() {
        let lines: Vec<_> = ["NO_REPLY", "Use NO_REPLY here", "**HEARTBEAT_OK**"]
            .into_iter()
            .enumerate()
            .map(|(i, text)| {
                let event = json!({"type":"user.notified","kind":"result","text":text});
                LogLine::new(
                    i as u64 + 1,
                    "2026-12-24T00:00:00Z",
                    serde_json::from_value(event).unwrap(),
                )
            })
            .collect();
        let (replies, last) = crate::unified_runtime::extract_reply_texts(&lines, 0);
        assert_eq!(last, 3);
        assert_eq!(replies, [(2, "Use NO_REPLY here".to_owned())]);
    }

    #[test]
    fn a_reply_for_a_channel_has_no_mark_syntax() {
        let line = |seq: u64, text: &str| {
            let event = json!({"type": "user.notified", "kind": "result", "text": text});
            LogLine::new(
                seq,
                "2026-12-24T00:00:00Z",
                serde_json::from_value(event).unwrap(),
            )
        };
        let lines = [
            line(
                1,
                ":mark[**배포** 완료]{rank=1 tone=good}\n- :mark[2 tests]{rank=3}",
            ),
            line(2, "```\n:mark[x]{rank=1}\n```"),
        ];
        let (replies, last) = crate::unified_runtime::extract_reply_texts(&lines, 0);
        assert_eq!(last, 2);
        assert_eq!(replies[0].1, "**배포** 완료\n- 2 tests");
        assert_eq!(replies[1].1, "```\n:mark[x]{rank=1}\n```");
    }

    #[test]
    fn extracts_routed_attachments_raw_files_and_rejected_notices() {
        let routed = json!({
            "attachments": [{
                "id": "F1",
                "filename": "shot.png",
                "mimeType": "image/png",
                "sizeBytes": 42,
                "downloadUrl": "https://files.slack.com/files-pri/T1-F1/shot.png"
            }],
            "rejectedAttachments": [{
                "id": "F2",
                "filename": "bad.exe",
                "reason": "blocked_type",
                "detail": "Blocked attachment type"
            }]
        });
        let extracted = extract_slack_attachments(&routed);
        assert_eq!(extracted.refs.len(), 1);
        assert_eq!(extracted.refs[0].channel_kind, "slack");
        assert_eq!(extracted.refs[0].external_id, "F1");
        assert_eq!(extracted.refs[0].declared_size_bytes, Some(42));
        assert_eq!(extracted.pre_rejected.len(), 1);
        assert_eq!(extracted.pre_rejected[0].filename, "bad.exe");

        let raw_files = json!({
            "files": [{
                "id": "F9",
                "name": "doc.pdf",
                "mimetype": "application/pdf",
                "size": 100,
                "url_private_download": "https://files.slack.com/files-pri/T1-F9/download/doc.pdf"
            }]
        });
        let from_raw = extract_slack_attachments(&raw_files);
        assert_eq!(from_raw.refs.len(), 1);
        assert_eq!(from_raw.refs[0].external_id, "F9");
        assert_eq!(from_raw.refs[0].filename.as_deref(), Some("doc.pdf"));
    }

    #[test]
    fn failure_notices_sanitize_brackets_newlines_and_secrets_and_respect_cap() {
        let token = concat!("xox", "b-1234567890-1234567890123-SecretBotTokenValue");
        let failures = vec![ChannelAttachmentFailure {
            external_id: "F1".into(),
            filename: "bad[name]\n.png".into(),
            reason: format!("download failed with {token}\r\n[detail]"),
        }];
        let notice = format_attachment_failure_notices(&failures);
        assert!(!notice.contains(token));
        assert!(!notice.contains('\n'));
        assert!(notice.starts_with("[Attachment unavailable: bad name  .png ("));

        let appended = append_failure_notices("hello".into(), &failures, 1024);
        assert!(appended.starts_with("hello\n\n[Attachment unavailable:"));

        let capped = append_failure_notices("hello".into(), &failures, 10);
        assert_eq!(capped, "hello");
    }

    #[test]
    fn upload_request_maps_images_files_and_size_bounds() {
        let base = StagedChannelFile {
            channel_kind: "slack".into(),
            external_id: "F1".into(),
            filename: "diagram.png".into(),
            mime_type: "image/png".into(),
            size_bytes: 128,
            sha256_hex: "00".into(),
            temp_path: PathBuf::from("/tmp/f"),
        };
        assert!(matches!(
            upload_request_for_staged(&base).unwrap(),
            AttachmentUploadRequest::Image {
                mime_type: AttachmentImageMimeType::Png,
                size_bytes: 128,
                ..
            }
        ));

        let empty = StagedChannelFile {
            size_bytes: 0,
            ..base.clone()
        };
        assert!(matches!(
            upload_request_for_staged(&empty),
            Err(ChannelAttachmentError::EmptyFile)
        ));

        let big_image = StagedChannelFile {
            size_bytes: ATTACHMENT_IMAGE_MAX_BYTES + 1,
            ..base.clone()
        };
        assert!(matches!(
            upload_request_for_staged(&big_image).unwrap(),
            AttachmentUploadRequest::File { .. }
        ));

        let too_large = StagedChannelFile {
            size_bytes: ATTACHMENT_FILE_MAX_BYTES + 1,
            ..base
        };
        assert!(matches!(
            upload_request_for_staged(&too_large),
            Err(ChannelAttachmentError::SizeExceeded { .. })
        ));
    }
}
