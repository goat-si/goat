//! This device's id: v1's persisted environment id (apps/server/src/environment/ServerEnvironment.ts
//! :107-204, apps/server/src/config.ts:178 @916b5ccc1b2), ported to Rust. One random id, made once
//! into `<data dir>/environment-id` and read back on every start, so it survives renames and two
//! machines with the same name stay apart. The hostname is only the display name; Pen 2 (lane
//! R-D) later maps its node id to this one (owner decision 2026-11-29).

use std::io::Write;
use std::path::{Path, PathBuf};

/// v1 `environment-id` under the state dir.
pub const DEVICE_ID_FILE: &str = "environment-id";

fn read_persisted(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(raw) => {
            // JavaScript's trim, as v1 reads the file: a byte-order mark (an editor's) is whitespace too.
            let raw = raw.trim_matches(crate::is_ecmascript_whitespace);
            Ok((!raw.is_empty()).then(|| raw.to_owned()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// v1 persistEnvironmentId: write the whole id to a temp file, then publish it with a hard link,
/// which never replaces an id another process published first. `recover` (the published file
/// is empty): link to `environment-id.recovery` instead, and rename a copy of that winner over
/// the empty file, so delayed starters also publish the same winner.
fn persist(dir: &Path, path: &Path, value: &str, recover: bool) -> std::io::Result<()> {
    let temp = dir.join(format!(".environment-id-{value}"));
    let result = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(format!("{value}\n").as_bytes())?;
        file.sync_all()?;
        let destination = if recover {
            PathBuf::from(format!("{}.recovery", path.display()))
        } else {
            path.to_path_buf()
        };
        match std::fs::hard_link(&temp, &destination) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        if recover {
            std::fs::remove_file(&temp)?;
            std::fs::copy(&destination, &temp)?;
            std::fs::rename(&temp, path)?;
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&temp);
    result
}

/// v1 makeIdentity's environmentIdRaw (:178-198): the persisted id, or a new one from
/// `generate` (the host passes a UUID v4) published once. Errors when the folder cannot be read
/// or written, or nothing is published after recovery. Blocking (small file reads and writes).
pub fn device_id(data_dir: &Path, generate: impl FnOnce() -> String) -> std::io::Result<String> {
    let path = data_dir.join(DEVICE_ID_FILE);
    if let Some(id) = read_persisted(&path)? {
        return Ok(id);
    }
    let generated = generate();
    persist(data_dir, &path, &generated, false)?;
    if let Some(id) = read_persisted(&path)? {
        return Ok(id);
    }
    persist(data_dir, &path, &generated, true)?;
    read_persisted(&path)?.ok_or_else(|| {
        std::io::Error::other(format!(
            "device id file is missing or empty after initialization at '{}'",
            path.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_id_is_made_once_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let first = device_id(dir.path(), || "11111111-aaaa".into()).unwrap();
        assert_eq!(first, "11111111-aaaa");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(DEVICE_ID_FILE)).unwrap(),
            "11111111-aaaa\n"
        );
        let again = device_id(dir.path(), || panic!("never generated twice")).unwrap();
        assert_eq!(again, first);
        // No temp file left behind.
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names, vec![DEVICE_ID_FILE.to_owned()]);
    }

    #[test]
    fn an_id_published_first_by_another_process_wins() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DEVICE_ID_FILE), "  other-winner \n").unwrap();
        assert_eq!(
            device_id(dir.path(), || "mine".into()).unwrap(),
            "other-winner"
        );
    }

    #[test]
    fn an_id_saved_with_a_byte_order_mark_reads_as_v1_reads_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DEVICE_ID_FILE), "\u{feff}abc-123\r\n").unwrap();
        assert_eq!(device_id(dir.path(), || "x".into()).unwrap(), "abc-123");
    }

    #[test]
    fn an_empty_file_is_recovered_with_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(DEVICE_ID_FILE), "\n").unwrap();
        assert_eq!(
            device_id(dir.path(), || "rescued".into()).unwrap(),
            "rescued"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(DEVICE_ID_FILE)).unwrap(),
            "rescued\n"
        );
        // A late starter that also found the file empty publishes the same winner.
        std::fs::write(dir.path().join(DEVICE_ID_FILE), "").unwrap();
        assert_eq!(device_id(dir.path(), || "late".into()).unwrap(), "rescued");
    }

    #[test]
    fn an_unwritable_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("nope");
        assert!(device_id(&missing, || "x".into()).is_err());
    }
}
