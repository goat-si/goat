//! The private sign-in files of an Antigravity profile: reading them without following links, dropping a
//! stale override, and copying the system login into the profile.

use super::*;

const MAX_AUTH_STATE_BYTES: u64 = 4_096;
const MAX_OAUTH_TOKEN_BYTES: u64 = 64 * 1024;

/// Check whether `dir` is a real directory (never a symlink) without following links on Unix.
fn is_real_dir_no_follow(dir: &Path) -> bool {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT keeps a link from being followed; Windows opens a folder
        // only with FILE_FLAG_BACKUP_SEMANTICS.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS);
    }
    match options.open(dir) {
        Ok(file) => file.metadata().is_ok_and(|meta| meta.file_type().is_dir()),
        Err(_) => false,
    }
}

/// Read a bounded regular file without following symlinks or blocking on FIFOs.
/// Returns `Ok(None)` when the file does not exist, and `Err(())` when it is a symlink,
/// non-regular file, empty, oversized, or unreadable.
fn read_regular_file_no_follow(path: &Path, max_bytes: u64) -> Result<Option<Vec<u8>>, ()> {
    use std::io::Read;
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(()),
    };
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.file_type().is_file() || meta.len() == 0 || meta.len() > max_bytes {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    if bytes.is_empty() || bytes.len() as u64 > max_bytes {
        return Err(());
    }
    Ok(Some(bytes))
}

/// Create a new private (`0600` on Unix) temporary file in `dir`, refusing existing paths and
/// symlinks, write `bytes` and sync to disk, then atomically rename over `dest_name`.
fn write_atomic_private_file(dir: &Path, dest_name: &str, bytes: &[u8]) -> bool {
    use std::io::Write;
    let dest = dir.join(dest_name);
    if let Ok(meta) = std::fs::symlink_metadata(&dest)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        return false;
    }
    let mut tmp = None;
    for _ in 0..8 {
        let candidate = dir.join(format!(
            ".{dest_name}.{}.tmp",
            uuid::Uuid::new_v4().simple()
        ));
        let mut options = std::fs::File::options();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
        }
        match options.open(&candidate) {
            Ok(file) => {
                tmp = Some((candidate, file));
                break;
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(_) => return false,
        }
    }
    let Some((tmp_path, mut file)) = tmp else {
        return false;
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    if let Ok(meta) = std::fs::symlink_metadata(&dest)
        && (meta.file_type().is_symlink() || !meta.is_file())
    {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    if std::fs::rename(&tmp_path, &dest).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    true
}

/// Remove a sticky `cache/acp-auth-state.json` override (`gemini-api-key` or `agent-platform`)
/// before a Google OAuth launch so `agy acp` does not stay pinned to a prior non-Google override.
/// Never follows symlinks. Returns `true` when an override file was removed.
pub fn clear_stale_override_auth_state(acp_dir: &Path) -> bool {
    if acp_dir.as_os_str().is_empty() || !is_real_dir_no_follow(acp_dir) {
        return false;
    }
    let cache = acp_dir.join("cache");
    if !is_real_dir_no_follow(&cache) {
        return false;
    }
    let state = cache.join("acp-auth-state.json");
    let Ok(Some(bytes)) = read_regular_file_no_follow(&state, MAX_AUTH_STATE_BYTES) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
        return false;
    };
    let is_override = matches!(
        value.get("methodId").and_then(Value::as_str),
        Some("gemini-api-key" | "agent-platform")
    );
    if !is_override {
        return false;
    }
    std::fs::remove_file(&state).is_ok()
}

/// Failure while synchronizing the system `agy` login file into a profile directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncSystemLoginError {
    /// A source or destination path was a symlink or non-regular file (fail closed).
    UnsafePath(&'static str),
    /// The authoritative source token file could not be parsed as a JSON object.
    CorruptToken(&'static str),
    /// A filesystem read, remove, or atomic write failed.
    Io(&'static str),
}

impl std::fmt::Display for SyncSystemLoginError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnsafePath(name) => write!(
                f,
                "Refused to sync Antigravity system login: {name} is a symlink or non-regular path."
            ),
            Self::CorruptToken(name) => write!(
                f,
                "Refused to sync Antigravity system login: {name} is not a valid JSON object."
            ),
            Self::Io(op) => write!(
                f,
                "Failed to sync Antigravity system login into profile during {op}."
            ),
        }
    }
}

impl std::error::Error for SyncSystemLoginError {}

fn remove_regular_file_no_follow(path: &Path) -> Result<bool, SyncSystemLoginError> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_file() => {
            Err(SyncSystemLoginError::UnsafePath("profile token"))
        }
        Ok(_) => std::fs::remove_file(path)
            .map(|()| true)
            .map_err(|_| SyncSystemLoginError::Io("remove stale token")),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(SyncSystemLoginError::Io("stat profile token")),
    }
}

/// Atomically copy the single authoritative system `agy` OAuth token file from
/// `<user_home>/.gemini/antigravity-cli/` into `<acp_dir>/` (created `0600` up-front via
/// `create_new`, never symlinking or following symlinks) for file-token hosts running in
/// `SystemCli` mode.
///
/// Single-authority precedence:
/// - `antigravity-oauth-token-unified` (`agy 1.5.30+`) is strictly authoritative when present;
///   corrupt or symlinked unified files fail closed without falling back to the legacy file.
/// - Otherwise `antigravity-oauth-token` (`agy <= 1.5.29`) is authoritative when present.
/// - Delete-before-rename removes any superseded sibling filename first so `<acp_dir>` holds at
///   most one OAuth token file even across interrupted transitions.
/// - Returns `Ok(true)` if a file was created, updated, or removed; `Ok(false)` if unchanged;
///   `Err(_)` on unsafe paths, corrupt authoritative tokens, or I/O failures.
pub fn sync_system_login_file_into_profile(
    acp_dir: &Path,
    user_home: &Path,
) -> Result<bool, SyncSystemLoginError> {
    if acp_dir.as_os_str().is_empty() || user_home.as_os_str().is_empty() {
        return Ok(false);
    }
    if !is_real_dir_no_follow(acp_dir) {
        return Err(SyncSystemLoginError::UnsafePath("profile acp directory"));
    }
    let unified_dest = acp_dir.join(UNIFIED_OAUTH_TOKEN_FILE);
    let legacy_dest = acp_dir.join(LEGACY_OAUTH_TOKEN_FILE);
    for (dest, label) in [
        (&unified_dest, UNIFIED_OAUTH_TOKEN_FILE),
        (&legacy_dest, LEGACY_OAUTH_TOKEN_FILE),
    ] {
        if let Ok(meta) = std::fs::symlink_metadata(dest)
            && (meta.file_type().is_symlink() || !meta.is_file())
        {
            return Err(SyncSystemLoginError::UnsafePath(label));
        }
    }

    let gemini_dir = user_home.join(".gemini");
    let source_dir = gemini_dir.join("antigravity-cli");
    if !is_real_dir_no_follow(&gemini_dir) || !is_real_dir_no_follow(&source_dir) {
        let gemini_absent = std::fs::symlink_metadata(&gemini_dir)
            .err()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        let source_absent = std::fs::symlink_metadata(&source_dir)
            .err()
            .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
        if !gemini_absent && !source_absent {
            return Err(SyncSystemLoginError::UnsafePath("system cli directory"));
        }
        let removed_unified = remove_regular_file_no_follow(&unified_dest)?;
        let removed_legacy = remove_regular_file_no_follow(&legacy_dest)?;
        return Ok(removed_unified || removed_legacy);
    }

    let unified_source = source_dir.join(UNIFIED_OAUTH_TOKEN_FILE);
    let legacy_source = source_dir.join(LEGACY_OAUTH_TOKEN_FILE);

    let (active_name, inactive_dest, bytes) =
        match read_regular_file_no_follow(&unified_source, MAX_OAUTH_TOKEN_BYTES) {
            Ok(Some(bytes)) => (UNIFIED_OAUTH_TOKEN_FILE, &legacy_dest, bytes),
            Err(()) => return Err(SyncSystemLoginError::UnsafePath(UNIFIED_OAUTH_TOKEN_FILE)),
            Ok(None) => match read_regular_file_no_follow(&legacy_source, MAX_OAUTH_TOKEN_BYTES) {
                Ok(Some(bytes)) => (LEGACY_OAUTH_TOKEN_FILE, &unified_dest, bytes),
                Err(()) => return Err(SyncSystemLoginError::UnsafePath(LEGACY_OAUTH_TOKEN_FILE)),
                Ok(None) => {
                    let removed_unified = remove_regular_file_no_follow(&unified_dest)?;
                    let removed_legacy = remove_regular_file_no_follow(&legacy_dest)?;
                    return Ok(removed_unified || removed_legacy);
                }
            },
        };

    let system_token = serde_json::from_slice::<Value>(&bytes)
        .map_err(|_| SyncSystemLoginError::CorruptToken(active_name))?;
    if !system_token.is_object() {
        return Err(SyncSystemLoginError::CorruptToken(active_name));
    }

    // Delete-before-rename: remove any superseded sibling filename first so `<acp_dir>` never holds
    // two conflicting token files simultaneously, even on an interrupted switch.
    let removed_sibling = remove_regular_file_no_follow(inactive_dest)?;
    let active_dest = acp_dir.join(active_name);

    if let Ok(Some(existing)) = read_regular_file_no_follow(&active_dest, MAX_OAUTH_TOKEN_BYTES) {
        if existing == bytes {
            return Ok(removed_sibling);
        }
        // Preserve a newer refresh for the same credential; a different refresh token can be
        // an account switch and must take precedence even if its expiry is earlier.
        if let Ok(profile_token) = serde_json::from_slice::<Value>(&existing)
            && let Some(refresh) = system_token
                .get("refresh_token")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            && profile_token.get("refresh_token").and_then(Value::as_str) == Some(refresh)
            && let Some(system_expiry) = system_token.get("expiry_date").and_then(Value::as_u64)
            && let Some(profile_expiry) = profile_token.get("expiry_date").and_then(Value::as_u64)
            && profile_expiry > system_expiry
        {
            return Ok(removed_sibling);
        }
    }
    if write_atomic_private_file(acp_dir, active_name, &bytes) {
        Ok(true)
    } else {
        Err(SyncSystemLoginError::Io("atomic write"))
    }
}
