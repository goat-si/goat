//! One change to a driver's account settings, decided and stored by the machine that owns the accounts.

use goat2_contracts::account_settings::MAX_ACCOUNT_NAME_CHARS;
use goat2_contracts::settings::provider_order;
use goat2_contracts::{HostSettings, ProviderAccountEdit, ProviderAccounts};

use super::*;

/// Why an edit changed nothing.
#[derive(Debug)]
pub enum EditRefusal {
    Provider(ProviderRefusal),
    /// The settings file was not written.
    NotSaved(String),
    /// The account cannot be the default as it is now.
    NoDefault {
        reason: &'static str,
        message: String,
    },
}

impl From<ProviderRefusal> for EditRefusal {
    fn from(refusal: ProviderRefusal) -> Self {
        Self::Provider(refusal)
    }
}

impl Providers {
    /// Changes one entry of driver's account settings and answers with what they are then.
    pub fn edit_account(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        edit: ProviderAccountEdit,
    ) -> Result<ProviderAccounts, EditRefusal> {
        apply(self, host, driver, edit)
    }
}

fn invalid(message: String) -> EditRefusal {
    ProviderRefusal::Invalid(message).into()
}

/// The account id names, when it belongs to driver.
fn account_of(
    providers: &Providers,
    driver: &str,
    id: &str,
) -> Result<ProviderInstance, EditRefusal> {
    let account = providers
        .instance(id)
        .ok_or_else(|| ProviderRefusal::NotFound(format!("No provider instance named '{id}'.")))?;
    if account.driver != driver {
        return Err(invalid(format!(
            "{id} is an account of {}, not of {driver}",
            account.driver
        )));
    }
    Ok(account)
}

/// See [Providers::edit_account].
fn apply(
    providers: &Providers,
    host: &dyn ProvidersHost,
    driver: &str,
    edit: ProviderAccountEdit,
) -> Result<ProviderAccounts, EditRefusal> {
    let mut display_name = None;
    let settings = match edit {
        ProviderAccountEdit::SetDefault { instance_id } => {
            let id = instance_id.as_str();
            if !account_of(providers, driver, id)?.enabled {
                return Err(EditRefusal::NoDefault {
                    reason: "account_disabled",
                    message: format!(
                        "{id} is turned off. Turn it on before making it the default."
                    ),
                });
            }
            change(providers, host, |s| {
                if s.paused_accounts
                    .get(driver)
                    .is_some_and(|paused| paused.iter().any(|p| p == id))
                {
                    return Err(EditRefusal::NoDefault {
                        reason: "account_paused",
                        message: format!("{id} is paused. Resume it before making it the default."),
                    });
                }
                // The driver's first account is the default when nothing is stored.
                if id == driver {
                    s.driver_default_accounts.remove(driver);
                } else {
                    s.driver_default_accounts
                        .insert(driver.to_owned(), id.to_owned());
                }
                Ok(())
            })?
        }
        ProviderAccountEdit::SetPaused {
            instance_id,
            paused,
        } => {
            let id = instance_id.as_str();
            account_of(providers, driver, id)?;
            change(providers, host, |s| {
                let mut ids = s.paused_accounts.remove(driver).unwrap_or_default();
                ids.retain(|p| p != id);
                if paused {
                    ids.push(id.to_owned());
                    ids = checked_list(ids)?;
                }
                if !ids.is_empty() {
                    s.paused_accounts.insert(driver.to_owned(), ids);
                }
                Ok(())
            })?
        }
        ProviderAccountEdit::SetOrder { instance_ids } => {
            for id in &instance_ids {
                account_of(providers, driver, id.as_str())?;
            }
            let ids = checked_list(instance_ids.iter().map(|id| id.as_str().into()).collect())?;
            change(providers, host, |s| {
                if ids.is_empty() {
                    s.provider_account_order.remove(driver);
                } else {
                    s.provider_account_order.insert(driver.to_owned(), ids);
                }
                Ok(())
            })?
        }
        ProviderAccountEdit::SetDisplayName {
            instance_id,
            display_name: name,
        } => {
            account_of(providers, driver, instance_id.as_str())?;
            let name = name.trim();
            if name.chars().count() > MAX_ACCOUNT_NAME_CHARS || name.chars().any(char::is_control) {
                return Err(invalid(format!(
                    "displayName must be one line of at most {MAX_ACCOUNT_NAME_CHARS} characters"
                )));
            }
            display_name = (!name.is_empty()).then(|| name.to_owned());
            providers.set_display_name(host, driver, instance_id.as_str(), display_name.clone())?;
            providers.listing_settings()
        }
    };
    Ok(accounts_in(providers, driver, &settings, display_name))
}

fn checked_list(ids: Vec<String>) -> Result<Vec<String>, EditRefusal> {
    provider_order::clean(ids).map_err(|_| {
        invalid("an account list names each account once and at most 128 accounts".into())
    })
}

/// One write of the settings file. change sees the settings as they are under the settings lock, so what a
/// sign-out or another edit stored meanwhile stays; a refusal from it stores nothing.
fn change(
    providers: &Providers,
    host: &dyn ProvidersHost,
    change: impl FnOnce(&mut HostSettings) -> Result<(), EditRefusal>,
) -> Result<HostSettings, EditRefusal> {
    let store = providers
        .settings
        .get()
        .ok_or_else(|| EditRefusal::NotSaved("This host keeps no settings file.".to_owned()))?;
    let mut refused = None;
    let saved = store
        .update(|s| {
            let mut next = s.clone();
            match change(&mut next) {
                Ok(()) => *s = next,
                Err(error) => refused = Some(error),
            }
        })
        .map_err(EditRefusal::NotSaved)?;
    if let Some(error) = refused {
        return Err(error);
    }
    // The providers list shows paused accounts.
    providers.publish(host);
    Ok(saved)
}

fn accounts_in(
    providers: &Providers,
    driver: &str,
    settings: &HostSettings,
    display_name: Option<String>,
) -> ProviderAccounts {
    let ids = |lists: &std::collections::BTreeMap<String, Vec<String>>| {
        lists
            .get(driver)
            .into_iter()
            .flatten()
            .map(|id| ProviderInstanceId::new(id.as_str()))
            .collect()
    };
    let default_instance_id = settings
        .driver_default_accounts
        .get(driver)
        .cloned()
        .or_else(|| providers.instance(driver).map(|i| i.instance_id))
        .map(ProviderInstanceId::new);
    ProviderAccounts {
        driver: driver.to_owned(),
        default_instance_id,
        order: ids(&settings.provider_account_order),
        paused: ids(&settings.paused_accounts),
        display_name,
    }
}
