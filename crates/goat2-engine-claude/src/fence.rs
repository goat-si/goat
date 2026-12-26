//! How Claude Code starts while a Vault fence is installed. Without one nothing here changes a start.
//!
//! It never runs behind the fence, because its sign-in is in the system's store. So it reads nothing that fenced agents write:
//! no settings, hooks, commands or MCP servers of the project (measured with 2.1.353,
//! docs/design/devlog/2026-12-23-vault-fence-follow-up.md).

use std::ffi::OsString;
use std::io;
use std::path::PathBuf;

use goat2_engine_api::vault_fence::{self, ProgramFence, active};
use tokio::process::Command;

use crate::launch::LaunchOptions;

/// The last one counts, so this goes after everything else.
const ONLY_THE_PERSONS: [&str; 2] = ["--setting-sources", "user"];
/// They bring in settings, programs or servers from elsewhere.
const REFUSED: &[&str] = &["setting-sources", "plugin-dir", "mcp-config", "agents"];
/// Nobody but the administrator can put settings of a project there.
const NO_PROJECT: &str = "/";

/// Whether a session or text generation has to leave out what the project says.
pub(crate) fn is_on() -> bool {
    active().is_some()
}

/// Leave out the settings of the project. Call it when nothing else is added to `args`.
pub(crate) fn finish_args(args: &mut Vec<OsString>) {
    if is_on() {
        args.extend(ONLY_THE_PERSONS.map(OsString::from));
    }
}

/// How the program of `options` starts. Refused when its launch arguments could bring the project back in.
pub(crate) async fn kind(options: &LaunchOptions) -> io::Result<ProgramFence> {
    if !is_on() {
        return Ok(ProgramFence::default());
    }
    let options = options.clone();
    let asked = tokio::task::spawn_blocking(move || kind_blocking(&options));
    asked.await.map_err(io::Error::other)?
}

/// [kind] with a fence, where it may read files.
fn kind_blocking(options: &LaunchOptions) -> io::Result<ProgramFence> {
    if let Some(word) = refused_word(&options.launch_args) {
        return Err(io::Error::other(format!(
            "while the Vault fence is on, GOAT does not start Claude with the launch argument {word}, because it could bring \
             in settings that agents can change"
        )));
    }
    let files = crate::engine::account_files::files_of(options).map_err(io::Error::other)?;
    if let Some(reason) = files.settings_unknown {
        return Err(io::Error::other(reason));
    }
    Ok(ProgramFence::Unfenced {
        account: options.account.clone(),
        arguments: Vec::new(),
        homes: files.paths,
        settings: files.settings,
    })
}

/// The first word that is refused. What follows a bare `--` is no option any more, not even GOAT's own.
fn refused_word(args: &[String]) -> Option<String> {
    args.iter().find_map(|word| {
        if word == "--" {
            return Some(word.clone());
        }
        let name = word.strip_prefix("--")?.split('=').next()?;
        REFUSED.contains(&name).then(|| format!("--{name}"))
    })
}

/// A check of the program itself, such as its version or sign-in. These know no option for the settings, so they run where there
/// is no project.
pub(crate) fn outside_projects(folder: &mut Option<PathBuf>) {
    if is_on() {
        *folder = Some(NO_PROJECT.into());
    }
}

/// `command`, set up except for its pipes and process group, as it may start now.
pub(crate) async fn open(options: &LaunchOptions, command: Command) -> io::Result<Command> {
    vault_fence::open_program(&kind(options).await?, command).await
}

/// The same for the sign-in in a terminal, which starts where files may be read.
#[cfg(unix)]
pub(crate) fn open_blocking(
    options: &LaunchOptions,
    mut command: std::process::Command,
) -> io::Result<std::process::Command> {
    if !is_on() {
        return Ok(command);
    }
    command.current_dir(NO_PROJECT);
    vault_fence::open_program_blocking(&kind_blocking(options)?, command)
}

#[cfg(all(test, unix))]
#[path = "fence_tests.rs"]
mod tests;
