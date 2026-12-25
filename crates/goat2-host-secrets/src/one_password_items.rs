//! The items of a 1Password account as references, for a person who wants to use them in a project.
//!
//! Runs op item list and nothing else: no value is read. The list also carries user names and
//! other private fields, so only id, title, category, vault and time are kept, in cleaned form.
//! Nothing is stored, and no error holds text that op printed.

use std::collections::HashMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{ProviderAccounts, ProviderAccountsError, is_default_vault};
use crate::one_password::{RunFailure, is_one_password_reference};

/// 1Password may ask the person at the computer to unlock it.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);
/// Output of op item list that is read. It is a few hundred bytes for an item.
pub(super) const LIST_MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_ITEMS: usize = 1000;
const MAX_TEXT_CHARS: usize = 120;
const MAX_NAME_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum OnePasswordItemsError {
    #[error(transparent)]
    Account(#[from] ProviderAccountsError),
    #[error("Another 1Password request is running. Try again when it is done.")]
    Busy,
    #[error("The 1Password CLI (op) is not installed on this machine.")]
    CliMissing,
    #[error("1Password did not answer in time. Unlock it and try again.")]
    TimedOut,
    #[error("The item list is too long to read at once. Name a vault.")]
    TooLarge,
    #[error("1Password refused the list. Check that op is signed in and the vault exists.")]
    Failed,
    #[error("The 1Password CLI answered in a form GOAT does not know.")]
    Unreadable,
}

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnePasswordItem {
    pub id: String,
    pub title: String,
    pub category: String,
    pub vault: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub updated_at: Option<String>,
    /// A variable name made from the title, different for every item of the list.
    pub suggested_name: String,
    /// What a project secret needs to read the item's main field. Absent when its kind has none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reference: Option<String>,
    /// Always false: a listed item gives no bot access to anything.
    pub bot_can_read: bool,
}

/// Titles are private, so they stay out of debug output.
impl std::fmt::Debug for OnePasswordItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OnePasswordItem").finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnePasswordItems {
    /// The account's entry in Settings, which a project secret names as its provider.
    pub provider: String,
    pub items: Vec<OnePasswordItem>,
    /// The account or vault has more items than are listed.
    pub truncated: bool,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    category: String,
    vault: ListedVault,
    #[serde(default)]
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct ListedVault {
    id: String,
    #[serde(default)]
    name: String,
}

impl ProviderAccounts {
    /// The items of the account with this id, in one vault: the named one, else the account's
    /// default vault, else all of them. One request at a time, like [Self::test].
    pub async fn items(
        &self,
        id: &str,
        vault: Option<&str>,
    ) -> Result<OnePasswordItems, OnePasswordItemsError> {
        use OnePasswordItemsError as E;
        let _testing = self.testing.try_lock().map_err(|_| E::Busy)?;
        let account = (self.list()?.accounts.into_iter())
            .find(|account| account.id == id)
            .ok_or(ProviderAccountsError::NotFound)?;
        let vault = vault.or(account.vault.as_deref());
        if vault.is_some_and(|vault| !is_default_vault(vault)) {
            return Err(ProviderAccountsError::InvalidVault.into());
        }
        let _permit = self.admission.enter().await.map_err(|()| E::Busy)?;
        let mut args = vec!["--cache=false".to_owned(), "item".into(), "list".into()];
        args.push(format!("--account={}", account.account));
        args.extend(vault.map(|vault| format!("--vault={vault}")));
        args.push("--format=json".into());
        let run = self.list_run.run_within(&self.program, &args, LIST_TIMEOUT);
        let output = match tokio::time::timeout(LIST_TIMEOUT, run).await {
            Ok(Ok(output)) => Zeroizing::new(output),
            Err(_) | Ok(Err(RunFailure::TimedOut)) => return Err(E::TimedOut),
            Ok(Err(RunFailure::Missing)) => return Err(E::CliMissing),
            Ok(Err(RunFailure::TooLarge)) => return Err(E::TooLarge),
            Ok(Err(RunFailure::Failed { .. })) => return Err(E::Failed),
        };
        let listed: Vec<Listed> = if output.iter().all(u8::is_ascii_whitespace) {
            Vec::new()
        } else {
            serde_json::from_slice(&output).map_err(|_| E::Unreadable)?
        };
        let truncated = listed.len() > MAX_ITEMS;
        let mut names = HashMap::new();
        let items = (listed.into_iter())
            .take(MAX_ITEMS)
            .filter_map(|listed| item(listed, &mut names))
            .collect();
        Ok(OnePasswordItems {
            provider: account.id,
            items,
            truncated,
        })
    }
}

fn is_id(value: &str) -> bool {
    (1..=64).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// One line without control or direction characters, cut, and with secret patterns masked: people
/// do paste keys into titles.
fn clean(text: &str) -> String {
    let line: String = (text.chars())
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|c| {
            !matches!(*c, '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}' | '\u{feff}')
        })
        .collect();
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let masked = crate::redact::redact_text(&line);
    masked.chars().take(MAX_TEXT_CHARS).collect()
}

fn item(listed: Listed, names: &mut HashMap<String, usize>) -> Option<OnePasswordItem> {
    if !is_id(&listed.id) || !is_id(&listed.vault.id) {
        return None;
    }
    let field = match listed.category.as_str() {
        "LOGIN" | "PASSWORD" | "DATABASE" | "SERVER" => Some("password"),
        "API_CREDENTIAL" => Some("credential"),
        _ => None,
    };
    let title = clean(&listed.title);
    Some(OnePasswordItem {
        reference: field
            .map(|field| format!("op://{}/{}/{field}", listed.vault.id, listed.id))
            .filter(|reference| is_one_password_reference(reference)),
        suggested_name: suggested_name(&title, names),
        id: listed.id,
        title,
        category: clean(&listed.category),
        vault: clean(&listed.vault.name),
        updated_at: listed.updated_at.map(|at| clean(&at)),
        bot_can_read: false,
    })
}

fn suggested_name(title: &str, names: &mut HashMap<String, usize>) -> String {
    let words: Vec<String> = title
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_ascii_uppercase)
        .collect();
    let mut name: String = words.join("_").chars().take(MAX_NAME_CHARS).collect();
    if !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        name.insert_str(0, if name.is_empty() { "SECRET" } else { "SECRET_" });
    }
    let base = name.clone();
    while names.contains_key(&name) {
        let count = names.entry(base.clone()).or_insert(1);
        *count += 1;
        name = format!("{base}_{count}");
    }
    names.insert(name.clone(), 1);
    name
}

#[cfg(test)]
#[path = "one_password_items_tests.rs"]
mod tests;
