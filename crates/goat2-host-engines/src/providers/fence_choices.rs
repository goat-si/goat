//! What the settings of the provider accounts lead to, for the Vault fence: programs, scripts and homes that an agent behind
//! it must not change, because GOAT starts something from them without it.
//!
//! [chosen] reads the saved settings alone. It needs no runtime, starts nothing and changes nothing, so a host asks it before
//! it starts its first program. What an account runs and reads comes from the functions that start it: [planned_target], the
//! settings of the ACP registry and [EngineFactory::account_files] of its driver.
//!
//! An account whose sessions run behind the fence writes to its homes, so those are not among the choices, and no other
//! account can run without the fence on the same ones.
//!
//! No value from `provider-secrets.json` leaves this module, except a path that a variable names. Reasons name settings.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use goat2_contracts::EngineDriver;
use goat2_engine_acp::agents::antigravity::RUNTIME_PROGRAM;
use goat2_engine_acp::registry::contracts::AcpRegistryDistribution;
use goat2_engine_acp::registry::local_presets::ACP_LOCAL_PRESETS;
use goat2_engine_acp::registry::package::package_manager_for;
use goat2_engine_acp::registry::settings::Source;
use goat2_engine_api::vault_fence::{
    AccountFiles, Choice, Chosen, FILES_UNKNOWN, ProgramRefusal, RefusedAccount, is_loader_variable,
};
use goat2_engine_api::{EngineFactory, ProviderTarget};
use goat2_engine_sdk::PiProfile;

use super::fence_arguments::{Named, of_command, of_node_options};
use super::install_recipes::RECIPES;
use super::launch::planned_target;
use super::saved::Secrets;
use super::{ACP_REGISTRY, FILE, HOMES, ProviderInstance, saved, settings, valid_instance_id};

/// A program that the environment of this host names for a driver, such as `GOAT2_CODEX_BIN`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostProgram {
    pub variable: &'static str,
    pub driver: &'static str,
    pub program: PathBuf,
}

/// Those of `named` that are set, and the one that the driver of Cursor reads itself.
pub fn host_programs<const N: usize>(
    named: [(&'static str, EngineDriver, Option<PathBuf>); N],
) -> Vec<HostProgram> {
    use crate::engine::sdk::{CURSOR_PROGRAM, cursor_program};
    let cursor = (CURSOR_PROGRAM, EngineDriver::Cursor, cursor_program());
    (named.into_iter().chain([cursor]))
        .filter_map(|(variable, driver, program)| {
            Some(HostProgram {
                variable,
                driver: driver.driver_kind(),
                program: program?,
            })
        })
        .collect()
}

/// Variables that make a program load other files, besides those of the system's loader and `NODE_OPTIONS`.
const LOADS_FILES: &[&str] = &[
    "BASH_ENV",
    "BUN_OPTIONS",
    "NODE_PATH",
    "PYTHONHOME",
    "PYTHONPATH",
    "PYTHONPYCACHEPREFIX",
    "PYTHONSTARTUP",
    "PYTHONUSERBASE",
    "ZDOTDIR",
];
/// Homes that their programs expand `~/` in. For `HOME` and `XDG_*` nobody does.
const EXPANDED: &[&str] = &[
    "MUSE_HOME",
    "OMO_CODING_AGENT_DIR",
    "OMO_CODING_AGENT_SESSION_DIR",
    "PI_CODING_AGENT_DIR",
    "SENPI_CODING_AGENT_DIR",
    "SENPI_CODING_AGENT_SESSION_DIR",
];

const HOME_UNKNOWN: &str =
    "one of its settings starts with ~/, and this computer names no home folder";

/// What the accounts in `data_dir` lead to.
pub fn chosen(data_dir: &Path, host_programs: &[HostProgram]) -> Chosen {
    let mut chosen = Chosen {
        names: program_names(),
        ..Chosen::default()
    };
    for HostProgram {
        variable, program, ..
    } in host_programs
    {
        if can_be_looked_up(program) {
            chosen.programs.push(Choice {
                path: program.clone(),
                source: format!("the variable {variable} that GOAT was started with"),
                account: None,
            });
        }
    }
    let mut saved = match saved::read(data_dir) {
        Ok(saved) => saved,
        Err(reason) => {
            chosen.refused.push(RefusedAccount {
                account: None,
                refusal: ProgramRefusal::Unusable {
                    program: data_dir.join(FILE),
                    reason: reason.to_owned(),
                },
            });
            return chosen;
        }
    };
    saved::add_default_slots(&mut saved.instances, built_in_drivers());
    for account in accounts(data_dir, host_programs, &saved.instances, &saved.secrets) {
        account.add_to(&mut chosen);
    }
    chosen
}

fn accounts(
    data_dir: &Path,
    host_programs: &[HostProgram],
    instances: &[ProviderInstance],
    secrets: &Result<Secrets, &'static str>,
) -> Vec<Account> {
    let values = |instance: &ProviderInstance| match secrets {
        Ok(secrets) => Ok(secrets.get(&instance.instance_id)),
        Err(reason) => Err(*reason),
    };
    let mut accounts: Vec<Account> = (instances.iter())
        // No start uses another id.
        .filter(|instance| valid_instance_id(&instance.instance_id))
        .map(|instance| Account::read(data_dir, host_programs, instance, values(instance)))
        .collect();
    refuse_shared_homes(&mut accounts);
    accounts
}

/// What each of `instances` leads to, by its id. The variables that this host was started with are not looked at, because no
/// change of a setting touches them. For comparing two states of the settings at one moment.
pub(super) fn by_account(
    data_dir: &Path,
    instances: &[ProviderInstance],
    secrets: Secrets,
) -> BTreeMap<String, Chosen> {
    let accounts = accounts(data_dir, &[], instances, &Ok(secrets));
    let each = accounts.into_iter().map(|account| {
        let (id, mut chosen) = (account.id.clone(), Chosen::default());
        account.add_to(&mut chosen);
        (id, chosen)
    });
    each.collect()
}

/// Of all accounts together. See [goat2_sandbox::MAX_VAULT_FENCE_PATHS].
const MOST_SETTINGS: usize = 300;
const TOO_MANY_SETTINGS: &str =
    "its home folder and those of the other accounts hold too many files with settings";

/// The drivers this host is built with, which all have a default account.
fn built_in_drivers() -> [&'static str; 12] {
    [
        EngineDriver::Codex,
        EngineDriver::ClaudeAgent,
        EngineDriver::Grok,
        EngineDriver::Fx,
        EngineDriver::Aside,
        EngineDriver::Antigravity,
        EngineDriver::Opencode,
        EngineDriver::Cursor,
        EngineDriver::Muse,
        EngineDriver::Pi,
        EngineDriver::Omo,
        EngineDriver::Mhc,
    ]
    .map(|driver| driver.driver_kind())
}

/// Every name under which GOAT looks for a provider's program or for what installs one.
fn program_names() -> Vec<String> {
    let recipes = RECIPES.iter();
    let packages = [AcpRegistryDistribution::Npx, AcpRegistryDistribution::Uvx];
    let mut names: Vec<&str> = recipes
        .flat_map(|recipe| std::iter::once(recipe.binary).chain(recipe.aliases.iter().copied()))
        .chain([
            RUNTIME_PROGRAM,
            PiProfile::Mhc.binary(),
            "aside",
            "aside-acp",
            "ego",
            "ocx",
        ])
        .chain(ACP_LOCAL_PRESETS.iter().map(|preset| preset.command))
        .chain(packages.map(AcpRegistryDistribution::as_str))
        .chain(packages.into_iter().filter_map(package_manager_for))
        .collect();
    names.sort_unstable();
    names.dedup();
    names.into_iter().map(str::to_owned).collect()
}

/// What the driver of `target` says about the files it reads. A host has the same drivers later. These need no disk, and the
/// ones that are missing here say nothing in either case.
fn files_of(
    data_dir: &Path,
    driver: &str,
    target: &ProviderTarget,
) -> Result<AccountFiles, String> {
    use crate::engine::{claude, codex};
    if driver == EngineDriver::Codex.driver_kind() {
        codex::codex_factory(data_dir, None).account_files(target)
    } else if driver == EngineDriver::ClaudeAgent.driver_kind() {
        claude::claude_factory(data_dir, None).account_files(target)
    } else if driver == EngineDriver::Opencode.driver_kind() {
        goat2_engine_opencode::OpencodeFactory::new().account_files(target)
    } else {
        Err(FILES_UNKNOWN.into())
    }
}

/// What one account leads to.
struct Account {
    id: String,
    /// For a person.
    name: String,
    /// Each with the setting it comes from, in words that “of the account” can follow.
    programs: Vec<(PathBuf, String)>,
    arguments: Vec<(PathBuf, String)>,
    homes: Vec<(PathBuf, String)>,
    /// Settings in those of [Self::fenced_homes], and scripts that settings name.
    settings: Vec<PathBuf>,
    /// The homes that it writes to behind the fence. Empty when it does not run there.
    fenced_homes: Vec<PathBuf>,
    /// Its driver knows its files and says that it cannot run behind the fence.
    needs_system_store: bool,
    refused: Vec<String>,
}

impl Account {
    /// `values` are those of its variables, or why there are none.
    fn read(
        data_dir: &Path,
        host_programs: &[HostProgram],
        instance: &ProviderInstance,
        values: Result<Option<&BTreeMap<String, String>>, &'static str>,
    ) -> Self {
        let mut account = Self {
            id: instance.instance_id.clone(),
            name: name_of(instance),
            programs: Vec::new(),
            arguments: Vec::new(),
            homes: Vec::new(),
            settings: Vec::new(),
            fenced_homes: Vec::new(),
            needs_system_store: false,
            refused: Vec::new(),
        };
        if let Err(reason) = values
            && !instance.environment.is_empty()
        {
            account.refuse(format!(
                "GOAT does not know its environment variables, as {reason}"
            ));
        }
        account.add_programs(host_programs, instance);
        let homes = data_dir.join(HOMES);
        // Its errors are for another place, and the only one that is left here is a missing home folder.
        let Ok(target) = planned_target(&homes, instance, values.ok().flatten()) else {
            account.refuse(HOME_UNKNOWN);
            return account;
        };
        account.add_environment(&target);
        let named = [
            (&target.shared_home, "the home folder (homePath)"),
            (&target.home, "the private home folder"),
        ];
        let named = named.map(|(home, words)| (home.clone(), words));
        for (home, words) in named.iter().cloned() {
            account
                .homes
                .extend(home.map(|home| (home, words.to_owned())));
        }
        match files_of(data_dir, &instance.driver, &target) {
            Ok(files) if files.runs_fenced => {
                account.homes.clear();
                account.fenced_homes = files.paths;
                account.settings = files.settings;
            }
            Ok(files) => {
                account.needs_system_store = instance.driver == EngineDriver::Codex.driver_kind();
                account.settings = files.settings;
                account.refused.extend(files.settings_unknown);
                let is_new =
                    |path: &PathBuf| named.iter().all(|(home, _)| home.as_ref() != Some(path));
                let read = files.paths.into_iter().filter(is_new);
                account
                    .homes
                    .extend(read.map(|path| (path, "the settings folder or file".to_owned())));
            }
            Err(reason) => account.refuse(reason),
        }
        account
    }

    fn refuse(&mut self, reason: impl Into<String>) {
        self.refused.push(reason.into());
    }

    fn add_programs(&mut self, host_programs: &[HostProgram], instance: &ProviderInstance) {
        let value = |key: &str| instance.config.get(key).map(String::as_str);
        for (key, words) in [
            (settings::BINARY_PATH, "the program path"),
            (
                settings::GROK_LEGACY_BINARY_PATH,
                "the program for the older Grok subscription",
            ),
        ] {
            if let Some(value) = value(key) {
                self.add_program(settings::expand_home(value), words, key);
            }
        }
        let host_program = host_programs
            .iter()
            .find(|host| host.driver == instance.driver);
        if let Some(host) = host_program.filter(|host| !can_be_looked_up(&host.program))
            && value(settings::BINARY_PATH).is_none()
        {
            self.refuse(format!(
                "the variable {} that GOAT was started with names its program without the full path",
                host.variable
            ));
        }
        if instance.driver != ACP_REGISTRY {
            return;
        }
        let agent = crate::engine::acp::registry_agent_settings_from_config(
            instance.acp_agent_id.as_deref(),
            &instance.config,
        );
        if value(settings::COMMAND_PATH).is_some_and(|value| !value.trim().is_empty()) {
            // It is expanded there already, unless that is not possible.
            let command = Some(agent.command_path.as_str()).filter(|path| !path.starts_with('~'));
            self.add_program(
                command.map(PathBuf::from),
                "the command",
                settings::COMMAND_PATH,
            );
        }
        if agent.source == Source::Local {
            let words = format!("the command arguments ({})", settings::COMMAND_ARGS);
            self.add_named(of_command(&agent.command_path, &agent.command_args), &words);
        }
    }

    /// `program` is None when `~/` in it cannot be expanded.
    fn add_program(&mut self, program: Option<PathBuf>, words: &str, key: &str) {
        match program {
            Some(program) if can_be_looked_up(&program) => {
                self.programs.push((program, format!("{words} ({key})")));
            }
            Some(_) => self.refuse(format!("{words} ({key}) is not a full path")),
            None => self.refuse(HOME_UNKNOWN),
        }
    }

    fn add_named(&mut self, named: Result<Named, &'static str>, words: &str) {
        match named {
            Ok(named) => {
                let with_words = |path: PathBuf| (path, words.to_owned());
                self.arguments
                    .extend(named.files.into_iter().map(with_words));
                self.homes.extend(named.folders.into_iter().map(with_words));
            }
            Err(reason) => self.refuse(format!("{words} {reason}")),
        }
    }

    fn add_environment(&mut self, target: &ProviderTarget) {
        let Some(launch) = &target.launch else {
            return;
        };
        for (name, value) in &launch.env {
            let words = format!("the environment variable {name}");
            if value.is_empty() {
                continue;
            }
            if name == "NODE_OPTIONS" {
                self.add_named(of_node_options(value), &format!("the options in {words}"));
            } else if is_loader_variable(OsStr::new(name)) || LOADS_FILES.contains(&name.as_str()) {
                self.refuse(format!(
                    "{words} makes its programs load other files, which GOAT cannot protect"
                ));
            } else {
                for home in homes_in(name, value) {
                    let path = if EXPANDED.contains(&name.as_str()) {
                        settings::expand_home(home)
                    } else {
                        Some(PathBuf::from(home))
                    };
                    match path {
                        Some(path) if path.is_absolute() => self.homes.push((path, words.clone())),
                        Some(_) => self.refuse(format!("{words} does not name a full path")),
                        None => self.refuse(HOME_UNKNOWN),
                    }
                }
            }
        }
    }

    fn add_to(self, chosen: &mut Chosen) {
        let Self {
            id,
            name,
            programs,
            arguments,
            homes,
            settings,
            mut refused,
            ..
        } = self;
        let choices = |list: Vec<(PathBuf, String)>| {
            let choice = |(path, words)| Choice {
                path,
                source: format!("{words} of the account {name}"),
                account: Some(id.clone()),
            };
            list.into_iter().map(choice).collect::<Vec<_>>()
        };
        chosen.programs.extend(choices(programs));
        chosen.arguments.extend(choices(arguments));
        chosen.homes.extend(choices(homes));
        let words = "the settings in the home folder, or a script that they name,".to_owned();
        let settings: Vec<_> = settings
            .into_iter()
            .filter(|path| !chosen.settings.iter().any(|known| known.path == *path))
            .map(|path| (path, words.clone()))
            .collect();
        if chosen.settings.len() + settings.len() <= MOST_SETTINGS {
            chosen.settings.extend(choices(settings));
        } else {
            // A policy can name only so many, and what agents make in a home must not keep others from starting.
            refused.push(TOO_MANY_SETTINGS.to_owned());
        }
        chosen
            .refused
            .extend(refused.into_iter().map(|reason| RefusedAccount {
                account: Some(id.clone()),
                refusal: ProgramRefusal::Account {
                    account: name.clone(),
                    reason,
                },
            }));
    }
}

/// The folders that a variable of an account names as a home.
fn homes_in<'a>(name: &str, value: &'a str) -> Vec<&'a str> {
    let of_xdg = name.strip_prefix("XDG_");
    if of_xdg.is_some_and(|rest| rest.ends_with("_DIRS")) {
        value
            .split(':')
            .filter(|folder| !folder.is_empty())
            .collect()
    } else if of_xdg.is_some_and(|rest| rest.ends_with("_HOME") || rest.ends_with("_DIR"))
        || name == "HOME"
        || EXPANDED.contains(&name)
    {
        vec![value]
    } else {
        Vec::new()
    }
}

/// An account that runs without the fence needs its homes unchanged, and one that runs behind it has to write to them. When
/// two want the same one, the first of them is refused, because the other works as it should.
fn refuse_shared_homes(accounts: &mut [Account]) {
    let fenced: Vec<(String, Vec<PathBuf>)> = (accounts.iter())
        .map(|account| {
            let homes = account.fenced_homes.iter().map(|home| real(home));
            (account.name.clone(), homes.collect())
        })
        .collect();
    for account in accounts {
        let shared = account.homes.iter().find_map(|(home, words)| {
            let home = real(home);
            let overlaps = |other: &PathBuf| home.starts_with(other) || other.starts_with(&home);
            let (other, _) = fenced
                .iter()
                .find(|(_, homes)| homes.iter().any(overlaps))?;
            Some((other.clone(), words.clone()))
        });
        let Some((other, words)) = shared else {
            continue;
        };
        account.refuse(if account.needs_system_store {
            format!(
                "its sign-in is in the Keychain or another store of the system, which the fence closes, and the account \
                 {other}, which runs behind the fence, writes to the same home folder"
            )
        } else {
            format!("the account {other}, which runs behind the Vault fence, writes to {words}")
        });
        account.homes.clear();
    }
}

/// The real path, also when its end does not exist yet.
fn real(path: &Path) -> PathBuf {
    let found = path.ancestors().find_map(|above| {
        let real = std::fs::canonicalize(above).ok()?;
        Some(real.join(path.strip_prefix(above).ok()?))
    });
    found.unwrap_or_else(|| path.to_path_buf())
}

/// A full path, or a bare name for `PATH`. Anything else would start from the work folder.
fn can_be_looked_up(program: &Path) -> bool {
    program.is_absolute() || program.file_name() == Some(program.as_os_str())
}

/// The account as the settings show it, with its provider.
fn name_of(instance: &ProviderInstance) -> String {
    let recipe = RECIPES
        .iter()
        .find(|recipe| recipe.driver == instance.driver);
    let agent = instance.acp_agent_id.as_deref().filter(|id| !id.is_empty());
    let provider = recipe.map_or(agent.unwrap_or(&instance.driver), |recipe| {
        recipe.display_name
    });
    let own = (instance.display_name.as_deref().map(str::trim))
        .filter(|name| !name.is_empty())
        .or_else(|| (instance.instance_id != instance.driver).then_some(&*instance.instance_id));
    match own {
        Some(own) => format!("{own} ({provider})"),
        None => provider.to_owned(),
    }
}

#[cfg(all(test, unix))]
#[path = "fence_choices_tests.rs"]
mod tests;
