//! Records that are not sent (any more). Their senders have a success, so they are set aside for whoever runs the relay
//! and not deleted at once. They still go with their address and with their time, and take up room until then.
//!
//! - One that no longer opens. A copy from a backup, put back under the old name, is delivered after a restart.
//! - One that may have run already, says its Hub. Sending it again changes nothing, and waiting for another answer would
//!   hold up everything behind it.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use goat2_pen_proto::webhook::MAX_OFFLINE_TTL_SECS;

use super::seal::{Header, read_header};
use crate::webhook_ingress::durable;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Why {
    Damaged,
    MayHaveRun,
}

impl Why {
    /// What the record's name ends in from then on.
    const fn suffix(self) -> &'static str {
        match self {
            Why::Damaged => ".damaged",
            Why::MayHaveRun => ".may-have-run",
        }
    }
}

struct Record {
    file: PathBuf,
    /// From its header, or from its name when that can not be read.
    token: Option<String>,
    account: Option<String>,
    bytes: u64,
    expires_at_ms: u64,
}

/// Records and their bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Held {
    pub(super) items: usize,
    pub(super) bytes: u64,
}

impl Held {
    pub(super) fn add(&mut self, items: usize, bytes: u64) {
        self.items += items;
        self.bytes += bytes;
    }
}

#[derive(Default)]
pub(super) struct Aside(Mutex<Vec<Record>>);

pub(super) fn is_set_aside(file: &Path) -> bool {
    let name = file.file_name().and_then(|name| name.to_str());
    let suffixes = [Why::Damaged, Why::MayHaveRun].map(Why::suffix);
    name.is_some_and(|name| suffixes.iter().any(|suffix| name.ends_with(suffix)))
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

impl Aside {
    fn records(&self) -> MutexGuard<'_, Vec<Record>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Takes a record out of the ones to deliver. A file that can not be renamed is looked at again at the next start.
    pub(super) fn put(&self, file: PathBuf, header: Option<Header>, why: Why) -> io::Result<()> {
        let to = durable::sibling(&file, why.suffix());
        let renamed = std::fs::rename(&file, &to).and_then(|()| durable::sync_parent(&to));
        let file = if to.exists() { to } else { file };
        let error = renamed.err().map(|e| e.kind());
        match why {
            Why::Damaged => tracing::error!(
                file = %file.display(),
                ?error,
                "a kept webhook delivery is damaged and was set aside"
            ),
            Why::MayHaveRun => tracing::error!(
                file = %file.display(),
                ?error,
                "a kept webhook delivery may have run already, says its Hub. It was set aside and is not sent again"
            ),
        }
        self.remember(file, header)
    }

    fn remember(&self, file: PathBuf, header: Option<Header>) -> io::Result<()> {
        let (token, account, expires_at_ms) = match header {
            Some(h) => (Some(h.token_sha256), Some(h.account_id), h.expires_at_ms),
            None => (token_in_name(&file), None, u64::MAX),
        };
        let bytes = std::fs::metadata(&file)?.len();
        // A damaged header may claim any time.
        let expires_at_ms = expires_at_ms.min(latest_expiry(&file)?);
        self.records().push(Record {
            file,
            token,
            account,
            bytes,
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

    pub(super) fn has(&self, token: &str) -> bool {
        let records = self.records();
        records.iter().any(|r| r.token.as_deref() == Some(token))
    }

    /// The room they take: of a token, of an account and in all.
    pub(super) fn held(&self, token: &str, account: &str) -> [Held; 3] {
        let [mut of_token, mut of_account, mut all] = [Held::default(); 3];
        for record in self.records().iter() {
            if record.token.as_deref() == Some(token) {
                of_token.add(1, record.bytes);
            }
            if record.account.as_deref() == Some(account) {
                of_account.add(1, record.bytes);
            }
            all.add(1, record.bytes);
        }
        [of_token, of_account, all]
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
