//! Which provider account an instance's limits belong to, as this host reports it on
//! `ProviderWireUsage.accountKey` / `accountLabel` (lane goat2_p6_fleet_usage identity rule,
//! docs/lanes/goat2_p6_fleet_usage.md section 3). Only this host's own data goes in; nothing here
//! looks at other machines, so a key never changes because a machine joined or left.

use std::collections::HashMap;

use goat2_contracts::{ProviderProbeResult, ServerProviderAuthStatus, UsageAccountIdentity};
use goat2_contracts::{ProviderUsageRoute, is_usage_plan};

/// Drivers whose limits carry the provider's account id (Codex `account/rateLimits/read`, its
/// ChatGPT account): their account is known only with it, so a reading without one is never keyed
/// by email alone (that key would change once the id arrives).
const ACCOUNT_SCOPED_DRIVERS: &[&str] = &["codex"];

/// An instance's signed-in email (trimmed, lowercased) and the workspace id the first probe that
/// named it reported (None when that probe named none).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Scope {
    email: String,
    workspace: Option<String>,
}

fn normalized_email(probe: &ProviderProbeResult) -> Option<String> {
    let email = probe.auth.email.as_deref()?.trim().to_lowercase();
    (!email.is_empty()).then_some(email)
}

fn non_blank(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|v| !v.is_empty())
}

/// How the instance reaches its provider and the plan the provider names, for
/// `ProviderWireUsage.route` / `plan` (Track C-2): custom when the probe names an endpoint, else
/// native; the plan is the probe's auth label, trimmed, sent only when it has the plan shape
/// ([is_usage_plan]: never an email).
pub(super) fn route_and_plan(probe: &ProviderProbeResult) -> (ProviderUsageRoute, Option<String>) {
    let route = if non_blank(probe.auth.endpoint.as_deref()).is_some() {
        ProviderUsageRoute::Custom
    } else {
        ProviderUsageRoute::Native
    };
    let plan = non_blank(probe.auth.label.as_deref()).filter(|plan| is_usage_plan(plan));
    (route, plan.map(str::to_owned))
}

/// Record the workspace scope of a probe that was just applied: the first probe naming an email
/// fixes it for the usage epoch (the map entry goes when the account may change). A probe naming
/// another email starts over; one naming the same email changes nothing, whatever workspace it
/// names or omits, so the key cannot flip between email-only and email+workspace.
///
/// True when the probe names another email than the one recorded: the login changed without a
/// GOAT sign-in or settings write (a CLI sign-in), so the limits the host holds are the previous
/// account's. The caller forgets them (a new usage epoch) before keying anything with the new
/// email, so they are never shown under the new account.
#[must_use]
pub(super) fn note_scope(
    scopes: &mut HashMap<String, Scope>,
    instance_id: &str,
    probe: &ProviderProbeResult,
) -> bool {
    if probe.auth.status != ServerProviderAuthStatus::Authenticated {
        return false;
    }
    let Some(email) = normalized_email(probe) else {
        return false;
    };
    let changed = match scopes.get(instance_id) {
        Some(scope) if scope.email == email => return false,
        Some(_) => true,
        None => false,
    };
    let workspace = non_blank(probe.auth.workspace_id.as_deref()).map(str::to_owned);
    scopes.insert(instance_id.to_owned(), Scope { email, workspace });
    changed
}

/// The workspace to key with: the epoch's recorded one when it is for the probe's email, else the
/// probe's own (no record yet).
pub(super) fn workspace<'a>(
    scope: Option<&'a Scope>,
    probe: &'a ProviderProbeResult,
) -> Option<&'a str> {
    match scope {
        Some(scope) if normalized_email(probe).as_deref() == Some(scope.email.as_str()) => {
            scope.workspace.as_deref()
        }
        _ => non_blank(probe.auth.workspace_id.as_deref()),
    }
}

/// The account of an instance's limits. `reported` is every recorded reading of the instance as
/// (arrival order, account id the driver sent with it); the newest non-blank id wins and stays while
/// the host keeps the readings (it forgets them all when the account may change: settings write,
/// sign-in, sign-out), so the key is stable within one account. Without one, `workspace` (see
/// [workspace]) is the scope. None when the instance is not signed in, sends to a custom endpoint
/// (its limits are not the login's), has no email, or for [ACCOUNT_SCOPED_DRIVERS] has no account
/// id yet.
pub(super) fn identity<'a>(
    reported: impl IntoIterator<Item = (u64, Option<&'a str>)>,
    driver: &str,
    probe: &ProviderProbeResult,
    workspace: Option<&str>,
) -> Option<UsageAccountIdentity> {
    if probe.auth.status != ServerProviderAuthStatus::Authenticated || probe.auth.endpoint.is_some()
    {
        return None;
    }
    let account = reported
        .into_iter()
        .filter_map(|(seq, account)| non_blank(account).map(|account| (seq, account)))
        .max_by_key(|(seq, _)| *seq)
        .map(|(_, account)| account);
    if account.is_none() && ACCOUNT_SCOPED_DRIVERS.contains(&driver) {
        return None;
    }
    let scope = account.or(non_blank(workspace));
    goat2_contracts::usage_account_identity(driver, probe.auth.email.as_deref(), scope)
}

#[cfg(test)]
mod tests;
