//! The 1Password accounts of this machine, as a person edits them: secret-providers.json with its other entries (AWS,
//! kinds this build does not know) left as they are. An account is a name for op --account, never a credential.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use goat2_contracts::{OnePasswordAccount, SecretProviderTestResult};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};

use super::one_password::{
    BoundedRun, MAX_PROVIDERS_FILE_BYTES, ONE_PASSWORD_KIND, PROVIDERS_FILE, Run, RunFailure,
    is_account, is_provider_slug, is_vault_name,
};
use super::requests::{ReadAdmission, shared_admission};
use super::store::write_verified;

/// The items of an account, as references.
#[path = "one_password_items.rs"]
pub mod items;

/// 1Password may ask the person at the computer to unlock it. A linked machine that asked waits 30 seconds in all.
const TEST_TIMEOUT: Duration = Duration::from_secs(25);
const MAX_LABEL_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ProviderAccountsError {
    #[error("The name may hold letters, digits, - and _ (at most 64), a letter or digit first.")]
    InvalidId,
    #[error("The label is empty, too long or has control characters.")]
    InvalidLabel,
    #[error("The 1Password account is a sign-in address or an account id.")]
    InvalidAccount,
    #[error("The 1Password vault name is not valid.")]
    InvalidVault,
    #[error("Another kind of provider already has this name.")]
    NameTaken,
    #[error("No 1Password account has this name.")]
    NotFound,
    #[error("The accounts changed in the meantime.")]
    Changed,
    #[error("secret-providers.json on this machine is damaged. Repair it by hand first.")]
    Damaged,
    #[error("The accounts could not be saved.")]
    Storage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccountList {
    /// Changes with every byte of the file.
    pub revision: String,
    pub accounts: Vec<OnePasswordAccount>,
}

pub struct ProviderAccounts {
    path: PathBuf,
    edit: Mutex<()>,
    testing: tokio::sync::Mutex<()>,
    admission: Arc<ReadAdmission>,
    program: String,
    run: Arc<dyn Run>,
    /// Runs op item list, whose answer is longer than any other.
    list_run: Arc<dyn Run>,
}

impl std::fmt::Debug for ProviderAccounts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderAccounts").finish_non_exhaustive()
    }
}

struct File {
    revision: String,
    entries: Map<String, Value>,
}

impl ProviderAccounts {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            list_run: Arc::new(BoundedRun {
                max_output: items::LIST_MAX_BYTES,
                ..BoundedRun::default()
            }),
            ..Self::with_run(data_dir, "op", Arc::new(BoundedRun::default()))
        }
    }

    /// [Self::new] with another program and runner (tests).
    pub fn with_run(data_dir: &Path, program: &str, run: Arc<dyn Run>) -> Self {
        Self {
            path: data_dir.join(PROVIDERS_FILE),
            edit: Mutex::default(),
            testing: tokio::sync::Mutex::default(),
            admission: shared_admission(),
            program: program.to_owned(),
            list_run: run.clone(),
            run,
        }
    }

    pub fn list(&self) -> Result<ProviderAccountList, ProviderAccountsError> {
        self.read().map(listed)
    }

    /// Adds the account, or changes the one with its id. revision is the one the edit started from.
    pub fn set(
        &self,
        account: &OnePasswordAccount,
        revision: &str,
    ) -> Result<ProviderAccountList, ProviderAccountsError> {
        check(account)?;
        self.edit(revision, |entries| {
            let entry = entries
                .entry(account.id.clone())
                .or_insert_with(|| serde_json::json!({ "kind": ONE_PASSWORD_KIND }));
            if entry.get("kind").and_then(Value::as_str) != Some(ONE_PASSWORD_KIND) {
                return Err(ProviderAccountsError::NameTaken);
            }
            let entry = entry
                .as_object_mut()
                .ok_or(ProviderAccountsError::Damaged)?;
            let config = entry
                .entry("config")
                .or_insert_with(|| Value::Object(Map::new()));
            if !config.is_object() {
                *config = Value::Object(Map::new());
            }
            let config = config
                .as_object_mut()
                .ok_or(ProviderAccountsError::Damaged)?;
            config.insert("account".into(), account.account.clone().into());
            for (key, value) in [("label", &account.label), ("vault", &account.vault)] {
                match value {
                    Some(value) => config.insert(key.into(), value.clone().into()),
                    None => config.remove(key),
                };
            }
            Ok(())
        })
    }

    pub fn remove(
        &self,
        id: &str,
        revision: &str,
    ) -> Result<ProviderAccountList, ProviderAccountsError> {
        self.edit(revision, |entries| {
            entries
                .get(id)
                .and_then(|entry| account(id, entry))
                .ok_or(ProviderAccountsError::NotFound)?;
            entries.remove(id);
            Ok(())
        })
    }

    /// Asks op for the default vault, or for the list of vaults without one. It reads no item. One test at a time: each
    /// can bring up a prompt on the computer, and a phone may have asked for it.
    pub async fn test(&self, id: &str) -> Result<SecretProviderTestResult, ProviderAccountsError> {
        let Ok(_testing) = self.testing.try_lock() else {
            return Ok(SecretProviderTestResult::Busy);
        };
        let account = (self.list()?.accounts.into_iter())
            .find(|account| account.id == id)
            .ok_or(ProviderAccountsError::NotFound)?;
        let Ok(_permit) = self.admission.enter().await else {
            return Ok(SecretProviderTestResult::Busy);
        };
        let mut args = vec!["vault".to_owned()];
        match &account.vault {
            Some(vault) => args.extend(["get".to_owned(), vault.clone()]),
            None => args.push("list".to_owned()),
        }
        args.extend([
            format!("--account={}", account.account),
            "--format=json".to_owned(),
        ]);
        let run = self.run.run_within(&self.program, &args, TEST_TIMEOUT);
        Ok(match tokio::time::timeout(TEST_TIMEOUT, run).await {
            Ok(Ok(_)) => SecretProviderTestResult::Ok,
            Err(_) | Ok(Err(RunFailure::TimedOut)) => SecretProviderTestResult::TimedOut,
            Ok(Err(RunFailure::Missing)) => SecretProviderTestResult::CliMissing,
            Ok(Err(RunFailure::TooLarge)) => SecretProviderTestResult::Failed,
            Ok(Err(RunFailure::Failed { stderr })) => reason(&stderr),
        })
    }

    fn edit(
        &self,
        revision: &str,
        change: impl FnOnce(&mut Map<String, Value>) -> Result<(), ProviderAccountsError>,
    ) -> Result<ProviderAccountList, ProviderAccountsError> {
        let _edit = self.edit.lock().unwrap_or_else(PoisonError::into_inner);
        let mut file = self.read()?;
        if file.revision != revision {
            return Err(ProviderAccountsError::Changed);
        }
        change(&mut file.entries)?;
        let mut bytes =
            serde_json::to_vec_pretty(&file.entries).map_err(|_| ProviderAccountsError::Storage)?;
        bytes.push(b'\n');
        // The readers ignore a larger file, so every account would be gone.
        if bytes.len() as u64 > MAX_PROVIDERS_FILE_BYTES {
            return Err(ProviderAccountsError::Storage);
        }
        write_verified(&self.path, &bytes).map_err(|_| ProviderAccountsError::Storage)?;
        file.revision = revision_of(&bytes);
        Ok(listed(file))
    }

    fn read(&self) -> Result<File, ProviderAccountsError> {
        let bytes = match std::fs::metadata(&self.path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(File {
                    revision: revision_of(&[]),
                    entries: Map::new(),
                });
            }
            Ok(meta) if meta.is_file() && meta.len() <= MAX_PROVIDERS_FILE_BYTES => {
                std::fs::read(&self.path).map_err(|_| ProviderAccountsError::Damaged)?
            }
            _ => return Err(ProviderAccountsError::Damaged),
        };
        let entries = serde_json::from_slice(&bytes).map_err(|_| ProviderAccountsError::Damaged)?;
        Ok(File {
            revision: revision_of(&bytes),
            entries,
        })
    }
}

fn revision_of(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn listed(file: File) -> ProviderAccountList {
    ProviderAccountList {
        accounts: (file.entries.iter())
            .filter_map(|(id, entry)| account(id, entry))
            .collect(),
        revision: file.revision,
    }
}

/// The entry as an account, when the reader would use it too.
fn account(id: &str, entry: &Value) -> Option<OnePasswordAccount> {
    if entry.get("kind")?.as_str()? != ONE_PASSWORD_KIND || !is_provider_slug(id) {
        return None;
    }
    let config = entry.get("config")?;
    let text = |key: &str| config.get(key).and_then(Value::as_str).map(str::to_owned);
    Some(OnePasswordAccount {
        id: id.to_owned(),
        label: text("label").filter(|label| is_label(label)),
        account: text("account").filter(|account| is_account(account))?,
        vault: text("vault").filter(|vault| is_default_vault(vault)),
    })
}

fn is_label(label: &str) -> bool {
    !label.trim().is_empty()
        && label.chars().count() <= MAX_LABEL_CHARS
        && !label.chars().any(char::is_control)
}

/// op reads "-" as standard input and "-x" as an option.
pub(crate) fn is_default_vault(vault: &str) -> bool {
    is_vault_name(vault) && !vault.starts_with('-')
}

fn check(account: &OnePasswordAccount) -> Result<(), ProviderAccountsError> {
    if !is_provider_slug(&account.id) {
        return Err(ProviderAccountsError::InvalidId);
    }
    if account
        .label
        .as_deref()
        .is_some_and(|label| !is_label(label))
    {
        return Err(ProviderAccountsError::InvalidLabel);
    }
    if !is_account(&account.account) {
        return Err(ProviderAccountsError::InvalidAccount);
    }
    if (account.vault.as_deref()).is_some_and(|vault| !is_default_vault(vault)) {
        return Err(ProviderAccountsError::InvalidVault);
    }
    Ok(())
}

/// op documents no failure texts, so only a clear match gives a reason. The text itself goes nowhere.
fn reason(stderr: &str) -> SecretProviderTestResult {
    let text = stderr.to_ascii_lowercase();
    let has = |parts: &[&str]| parts.iter().any(|part| text.contains(part));
    if has(&["isn't a vault"]) {
        SecretProviderTestResult::VaultNotFound
    } else if has(&[
        "not currently signed in",
        "not signed in",
        "no active session",
    ]) {
        SecretProviderTestResult::SignedOut
    } else {
        SecretProviderTestResult::Failed
    }
}

#[cfg(test)]
#[path = "provider_accounts_tests.rs"]
mod tests;
