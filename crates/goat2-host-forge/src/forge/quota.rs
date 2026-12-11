//! Value-free quota, pause and refusal reports per credential, for host diagnostics
//! (`ScopedForgeBackend::quota_report`). No secret and no source fingerprint is ever carried.

use super::credentials::CredentialIdentity;

/// One credential's GitHub buckets as its backend last saw them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaSeen {
    pub buckets: Vec<QuotaBucket>,
    pub observed_at_ms: u64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaBucket {
    pub resource: String,
    pub limit: u64,
    pub remaining: u64,
    pub reset_at_ms: u64,
    /// Restored from the host's stored state, not yet seen on GitHub this run.
    pub restored: bool,
}
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Refusal {
    pub sequence: u64,
    pub operation: String,
    pub status: u16,
    pub resource: String,
    pub has_retry_after: bool,
    pub has_reset: bool,
    pub kind: String,
    pub attempt: u32,
    pub until: u64,
}
/// One credential's quota and pauses for host diagnostics (no secret, no source fingerprint).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuotaReport {
    pub identity: CredentialIdentity,
    pub quota: Option<QuotaSeen>,
    /// (mechanism, until in ms since the epoch).
    pub pauses: Vec<(&'static str, u64)>,
    pub refusals: Vec<Refusal>,
}
