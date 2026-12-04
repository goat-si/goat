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
        let stripped = std::process::Command::new("/bin/chmod")
            .arg("-N")
            .arg(dir)
            .status()?;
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
        let acl = std::process::Command::new("icacls")
            .arg(dir)
            .args(["/inheritance:r", "/grant:r", &format!("{user}:(OI)(CI)F")])
            .output()?;
        if !acl.status.success() {
            return Err(std::io::Error::other(format!(
                "icacls on the staging folder failed: {}",
                String::from_utf8_lossy(&acl.stdout).trim()
            )));
        }
    }
    Ok(())
}
