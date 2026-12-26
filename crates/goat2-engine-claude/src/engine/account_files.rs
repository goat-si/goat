//! Which files Claude Code reads its settings from.

use std::path::{Path, PathBuf};

use goat2_engine_api::ProviderTarget;
use goat2_engine_api::vault_fence::{
    AccountFiles, NamedFiles, TOO_MANY_SCRIPTS, files_in_settings, leads_to,
};

use super::factory::instance_launch;
use crate::launch::{LaunchOptions, resolve_claude_config_dir_override, resolve_home_dir};
use crate::skills::DiscoveryOptions;

/// Folders of a home in which Claude Code keeps what it did, and names nothing that it runs.
const DATA: &[&str] = &[
    "debug",
    "file-history",
    "paste-cache",
    "projects",
    "session-env",
    "shell-snapshots",
    "statsig",
    "tasks",
    "telemetry",
    "todos",
];

/// What names commands in the settings of Claude Code and in its state file, which holds the person's servers.
const COMMANDS: &[&str] = &[
    "hooks",
    "mcpServers",
    "statusLine",
    "subagentStatusLine",
    "fileSuggestion",
    "apiKeyHelper",
    "awsAuthRefresh",
    "awsCredentialExport",
    "gcpAuthRefresh",
    "otelHeadersHelper",
];
/// Where a home has them.
const SETTINGS: &[&str] = &["settings.json", ".claude.json"];

const NO_HOME: &str = "there is no home folder to look for its settings in";
const NOT_FULL: &str = "its home folder is not a full path";
const RELATIVE: &str = "its launch arguments (launchArgs) name a settings file without its full path, and agents can change the \
     folder it is then looked for in";

/// GOAT gives Claude a home of its own, so `~/.claude` and `~/.claude.json` count only for an account that uses them.
///
/// Its sessions never run behind the fence. On macOS the sign-in is in the Keychain, and elsewhere no driver starts it there
/// yet.
///
/// Limits: the settings in the work folder, which are switched off when it starts, and what a script that settings name loads itself.
pub(super) fn account_files(
    options: &LaunchOptions,
    target: &ProviderTarget,
) -> Result<AccountFiles, String> {
    let (launch, _) = instance_launch(options, Some(target));
    files_of(&launch)
}

/// The same for the launch of one account.
pub(crate) fn files_of(launch: &LaunchOptions) -> Result<AccountFiles, String> {
    let home = resolve_home_dir(&launch.env);
    let mut paths = match resolve_claude_config_dir_override(&launch.env, None) {
        Some(home) => vec![home],
        None => {
            let home = home.as_ref().ok_or(NO_HOME)?;
            vec![home.join(".claude"), home.join(".claude.json")]
        }
    };
    if paths.iter().any(|home| !home.is_absolute()) {
        return Err(NOT_FULL.into());
    }
    paths.extend(named_by(&launch.launch_args, home.as_deref())?);
    // Settings of the administrator, who alone makes them when they are missing.
    let managed = DiscoveryOptions::new(PathBuf::new(), PathBuf::new()).managed_dir;
    paths.extend(managed.filter(|folder| folder.exists()));
    paths.extend(leads_to(&paths, DATA)?);
    let scripts = scripts_of(&paths, home.as_deref());
    Ok(AccountFiles {
        paths,
        settings: scripts.files,
        settings_unknown: scripts.is_cut.then(|| TOO_MANY_SCRIPTS.to_owned()),
        runs_fenced: false,
    })
}

/// The scripts that hooks, servers and helpers in `settings` run. Claude says itself when it cannot read one of those files.
fn scripts_of(settings: &[PathBuf], home: Option<&Path>) -> NamedFiles {
    let files = settings.iter().flat_map(|path| {
        let below = SETTINGS.iter().map(|name| path.join(name));
        std::iter::once(path.clone()).chain(below)
    });
    let read = files.filter(|path| path.is_file()).filter_map(|path| {
        serde_json::from_slice::<serde_json::Value>(&std::fs::read(path).ok()?).ok()
    });
    let read: Vec<_> = read.collect();
    let mut scripts = files_in_settings(&read, COMMANDS, home);
    // What lies in a home stays as it is with the home.
    (scripts.files).retain(|script| !settings.iter().any(|path| script.starts_with(path)));
    scripts
}

/// The files and folders with settings that launch arguments name. Settings written out in an argument need none.
fn named_by(args: &[String], home: Option<&Path>) -> Result<Vec<PathBuf>, &'static str> {
    let mut out = Vec::new();
    let mut flag = "";
    for word in args {
        let value = match word.strip_prefix("--") {
            Some(name) => {
                let (name, value) = (name.split_once('='))
                    .map_or((name, None), |(name, value)| (name, Some(value)));
                flag = name;
                value
            }
            None => Some(word.as_str()),
        };
        let is_file = matches!(flag, "settings" | "mcp-config" | "plugin-dir" | "agents");
        let value = value
            .map(str::trim)
            .filter(|value| is_file && !value.is_empty() && !value.starts_with('{'));
        let Some(value) = value else {
            continue;
        };
        // GOAT reads this file itself. Claude gets the others as they are written.
        let path = match (flag, value.strip_prefix("~/"), home) {
            ("settings", Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(value),
        };
        if !path.is_absolute() {
            return Err(RELATIVE);
        }
        out.push(path);
        // The others take more than one.
        if flag == "settings" {
            flag = "";
        }
    }
    Ok(out)
}

#[cfg(all(test, unix))]
#[path = "account_files_tests.rs"]
mod tests;
