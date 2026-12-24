//! Which files Codex reads its settings from, and whether an account's sign-in lets its sessions run behind the Vault fence.

use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::ProviderTarget;
use goat2_engine_api::vault_fence::{AccountFiles, leads_to};

use super::factory::{config_overrides, instance_layout, instance_options};
use super::{CodexEngineOptions, HomeLayout};
use crate::hooks;

/// Settings of the administrator.
pub(super) const SYSTEM_FOLDER: &str = "/etc/codex";
const SETTINGS: &str = "config.toml";
/// It wins over everything else.
const MANAGED_SETTINGS: &str = "managed_config.toml";
/// Where Codex keeps the sign-in: `file`, `keyring`, `auto` or `ephemeral`. Without it, in a file.
const STORE: &str = "cli_auth_credentials_store";
/// Folders of a home in which Codex keeps what it did, and names nothing that it runs.
const DATA: &[&str] = &["sessions", "archived_sessions", "worktrees", "log", "logs"];

const UNREADABLE: &str =
    "GOAT cannot read the Codex settings (config.toml) to see where its sign-in is";
const UNKNOWN_STORE: &str = "its Codex settings name a place for the sign-in that GOAT does not know (cli_auth_credentials_store)";
const NOT_FULL: &str = "its home folder is not a full path";

/// `system` is [SYSTEM_FOLDER].
///
/// The default account uses the shared home. Every other one has a private home whose entries are links into the shared one,
/// and gets more of them with each start. So both homes count as a whole, and what links in them lead to elsewhere as well.
///
/// Limits: programs that the settings name, and `~/.agents/skills`, whose texts the model reads.
pub(super) fn account_files(
    options: &CodexEngineOptions,
    target: &ProviderTarget,
    system: &Path,
) -> Result<AccountFiles, String> {
    let layout = instance_layout(options, Some(target));
    let own = instance_options(options, target.launch.as_ref());
    // Without a home of its own Codex goes by what its process gets, and there an account can set HOME.
    let shared = match &layout {
        Some(layout) => layout.shared().to_path_buf(),
        None => hooks::config_home(&own),
    };
    let private = match &layout {
        Some(HomeLayout::AuthOverlay { effective, .. }) => Some(effective.clone()),
        _ => None,
    };
    let mut paths: Vec<PathBuf> = private.iter().chain([&shared]).cloned().collect();
    if paths.iter().any(|home| !home.is_absolute()) {
        return Err(NOT_FULL.into());
    }
    let home = private.as_deref().unwrap_or(&shared);
    let is_in_store = match store(&own, &shared, system)?.as_deref() {
        None | Some("file" | "ephemeral") => false,
        Some("keyring") => true,
        // Codex asks the store first and writes the file only when that does not work.
        Some("auto") => !home.join("auth.json").exists(),
        Some(_) => return Err(UNKNOWN_STORE.into()),
    };
    if is_in_store {
        // Only the administrator makes this one when it is missing.
        paths.extend(system.exists().then(|| system.to_path_buf()));
        paths.extend(leads_to(&paths, DATA)?);
    }
    Ok(AccountFiles {
        paths,
        runs_fenced: !is_in_store,
    })
}

/// The place for the sign-in that the settings name. The last one that names it wins.
fn store(
    options: &CodexEngineOptions,
    shared: &Path,
    system: &Path,
) -> Result<Option<String>, String> {
    let of_system = read(&system.join(SETTINGS))?;
    let of_person = read(&shared.join(SETTINGS))?;
    let managed = read(&system.join(MANAGED_SETTINGS))?;
    let mut of_arguments = None;
    let mut words = config_overrides(&options.extra_args).into_iter();
    while let Some(word) = words.next() {
        let word = word.to_string_lossy().into_owned();
        let setting = match &*word {
            "-c" | "--config" => words.next().map(|word| word.to_string_lossy().into_owned()),
            _ => (word
                .strip_prefix("--config=")
                .or_else(|| word.strip_prefix("-c")))
            .map(str::to_owned),
        };
        if let Some((key, value)) = setting.as_deref().and_then(|text| text.split_once('='))
            && key.trim() == STORE
        {
            of_arguments = Some(text_of(value));
        }
    }
    Ok(managed.or(of_arguments).or(of_person).or(of_system))
}

/// The value of an argument as Codex reads it: TOML, or else the text itself.
fn text_of(value: &str) -> String {
    let parsed = toml::from_str::<toml::Table>(&format!("value = {value}"));
    let text = parsed
        .ok()
        .and_then(|table| Some(table.get("value")?.as_str()?.to_owned()));
    text.unwrap_or_else(|| value.trim().to_owned())
}

/// What one settings file names. None when it says nothing, or is not there.
fn read(settings: &Path) -> Result<Option<String>, String> {
    let text = match std::fs::read_to_string(settings) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(UNREADABLE.into()),
    };
    // The error of the parser quotes the file, which can hold keys.
    let table: toml::Table = toml::from_str(&text).map_err(|_| UNREADABLE)?;
    match table.get(STORE) {
        None => Ok(None),
        Some(toml::Value::String(store)) => Ok(Some(store.clone())),
        Some(_) => Err(UNKNOWN_STORE.into()),
    }
}

#[cfg(all(test, unix))]
#[path = "account_files_tests.rs"]
mod tests;
