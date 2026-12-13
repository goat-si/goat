//! Durable atomic JSON persistence helpers for `McpToolApprovalStore`.

use super::*;

pub(super) fn io_store_err(detail: String) -> AlwaysAllowGateError {
    AlwaysAllowGateError {
        code: ERR_APPROVAL_STORE_IO,
        server_id: String::new(),
        tool_name: String::new(),
        read_only_hint: None,
        destructive_hint: None,
        message: format!("MCP tool approval store error: {detail}"),
    }
}

pub(super) fn load_grants_from_disk(
    path: &Path,
) -> Result<BTreeMap<McpApprovalGrantKey, McpApprovalGrant>, AlwaysAllowGateError> {
    let mut grants = BTreeMap::new();
    if !path.exists() {
        return Ok(grants);
    }
    let bytes = fs::read(path).map_err(|err| io_store_err(format!("read failed: {err}")))?;
    let parsed: PersistedApprovalStore = serde_json::from_slice(&bytes)
        .map_err(|err| io_store_err(format!("corrupt approval store JSON: {err}")))?;
    if parsed.version != STORE_SCHEMA_VERSION {
        return Err(io_store_err(format!(
            "unsupported approval store schema version {}",
            parsed.version
        )));
    }
    if parsed.grants.len() > DEFAULT_MAX_APPROVAL_GRANTS {
        return Err(io_store_err(format!(
            "persisted approval store exceeds capacity ({} > {})",
            parsed.grants.len(),
            DEFAULT_MAX_APPROVAL_GRANTS
        )));
    }
    for grant in parsed.grants {
        validate_identifier("server_id", &grant.key.server_id)?;
        validate_identifier("tool_name", &grant.key.tool_name)?;
        validate_fingerprint("server_config", &grant.server_config_fingerprint)?;
        validate_fingerprint("tool_schema", &grant.tool_schema_fingerprint)?;
        if grant.key.canonical_workspace_root.trim().is_empty()
            || grant.key.canonical_workspace_root.contains('\0')
        {
            return Err(io_store_err(
                "corrupt empty workspace root in persisted grant".to_owned(),
            ));
        }
        grants.insert(grant.key.clone(), grant);
    }
    Ok(grants)
}

pub(super) fn refresh_from_disk_locked(inner: &mut StoreInner) -> Result<(), AlwaysAllowGateError> {
    let Some(ref path) = inner.backing_path else {
        return Ok(());
    };
    inner.grants = load_grants_from_disk(path)?;
    Ok(())
}

pub(super) fn persist_locked(inner: &StoreInner) -> Result<(), AlwaysAllowGateError> {
    let Some(ref path) = inner.backing_path else {
        return Ok(());
    };
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        fs::create_dir_all(parent)
            .map_err(|err| io_store_err(format!("create_dir_all failed: {err}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let payload = PersistedApprovalStore {
        version: STORE_SCHEMA_VERSION,
        grants: inner.grants.values().cloned().collect(),
    };
    let bytes = serde_json::to_vec_pretty(&payload)
        .map_err(|err| io_store_err(format!("serialize failed: {err}")))?;

    let tmp_name = format!(
        ".{}.tmp.{}",
        path.file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("mcp_approvals"),
        uuid::Uuid::new_v4()
    );
    let tmp_path = path.with_file_name(tmp_name);

    let mut file = {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&tmp_path)
            .map_err(|err| io_store_err(format!("create temp file failed: {err}")))?
    };

    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_store_err(format!("write temp file failed: {err}")));
    }
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_store_err(format!("atomic rename failed: {err}")));
    }
    Ok(())
}
