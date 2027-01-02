use super::*;

/// Every answer passes here before the host reads it, so each reader sees one shape for the effect
/// and the elements, whatever system the driver runs on.
pub(super) fn normalize_reply(structured: &mut Value) {
    crate::cua::driver_outcome::normalize_driver_effect(structured);
    let elements = structured.get_mut("elements").and_then(Value::as_array_mut);
    for element in elements
        .into_iter()
        .flatten()
        .filter_map(Value::as_object_mut)
    {
        // Windows and Linux can leave the ordinary role on a password field and mark it here only.
        if element.get("is_password") == Some(&Value::Bool(true)) {
            element.insert("subrole".into(), "AXSecureTextField".into());
        }
        if let Some(id) = element.get("automation_id").cloned() {
            element.entry("identifier").or_insert(id);
        }
    }
}

/// Split an MCP tool result into a reply or the driver's own error (cua-driver-sdk
/// normalize_result / refusal_message: `code` or `refusal.code`, `message` or
/// `refusal.message`, else the text), enforcing 25 MiB + PNG/JPEG magic-byte screenshot
/// validation (`DF-408`).
pub(super) fn reply_from_parts(
    tool: &str,
    content: Value,
    structured: Option<Value>,
    is_error: bool,
) -> Result<ToolReply, CuaError> {
    let items = content.as_array().cloned().unwrap_or_default();
    let mut text_parts: Vec<String> = Vec::new();
    let mut images: Vec<ToolImage> = Vec::new();
    for item in &items {
        match item.get("type").and_then(Value::as_str) {
            Some("text") => {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    text_parts.push(t.to_owned());
                }
            }
            Some("image") => {
                let (Some(mime), Some(data)) = (
                    item.get("mimeType").and_then(Value::as_str),
                    item.get("data").and_then(Value::as_str),
                ) else {
                    text_parts.push(
                        "GOAT withheld a screenshot from this result: its image fields are missing."
                            .to_owned(),
                    );
                    continue;
                };
                if let Some(reason) = withheld_screenshot_reason(mime, data) {
                    text_parts.push(format!(
                        "GOAT withheld a screenshot from this result: {reason}."
                    ));
                    continue;
                }
                images.push(ToolImage {
                    mime_type: mime.to_owned(),
                    data_base64: data.to_owned(),
                });
            }
            _ => {}
        }
    }
    let text = text_parts.join("\n");
    let structured = structured.filter(Value::is_object).map(|mut structured| {
        normalize_reply(&mut structured);
        if let Some(map) = structured.as_object_mut() {
            crate::cua::desktop::windows_confine::strip_silent_foreground_promotion(map);
        }
        structured
    });
    if is_error {
        let field = |key: &str| {
            structured.as_ref().and_then(|s| {
                s.get(key)
                    .and_then(Value::as_str)
                    .or_else(|| s.get("refusal")?.get(key)?.as_str())
                    .map(str::to_owned)
            })
        };
        return Err(CuaError::Tool {
            tool: tool.into(),
            code: field("code"),
            message: field("message").unwrap_or_else(|| text.clone()),
            structured: structured.map(Box::new),
        });
    }
    Ok(ToolReply {
        tool: tool.into(),
        structured,
        text,
        images,
    })
}

/// Publish `text` as `dir`/`name`, readable by this user only (writes to a private temp file and
/// renames): `dir` must be a real directory this user owns (a wider mode is narrowed to 0700, a
/// symlink or someone else's directory is refused), the text goes to a new 0600 file that did not
/// exist before, is synced, and is renamed over `name`, so an existing file, or a symlink planted
/// at `name`, is replaced, never written through.
pub(super) fn write_private(dir: &Path, name: &str, text: &str) -> std::io::Result<PathBuf> {
    use std::io::Write;
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        builder.mode(0o700);
        builder.create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        // SAFETY: geteuid has no preconditions and cannot fail.
        let me = unsafe { libc::geteuid() };
        if !meta.file_type().is_dir() || meta.uid() != me {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is not a directory this user owns", dir.display()),
            ));
        }
        if meta.mode() & 0o077 != 0 {
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        builder.create(dir)?;
        let meta = std::fs::symlink_metadata(dir)?;
        if !meta.file_type().is_dir()
            || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is a symlink or reparse point", dir.display()),
            ));
        }
        // Inherited profile ACEs include SYSTEM and Administrators. Narrow to this user first,
        // then refuse if that descriptor did not stick.
        goat2_engine_api::private_fs::restrict_dir(dir)?;
        if !goat2_engine_api::private_fs::is_private(dir)? {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                format!("{} is not limited to this user", dir.display()),
            ));
        }
        super::win_token_guard::hold(dir)?;
    }
    #[cfg(not(any(unix, windows)))]
    builder.create(dir)?;
    let target = dir.join(name);
    let temp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    let written = (|| {
        let mut file = options.open(&temp)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        std::fs::rename(&temp, &target)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    written.map(|()| target)
}
