//! In-app install, update and repair of a provider CLI with its vendor's official installer, for the
//! drivers whose engine does not install itself (every production driver as of 2026-12-07:
//! `EngineFactory::install_start` is unsupported). The host runs the recipe as this user (user
//! scope, never `sudo`), with its own login-shell PATH, and reports `ProviderInstallState`
//! phases; Settings > Providers shows them on this machine or, through
//! `ui_remote_panels.provider_flows/1`, on the machine a person picked in another window.
//!
//! GOAT 1 ran the same job for remote machines (provider host sync,
//! `apps/server/src/provider/ProviderHostSyncRecipes.ts:66-140` at 916b5ccc1b2): npm packages
//! `@openai/codex`, `@xai-official/grok`, `omo-ai`, Pi's package, and Cursor's release layout.
//! GOAT 2 follows it for the npm-distributed CLIs. For Claude Code, Cursor and OpenCode it runs the
//! vendor's documented installer (owner 2026-12-07: "use each provider's official installer
//! path"): Claude's native installer (`claude.ai/install.sh`, the vendor's recommended method),
//! Cursor's `cursor.com/install`, OpenCode's `opencode.ai/install`. None needs Node.js.
//!
//! A missing prerequisite (no npm for an npm-distributed CLI, no curl) fails with a sentence naming
//! it. The installer's raw output never leaves this process (GOAT 1 `describeInstallFailure`,
//! ProviderHostSyncRecipes.ts:160-170): the state carries a summary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{ProviderInstallPhase, ProviderInstallState};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch};

/// GOAT 1's installer bound (ProviderHostSyncRecipes.ts:161, "within 10 minutes").
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
/// The tail of the installer's output kept in memory to classify a failure (never sent).
const OUTPUT_TAIL: usize = 16 * 1024;

/// How a recipe installs its CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Method {
    /// `npm install -g <package>@latest`: into npm's own global prefix when this user can write
    /// it, else into `~/.local` (bin in `~/.local/bin`, which the host's PATH includes).
    Npm {
        package: &'static str,
        extra_args: &'static [&'static str],
    },
    /// The vendor's documented installer script, fetched over HTTPS with curl and run by `bash`
    /// as this user.
    VendorScript { url: &'static str },
}

/// One driver's install recipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipe {
    pub driver: &'static str,
    pub display_name: &'static str,
    /// The program the install provides (also what the probe looks for).
    pub binary: &'static str,
    /// Other names the same CLI installs under.
    pub aliases: &'static [&'static str],
    pub method: Method,
    /// A folder (under the home folder) the vendor installer puts the binary in, linked into
    /// `~/.local/bin` when it is not already there, so the host finds it without a restart.
    pub vendor_bin_dir: Option<&'static str>,
}

const RECIPES: &[Recipe] = &[
    Recipe {
        driver: "codex",
        display_name: "Codex",
        binary: "codex",
        aliases: &[],
        method: Method::Npm {
            package: "@openai/codex",
            extra_args: &[],
        },
        vendor_bin_dir: None,
    },
    Recipe {
        driver: "claudeAgent",
        display_name: "Claude Code",
        binary: "claude",
        aliases: &[],
        method: Method::VendorScript {
            url: "https://claude.ai/install.sh",
        },
        vendor_bin_dir: None,
    },
    Recipe {
        driver: "cursor",
        display_name: "Cursor",
        // Cursor's installer links `agent`; older installs have only `cursor-agent` (v1 :81-83).
        binary: "agent",
        aliases: &["cursor-agent"],
        method: Method::VendorScript {
            url: "https://cursor.com/install",
        },
        vendor_bin_dir: None,
    },
    Recipe {
        driver: "opencode",
        display_name: "OpenCode",
        binary: "opencode",
        aliases: &[],
        method: Method::VendorScript {
            url: "https://opencode.ai/install",
        },
        vendor_bin_dir: Some(".opencode/bin"),
    },
    Recipe {
        driver: "grok",
        display_name: "Grok",
        binary: "grok",
        aliases: &[],
        method: Method::Npm {
            package: "@xai-official/grok",
            extra_args: &[],
        },
        vendor_bin_dir: None,
    },
    Recipe {
        driver: "pi",
        display_name: "Pi",
        binary: "pi",
        aliases: &[],
        // The package GOAT 2's fleet updater updates (goat2-host-service runtime_install.rs).
        method: Method::Npm {
            package: "@mariozechner/pi-coding-agent",
            extra_args: &[],
        },
        vendor_bin_dir: None,
    },
    Recipe {
        driver: "omo",
        display_name: "OmO",
        binary: "omo",
        aliases: &[],
        method: Method::Npm {
            package: "omo-ai",
            extra_args: &[],
        },
        vendor_bin_dir: None,
    },
];

/// The recipe for `driver` on this machine: macOS and Linux only (the vendor installers above are
/// POSIX shell scripts; a Windows install is set up by hand there for now).
pub fn recipe_for(driver: &str) -> Option<&'static Recipe> {
    if !cfg!(unix) {
        return None;
    }
    RECIPES.iter().find(|r| r.driver == driver)
}

/// Single-quote `value` for POSIX sh.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The POSIX sh script that installs `recipe`. Fixed text: nothing a person or a peer sends is
/// part of it. Exit codes: 0 done, 90 a missing prerequisite (its name on the last line).
pub fn script(recipe: &Recipe) -> String {
    let mut out =
        String::from("set -eu\nmissing() { printf 'GOAT2_MISSING\\t%s\\n' \"$1\"; exit 90; }\n");
    match &recipe.method {
        Method::Npm {
            package,
            extra_args,
        } => {
            let extra: String = extra_args
                .iter()
                .map(|a| format!(" {}", sh_quote(a)))
                .collect();
            let pkg = sh_quote(&format!("{package}@latest"));
            out.push_str("command -v npm >/dev/null 2>&1 || missing npm\n");
            out.push_str("prefix=$(npm prefix -g 2>/dev/null || true)\n");
            // npm's own global prefix when this user can write it (nvm, fnm, Homebrew); else
            // ~/.local, never sudo.
            out.push_str(&format!(
                "if [ -n \"$prefix\" ] && [ -w \"$prefix\" ] && {{ [ ! -e \"$prefix/lib\" ] || [ -w \"$prefix/lib\" ]; }}; then\n  npm install -g {pkg}{extra}\nelse\n  mkdir -p \"$HOME/.local/bin\"\n  npm install -g --prefix \"$HOME/.local\" {pkg}{extra}\nfi\n"
            ));
        }
        Method::VendorScript { url } => {
            out.push_str("command -v curl >/dev/null 2>&1 || missing curl\n");
            out.push_str("command -v bash >/dev/null 2>&1 || missing bash\n");
            // Downloaded whole to a private file first, run only when curl succeeded: a failed
            // or cut-off download never runs (a pipe would report bash's status, review R1 P1).
            // `$1` is a private folder the host made for this install and removes when it ends,
            // also after a cancel or a timeout (review R2 P2).
            out.push_str("tmp=\"${1:?}/installer.sh\"\n");
            out.push_str(&format!(
                "curl -fsSL --proto '=https' --tlsv1.2 -o \"$tmp\" {}\n",
                sh_quote(url)
            ));
            out.push_str("bash \"$tmp\"\n");
        }
    }
    if let Some(dir) = recipe.vendor_bin_dir {
        let bin = sh_quote(recipe.binary);
        out.push_str(&format!(
            "if [ -x \"$HOME/{dir}/\"{bin} ] && [ ! -e \"$HOME/.local/bin/\"{bin} ]; then mkdir -p \"$HOME/.local/bin\" && ln -s \"$HOME/{dir}/\"{bin} \"$HOME/.local/bin/\"{bin}; fi\n"
        ));
    }
    out
}

/// What a person reads when an install fails, from its exit and its (private) output.
pub fn describe_failure(recipe: &Recipe, exit: Option<i32>, output: &str) -> String {
    let name = recipe.display_name;
    if exit.is_none() {
        return format!("Installing {name} did not finish within 10 minutes.");
    }
    if exit == Some(90) {
        let missing = output
            .lines()
            .rev()
            .find_map(|l| l.strip_prefix("GOAT2_MISSING\t"))
            .unwrap_or("");
        return match missing {
            "npm" => format!(
                "{name} installs with npm, and Node.js with npm is not installed on this machine. Install Node.js 18 or newer, then Install again."
            ),
            "curl" => format!(
                "{name}'s installer downloads with curl, which is not installed on this machine. Install curl, then Install again."
            ),
            "bash" => format!(
                "{name}'s installer needs bash, which is not installed on this machine. Install bash, then Install again."
            ),
            _ => format!("Installing {name} needs a tool this machine does not have."),
        };
    }
    let lower = output.to_ascii_lowercase();
    if lower.contains("eacces") || lower.contains("permission denied") {
        return format!(
            "{name}'s installer could not write its install folder for this user. Fix that folder's permissions, then Install again."
        );
    }
    if [
        "enotfound",
        "econnrefused",
        "etimedout",
        "eai_again",
        "could not resolve host",
        "failed to connect",
    ]
    .iter()
    .any(|m| lower.contains(m))
    {
        return format!("{name}'s installer could not reach the network from this machine.");
    }
    format!(
        "{name}'s installer exited with code {}.",
        exit.unwrap_or_default()
    )
}

/// The folders searched for the installed binary after an install: the host's PATH, then the user
/// folders the installers above write to.
pub fn search_dirs(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = path
        .map(|p| goat2_engine_api::path_env::split_paths(p).collect())
        .unwrap_or_default();
    if let Some(home) = home {
        for extra in [".local/bin", ".opencode/bin", ".npm-global/bin"] {
            let dir = home.join(extra);
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

/// Where `recipe`'s binary (or an alias) is now, if anywhere in `dirs`.
pub fn find_installed(recipe: &Recipe, dirs: &[PathBuf]) -> Option<PathBuf> {
    std::iter::once(recipe.binary)
        .chain(recipe.aliases.iter().copied())
        .flat_map(|name| dirs.iter().map(move |d| d.join(name)))
        .find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Recipe installs running on this host, by operation id: cancel ends one.
#[derive(Default)]
pub struct RecipeInstalls {
    running: Mutex<HashMap<String, watch::Sender<bool>>>,
}

impl RecipeInstalls {
    /// Ask the install `operation_id` to stop (its process group is killed). False when it is not
    /// running here.
    pub fn cancel(&self, operation_id: &str) -> bool {
        let sender = self
            .running
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(operation_id)
            .cloned();
        sender.is_some_and(|s| s.send(true).is_ok())
    }

    /// Start `recipe` (`program` + `args` run the script; tests pass a fake) and return its first
    /// state; later phases go to `updates`.
    pub fn start(
        self: &Arc<Self>,
        recipe: &'static Recipe,
        program: PathBuf,
        args: Vec<String>,
        updates: mpsc::UnboundedSender<ProviderInstallState>,
        timeout: Duration,
    ) -> Result<ProviderInstallState, String> {
        let operation_id = uuid::Uuid::new_v4().to_string();
        // A private folder for this install (the downloaded vendor script), removed by this host
        // when the install ends however it ends; the script gets it as its first argument.
        let work = std::env::temp_dir().join(format!("goat2-install-{operation_id}"));
        {
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder
                .create(&work)
                .map_err(|_| format!("Could not start the {} installer.", recipe.display_name))?;
        }
        let remove_work = {
            let work = work.clone();
            move || {
                let _ = std::fs::remove_dir_all(&work);
            }
        };
        let mut command = std::process::Command::new(&program);
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            command.no_console_window();
        }
        command
            .args(&args)
            .arg("goat2-install")
            .arg(&work)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        // Spawned under the guard every host child uses (no pipe end leaks into another child).
        let mut child = match goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn()) {
            Ok(child) => child,
            Err(_) => {
                remove_work();
                return Err(format!(
                    "Could not start the {} installer.",
                    recipe.display_name
                ));
            }
        };
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        self.running
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(operation_id.clone(), cancel_tx);
        let state = {
            let operation_id = operation_id.clone();
            move |phase: ProviderInstallPhase, message: Option<String>| ProviderInstallState {
                driver: recipe.driver.to_owned(),
                operation_id: Some(operation_id.clone()),
                phase,
                downloaded_bytes: 0,
                total_bytes: None,
                version: None,
                installed_version: None,
                executable_path: None,
                source: None,
                can_remove: false,
                message,
            }
        };
        let first = state(
            ProviderInstallPhase::Downloading,
            Some(format!(
                "Installing {} on this machine.",
                recipe.display_name
            )),
        );
        let installs = self.clone();
        let op = operation_id.clone();
        let pid = child.id();
        let mut stdout = child.stdout.take();
        let mut stderr = child.stderr.take();
        tokio::spawn(async move {
            // Both pipes drain at once into one bounded tail, so an installer that fills one pipe
            // while the other stays open never blocks (review R1 P1).
            let tail = Arc::new(Mutex::new(Vec::<u8>::new()));
            let drain = |pipe: Option<Box<dyn tokio::io::AsyncRead + Send + Unpin>>| {
                let tail = tail.clone();
                tokio::spawn(async move {
                    let Some(mut pipe) = pipe else { return };
                    let mut buf = [0u8; 4096];
                    while let Ok(n) = pipe.read(&mut buf).await {
                        if n == 0 {
                            break;
                        }
                        let mut out = tail.lock().unwrap_or_else(|p| p.into_inner());
                        out.extend_from_slice(&buf[..n]);
                        if out.len() > OUTPUT_TAIL * 2 {
                            let cut = out.len() - OUTPUT_TAIL;
                            out.drain(..cut);
                        }
                    }
                })
            };
            let readers = [
                drain(
                    stdout
                        .take()
                        .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
                ),
                drain(
                    stderr
                        .take()
                        .map(|p| Box::new(p) as Box<dyn tokio::io::AsyncRead + Send + Unpin>),
                ),
            ];
            let outcome = tokio::select! {
                status = child.wait() => Ok(status.ok().and_then(|s| s.code())),
                _ = tokio::time::sleep(timeout) => Err(false),
                _ = cancel_rx.wait_for(|c| *c) => Err(true),
            };
            if outcome.is_err() {
                // Cancelled or past its deadline: the installer has not been reaped (its wait never
                // completed), so its process group id is still its own. Kill the whole group once,
                // then reap. An installer that exited on its own is never signalled: its group id
                // may belong to another process by now (review R2 P1).
                #[cfg(unix)]
                if let Some(pid) = pid.and_then(|p| i32::try_from(p).ok()) {
                    // SAFETY: signals the process group this task started (process_group(0)),
                    // whose leader is not reaped yet.
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
                let _ = child.wait().await;
            }
            for mut reader in readers {
                if tokio::time::timeout(Duration::from_secs(2), &mut reader)
                    .await
                    .is_err()
                {
                    // A process that left the group still holds a pipe: stop reading it.
                    reader.abort();
                    let _ = reader.await;
                }
            }
            remove_work();
            let tail = std::mem::take(&mut *tail.lock().unwrap_or_else(|p| p.into_inner()));
            let outcome = outcome.map(|code| (code, tail));
            let next = match outcome {
                Err(true) => state(
                    ProviderInstallPhase::Cancelled,
                    Some("Install cancelled.".into()),
                ),
                Err(false) => state(
                    ProviderInstallPhase::Failed,
                    Some(describe_failure(recipe, None, "")),
                ),
                Ok((Some(0), _)) => {
                    let _ = updates.send(state(
                        ProviderInstallPhase::Verifying,
                        Some(format!("Checking {}.", recipe.display_name)),
                    ));
                    let dirs = search_dirs(
                        std::env::var_os("PATH").as_deref(),
                        std::env::var_os("HOME").map(PathBuf::from).as_deref(),
                    );
                    match find_installed(recipe, &dirs) {
                        Some(_) => state(ProviderInstallPhase::Succeeded, None),
                        None => state(
                            ProviderInstallPhase::Failed,
                            Some(format!(
                                "The installer finished, but GOAT cannot find {} on its PATH here. Add the install folder to PATH and restart GOAT.",
                                recipe.binary
                            )),
                        ),
                    }
                }
                Ok((code, tail)) => state(
                    ProviderInstallPhase::Failed,
                    Some(describe_failure(
                        recipe,
                        Some(code.unwrap_or(-1)),
                        &String::from_utf8_lossy(&tail),
                    )),
                ),
            };
            installs
                .running
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&op);
            let _ = updates.send(next);
        });
        Ok(first)
    }
}

#[cfg(test)]
#[path = "install_recipes_tests.rs"]
mod tests;
