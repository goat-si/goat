//! The provider accounts of one machine: reading them, finding the one a person names, and editing them.

use goat2_contracts::{ProviderAccountEdit, ProviderAccounts};

use super::*;

impl HostClient {
    /// The provider accounts of machine, or of this one.
    pub(crate) async fn providers_of(
        &mut self,
        machine: Option<&MachineRef>,
    ) -> Result<Vec<ServerProviderEntry>, CliOutcome> {
        let sub_id = self.next_id("providers");
        let subscribe = ClientFrame::SubscribeProviders {
            sub_id: sub_id.clone(),
            machine: machine.cloned(),
        };
        self.first_frame(sub_id, subscribe, |frame, sub| match frame {
            HostFrame::Providers {
                sub_id, providers, ..
            } if sub_id == sub => Some(providers),
            _ => None,
        })
        .await
    }

    /// The settings of machine, or of this one.
    pub(crate) async fn settings_of(
        &mut self,
        machine: Option<&MachineRef>,
    ) -> Result<HostSettings, CliOutcome> {
        let sub_id = self.next_id("settings");
        let subscribe = ClientFrame::SubscribeSettings {
            sub_id: sub_id.clone(),
            machine: machine.cloned(),
        };
        self.first_frame(sub_id, subscribe, |frame, sub| match frame {
            HostFrame::Settings {
                sub_id, settings, ..
            } if sub_id == sub => Some(settings),
            _ => None,
        })
        .await
    }

    /// Changes one entry of driver's account settings on machine and returns what they are then.
    pub(crate) async fn edit_accounts(
        &mut self,
        machine: Option<&MachineRef>,
        driver: &str,
        edit: ProviderAccountEdit,
    ) -> Result<ProviderAccounts, CliOutcome> {
        let req_id = self.next_id("account-edit");
        let frame = ClientFrame::PatchProviderAccounts {
            req_id: req_id.clone(),
            client_request_id: self.next_id("req"),
            driver: driver.to_owned(),
            edit,
            machine: machine.cloned(),
        };
        let value = self.send_command(&req_id, &frame, COMMAND_TIMEOUT).await?;
        value
            .and_then(|v| v.provider_accounts)
            .map(|accounts| *accounts)
            .ok_or_else(|| {
                CliOutcome::error(
                    "protocol_error",
                    "goat2-host answered an account edit without the accounts",
                )
            })
    }
}

/// The name a person gave the account.
pub(crate) fn alias_of(entry: &ServerProviderEntry) -> Option<&str> {
    entry
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
}

/// What the account is called: the name a person gave it, else what its sign-in says it is.
pub(crate) fn shown_name(entry: &ServerProviderEntry) -> Option<&str> {
    alias_of(entry).or(entry.account_name.as_deref())
}

/// Work (codex-2), or the id alone for an account without a name.
pub(crate) fn describe_account(entry: &ServerProviderEntry) -> String {
    let id = entry.instance_id.as_str();
    shown_name(entry).map_or_else(|| id.to_owned(), |name| format!("{name} ({id})"))
}

fn same_text(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// The accounts of driver that are called this, in any letter case.
pub(crate) fn accounts_named<'a>(
    providers: &'a [ServerProviderEntry],
    driver: &str,
    alias: &str,
) -> Vec<&'a ServerProviderEntry> {
    providers
        .iter()
        .filter(|p| same_text(&p.driver, driver))
        .filter(|p| shown_name(p).is_some_and(|name| same_text(name, alias)))
        .collect()
}

fn one_account<'a>(
    found: Vec<&'a ServerProviderEntry>,
    wanted: &str,
) -> Result<&'a ServerProviderEntry, CliOutcome> {
    match found[..] {
        [one] => Ok(one),
        [] => Err(CliOutcome::error(
            "provider_not_found",
            format!(
                "no provider account '{wanted}'. Name it by its id or as driver:alias. goat2 provider list shows both"
            ),
        )),
        _ => {
            let candidates: Vec<String> = found
                .iter()
                .map(|p| format!("{} ({})", p.instance_id, p.driver))
                .collect();
            Err(CliOutcome::error(
                "ambiguous_account",
                format!(
                    "{} accounts match '{wanted}'. Name one by its id: {}",
                    found.len(),
                    candidates.join(", ")
                ),
            ))
        }
    }
}

/// The account wanted names: an exact instance id, else driver:alias in any letter case.
pub(crate) fn resolve_account<'a>(
    providers: &'a [ServerProviderEntry],
    wanted: &str,
) -> Result<&'a ServerProviderEntry, CliOutcome> {
    if let Some(exact) = providers.iter().find(|p| p.instance_id.as_str() == wanted) {
        return Ok(exact);
    }
    let found = wanted
        .split_once(':')
        .map(|(driver, alias)| accounts_named(providers, driver, alias))
        .unwrap_or_default();
    one_account(found, wanted)
}

/// The account of driver that wanted names: an exact instance id, else an alias (alone or as driver:alias).
pub(crate) fn resolve_account_of<'a>(
    providers: &'a [ServerProviderEntry],
    driver: &str,
    wanted: &str,
) -> Result<&'a ServerProviderEntry, CliOutcome> {
    let found = match providers.iter().find(|p| p.instance_id.as_str() == wanted) {
        Some(exact) => exact,
        None => match accounts_named(providers, driver, wanted) {
            named if named.is_empty() => resolve_account(providers, wanted)?,
            named => one_account(named, wanted)?,
        },
    };
    if found.driver != driver {
        return Err(CliOutcome::error(
            "invalid_arguments",
            format!(
                "{} is an account of {}, not of {driver}",
                found.instance_id, found.driver
            ),
        ));
    }
    Ok(found)
}

/// The host's spelling of a driver a person typed.
pub(crate) fn resolve_driver(
    providers: &[ServerProviderEntry],
    wanted: &str,
) -> Result<String, CliOutcome> {
    if let Some(found) = providers.iter().find(|p| same_text(&p.driver, wanted)) {
        return Ok(found.driver.clone());
    }
    let drivers: std::collections::BTreeSet<&str> =
        providers.iter().map(|p| p.driver.as_str()).collect();
    Err(CliOutcome::error(
        "unknown_driver",
        format!(
            "no provider '{wanted}' on this machine. It has {}",
            drivers.into_iter().collect::<Vec<_>>().join(", ")
        ),
    ))
}

/// The account new work of driver uses when it names none: the person's choice, else the driver's first account
/// (goat2-host-core provider_accounts.rs, accounts_in). None when that account is not there.
pub(crate) fn default_account<'a>(
    providers: &'a [ServerProviderEntry],
    settings: &HostSettings,
    driver: &str,
) -> Option<&'a ServerProviderEntry> {
    let id = settings
        .driver_default_accounts
        .get(driver)
        .map_or(driver, String::as_str);
    providers
        .iter()
        .find(|p| p.driver == driver && p.instance_id.as_str() == id)
}
