//! Which provider account an instance's limits belong to, as this host reports it on
//! `ProviderWireUsage.accountKey` / `accountLabel` (lane goat2_p6_fleet_usage identity rule,
//! docs/lanes/goat2_p6_fleet_usage.md section 3). Only this host's own data goes in; nothing here
//! looks at other machines, so a key never changes because a machine joined or left.

use goat2_contracts::{ProviderProbeResult, ServerProviderAuthStatus, UsageAccountIdentity};

/// Drivers whose limits carry the provider's account id (Codex `account/rateLimits/read`, its
/// ChatGPT account): their account is known only with it, so a reading without one is never keyed
/// by email alone (that key would change once the id arrives).
const ACCOUNT_SCOPED_DRIVERS: &[&str] = &["codex"];

/// The account of an instance's limits. `reported` is every recorded reading of the instance as
/// (arrival order, account id the driver sent with it); the newest id wins and stays while the
/// host keeps the readings (it forgets them all when the account may change: settings write,
/// sign-in, sign-out), so the key is stable within one account. Without one the probe's workspace
/// id is the scope. None when the instance is not signed in, sends to a custom endpoint (its limits
/// are not the login's), has no email, or for [ACCOUNT_SCOPED_DRIVERS] has no account id yet.
pub(super) fn identity<'a>(
    reported: impl IntoIterator<Item = (u64, Option<&'a str>)>,
    driver: &str,
    probe: &ProviderProbeResult,
) -> Option<UsageAccountIdentity> {
    if probe.auth.status != ServerProviderAuthStatus::Authenticated || probe.auth.endpoint.is_some()
    {
        return None;
    }
    let account = reported
        .into_iter()
        .filter_map(|(seq, account)| account.map(|account| (seq, account)))
        .max_by_key(|(seq, _)| *seq)
        .map(|(_, account)| account);
    if account.is_none() && ACCOUNT_SCOPED_DRIVERS.contains(&driver) {
        return None;
    }
    let scope = account.or(probe.auth.workspace_id.as_deref());
    goat2_contracts::usage_account_identity(driver, probe.auth.email.as_deref(), scope)
}

#[cfg(test)]
mod tests;
