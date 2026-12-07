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
    // Windows: replace the inherited entries with exactly this user (the token's SID, owner and one
    // OI|CI full-access entry, protected), inherited by what is created inside. One SetSecurityInfo
    // call, read back before it counts: `icacls /inheritance:r /grant:r %USERDOMAIN%\%USERNAME%`
    // failed where that name does not map to a SID, and a failed grant after the inheritance was
    // removed could leave the folder with no entry at all (docs/design/windows-landmine-audit.md WA-4).
    #[cfg(windows)]
    {
        use crate::owner_acl::{Kind, Pinned};
        Pinned::open(dir, Kind::Dir)?.make_exact()?;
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
