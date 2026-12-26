//! Which files Codex reads its settings from, and whether an account's sign-in lets its sessions run behind the Vault fence.

use std::io;
use std::path::{Path, PathBuf};

use goat2_engine_api::ProviderTarget;
use goat2_engine_api::vault_fence::{
    AccountFiles, NamedFiles, TOO_MANY_SCRIPTS, files_in_settings, leads_to,
};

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
/// What in a home names commands or tells the model something, as measured with Codex 0.179.0. The session works without
/// changing any of it (docs/design/devlog/2026-12-23-vault-fence-follow-up.md).
const SETTINGS_FILES: &[&str] = &[
    SETTINGS,
    ".env",
    "environments.toml",
    "hooks.json",
    "AGENTS.md",
    "AGENTS.override.md",
    "cloud-config-bundle-cache.json",
    ".sandbox_migration",
    "models_cache.json",
];
const SETTINGS_FOLDERS: &[&str] = &[
    "rules",
    "agents",
    "skills",
    "plugins",
    ".tmp",
    "packages",
    "app-server-daemon",
    "prompts",
    "shell_snapshots",
    "tmp",
    "hooks",
];

/// What names commands in config.toml and hooks.json.
const COMMANDS: &[&str] = &["notify", "mcp_servers", "hooks", "model_providers"];

const UNREADABLE: &str =
    "GOAT cannot read the Codex settings (config.toml) to see where its sign-in is";
const UNKNOWN_STORE: &str = "its Codex settings name a place for the sign-in that GOAT does not know (cli_auth_credentials_store)";
const NOT_FULL: &str = "its home folder is not a full path";

/// `system` is [SYSTEM_FOLDER].
///
/// The default account uses the shared home. Every other one has a private home whose entries are links into the shared one,
/// and gets more of them with each start. So both homes count as a whole, and what links in them lead to elsewhere as well.
///
/// Limits: what a script that the settings name loads itself, and `~/.agents/skills`, whose texts the model reads.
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
    // Behind the fence a session writes to its homes, so a script in one needs a rule of its own.
    let closed = if is_in_store { &paths[..] } else { &[] };
    let scripts = scripts_of(&own, &paths, closed);
    let settings = if is_in_store {
        Vec::new()
    } else {
        settings_in(&paths)?
    };
    let (mut settings, settings_unknown) = add_links(settings);
    settings.extend(scripts.files);
    settings.sort();
    settings.dedup();
    let settings_unknown =
        settings_unknown.or_else(|| scripts.is_cut.then(|| TOO_MANY_SCRIPTS.to_owned()));
    Ok(AccountFiles {
        paths,
        settings,
        settings_unknown,
        runs_fenced: !is_in_store,
    })
}

/// The scripts that the settings in `homes` and in the launch arguments run. Codex says itself when it cannot read a file.
fn scripts_of(options: &CodexEngineOptions, homes: &[PathBuf], closed: &[PathBuf]) -> NamedFiles {
    let mut read: Vec<serde_json::Value> = Vec::new();
    let of_toml = |text: &str| -> Option<serde_json::Value> {
        serde_json::to_value(toml::from_str::<toml::Table>(text).ok()?).ok()
    };
    for home in homes.iter().filter(|home| home.is_dir()) {
        let text = |name: &str| std::fs::read_to_string(home.join(name)).ok();
        read.extend(text(SETTINGS).and_then(|text| of_toml(&text)));
        read.extend(text("hooks.json").and_then(|text| serde_json::from_str(&text).ok()));
    }
    let arguments = config_overrides(&options.extra_args);
    read.extend(arguments.iter().filter_map(|word| {
        let word = word.to_string_lossy();
        of_toml(word.strip_prefix("--config=").unwrap_or(&word))
    }));
    let home = crate::state_volume::home_dir(options);
    files_in_settings(&read, COMMANDS, home.as_deref(), closed)
}

/// The settings in `homes`, there or not. Files that only a pattern
/// names count when they are there. A new one makes the next start without the fence fail, because nobody wrote it down.
fn settings_in(homes: &[PathBuf]) -> Result<Vec<PathBuf>, String> {
    let mut out: Vec<PathBuf> = Vec::new();
    for home in homes {
        let names = SETTINGS_FILES.iter().chain(SETTINGS_FOLDERS);
        out.extend(names.map(|name| home.join(name)));
        let entries = match std::fs::read_dir(home) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(UNREADABLE.into()),
        };
        for entry in entries {
            let name = entry.map_err(|_| UNREADABLE)?.file_name();
            let text = name.to_string_lossy();
            let is_managed = text.starts_with("managed-config-") && text.ends_with(".json");
            if is_managed || text.ends_with(".config.toml") {
                out.push(home.join(&name));
            }
        }
    }
    Ok(out)
}

/// `settings` and what links among them and in their folders lead to, or why nobody can tell.
fn add_links(mut settings: Vec<PathBuf>) -> (Vec<PathBuf>, Option<String>) {
    let folders: Vec<PathBuf> = (settings.iter())
        .filter(|path| path.is_dir())
        .cloned()
        .collect();
    let real: Vec<PathBuf> = (settings.iter())
        .filter(|path| path.is_symlink())
        .filter_map(|path| path.canonicalize().ok())
        .collect();
    settings.extend(real);
    let unknown = match leads_to(&folders, &[]) {
        Ok(links) => {
            settings.extend(links);
            None
        }
        Err(reason) => Some(reason.to_owned()),
    };
    settings.sort();
    settings.dedup();
    (settings, unknown)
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
