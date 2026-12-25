//! The two files that hold the provider accounts, `provider-instances.json` and `provider-secrets.json`.
//!
//! [super::Providers::open] reads them when it takes them over, and then it finishes an interrupted save and puts a broken
//! file aside. [read] is for a question before that. It changes nothing.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;

use super::secrets_wal::{SECRETS_WAL_FILE, Unfinished, judge_wal};
use super::{FILE, ProviderInstance, SECRETS_FILE};

/// Values of variables and secret settings by instance.
pub(super) type Secrets = BTreeMap<String, BTreeMap<String, String>>;

/// How often the files are read again because GOAT saved them meanwhile.
const TRIES: usize = 5;

const NOT_READ: &str = "the file with the provider accounts cannot be read";
const BROKEN: &str = "the file with the provider accounts is damaged";
const SECRETS_NOT_READ: &str = "provider-secrets.json cannot be read or is damaged";
const CHANGING: &str = "the files with the provider accounts keep changing";

/// No Debug: it holds secrets.
pub(super) struct Saved {
    pub(super) instances: Vec<ProviderInstance>,
    /// An error leaves the instances usable, except for what depends on their values.
    pub(super) secrets: Result<Secrets, &'static str>,
}

/// The errors of the parser can quote a file, so [read] does not pass them on.
pub(super) fn parse_instances(bytes: &[u8]) -> serde_json::Result<Vec<ProviderInstance>> {
    serde_json::from_slice(bytes)
}

pub(super) fn parse_secrets(bytes: &[u8]) -> serde_json::Result<Secrets> {
    serde_json::from_slice(bytes)
}

/// Every built-in driver has an account named after it, also when the file does not list it yet. GOAT decides whether it is
/// on (on until the first check says the provider is not installed here).
pub(super) fn add_default_slots<'a>(
    instances: &mut Vec<ProviderInstance>,
    drivers: impl IntoIterator<Item = &'a str>,
) {
    for driver in drivers {
        if !instances.iter().any(|i| i.instance_id == driver) {
            instances.push(ProviderInstance::default_slot(driver));
        }
    }
}

/// The accounts as [super::Providers::open] would see them after an interrupted save. An error means that nothing in the
/// files counts. Errors are fixed text.
pub(super) fn read(data_dir: &Path) -> Result<Saved, &'static str> {
    let instances_path = data_dir.join(FILE);
    let journal_path = data_dir.join(SECRETS_WAL_FILE);
    // An error for the journal counts against the secrets alone.
    let look = || {
        let instances = bytes_of(&instances_path).map_err(|_| NOT_READ)?;
        let journal = bytes_of(&journal_path).map_err(|_| SECRETS_NOT_READ);
        Ok::<_, &'static str>((journal, instances))
    };
    for _ in 0..TRIES {
        let before = look()?;
        let secrets = bytes_of(&data_dir.join(SECRETS_FILE));
        // A save in between would mix the values of two states.
        if look()? != before {
            continue;
        }
        let (journal, instances) = before;
        let unfinished = journal.map(|journal| {
            journal.map_or(Ok(Unfinished::Committed), |journal| {
                judge_wal(&journal, instances.as_deref())
            })
        });
        let secrets = match unfinished {
            // The next open puts these back.
            Ok(Ok(Unfinished::RolledBack(journal))) if journal.previous_secrets_existed => {
                Ok(journal.previous_secrets)
            }
            Ok(Ok(Unfinished::RolledBack(_))) => Ok(Secrets::new()),
            Ok(Ok(Unfinished::Committed)) => match secrets {
                Ok(None) => Ok(Secrets::new()),
                Ok(Some(bytes)) => parse_secrets(&bytes).map_err(|_| SECRETS_NOT_READ),
                Err(_) => Err(SECRETS_NOT_READ),
            },
            Ok(Err(_)) | Err(_) => Err(SECRETS_NOT_READ),
        };
        let instances = match instances {
            None => Vec::new(),
            Some(bytes) => parse_instances(&bytes).map_err(|_| BROKEN)?,
        };
        return Ok(Saved { instances, secrets });
    }
    Err(CHANGING)
}

/// None when there is no file. A link that leads nowhere is an error.
fn bytes_of(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound && path.symlink_metadata().is_err() =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}
