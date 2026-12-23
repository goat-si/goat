//! What an older GOAT leaves when it runs on this folder after its key was sealed.
//!
//! It finds no key it knows, writes a plaintext one of its own and may sign in under it. That key is
//! never used here: a plaintext file beside a sealed vault could be anyone's. What was sealed under
//! it is moved aside, so the person can sign in again instead of finding the store locked for good.

use super::*;
use crate::mcp_oauth_sealed::open_oauth_bundle;
use crate::store::read_value;

/// Added to the file names of what was moved aside. Nothing reads them again.
const ASIDE_SUFFIX: &str = ".other-key";

/// Moves aside every sealed OAuth item in the folder that does not open under `key`. Called while
/// an older version's plaintext key is there, before it is deleted; a second run changes nothing.
/// An item that cannot be read now is an error, so the next use tries again.
pub(super) fn set_aside_what_does_not_open(
    secrets: &dyn SecretStore,
    key: &[u8],
) -> Result<(), StoreError> {
    let Some(dir) = secrets.directory() else {
        return Ok(());
    };
    let sealing = UnboundKey::new(&AES_256_GCM, key)
        .map(LessSafeKey::new)
        .map_err(|_| corrupt())?;
    let mut servers = BTreeSet::new();
    let mut aside = Vec::new();

    let bundle = SealedMcpOAuthStore::in_secrets_dir(dir);
    if let Some(sealed) = read_value(bundle.path())? {
        match open_oauth_bundle(key, &sealed) {
            Ok(records) => servers.extend(records.into_keys()),
            Err(_) => aside.push(bundle.path().to_path_buf()),
        }
    }
    let mut has_index = false;
    if let Some(sealed) = secrets.get(MCP_OAUTH_INDEX_NAME)?
        && let Ok(plain) = open_sealed(&sealing, INDEX_AAD.to_vec(), &sealed)
        && let Ok(index) = serde_json::from_slice::<IndexBody>(&plain)
    {
        servers.extend(index.servers);
        has_index = true;
    }
    // A record's file name is a hash; its seal needs the server's own name.
    let known: std::collections::HashMap<String, &String> = servers
        .iter()
        .map(|server| (record_name(server), server))
        .collect();
    for name in secrets.names()? {
        let aad = if name == MCP_OAUTH_INDEX_NAME {
            Some(INDEX_AAD.to_vec())
        } else if let Some(id) = name.strip_prefix(MCP_OAUTH_REVOKE_PREFIX) {
            Some(revoke_aad_for(id))
        } else if let Some(slot) = name.strip_prefix(CONNECTOR_PREFIX) {
            Some(connector_aad_for(slot))
        } else if is_record_name(&name) {
            known.get(&name).map(|server| aad_for(server))
        } else {
            continue;
        };
        let Some(sealed) = secrets.get(&name)? else {
            continue;
        };
        let opens = aad.is_some_and(|aad| open_sealed(&sealing, aad, &sealed).is_ok());
        if !opens {
            aside.push(dir.join(format!("{name}.bin")));
        }
    }
    for path in &aside {
        let mut to = path.as_os_str().to_owned();
        to.push(ASIDE_SUFFIX);
        std::fs::rename(path, to).map_err(StoreError::Persist)?;
    }
    // Records no index names are deleted without being revoked, so the bundle's names go in one.
    if !has_index && !servers.is_empty() {
        let body = serde_json::to_vec(&IndexBody { servers }).map_err(|_| corrupt())?;
        let body = Zeroizing::new(body);
        let index = seal_item(&sealing, &SystemRandom::new(), INDEX_AAD.to_vec(), body)?;
        secrets.set(MCP_OAUTH_INDEX_NAME, &index)?;
    }
    // Durable before the plaintext key goes: it is what brings the next use here again.
    #[cfg(unix)]
    std::fs::File::open(dir)
        .and_then(|dir| dir.sync_all())
        .map_err(StoreError::Persist)?;
    if !aside.is_empty() {
        tracing::warn!(
            items = aside.len(),
            "MCP OAuth items an older version sealed under its own key were set aside; sign in again"
        );
    }
    Ok(())
}
