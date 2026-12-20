//! TOCTOU-hardened lookup of this running host's loopback HTTP port from `<data_dir>/host.json`.
//!
//! Shared between the paired-phone Pen router (`connectors_http` OAuth redirect URI resolution,
//! scoped phone device preview proxying) and `goat2-host::pen_service`. Never exposes `HttpGuard`
//! or CORS onto the Pen phone router.

use std::io::Read;
use std::path::Path;

use serde::Deserialize;

use crate::http_guard::constant_time_token_eq;

/// Hard cap on `<data_dir>/host.json` size read by [live_host_bound_port]. Real host records are
/// under 2 KiB; capping at 64 KiB bounds memory and prevents DoS if replaced with a huge file.
const MAX_HOST_JSON_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
struct HostPortRecord {
    pid: u32,
    port: u16,
    #[serde(default)]
    token: Option<String>,
}

/// Reads `<data_dir>/host.json` safely and returns its loopback HTTP port ONLY when the file is
/// a regular non-symlink file owned by this user, within [MAX_HOST_JSON_BYTES], naming this exact
/// process (`pid == std::process::id()`), with a non-zero `port`, and carrying a `token` matching
/// `expected_ui_token` in constant time.
pub fn live_host_bound_port(data_dir: &Path, expected_ui_token: &str) -> Option<u16> {
    if expected_ui_token.is_empty() {
        return None;
    }
    let path = data_dir.join("host.json");
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
    }
    #[cfg(not(unix))]
    {
        if std::fs::symlink_metadata(&path)
            .ok()?
            .file_type()
            .is_symlink()
        {
            return None;
        }
    }
    let file = opts.open(&path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_HOST_JSON_BYTES {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        if meta.uid() != me || (meta.mode() & 0o077) != 0 {
            return None;
        }
    }
    let mut buf = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(0).min(4096));
    file.take(MAX_HOST_JSON_BYTES + 1)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 > MAX_HOST_JSON_BYTES {
        return None;
    }
    let record: HostPortRecord = serde_json::from_slice(&buf).ok()?;
    if record.pid != std::process::id() || record.port == 0 {
        return None;
    }
    let token = record.token.as_deref()?;
    if !constant_time_token_eq(token, expected_ui_token) {
        return None;
    }
    Some(record.port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_private(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).expect("write host.json");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
                .expect("chmod 0600");
        }
    }

    #[test]
    fn live_host_bound_port_accepts_verified_record_and_rejects_mismatches() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("host.json");
        let token = "tok-verified-secret-123";
        let pid = std::process::id();

        assert_eq!(live_host_bound_port(dir.path(), token), None);
        assert_eq!(live_host_bound_port(dir.path(), ""), None);

        write_private(
            &path,
            &serde_json::to_vec(&json!({
                "pid": pid,
                "port": 41234,
                "token": token,
            }))
            .expect("json"),
        );
        assert_eq!(live_host_bound_port(dir.path(), token), Some(41234));
        assert_eq!(live_host_bound_port(dir.path(), "wrong-token"), None);

        // Wrong PID rejected.
        write_private(
            &path,
            &serde_json::to_vec(&json!({
                "pid": pid.wrapping_add(1),
                "port": 41234,
                "token": token,
            }))
            .expect("json"),
        );
        assert_eq!(live_host_bound_port(dir.path(), token), None);

        // Zero port rejected.
        write_private(
            &path,
            &serde_json::to_vec(&json!({
                "pid": pid,
                "port": 0,
                "token": token,
            }))
            .expect("json"),
        );
        assert_eq!(live_host_bound_port(dir.path(), token), None);

        // Oversized file rejected.
        let mut huge = vec![b' '; (MAX_HOST_JSON_BYTES as usize) + 16];
        let payload = serde_json::to_vec(&json!({
            "pid": pid,
            "port": 41234,
            "token": token,
        }))
        .expect("json");
        huge[..payload.len()].copy_from_slice(&payload);
        write_private(&path, &huge);
        assert_eq!(live_host_bound_port(dir.path(), token), None);
    }

    #[cfg(unix)]
    #[test]
    fn live_host_bound_port_rejects_group_or_world_accessible_host_json() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("host.json");
        let token = "tok-mode-test";
        write_private(
            &path,
            &serde_json::to_vec(&json!({
                "pid": std::process::id(),
                "port": 41236,
                "token": token,
            }))
            .expect("json"),
        );
        assert_eq!(live_host_bound_port(dir.path(), token), Some(41236));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))
            .expect("chmod 0644");
        assert_eq!(live_host_bound_port(dir.path(), token), None);
    }

    #[cfg(unix)]
    #[test]
    fn live_host_bound_port_rejects_symlinks_via_o_nofollow() {
        let dir = tempfile::tempdir().expect("tempdir");
        let target = dir.path().join("real-host.json");
        let token = "tok-symlink-test";
        std::fs::write(
            &target,
            serde_json::to_vec(&json!({
                "pid": std::process::id(),
                "port": 41235,
                "token": token,
            }))
            .expect("json"),
        )
        .expect("write target");
        std::os::unix::fs::symlink(&target, dir.path().join("host.json")).expect("symlink");
        assert_eq!(live_host_bound_port(dir.path(), token), None);
    }
}
