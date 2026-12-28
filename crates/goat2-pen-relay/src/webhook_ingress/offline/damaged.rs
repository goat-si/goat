//! Records that no longer open. Their senders have a success, so they are set aside for whoever runs the relay and not
//! deleted at once: a copy from a backup, put back under the old name, is delivered after a restart. They still go with
//! their address and with their time.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use goat2_pen_proto::webhook::MAX_OFFLINE_TTL_SECS;

use super::seal::{Header, read_header};
use crate::webhook_ingress::durable;

const DAMAGED_SUFFIX: &str = ".damaged";

struct Record {
    file: PathBuf,
    /// From its header, or from its name when that can not be read.
    token: Option<String>,
    expires_at_ms: u64,
}

#[derive(Default)]
pub(super) struct Damaged(Mutex<Vec<Record>>);

pub(super) fn is_damaged(file: &Path) -> bool {
    let name = file.file_name().and_then(|name| name.to_str());
    name.is_some_and(|name| name.ends_with(DAMAGED_SUFFIX))
}

/// The token hash in a record's name (number, hash, id), which is left when the record itself is garbage.
fn token_in_name(file: &Path) -> Option<String> {
    let hash = file.file_name()?.to_str()?.split('-').nth(1)?;
    let is_hash = hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    is_hash.then(|| hash.to_owned())
}

/// When a file without a readable header has to go: 72 hours after it was written.
fn latest_expiry(file: &Path) -> io::Result<u64> {
    let written = std::fs::metadata(file)?.modified()?;
    let written = written.duration_since(std::time::UNIX_EPOCH);
    let written = written.map_or(0, |d| d.as_millis() as u64);
    Ok(written.saturating_add(u64::from(MAX_OFFLINE_TTL_SECS) * 1000))
}

impl Damaged {
    fn records(&self) -> MutexGuard<'_, Vec<Record>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Takes a record out of the ones to deliver. A file that can not be renamed is looked at again at the next start.
    pub(super) fn set_aside(&self, file: PathBuf, header: Option<Header>) -> io::Result<()> {
        let to = durable::sibling(&file, DAMAGED_SUFFIX);
        let renamed = std::fs::rename(&file, &to).and_then(|()| durable::sync_parent(&to));
        let file = if to.exists() { to } else { file };
        tracing::error!(
            file = %file.display(),
            error = ?renamed.err().map(|e| e.kind()),
            "a kept webhook delivery is damaged and was set aside"
        );
        self.remember(file, header)
    }

    fn remember(&self, file: PathBuf, header: Option<Header>) -> io::Result<()> {
        let (token, expires_at_ms) = match header {
            Some(header) => (Some(header.token_sha256), header.expires_at_ms),
            None => (token_in_name(&file), u64::MAX),
        };
        // A damaged header may claim any time.
        let expires_at_ms = expires_at_ms.min(latest_expiry(&file)?);
        self.records().push(Record {
            file,
            token,
            expires_at_ms,
        });
        Ok(())
    }

    /// Finds one again after a restart. False when its address is gone and it has to go too.
    pub(super) fn found(&self, file: &Path, known: impl Fn(&str) -> bool) -> io::Result<bool> {
        let header = read_header(file)?;
        let token = match &header {
            Some(header) => Some(header.token_sha256.clone()),
            None => token_in_name(file),
        };
        if token.is_some_and(|token| !known(&token)) {
            return Ok(false);
        }
        self.remember(file.to_owned(), header)?;
        Ok(true)
    }

    /// Forgets those of a token that is gone, and hands over their files.
    pub(super) fn of_token(&self, token: &str) -> Vec<PathBuf> {
        self.take(|record| record.token.as_deref() == Some(token))
    }

    pub(super) fn expired(&self, now_ms: u64) -> Vec<PathBuf> {
        self.take(|record| record.expires_at_ms <= now_ms)
    }

    fn take(&self, which: impl Fn(&Record) -> bool) -> Vec<PathBuf> {
        let mut records = self.records();
        let all = std::mem::take(&mut *records);
        let (taken, left): (Vec<_>, Vec<_>) = all.into_iter().partition(which);
        *records = left;
        taken.into_iter().map(|record| record.file).collect()
    }
}
