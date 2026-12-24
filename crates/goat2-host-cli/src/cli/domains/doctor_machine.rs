//! The doctor's machine checks: what installing and updating provider CLIs needs here.

use std::ffi::OsString;
use std::io::BufRead as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use goat2_host_diagnostics::doctor::{Area, Check, Status, data_dir::shell_word};

use super::shown;
use crate::providers::cli_scan::{self, Cli};

const ANSWER_WITHIN: Duration = Duration::from_secs(10);
/// What the npm-installed CLIs need.
const MIN_NODE: u64 = 18;

fn check(id: &str, status: Status, summary: String) -> Check {
    Check::new(Area::Machine, format!("machine.{id}"), status, summary)
}

pub(super) fn checks(found: &[Cli]) -> Vec<Check> {
    let mut checks = node_and_npm(found);
    if cfg!(not(windows)) {
        checks.extend(missing_tools(&|name| on_path(name).is_some()));
    }
    checks.extend(temporary_folder(&std::env::temp_dir()));
    #[cfg(unix)]
    checks.extend(goat2_engine_api::home::home_dir().and_then(|home| install_locks(&home)));
    let names: Vec<&str> =
        goat2_engine_api::process::app_image_env_edits(|name| std::env::var_os(name))
            .into_iter()
            .map(|(name, _)| name)
            .collect();
    checks.extend(app_image(&names));
    #[cfg(windows)]
    checks.extend(windows());
    checks
}

/// The PATH GOAT's installers run with: this terminal's, then the folders node and npm are usually in.
fn installer_path() -> Option<OsString> {
    let home = goat2_engine_api::home::home_dir();
    let dirs = goat2_engine_api::cli_dirs::on_this_machine(home.as_deref());
    goat2_engine_api::cli_dirs::appended(std::env::var_os("PATH").as_deref(), &dirs)
}

/// The first program called `name` an installer would start.
pub(super) fn on_path(name: &str) -> Option<PathBuf> {
    let path = installer_path()?;
    let names: &[&str] = if cfg!(windows) {
        &[".exe", ".cmd"]
    } else {
        &[""]
    };
    goat2_engine_api::path_env::executable_folders(&path)
        .flat_map(|dir| {
            names
                .iter()
                .map(move |ext| dir.join(format!("{name}{ext}")))
        })
        .find(|file| file.is_file())
}

/// The first line `program` prints, None when it fails or takes too long. npm writes a log file for every run and
/// looks for its own updates unless told not to.
fn answer(program: &Path, args: &[&str]) -> Option<String> {
    timed_answer(program, args, None).map(|(said, _)| said)
}

/// Where a program starts that must not reach a project.
pub(super) struct Away<'a> {
    pub(super) dir: &'a Path,
    /// Left out of its PATH, with every folder in it. A link the person made elsewhere to a program in it still counts.
    pub(super) untrusted: Option<&'a Path>,
}

impl Away<'_> {
    pub(super) fn path(&self, path: &std::ffi::OsStr) -> Option<OsString> {
        let mut dirs: Vec<_> = goat2_engine_api::path_env::executable_folders(path).collect();
        dirs.retain(|dir| {
            let real = dir.canonicalize();
            real.is_ok_and(|real| self.untrusted.is_none_or(|not| !real.starts_with(not)))
        });
        std::env::join_paths(dirs).ok()
    }
}

/// [answer] of a program, and the least time it can have run.
pub(super) fn timed_answer(
    program: &Path,
    args: &[&str],
    away: Option<Away<'_>>,
) -> Option<(String, Duration)> {
    let began = Instant::now();
    let mut cmd = std::process::Command::new(program);
    if let Some(away) = &away {
        cmd.current_dir(away.dir);
    }
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    // As for an installer: Windows PowerShell cannot load its own cmdlets with PowerShell 7's module path.
    #[cfg(windows)]
    cmd.env_remove("PSModulePath");
    if let Some(path) = installer_path() {
        match &away {
            Some(away) => cmd.env("PATH", away.path(&path)?),
            None => cmd.env("PATH", path),
        };
    }
    cmd.args(args)
        .env("npm_config_logs_max", "0")
        .env("npm_config_update_notifier", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .no_console_window();
    let mut child = spawn_locked(|| cmd.spawn()).ok()?;
    // Read beside the wait: something the program left running may keep its output open after it ended.
    let mut lines = std::io::BufReader::new(child.stdout.take()?).lines();
    let (said, first) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let is_text = |line: &String| !line.trim().is_empty();
        if let Some(line) = lines.by_ref().map_while(Result::ok).find(is_text) {
            let _ = said.send(line.trim().to_owned());
        }
        lines.map_while(Result::ok).for_each(drop);
    });
    let until = Instant::now() + ANSWER_WITHIN;
    let mut pause = Duration::from_millis(1);
    let mut ran = Duration::ZERO;
    loop {
        let asked = Instant::now();
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(None) if asked < until => {
                ran = asked - began;
                std::thread::sleep(pause);
                pause = (pause * 2).min(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let left = until.saturating_duration_since(Instant::now());
    Some((first.recv_timeout(left).ok()?, ran))
}

fn node_and_npm(found: &[Cli]) -> Vec<Check> {
    let node = on_path("node").and_then(|node| answer(&node, &["--version"]));
    let npm = on_path("npm").and_then(|npm| {
        let version = answer(&npm, &["--version"])?;
        Some((version, answer(&npm, &["prefix", "-g"])))
    });
    let names: Vec<&str> = found
        .iter()
        .filter(|cli| cli.npm_package.is_some())
        .map(|cli| cli.display_name)
        .collect();
    let version = npm.as_ref().map(|(version, _)| version.as_str());
    let mut checks = vec![node_check(node.as_deref(), version, &names.join(", "))];
    if let Some(prefix) = npm.and_then(|(_, prefix)| prefix) {
        checks.extend(npm_prefix(Path::new(&prefix)));
    }
    checks
}

/// `names`: the providers npm installs here.
fn node_check(node: Option<&str>, npm: Option<&str>, names: &str) -> Check {
    let fix = "Install Node.js 18 or newer from nodejs.org, or with your version manager.";
    let major = node.and_then(|v| {
        v.trim_start_matches('v')
            .split('.')
            .next()?
            .parse::<u64>()
            .ok()
    });
    match (node, npm) {
        (Some(node), Some(npm)) if major.is_none_or(|major| major >= MIN_NODE) => check(
            "node",
            Status::Ok,
            format!("Node.js {node} with npm {npm}."),
        ),
        (Some(node), Some(_)) => check(
            "node",
            Status::Warn,
            format!("Node.js {node} is too old for {names}."),
        )
        .fix(fix),
        (Some(_), None) => check(
            "node",
            Status::Warn,
            format!("npm is missing or does not start. GOAT installs {names} with it."),
        )
        .fix("Install npm, which comes with Node.js from nodejs.org."),
        (None, _) => check(
            "node",
            Status::Warn,
            format!("Node.js is missing or does not start. {names} need it."),
        )
        .fix(fix),
    }
}

fn npm_prefix(prefix: &Path) -> Vec<Check> {
    let mut checks = Vec::new();
    #[cfg(unix)]
    if let Some(folder) = cli_scan::unwritable_npm_folders(prefix).first() {
        checks.push(
            check(
                "npmPrefix",
                Status::Warn,
                format!(
                    "npm installs into {}, and your account cannot change {}. GOAT installs into ~/.local instead, but it cannot update a CLI that is there already.",
                    shown(prefix),
                    shown(folder)
                ),
            )
            .fix("Give npm a folder of your own: npm config set prefix ~/.local. Then install the CLIs again."),
        );
    }
    let leftovers = cli_scan::npm_leftovers(prefix);
    if let Some(first) = leftovers.first() {
        checks.push(
            check(
                "npmLeftovers",
                Status::Warn,
                format!(
                    "An npm install that was stopped left {}. npm cannot update that CLI until it is gone.",
                    shown(first)
                ),
            )
            .fix(format!(
                "Update the CLI in Settings > Providers, which clears it, or delete {}.",
                shell_word(&shown(first))
            )),
        );
    }
    checks
}

/// What the vendors' install scripts run with.
fn missing_tools(is_there: &dyn Fn(&str) -> bool) -> Option<Check> {
    let missing: Vec<&str> = ["curl", "bash"]
        .into_iter()
        .filter(|name| !is_there(name))
        .collect();
    (!missing.is_empty()).then(|| {
        let names = missing.join(" and ");
        check(
            "installTools",
            Status::Warn,
            format!("{names} missing. The vendors' own installers (Claude Code, Cursor, OpenCode and others) need it."),
        )
        .fix(format!("Install {names} with your system's package manager."))
    })
}

#[cfg(unix)]
fn install_locks(home: &Path) -> Option<Check> {
    let folder = shown(&cli_scan::unwritable_lock_folder(home)?);
    Some(
        check(
            "installLocks",
            Status::Warn,
            format!(
                "Your account cannot write to {folder}. GOAT keeps two npm installs apart with a file there, and installs nothing with npm without it."
            ),
        )
        .fix(format!(
            "sudo chown -R \"$(id -un)\" {}",
            shell_word(&folder)
        )),
    )
}

fn temporary_folder(dir: &Path) -> Option<Check> {
    (!dir.is_dir()).then(|| {
        check(
            "temporaryFolder",
            Status::Fail,
            format!(
                "The temporary folder {} does not exist, so no installer can start.",
                shown(dir)
            ),
        )
        .fix(if cfg!(windows) {
            "Create it, or correct TEMP in your environment variables."
        } else {
            "Create it, or correct TMPDIR in your shell profile."
        })
    })
}

/// `names`: variables of this terminal that point into an AppImage.
fn app_image(names: &[&str]) -> Option<Check> {
    (!names.is_empty()).then(|| {
        check(
            "appImage",
            Status::Warn,
            format!(
                "This terminal has folders of an AppImage in {}. Programs started here may load its libraries and crash.",
                names.join(", ")
            ),
        )
        .fix("Open a new terminal from your desktop. GOAT leaves these out for what it starts itself.")
    })
}

#[cfg(windows)]
fn windows() -> Vec<Check> {
    let mut checks = Vec::new();
    let script = "(Get-ExecutionPolicy -Scope MachinePolicy).ToString() + ' ' + (Get-ExecutionPolicy -Scope UserPolicy).ToString()";
    let args = [
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        script,
    ];
    let said = answer(Path::new("powershell.exe"), &args);
    checks.push(powershell_policy(said.as_deref()));
    let newer = goat2_engine_api::windows_path::missing_here();
    checks.extend(stale_path(&newer));
    checks
}

/// `said`: the policies an administrator set for the machine and the account.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "Windows only, tested on every OS")
)]
fn powershell_policy(said: Option<&str>) -> Check {
    let blocked = |policy: &str| ["Restricted", "AllSigned"].contains(&policy);
    match said {
        None => check(
            "powershell",
            Status::Warn,
            "Windows PowerShell does not start, or took too long to answer. GOAT runs every provider's installer with it.".to_owned(),
        )
        .fix("Run powershell.exe in a terminal to see why."),
        Some(said) if said.split_whitespace().any(blocked) => check(
            "powershell",
            Status::Warn,
            "This PC's policy does not let PowerShell run scripts, so GOAT cannot install or update providers.".to_owned(),
        )
        .fix("Ask your administrator to allow scripts, or install the CLIs in a terminal the way your organization allows."),
        Some(_) => check(
            "powershell",
            Status::Ok,
            "PowerShell may run installers.".to_owned(),
        ),
    }
}

/// `newer`: folders of the registry's PATH this terminal does not have.
#[cfg_attr(
    not(windows),
    allow(dead_code, reason = "Windows only, tested on every OS")
)]
fn stale_path(newer: &[String]) -> Option<Check> {
    let first = shown(Path::new(newer.first()?));
    Some(
        check(
            "path",
            Status::Warn,
            format!("This terminal's PATH is older than the PC's: {first} is not on it."),
        )
        .fix("Open a new terminal. GOAT takes the new PATH over by itself when it installs a provider."),
    )
}

#[cfg(test)]
#[path = "doctor_machine_tests.rs"]
mod tests;
