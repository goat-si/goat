//! MCP-layer outbound upload secret/key exfiltration guard (PRD Part 9).
//!
//! Enforces [`goat2_host_secrets::outbound_upload_guard`] across outbound upload MCP tool calls
//! (`slack.upload`, `thread.send_attachments`, `attachment.prepare_upload`, `attachment.deliver`,
//! `origin.report`).
//!
//! Security & compatibility invariants:
//! - Sensitive paths/filenames (including symlinks to credential stores) are blocked immediately
//!   with non-retryable [`ErrorCode::PermissionDenied`] and [`ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED`].
//! - For on-disk files that exist, scans the full contents for private keys, registered live
//!   secrets, and credential patterns before handing control to downstream handlers.
//! - For non-existent synthetic test paths (e.g. unit-test fixtures that never touch disk),
//!   path-name rules still run without failing on missing files so downstream tier/gate tests
//!   keep their exact error ordering.

use std::path::Path;

use serde_json::{Value, json};

use crate::api::{ErrorCode, SurfaceError, SurfaceResult};

pub use goat2_host_secrets::outbound_upload_guard::{
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, OutboundUploadLocation,
    OutboundUploadViolation, check_outbound_upload_bytes, check_outbound_upload_file,
    check_outbound_upload_filename, check_outbound_upload_path, check_outbound_upload_text,
};

/// Convert an [`OutboundUploadViolation`] into a non-retryable MCP [`SurfaceResult`].
pub fn upload_guard_surface_error(violation: &OutboundUploadViolation) -> SurfaceResult {
    let mut details = serde_json::Map::new();
    details.insert("code".to_owned(), json!(violation.code));
    details.insert("findingKind".to_owned(), json!(violation.kind.as_str()));
    if let Some(pattern) = &violation.pattern {
        details.insert("pattern".to_owned(), json!(pattern));
    }
    if let Some(loc) = &violation.location {
        if let Some(member) = &loc.archive_member {
            details.insert("archiveMember".to_owned(), json!(member));
        }
        if let Some(offset) = loc.byte_offset {
            details.insert("byteOffset".to_owned(), json!(offset));
        }
        if let Some(line) = loc.line {
            details.insert("line".to_owned(), json!(line));
        }
    }
    SurfaceError::new(
        ErrorCode::PermissionDenied,
        violation.code,
        violation.message.clone(),
        false,
    )
    .with_details(Value::Object(details))
    .into()
}

fn check_path_arg(raw: &str) -> Result<(), OutboundUploadViolation> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    // Some tools open the path as given, others without the spaces around it.
    let given = (raw != trimmed).then_some(raw);
    for path in [trimmed].into_iter().chain(given).map(Path::new) {
        check_outbound_upload_path(path)?;
        if path.is_file() {
            check_outbound_upload_file(path)?;
        }
    }
    Ok(())
}

/// Inspect an MCP call's arguments for outbound upload secret exfiltration before dispatch.
pub fn check_mcp_call_outbound_upload(path: &str, args: &Value) -> Option<SurfaceResult> {
    let result: Result<(), OutboundUploadViolation> = match path {
        "slack.upload" => (|| {
            if let Some(p) = args.get("path").and_then(Value::as_str) {
                check_path_arg(p)?;
            }
            if let Some(title) = args.get("title").and_then(Value::as_str) {
                check_outbound_upload_text(title)?;
            }
            if let Some(comment) = args.get("comment").and_then(Value::as_str) {
                check_outbound_upload_text(comment)?;
            }
            Ok(())
        })(),
        "thread.send_attachments" => (|| {
            if let Some(items) = args.get("attachments").and_then(Value::as_array) {
                for item in items {
                    if let Some(p) = item.as_str() {
                        check_path_arg(p)?;
                    } else if let Some(p) = item.get("path").and_then(Value::as_str) {
                        check_path_arg(p)?;
                    }
                    if let Some(name) = item.get("name").and_then(Value::as_str) {
                        check_outbound_upload_filename(name)?;
                    }
                }
            }
            Ok(())
        })(),
        "attachment.prepare_upload" => (|| {
            if let Some(name) = args
                .get("upload")
                .and_then(|u| u.get("name"))
                .and_then(Value::as_str)
            {
                check_outbound_upload_filename(name)?;
            }
            if let Some(name) = args.get("name").and_then(Value::as_str) {
                check_outbound_upload_filename(name)?;
            }
            if let Some(p) = args.get("path").and_then(Value::as_str) {
                check_path_arg(p)?;
            }
            Ok(())
        })(),
        "attachment.deliver" => (|| {
            let paths = args.get("paths").and_then(Value::as_array);
            for path in paths.into_iter().flatten().filter_map(Value::as_str) {
                check_path_arg(path)?;
            }
            Ok(())
        })(),
        "origin.report" => (|| {
            if let Some(items) = args.get("attachments").and_then(Value::as_array) {
                for item in items {
                    if let Some(p) = item.as_str() {
                        check_path_arg(p)?;
                    } else if let Some(p) = item.get("path").and_then(Value::as_str) {
                        check_path_arg(p)?;
                    }
                }
            }
            Ok(())
        })(),
        _ => Ok(()),
    };

    result.err().map(|v| upload_guard_surface_error(&v))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "notes.txt " with a space at its end was sent unscanned, because the guard looked for "notes.txt".
    #[cfg(unix)]
    #[test]
    fn a_space_around_a_file_name_does_not_skip_the_scan() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("notes.txt ");
        let key = [
            "-----BEGIN RSA PRIVATE",
            " KEY-----\nMIIE\n-----END RSA PRIVATE",
            " KEY-----",
        ];
        std::fs::write(&file, key.concat()).unwrap();
        let blocked = |args: Value| check_mcp_call_outbound_upload("attachment.deliver", &args);
        assert!(blocked(json!({"paths": [file.to_str().unwrap()]})).is_some());
        std::fs::write(&file, "minutes").unwrap();
        assert!(blocked(json!({"paths": [file.to_str().unwrap()]})).is_none());
    }

    #[test]
    fn mcp_upload_guard_blocks_sensitive_paths_and_secret_files_while_allowing_benign_ones() {
        let blocked = check_mcp_call_outbound_upload(
            "slack.upload",
            &json!({"path": "/home/alice/.ssh/id_rsa"}),
        )
        .expect("sensitive path must be blocked");
        assert!(matches!(
            blocked,
            SurfaceResult::Error { ref error }
                if error.code == ErrorCode::PermissionDenied
                    && error.reason == ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED
        ));

        // Synthetic non-existent benign path passes so downstream Slack gate handles it.
        assert!(
            check_mcp_call_outbound_upload("slack.upload", &json!({"path": "/tmp/x"})).is_none()
        );

        // Existing file containing a PEM private key is blocked on disk scan.
        let dir = tempfile::tempdir().unwrap();
        let secret_file = dir.path().join("notes.txt");
        std::fs::write(
            &secret_file,
            b"notes\n-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEA\n",
        )
        .unwrap();
        // One file with a key among the files of a reply refuses the call.
        let benign = dir.path().join("report.docx");
        std::fs::write(&benign, b"report").unwrap();
        let deliver = |paths: &[&Path]| {
            check_mcp_call_outbound_upload("attachment.deliver", &json!({ "paths": paths }))
        };
        assert!(deliver(&[&benign]).is_none());
        assert!(matches!(
            deliver(&[&benign, &secret_file]),
            Some(SurfaceResult::Error { ref error })
                if error.reason == ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED
        ));

        let blocked_content = check_mcp_call_outbound_upload(
            "thread.send_attachments",
            &json!({"attachments": [{"path": secret_file.to_string_lossy()}]}),
        )
        .expect("file containing PEM key must be blocked");
        assert!(matches!(
            blocked_content,
            SurfaceResult::Error { ref error }
                if error.reason == ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED
        ));

        // Benign file passes cleanly.
        let safe_file = dir.path().join("summary.md");
        std::fs::write(&safe_file, b"# Summary\nAll checks passed.\n").unwrap();
        assert!(
            check_mcp_call_outbound_upload(
                "thread.send_attachments",
                &json!({"attachments": [{"path": safe_file.to_string_lossy()}]})
            )
            .is_none()
        );
        let blocked_prepare = check_mcp_call_outbound_upload(
            "attachment.prepare_upload",
            &json!({
                "upload": {
                    "type": "file",
                    "name": ".env",
                    "mimeType": "text/plain",
                    "sizeBytes": 16
                },
                "clientRequestId": "req-upload-guard-1"
            }),
        )
        .expect("nested upload.name sensitive filename must be blocked");
        let serialized_prepare = serde_json::to_value(&blocked_prepare).unwrap();
        assert_eq!(
            serialized_prepare["error"]["reason"],
            ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED
        );

        // origin.report refusal surfaces structured pattern + location details without secret bytes.
        let env_secret = "mcp_origin_report_plain_secret_4433";
        let renamed_apk = dir.path().join("fake-build.apk");
        std::fs::write(&renamed_apk, format!("ok=1\nAPI_SECRET={env_secret}\n")).unwrap();
        let blocked_origin = check_mcp_call_outbound_upload(
            "origin.report",
            &json!({"attachments": [renamed_apk.to_string_lossy()]}),
        )
        .expect("renamed text secret on origin.report must be blocked");
        let serialized_origin = serde_json::to_value(&blocked_origin).unwrap();
        assert_eq!(
            serialized_origin["error"]["reason"],
            ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED
        );
        assert_eq!(
            serialized_origin["error"]["details"]["pattern"],
            "secret-assignment"
        );
        assert_eq!(serialized_origin["error"]["details"]["line"], 2);
        assert!(
            serialized_origin["error"]["details"]["byteOffset"]
                .as_u64()
                .is_some()
        );
        assert!(!serialized_origin.to_string().contains(env_secret));
    }
}
