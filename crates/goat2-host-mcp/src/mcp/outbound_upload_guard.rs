//! MCP-layer outbound upload secret/key exfiltration guard (PRD Part 9).
//!
//! Enforces [`goat2_host_secrets::outbound_upload_guard`] across outbound upload MCP tool calls
//! (`slack.upload`, `thread.send_attachments`, `attachment.prepare_upload`, `origin.report`).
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
    ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED, OutboundUploadFindingKind, OutboundUploadViolation,
    check_outbound_upload_bytes, check_outbound_upload_file, check_outbound_upload_filename,
    check_outbound_upload_path, check_outbound_upload_text,
};

/// Convert an [`OutboundUploadViolation`] into a non-retryable MCP [`SurfaceResult`].
pub fn upload_guard_surface_error(violation: &OutboundUploadViolation) -> SurfaceResult {
    SurfaceError::new(
        ErrorCode::PermissionDenied,
        violation.code,
        violation.message.clone(),
        false,
    )
    .with_details(json!({
        "code": violation.code,
        "findingKind": violation.kind.as_str(),
    }))
    .into()
}

fn check_path_arg(raw: &str) -> Result<(), OutboundUploadViolation> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let path = Path::new(trimmed);
    check_outbound_upload_path(path)?;
    if path.is_file() {
        check_outbound_upload_file(path)?;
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
    }
}
