//! Attempts a provider refused, and the pin that names the account a row belongs to.
//!
//! A refused attempt is not usage. It is kept beside its log file's cursor
//! ([FileCursor::refused](super::cursor::FileCursor::refused)) and never among the events, so no total,
//! rollup or price can include it, in this version of the host or an older one.

use sha2::{Digest, Sha256};

use super::cursor::FileCursor;
use super::types::{TokenCounts, UsageEvent};

/// The newest refused attempts kept per log file.
pub(super) const MAX_REFUSED_PER_FILE: usize = 200;
const PIN_DOMAIN: &[u8] = b"goat2-usage-credential-header-v1\0";

/// An error a log records for an attempt, with its HTTP status when the log has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LoggedError {
    pub status: Option<u64>,
}

/// Whether a logged attempt was refused. The log must mark an error or an abort, and nothing may have
/// come back or been charged. Input tokens alone stay billed usage (a person who stops a run still pays
/// for its input) unless the provider answered with a 4xx status.
pub(super) fn is_refused(
    error: Option<LoggedError>,
    tokens: &TokenCounts,
    reported_cost_usd: Option<f64>,
) -> bool {
    error.is_some_and(|error| {
        tokens.total_output_tokens() == 0
            && reported_cost_usd.is_none_or(|cost| cost <= 0.0)
            && (tokens.is_zero() || error.status.is_some_and(|s| (400..500).contains(&s)))
    })
}

/// A stable name for the account a run was billed to: a hash of the provider and its instance id, never of
/// a credential.
pub(super) fn credential_header_id(driver: &str, instance_id: &str) -> Option<String> {
    let instance_id = instance_id.trim();
    if instance_id.is_empty() {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(PIN_DOMAIN);
    hash.update((driver.len() as u64).to_be_bytes());
    hash.update(driver.as_bytes());
    hash.update(instance_id.as_bytes());
    let digest = hash.finalize();
    Some(digest[..8].iter().map(|b| format!("{b:02x}")).collect())
}

impl FileCursor {
    /// Keeps a refused attempt, unless the same message was `accepted` already.
    pub(super) fn refuse(&mut self, event: UsageEvent, accepted: bool) {
        if accepted {
            return;
        }
        if let Some(key) = event.dedup_key.as_deref()
            && let Some(existing) = self
                .refused
                .iter_mut()
                .find(|known| known.dedup_key.as_deref() == Some(key))
        {
            existing.merge_duplicate(&event);
            return;
        }
        if self.refused.len() >= MAX_REFUSED_PER_FILE {
            self.refused.remove(0);
        }
        self.refused.push(event);
    }

    /// The message behind `event` was accepted after all.
    pub(super) fn accept(&mut self, event: &UsageEvent) {
        if !self.refused.is_empty() && event.dedup_key.is_some() {
            self.refused
                .retain(|known| known.dedup_key != event.dedup_key);
        }
    }
}

#[cfg(test)]
#[path = "refused_tests.rs"]
mod tests;
