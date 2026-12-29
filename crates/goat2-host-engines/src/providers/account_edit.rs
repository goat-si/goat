//! One change to a driver's account settings, decided and stored by the machine that owns the accounts.

use goat2_contracts::account_settings::{MAX_ACCOUNT_NAME_CHARS, MAX_MOVE_THREADS};
use goat2_contracts::settings::provider_order;
use goat2_contracts::{
    ExpectedAccount, HostSettings, ProviderAccountEdit, ProviderAccounts, ThreadId,
};

use super::account_identity::{AccountExpectation, AccountMatchOutcome};
use super::account_moves::{AccountMove, default_account};
use super::account_select::match_instance;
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

/// Why the default did not move to the expected account.
#[derive(Debug)]
pub enum DefaultRefusal {
    Edit(EditRefusal),
    /// The entry is not confirmed as the expected account: IdentityUnconfirmed or Mismatch.
    Identity(AccountMatchOutcome),
}

impl From<EditRefusal> for DefaultRefusal {
    fn from(refusal: EditRefusal) -> Self {
        Self::Edit(refusal)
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

    /// Makes instance_id the default of driver, only while it is confirmed as the expected account. Otherwise nothing
    /// is stored. The identity is read in the same step as the write, so a sign-in that ends meanwhile is noticed.
    pub fn set_default_expecting(
        &self,
        host: &dyn ProvidersHost,
        driver: &str,
        instance_id: &str,
        expected: &AccountExpectation,
    ) -> Result<ProviderAccounts, DefaultRefusal> {
        let account = account_of(self, driver, instance_id)?;
        let (settings, affected_threads) =
            set_default(self, host, &account, || {
                match match_instance(&self.locked(), &account, expected) {
                    AccountMatchOutcome::Matched { .. } => Ok(()),
                    other => Err(DefaultRefusal::Identity(other)),
                }
            })?;
        let mut accounts = accounts_in(self, driver, &settings, None);
        accounts.affected_threads = affected_threads;
        Ok(accounts)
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
    let mut affected_threads = None;
    let settings = match edit {
        ProviderAccountEdit::SetDefault {
            instance_id,
            expected: Some(expected),
        } => return expecting(providers, host, driver, instance_id.as_str(), &expected),
        ProviderAccountEdit::SetDefault {
            instance_id,
            expected: None,
        } => {
            let account = account_of(providers, driver, instance_id.as_str())?;
            // The person chose this entry itself, whoever it is signed in as.
            let (settings, moved) =
                set_default(providers, host, &account, || Ok::<_, EditRefusal>(()))?;
            affected_threads = moved;
            settings
        }
        ProviderAccountEdit::MoveThreads {
            instance_id,
            thread_ids,
        } => {
            affected_threads = Some(move_threads(
                providers,
                host,
                driver,
                instance_id.as_str(),
                thread_ids,
            )?);
            providers.listing_settings()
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
    let mut accounts = accounts_in(providers, driver, &settings, display_name);
    accounts.affected_threads = affected_threads;
    Ok(accounts)
}

/// The switch of a caller that named the account it means. A refusal names entries by id only.
fn expecting(
    providers: &Providers,
    host: &dyn ProvidersHost,
    driver: &str,
    id: &str,
    expected: &ExpectedAccount,
) -> Result<ProviderAccounts, EditRefusal> {
    let expected = AccountExpectation::new(&expected.email, expected.account_id.as_deref())
        .ok_or_else(|| invalid("expected.email must be the full address of the account".into()))?;
    providers
        .set_default_expecting(host, driver, id, &expected)
        .map_err(|refusal| match refusal {
            DefaultRefusal::Edit(refusal) => refusal,
            DefaultRefusal::Identity(outcome) => match outcome.refusal() {
                Some((reason, message)) => EditRefusal::NoDefault { reason, message },
                None => invalid("the account was not compared".into()),
            },
        })
}

/// Stores account as the default of its driver once confirm lets it, and answers with the settings and how many threads
/// that concerns ([Providers::default_moved]). confirm runs under the settings lock.
fn set_default<E: From<EditRefusal>>(
    providers: &Providers,
    host: &dyn ProvidersHost,
    account: &ProviderInstance,
    confirm: impl FnOnce() -> Result<(), E>,
) -> Result<(HostSettings, Option<u32>), E> {
    let (driver, id) = (account.driver.as_str(), account.instance_id.as_str());
    let refused = |reason, message| E::from(EditRefusal::NoDefault { reason, message });
    if !account.enabled {
        let message = format!("{id} is turned off. Turn it on before making it the default.");
        return Err(refused("account_disabled", message));
    }
    let mut changed = false;
    let settings = change_or(providers, host, |s| {
        if s.paused_accounts
            .get(driver)
            .is_some_and(|paused| paused.iter().any(|p| p == id))
        {
            let message = format!("{id} is paused. Resume it before making it the default.");
            return Err(refused("account_paused", message));
        }
        confirm()?;
        changed = default_account(s, driver) != id;
        // The driver's first account is the default when nothing is stored.
        if id == driver {
            s.driver_default_accounts.remove(driver);
        } else {
            s.driver_default_accounts
                .insert(driver.to_owned(), id.to_owned());
        }
        Ok(())
    })?;
    let moved = changed
        .then(|| providers.default_moved(host, &settings, driver, id))
        .flatten();
    Ok((settings, moved))
}

/// The person moves threads to one account: the named ones, or every one with work on another account of driver.
/// Threads without work there, or that are gone, are passed over. Answers how many move.
fn move_threads(
    providers: &Providers,
    host: &dyn ProvidersHost,
    driver: &str,
    to: &str,
    only: Option<Vec<ThreadId>>,
) -> Result<u32, EditRefusal> {
    account_of(providers, driver, to)?;
    if !providers.moves_threads() {
        return Err(ProviderRefusal::NotAvailable("This host cannot move threads.".into()).into());
    }
    if only
        .as_ref()
        .is_some_and(|ids| ids.len() > MAX_MOVE_THREADS)
    {
        return Err(invalid(format!("Name at most {MAX_MOVE_THREADS} threads.")));
    }
    if !providers.can_take_over(to, None) {
        return Err(EditRefusal::NoDefault {
            reason: "account_closed",
            message: format!("{to} cannot take threads now. Choose an account that is ready."),
        });
    }
    let mut threads = providers.threads_elsewhere(host, to);
    if let Some(only) = only {
        threads.retain(|id| only.contains(id));
    }
    let count = u32::try_from(threads.len()).unwrap_or(u32::MAX);
    if count > 0 {
        providers.send_move(AccountMove {
            driver: driver.to_owned(),
            to: to.to_owned(),
            threads,
            follows_default: false,
        });
    }
    Ok(count)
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
    change_or(providers, host, change)
}

/// [change] with a refusal of the caller's own type.
fn change_or<E: From<EditRefusal>>(
    providers: &Providers,
    host: &dyn ProvidersHost,
    change: impl FnOnce(&mut HostSettings) -> Result<(), E>,
) -> Result<HostSettings, E> {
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
        affected_threads: None,
    }
}
