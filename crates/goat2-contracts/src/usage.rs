//! Token usage lifted from v1 providerRuntime.ts:260-284.
//!
//! The data types live in goat2-usage and are re-exported here. This file keeps what needs more than
//! serde: the account identity (SHA-256) and the machine reports ([crate::MachineRef]). The TypeScript
//! and JSON Schema of the moved types come from [crate::usage_schema], the same source file.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

pub use goat2_usage::usage::*;

/// [goat2_usage::usage::ProviderUsageSnapshot] of a configured provider instance.
pub type ProviderUsageSnapshot =
    goat2_usage::usage::ProviderUsageSnapshot<crate::ids::ProviderInstanceId>;
/// [goat2_usage::usage::ProviderWireUsage] of a configured provider instance.
pub type ProviderWireUsage = goat2_usage::usage::ProviderWireUsage<crate::ids::ProviderInstanceId>;

/// Version prefix of the account keys [usage_account_identity] makes today. A change to what goes
/// into the key uses a new prefix, so keys made by two rules never compare equal.
pub const USAGE_ACCOUNT_KEY_PREFIX: &str = "acct1_";
/// Domain separator hashed before the key material (rule version 1).
const USAGE_ACCOUNT_KEY_DOMAIN: &[u8] = b"goat2.usage-account.v1\0";

/// A provider account as it travels: [ProviderWireUsage::account_key] and
/// [ProviderWireUsage::account_label].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageAccountIdentity {
    pub key: String,
    pub label: String,
}

/// The account key and masked label for limits of `driver` signed in as `email` in `scope`
/// (lane goat2_p6_fleet_usage identity rule, docs/lanes/goat2_p6_fleet_usage.md section 3).
///
/// Called only by the host that runs the provider, with its own data: `email` is the signed-in
/// email the provider reported, `scope` the account or workspace id the provider reported (Codex
/// ChatGPT account id, Claude organization id), or None. The key is `acct1_` and the first 32 hex
/// digits of SHA-256 over the domain separator, the driver, the trimmed lowercased email and the
/// trimmed scope, each separated by NUL: a pure function of these three values, so it never
/// depends on which other machines are visible. None when the email is missing or not an address
/// (no account identity: the caller sends no key, and nothing merges with that reading).
pub fn usage_account_identity(
    driver: &str,
    email: Option<&str>,
    scope: Option<&str>,
) -> Option<UsageAccountIdentity> {
    use sha2::{Digest, Sha256};
    let driver = driver.trim();
    let email = email?.trim().to_lowercase();
    if driver.is_empty()
        || driver.contains('\0')
        || email.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let (local, domain) = email.rsplit_once('@')?;
    if local.is_empty() || domain.is_empty() {
        return None;
    }
    let scope = scope.map(str::trim).unwrap_or("");
    if scope.contains('\0') {
        return None;
    }
    let mut hash = Sha256::new();
    hash.update(USAGE_ACCOUNT_KEY_DOMAIN);
    hash.update(driver.as_bytes());
    hash.update(b"\0");
    hash.update(email.as_bytes());
    hash.update(b"\0");
    hash.update(scope.as_bytes());
    let digest = hash.finalize();
    let mut key = String::with_capacity(USAGE_ACCOUNT_KEY_PREFIX.len() + 32);
    key.push_str(USAGE_ACCOUNT_KEY_PREFIX);
    for byte in &digest[..16] {
        key.push_str(&format!("{byte:02x}"));
    }
    Some(UsageAccountIdentity {
        key,
        label: mask_email(local, domain),
    })
}

/// `b•••@example.com` (as Settings > Providers masks it, apps/web/src/providers/view.ts
/// maskEmail): the first character of the local part, three bullets, the domain. Cut to
/// [MAX_USAGE_ACCOUNT_LABEL_CHARS] with a trailing ellipsis.
fn mask_email(local: &str, domain: &str) -> String {
    let first = local.chars().next().unwrap_or('?');
    let label = format!("{first}\u{2022}\u{2022}\u{2022}@{domain}");
    if label.chars().count() <= MAX_USAGE_ACCOUNT_LABEL_CHARS {
        return label;
    }
    let mut cut: String = label
        .chars()
        .take(MAX_USAGE_ACCOUNT_LABEL_CHARS - 1)
        .collect();
    cut.push('\u{2026}');
    cut
}

/// Most machines one [UsageLedgerScopeReport] lists (this host and 32 peers).
pub const MAX_USAGE_LEDGER_SCOPE_MACHINES: usize = 33;

crate::open_enum! {
    /// Whether a machine's ledger is in a scoped `query_usage` answer.
    pub enum UsageLedgerMachineStatus {
        /// The machine answered; its rows are in the merged ledger.
        Reporting => "reporting",
        /// The machine did not answer in time or is not connected.
        Unreachable => "unreachable",
        /// The machine runs a build that does not serve its ledger to peers.
        Unsupported => "unsupported",
    }
}

/// One machine of a [UsageLedgerScopeReport].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerMachineReport {
    pub machine: crate::MachineRef,
    pub status: UsageLedgerMachineStatus,
    /// When that machine built its ledger (`reporting` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub generated_at: Option<String>,
    /// The machine's own totals per window (`reporting` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional, as = "Option<crate::usage_schema::UsageLedgerWindowTotals>")]
    #[schemars(with = "Option<crate::usage_schema::UsageLedgerWindowTotals>")]
    pub totals: Option<UsageLedgerWindowTotals>,
    /// Why the machine is not reporting: one secret-free line of at most
    /// [MAX_USAGE_STATUS_DETAIL_CHARS] characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    #[schemars(length(max = 256))]
    pub detail: Option<String>,
}

/// Which machines a scoped `query_usage` answer covers (`value.usageLedgerScope`): the connected host
/// first, then its peers by name, at most [MAX_USAGE_LEDGER_SCOPE_MACHINES].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct UsageLedgerScopeReport {
    #[schemars(length(max = 33))]
    pub machines: Vec<UsageLedgerMachineReport>,
    /// Enabled machines past the fan-out bound that were not asked.
    #[serde(default, with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub omitted_machines: u64,
}
