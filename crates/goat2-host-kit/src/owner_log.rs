//! The owner generation log (moved from goat2-host `server.rs` with R-FP-5, which made it
//! owner-only on every platform).

use std::path::Path;

use serde::{Deserialize, Serialize};

/// `<dataDir>/server-owner.log`: one JSON line per host start, appended once that host holds the
/// store lock, so the last line names the current lock holder. Lifted from GOAT v1's owner
/// generation log (`server-owner.lock`, apps/server/src/serverOwnerLockFile.ts: every lock
/// acquisition records its owner) and owner tags (serverOwnerLock.ts `serverOwnerTag`). The app
/// reads it to prove that the running host is one it started (see docs/structure/10_processes.md).
pub const OWNER_LOG: &str = "server-owner.log";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OwnerGeneration {
    pub generation: u64,
    /// `app:<ownerId>`, `app` (no owner id) or `service`.
    pub owner: String,
    pub instance: String,
    pub pid: u32,
    pub started_at_ms: u64,
}

/// Appends this start's line; only called while holding the store lock. Keeps the newest 200
/// lines once the file passes 64 KiB.
///
/// The log is this user's alone (R-FP-5): a log that is not (an older one, or one from before
/// owner-only ACLs on Windows, which someone else may still hold open) is rewritten into a new
/// private file first, and the line is appended only through a handle on a private file
/// (goat2_engine_api::private_fs::open_private_append; 0600, the owner-only DACL on Windows).
pub fn append_owner_generation(data_dir: &Path, entry: &OwnerGeneration) -> std::io::Result<()> {
    use goat2_engine_api::private_fs;
    use std::io::Write;
    let path = data_dir.join(OWNER_LOG);
    let line = serde_json::to_string(entry).map_err(std::io::Error::other)?;
    let too_big = std::fs::metadata(&path)
        .map(|m| m.len() > 64 * 1024)
        .unwrap_or(false);
    let not_private = match private_fs::is_private_as_made(&path) {
        Ok(private) => !private,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(e),
    };
    if too_big || not_private {
        let old = std::fs::read_to_string(&path).unwrap_or_default();
        let lines: Vec<&str> = old.lines().collect();
        let kept = lines[lines.len().saturating_sub(200)..].join("\n");
        let tmp = data_dir.join(format!("{OWNER_LOG}.tmp"));
        // A leftover temp file goes first: the new one is created private, never reused.
        match std::fs::remove_file(&tmp) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let written = private_fs::create_private_file(&tmp).and_then(|mut file| {
            if !kept.is_empty() {
                file.write_all(format!("{kept}\n").as_bytes())?;
            }
            file.sync_data()?;
            drop(file);
            std::fs::rename(&tmp, &path)
        });
        if let Err(e) = written {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    let mut file = private_fs::open_private_append(&path)?;
    file.write_all(format!("{line}\n").as_bytes())?;
    file.sync_data()
}

/// The newest readable line of the owner log.
pub fn last_owner_generation(data_dir: &Path) -> Option<OwnerGeneration> {
    let text = std::fs::read_to_string(data_dir.join(OWNER_LOG)).ok()?;
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-FP-5: an owner log someone else could read (an older one; on Windows, one from before
    /// owner-only ACLs) is rewritten into a new private file, its lines kept, before this start's
    /// line is appended.
    #[test]
    fn a_wider_owner_log_is_rewritten_private() {
        use goat2_engine_api::private_fs::is_private;
        let dir = tempfile::tempdir().unwrap();
        let entry = |generation| OwnerGeneration {
            generation,
            owner: "app:install-a".into(),
            instance: "i".repeat(32),
            pid: 1,
            started_at_ms: 0,
        };
        let path = dir.path().join(OWNER_LOG);
        std::fs::write(
            &path,
            format!("{}\n", serde_json::to_string(&entry(1)).unwrap()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        #[cfg(windows)]
        assert!(
            std::process::Command::new("icacls")
                .arg(&path)
                .args(["/grant", "*S-1-1-0:R"])
                .output()
                .unwrap()
                .status
                .success()
        );
        assert!(!is_private(&path).unwrap());
        append_owner_generation(dir.path(), &entry(2)).unwrap();
        assert!(is_private(&path).unwrap());
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 2, "{text}");
        assert_eq!(last_owner_generation(dir.path()).unwrap().generation, 2);
    }

    // Final review 72d03cd886 finding 5: the owner log stays 0600 and bounded when it is trimmed,
    // also over a leftover temp file with a wider mode.
    #[cfg(unix)]
    #[test]
    fn a_trimmed_owner_log_stays_private_and_bounded() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let entry = |generation| OwnerGeneration {
            generation,
            owner: "app:install-a".into(),
            instance: "i".repeat(32),
            pid: 1,
            started_at_ms: 0,
        };
        let mut big = String::new();
        for generation in 0..1_000 {
            big.push_str(&serde_json::to_string(&entry(generation)).unwrap());
            big.push('\n');
        }
        std::fs::write(dir.path().join(OWNER_LOG), big).unwrap();
        let tmp = dir.path().join(format!("{OWNER_LOG}.tmp"));
        std::fs::write(&tmp, "").unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)).unwrap();
        append_owner_generation(dir.path(), &entry(1_000)).unwrap();
        let path = dir.path().join(OWNER_LOG);
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let lines = std::fs::read_to_string(&path).unwrap().lines().count();
        assert_eq!(lines, 201, "the newest 200 lines plus this start");
        assert_eq!(last_owner_generation(dir.path()).unwrap().generation, 1_000);
    }

    /// R-FP-5: a new owner log is this user's alone on every platform (the DACL on Windows).
    #[test]
    fn a_new_owner_log_is_private() {
        use goat2_engine_api::private_fs::is_private;
        let dir = tempfile::tempdir().unwrap();
        let entry = OwnerGeneration {
            generation: 1,
            owner: "app:install-a".into(),
            instance: "i".repeat(32),
            pid: 1,
            started_at_ms: 0,
        };
        append_owner_generation(dir.path(), &entry).unwrap();
        assert!(is_private(&dir.path().join(OWNER_LOG)).unwrap());
        assert_eq!(last_owner_generation(dir.path()).unwrap(), entry);
    }

    /// #7004's rule for the owner log: a log with the one entry its private folder gives reads as
    /// private, but appending refused it on every start. It moves into a new private file: a handle
    /// another account opened on the old one before must not see new lines.
    #[cfg(windows)]
    #[test]
    fn an_owner_log_with_an_inherited_entry_is_rewritten() {
        use crate::owner_acl::{Kind, Pinned, Verdict, current_user_sid};
        let entry = |generation| OwnerGeneration {
            generation,
            owner: "app:install-a".into(),
            instance: "i".repeat(32),
            pid: 1,
            started_at_ms: 0,
        };
        let pin = |path: &std::path::Path| Pinned::open_readonly(path, Kind::File).unwrap();
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("data");
        goat2_engine_api::private_fs::create_private_dir_all(&dir).unwrap();
        append_owner_generation(&dir, &entry(1)).unwrap();
        let path = dir.join(OWNER_LOG);
        let old = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, old).unwrap();
        // An elevated test process would make Administrators the owner.
        let out = std::process::Command::new("icacls")
            .arg(&path)
            .args(["/setowner", &format!("*{}", current_user_sid().unwrap())])
            .output()
            .unwrap();
        assert!(out.status.success(), "icacls failed");
        assert_eq!(pin(&path).verdict().unwrap(), Verdict::Inherited);
        let before = std::fs::File::open(&path).unwrap();
        append_owner_generation(&dir, &entry(2)).unwrap();
        assert_eq!(pin(&path).verdict().unwrap(), Verdict::Exact);
        assert!(!pin(&path).same_file(&before).unwrap(), "appended in place");
        assert_eq!(std::fs::read_to_string(&path).unwrap().lines().count(), 2);
    }
}
