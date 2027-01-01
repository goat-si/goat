//! The value of a Vault entry for one use by an app its owner installed.
//!
//! An app runs with nobody there to ask, so an entry that asks before a use is refused. An entry without a rule was saved
//! as a plain value and counts as allowed. A server gets a value only when it is the site the value is saved for, as with
//! `secret.fetch`: whoever names the server, a person or an agent, does not decide that alone.

use goat2_contracts::{ManagedSecretEntry, SecretPlaintext, VaultAgentAccessPolicy};

use super::items::{VaultPayload, is_listed_by_name};
use super::{ManagedSecretsVault, VaultError, managed_record, saved_for_origin};

/// A shorter value could not be kept out of what the app answers, because it is also part of ordinary words.
const MIN_VALUE_BYTES: usize = 8;

/// What an app needs a value for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppUse<'a> {
    /// `Authorization: Bearer` of requests to this origin. None while the app has no server yet.
    Bearer(Option<&'a str>),
    /// A variable of a program on this machine.
    Program,
    /// The key that checks what the app's server signed. It stays in the host.
    Signature,
}

/// A value for one use.
pub struct AppValue {
    /// The id of the entry it is from.
    pub entry: String,
    pub value: SecretPlaintext,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AppValueError {
    #[error("The Vault has no such entry.")]
    NotFound,
    #[error("This Vault entry is never shared.")]
    NeverShared,
    #[error("This Vault entry asks before each use, and an app uses it with nobody there to ask.")]
    NeedsApproval,
    #[error("This Vault entry is saved for a site, and this use is not known to go there.")]
    OtherSite,
    #[error(
        "This Vault entry has no saved site, so no server of an app gets it. In the Vault it has to be saved for the site of the server."
    )]
    NoSite,
    #[error("An app can use a plain secret or an API key, no other kind of Vault entry.")]
    OtherKind,
    #[error("The value of this Vault entry does not fit: {0}.")]
    Unusable(&'static str),
    #[error(transparent)]
    Vault(#[from] VaultError),
}

impl AppValueError {
    /// Stable code for replies and logs.
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "secret_not_found",
            Self::NeverShared => "secret_never_shared",
            Self::NeedsApproval => "secret_needs_approval",
            Self::OtherSite => "secret_other_site",
            Self::NoSite => "secret_no_site",
            Self::OtherKind => "secret_other_kind",
            Self::Unusable(_) => "secret_unusable",
            Self::Vault(_) => "vault_unavailable",
        }
    }
}

/// The entry with this id, else the one that is read by this name.
fn find<'a>(entries: &'a [ManagedSecretEntry], key: &str) -> Option<&'a ManagedSecretEntry> {
    let named = |e: &&ManagedSecretEntry| is_listed_by_name(e) && e.name.eq_ignore_ascii_case(key);
    let by_id = entries.iter().find(|e| e.id == key);
    by_id.or_else(|| entries.iter().find(named))
}

impl ManagedSecretsVault {
    /// The value of the entry with this id or name for one use by an app, once the use stands in the history. What decides
    /// comes from the record that was opened, not from the list.
    pub fn resolve_for_app(&self, key: &str, usage: AppUse<'_>) -> Result<AppValue, AppValueError> {
        let value = self.inspect_for_app(key, usage)?;
        let origin = match usage {
            AppUse::Bearer(origin) => origin,
            AppUse::Program | AppUse::Signature => None,
        };
        self.record_app_use(&value.entry, origin)?;
        Ok(value)
    }

    /// [Self::resolve_for_app] without the line in the history, for a value that stays in this host: whether an app may
    /// have the entry, whether its server signed something, and what to take out of what it says. Once something comes of
    /// that, the caller adds the line with [Self::record_app_use].
    pub fn inspect_for_app(&self, key: &str, usage: AppUse<'_>) -> Result<AppValue, AppValueError> {
        let _dir_guard = self.dir_lock.lock().unwrap_or_else(|p| p.into_inner());
        let index = self.read_index()?;
        let entry = find(&index.entries, key).ok_or(AppValueError::NotFound)?;
        let record = managed_record(entry);
        let (sites, value) = if self.core.is_item(&record)? {
            let item = self.read_item(entry)?;
            let value = match &item.payload {
                VaultPayload::ApiKey(key) => &key.value,
                VaultPayload::Secret(value) => value,
                _ => return Err(AppValueError::OtherKind),
            };
            match item.access {
                None | Some(VaultAgentAccessPolicy::AutoUse) => {}
                Some(VaultAgentAccessPolicy::NeverShare) => return Err(AppValueError::NeverShared),
                _ => return Err(AppValueError::NeedsApproval),
            }
            let mut sites = item.allowed_hosts().to_vec();
            sites.extend(item.domain.clone());
            (sites, SecretPlaintext::new(value.as_str().trim()))
        } else {
            let value = (self.core.open_record(&record)?).ok_or(AppValueError::NotFound)?;
            let value = std::str::from_utf8(value.expose()).map_err(|_| VaultError::Storage)?;
            let sites = entry.domain.clone().into_iter().collect();
            (sites, SecretPlaintext::new(value.trim()))
        };
        let fits = |origin| {
            sites
                .iter()
                .any(|site| saved_for_origin(Some(site), origin))
        };
        match usage {
            AppUse::Bearer(_) if sites.is_empty() => return Err(AppValueError::NoSite),
            AppUse::Bearer(Some(origin)) if !fits(origin) => return Err(AppValueError::OtherSite),
            // Nobody knows where a program sends it.
            AppUse::Program if !sites.is_empty() => return Err(AppValueError::OtherSite),
            _ => {}
        }
        let text = value.as_str();
        let why = match usage {
            _ if text.len() < MIN_VALUE_BYTES => "it is shorter than 8 bytes",
            AppUse::Bearer(_) if !text.bytes().all(|b| matches!(b, 0x21..=0x7e)) => {
                "a request header cannot carry it"
            }
            AppUse::Program if text.contains('\0') => "a program cannot be given it",
            _ => {
                let entry = entry.id.clone();
                return Ok(AppValue { entry, value });
            }
        };
        Err(AppValueError::Unusable(why))
    }
}

#[cfg(test)]
#[path = "for_app_tests.rs"]
mod tests;
