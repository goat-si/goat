//! The Vault's history on disk: one line for each use or change of an entry, never a value.
//!
//! Each line holds the hash of the line before it, so a line that was changed or taken out in between shows. That does not
//! stop somebody who can write the file: they can cut its end or make the whole chain again.

use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
use std::path::Path;

use goat2_contracts::{ThreadId, VaultAgentAccessPolicy, VaultAuditAction, VaultAuditEntry};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::{ManagedSecretsVault, VaultError, blocking, goes_without_card, managed_record};

pub(super) const AUDIT_FILE: &str = "vault-audit.jsonl";
/// The file before this one. The chain goes on from it.
const EARLIER_FILE: &str = "vault-audit.1.jsonl";
const MAX_FILE_BYTES: u64 = 8 * 1024 * 1024;
/// Far more than one line, which holds two ids and a site.
const TAIL_BYTES: u64 = 64 * 1024;

#[derive(Serialize, Deserialize)]
struct Line {
    seq: u64,
    /// The hash of the line before. Empty in the first one.
    prev: String,
    hash: String,
    entry: VaultAuditEntry,
}

impl Line {
    fn after(last: Option<&Self>, entry: VaultAuditEntry) -> Result<Self, VaultError> {
        let (seq, prev) = last.map_or((1, String::new()), |last| (last.seq + 1, last.hash.clone()));
        let hash = Self::digest(seq, &prev, &entry)?;
        Ok(Self {
            seq,
            prev,
            hash,
            entry,
        })
    }

    fn digest(seq: u64, prev: &str, entry: &VaultAuditEntry) -> Result<String, VaultError> {
        let text = serde_json::to_vec(&(seq, prev, entry)).map_err(|_| VaultError::Storage)?;
        Ok(Sha256::digest(text)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect())
    }

    fn read(text: &[u8]) -> Option<Self> {
        let line: Self = serde_json::from_slice(text).ok()?;
        let hash = Self::digest(line.seq, &line.prev, &line.entry).ok()?;
        (hash == line.hash && line.seq < u64::MAX).then_some(line)
    }
}

/// The size of a history file and its last bytes, or None when there is no file.
fn read_tail(path: &Path) -> std::io::Result<Option<(u64, Vec<u8>)>> {
    let len = match std::fs::symlink_metadata(path) {
        Ok(found) if found.is_file() => found.len(),
        Ok(_) => return Err(std::io::Error::other("the history is not a file")),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut tail = Vec::new();
    let mut file = std::fs::File::open(path)?;
    file.seek(SeekFrom::Start(len.saturating_sub(TAIL_BYTES)))?;
    file.take(TAIL_BYTES).read_to_end(&mut tail)?;
    Ok(Some((len, tail)))
}

/// Makes the history private again, for example after a restored backup. A link is left alone.
pub(super) fn tighten(dir: &Path) {
    let path = dir.join(AUDIT_FILE);
    if std::fs::symlink_metadata(&path).is_ok_and(|found| found.is_file()) {
        super::tighten_if_present(&path);
    }
}

/// Adds a line and syncs it. The caller holds the Vault, so no other process writes at the same time. A line that a crash
/// cut off stays, on a line of its own, and the chain goes on from the last whole one.
fn append(dir: &Path, entry: VaultAuditEntry) -> std::io::Result<()> {
    let path = dir.join(AUDIT_FILE);
    let current = read_tail(&path)?;
    let full = current
        .as_ref()
        .is_some_and(|(len, _)| *len >= MAX_FILE_BYTES);
    let starts_file = full || current.is_none();
    // A crash can come right after a full file moved aside.
    let tail = match current {
        Some((_, tail)) => tail,
        None => read_tail(&dir.join(EARLIER_FILE))?.map_or_else(Vec::new, |(_, tail)| tail),
    };
    let last = tail.rsplit(|byte| *byte == b'\n').find_map(Line::read);
    if last.is_none() && !tail.is_empty() {
        tracing::warn!("the Vault's history is damaged, so its chain starts again");
    }
    let line = Line::after(last.as_ref(), entry).map_err(std::io::Error::other)?;
    let mut text = Vec::new();
    if full {
        std::fs::rename(&path, dir.join(EARLIER_FILE))?;
    } else if !starts_file && tail.last().is_some_and(|byte| *byte != b'\n') {
        text.push(b'\n');
    }
    serde_json::to_writer(&mut text, &line)?;
    text.push(b'\n');
    let mut file = goat2_engine_api::private_fs::open_private_append(&path)?;
    file.write_all(&text)?;
    file.sync_all()?;
    #[cfg(unix)]
    if starts_file {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

impl ManagedSecretsVault {
    /// Call when nothing else can refuse the use, right before the value of entry `id` leaves the Vault for a page or a
    /// site. After an error it must not leave. The owner may have deleted the entry or changed its rule since the value was
    /// read, so both are checked again. `without_card` says that no person was asked.
    pub(crate) fn record_use(
        &self,
        id: &str,
        thread: Option<&ThreadId>,
        origin: &str,
        without_card: bool,
    ) -> Result<(), VaultError> {
        let at = goat2_engine_api::rfc3339_ms((self.clock)());
        let entry = VaultAuditEntry {
            at: at.clone(),
            action: VaultAuditAction::Filled,
            item_id: Some(id.to_owned()),
            thread_id: thread.cloned(),
            origin: Some(origin.to_owned()),
        };
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let listed = self.read_index()?.entries.into_iter().find(|e| e.id == id);
        let listed = listed.ok_or(VaultError::NotFound)?;
        let access = if self.core.is_item(&managed_record(&listed))? {
            Some(self.read_item(&listed)?.access)
        } else {
            // Only a value that opens has no rule. An item whose header was changed does not.
            let value = self.core.open_record(&managed_record(&listed))?;
            value.map(|_| None).ok_or(VaultError::NotFound)?
        };
        if access == Some(VaultAgentAccessPolicy::NeverShare)
            || (without_card && !goes_without_card(access.as_ref()))
        {
            return Err(VaultError::Refused);
        }
        blocking(|| {
            let _held = self.core.hold()?;
            let mut index = self.read_index()?;
            // Another process may have deleted it meanwhile.
            let used = index.entries.iter_mut().find(|entry| entry.id == id);
            used.ok_or(VaultError::NotFound)?.last_used_at = Some(at);
            append(&self.dir, entry).map_err(|error| {
                tracing::warn!(kind = ?error.kind(), "a use of the Vault could not be written down");
                VaultError::Storage
            })?;
            // Only for display, so a list that cannot be written holds up nothing.
            let _ = self.write_index(&index);
            Ok(())
        })
    }

    /// For a change that is done already. No value leaves, so a failure is only logged. The caller holds the Vault.
    pub(super) fn record_change(&self, action: VaultAuditAction, id: &str) {
        let entry = VaultAuditEntry {
            at: goat2_engine_api::rfc3339_ms((self.clock)()),
            action,
            item_id: Some(id.to_owned()),
            thread_id: None,
            origin: None,
        };
        if let Err(error) = append(&self.dir, entry) {
            tracing::warn!(kind = ?error.kind(), "a change of the Vault could not be written down");
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry(id: &str) -> VaultAuditEntry {
        VaultAuditEntry {
            at: "2026-12-31T00:00:00.000Z".into(),
            action: VaultAuditAction::Filled,
            item_id: Some(id.into()),
            thread_id: None,
            origin: None,
        }
    }

    /// The whole lines, and whether each one follows the one before.
    fn chain(path: &Path) -> (Vec<String>, bool) {
        let text = std::fs::read(path).unwrap();
        let lines: Vec<_> = text.split(|b| *b == b'\n').filter_map(Line::read).collect();
        let mut last: Option<&Line> = None;
        let follows = lines.iter().all(|line| {
            let prev = last.replace(line);
            line.seq == prev.map_or(1, |p| p.seq + 1) && line.prev == prev.map_or("", |p| &p.hash)
        });
        let ids = lines.iter().map(|line| line.entry.item_id.clone().unwrap());
        (ids.collect(), follows)
    }

    #[test]
    fn a_changed_or_missing_line_breaks_the_chain_and_a_cut_off_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(AUDIT_FILE);
        for id in ["a", "b"] {
            append(dir.path(), entry(id)).unwrap();
        }
        // A crash in the middle of a line.
        let whole = std::fs::read(&path).unwrap();
        let mut cut = whole.clone();
        cut.extend_from_slice(&whole[..40]);
        std::fs::write(&path, &cut).unwrap();
        append(dir.path(), entry("c")).unwrap();
        assert_eq!(
            chain(&path),
            (["a", "b", "c"].map(String::from).to_vec(), true)
        );
        assert!(goat2_engine_api::private_fs::is_private(&path).unwrap());

        let text = std::fs::read_to_string(&path).unwrap();
        let without = |id: &str| {
            let keep = |line: &&str| !line.contains(&format!("\"itemId\":\"{id}\""));
            text.lines().filter(keep).collect::<Vec<_>>().join("\n") + "\n"
        };
        for changed in [
            without("b"),
            text.replace("\"itemId\":\"b\"", "\"itemId\":\"x\""),
        ] {
            std::fs::write(&path, changed).unwrap();
            assert!(!chain(&path).1);
        }
        // A full file moves aside, and the chain goes on in the next one.
        std::fs::write(&path, &whole).unwrap();
        let grown = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        grown.set_len(MAX_FILE_BYTES - whole.len() as u64).unwrap();
        (&grown)
            .write_all(&[b"\n", &whole[..], &whole[..]].concat())
            .unwrap();
        let before = Line::read(
            whole
                .trim_ascii_end()
                .rsplit(|b| *b == b'\n')
                .next()
                .unwrap(),
        )
        .unwrap();
        // The second time as after a crash right behind the move.
        for id in ["e", "f"] {
            append(dir.path(), entry(id)).unwrap();
            let next = Line::read(std::fs::read(&path).unwrap().trim_ascii_end()).unwrap();
            assert_eq!((next.seq, &next.prev), (before.seq + 1, &before.hash));
            std::fs::remove_file(&path).unwrap();
        }
        // Nothing to go on from: uses are still written down.
        append(dir.path(), entry("g")).unwrap();
        let hash = Line::digest(u64::MAX, "", &entry("z")).unwrap();
        let last = json!({"seq": u64::MAX, "prev": "", "hash": hash, "entry": entry("z")});
        for text in ["damaged\n".to_owned(), format!("{last}\n")] {
            std::fs::write(&path, text).unwrap();
            append(dir.path(), entry("d")).unwrap();
            assert_eq!(chain(&path), (vec!["d".into()], true));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_history_that_is_a_link_is_not_followed() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let elsewhere = dir.path().join("elsewhere");
        std::fs::write(&elsewhere, "").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.path().join(AUDIT_FILE)).unwrap();
        let mode = |mode| std::fs::Permissions::from_mode(mode);
        std::fs::set_permissions(&elsewhere, mode(0o644)).unwrap();
        append(dir.path(), entry("a")).unwrap_err();
        tighten(dir.path());
        assert_eq!(std::fs::read(&elsewhere).unwrap(), b"");
        assert!(!goat2_engine_api::private_fs::is_private(&elsewhere).unwrap());
        // A history of its own is made private again.
        std::fs::rename(&elsewhere, dir.path().join(AUDIT_FILE)).unwrap();
        tighten(dir.path());
        append(dir.path(), entry("a")).unwrap();
    }
}
