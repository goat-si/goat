//! Private staging folders (moved from goat2-host `server.rs`, PART_HOT Wave 0a).

use std::path::Path;

/// Make the new staging folder private to this user (macOS: drop inherited ACL entries;
/// Windows: an allow-list of exactly this user). Elsewhere the 0700 mode already does it.
pub fn make_staging_private(dir: &Path) -> std::io::Result<()> {
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = dir;
    // macOS ACLs sit beside the mode: drop entries the new folder inherited.
    #[cfg(target_os = "macos")]
    {
        // Spawned under the host's spawn lock (goat2_engine_api::spawn_guard); the wait runs outside it.
        let mut chmod = std::process::Command::new("/bin/chmod");
        chmod.arg("-N").arg(dir);
        let stripped = goat2_engine_api::spawn_guard::spawn_locked(|| chmod.spawn())?.wait()?;
        if !stripped.success() {
            return Err(std::io::Error::other(
                "chmod -N on the staging folder failed",
            ));
        }
    }
    // Windows: a new folder has only inherited entries; removing inheritance leaves an
    // allow-list of exactly this user, inherited by what is created inside.
    #[cfg(windows)]
    {
        let user = match (std::env::var("USERDOMAIN"), std::env::var("USERNAME")) {
            (Ok(d), Ok(u)) if !d.is_empty() => format!("{d}\\{u}"),
            (_, Ok(u)) => u,
            _ => {
                return Err(std::io::Error::other(
                    "no USERNAME for the staging folder ACL",
                ));
            }
        };
        // std output()'s stdio, spawned under the host's spawn lock; the wait runs outside it.
        let mut icacls = std::process::Command::new("icacls");
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        icacls.no_console_window();
        icacls
            .arg(dir)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:(OI)(CI)F")])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let acl =
            goat2_engine_api::spawn_guard::spawn_locked(|| icacls.spawn())?.wait_with_output()?;
        if !acl.status.success() {
            return Err(std::io::Error::other(format!(
                "icacls on the staging folder failed: {}",
                String::from_utf8_lossy(&acl.stdout).trim()
            )));
        }
    }
    Ok(())
}

#[cfg(all(test, windows))]
mod tests {
    /// The staging folder ends owner-only whatever USERDOMAIN and USERNAME say. Run it on Windows as
    /// is and with `USERDOMAIN=NO-SUCH-DOMAIN`: that name maps to no SID, and before WA-4 the icacls
    /// grant failed there after the inheritance was removed (docs/design/windows-landmine-audit.md WA-4).
    #[test]
    fn staging_folder_is_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staging");
        std::fs::create_dir(&staging).unwrap();
        super::make_staging_private(&staging).unwrap();
        assert!(crate::owner_acl::is_owner_only(&staging).unwrap());
        let inside = staging.join("file");
        std::fs::write(&inside, b"x").unwrap();
        assert!(crate::owner_acl::is_owner_only(&inside).unwrap());
    }
}
