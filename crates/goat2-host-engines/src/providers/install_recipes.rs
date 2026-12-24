//! In-app install, update and repair of a provider CLI with its vendor's official installer, for
//! every built-in driver (none of their engines installs itself: `EngineFactory::install_start`
//! is unsupported). The host runs the recipe as this user (user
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
//! Antigravity, Muse Code and fx have no npm package; each vendor's install page gives one script
//! (antigravity.google/docs/cli/getting-started, dev.meta.ai/docs/muse-code,
//! fx.sh/docs/getting-started/installation), and each puts its CLI in `~/.local/bin`.
//!
//! npm installs run one at a time on a host (two `npm install -g` into one prefix at once can
//! corrupt it). A repair of a CLI the check found in an npm global install of the recipe's
//! package goes into that install's prefix (GOAT 1 `maintenanceResolver.ts`
//! `resolveNpmGlobalPrefix`), so a second copy never lands behind the broken one on PATH. When an
//! installer ends, by itself or not, its whole process group ends with it (`install_recipes_group.rs`).
//!
//! A missing prerequisite (no npm for an npm-distributed CLI, no curl) fails with a sentence naming
//! it. The installer's raw output never leaves this process (GOAT 1 `describeInstallFailure`,
//! ProviderHostSyncRecipes.ts:160-170): the state carries a summary and a short tail without secrets,
//! which the host log gets too (`installer_output.rs`, #7237).

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_contracts::{ProviderInstallPhase, ProviderInstallState};
use tokio::io::AsyncReadExt;
use tokio::sync::{Semaphore, mpsc, watch};

use super::installer_output::{Failed, Output, drain, report};

/// GOAT 1's installer bound (ProviderHostSyncRecipes.ts:161, "within 10 minutes").
pub const INSTALL_TIMEOUT: Duration = Duration::from_secs(600);
/// How long an npm install waits for the machine's npm lock: another GOAT's install or runtime
/// update (both bounded) ends first.
const NPM_LOCK_WAIT: Duration = Duration::from_secs(30 * 60);
/// Finished installs remembered, so a late or repeated cancel answers how they ended.
const FINISHED_KEPT: usize = 16;
/// What an npm install waiting for another one says.
pub const WAITING: &str = "Waiting for another install to finish.";
/// How long removing a CLI with npm may take.
pub const REMOVE_TIMEOUT: Duration = Duration::from_secs(300);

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
    /// The CLI updates itself and its installer does nothing once it is installed (it exits 0
    /// without a change): a reinstall or update of an installed copy is refused, never reported as
    /// done ([reinstall_refusal]).
    pub self_updating: bool,
}

pub(super) const RECIPES: &[Recipe] = &[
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
        self_updating: false,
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
        self_updating: false,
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
        self_updating: false,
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
        self_updating: false,
    },
    Recipe {
        driver: "antigravity",
        display_name: "Antigravity",
        binary: "agy",
        aliases: &[],
        method: Method::VendorScript {
            url: "https://antigravity.google/cli/install.sh",
        },
        vendor_bin_dir: None,
        self_updating: true,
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
        self_updating: false,
    },
    Recipe {
        driver: "pi",
        display_name: "Pi",
        binary: "pi",
        aliases: &[],
        // GOAT 1's package (provider-pi profile.ts). `@mariozechner/pi-coding-agent` is deprecated
        // on npm ("please use @earendil-works/pi-coding-agent instead going forward") and stopped
        // at 0.73.x; GOAT 2's Pi extension imports `@earendil-works/pi-coding-agent`.
        method: Method::Npm {
            package: "@earendil-works/pi-coding-agent",
            extra_args: &[],
        },
        vendor_bin_dir: None,
        self_updating: false,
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
        self_updating: false,
    },
    Recipe {
        driver: "muse",
        display_name: "Muse Code",
        binary: "muse",
        aliases: &[],
        method: Method::VendorScript {
            url: "https://dev.meta.ai/install.sh",
        },
        vendor_bin_dir: None,
        self_updating: false,
    },
    Recipe {
        driver: "fx",
        display_name: "fx",
        binary: "fx",
        aliases: &[],
        method: Method::VendorScript {
            url: "https://fx.sh/setup.sh",
        },
        vendor_bin_dir: None,
        self_updating: false,
    },
];

/// The recipe for `driver` on this machine: macOS, Linux, and Windows (native recipes; `fx` has
/// no native Windows release and returns `None` there).
pub fn recipe_for(driver: &str) -> Option<&'static Recipe> {
    #[cfg(unix)]
    {
        RECIPES.iter().find(|r| r.driver == driver)
    }
    #[cfg(windows)]
    {
        windows::windows_recipe_for(driver)?;
        RECIPES.iter().find(|r| r.driver == driver)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = driver;
        None
    }
}

/// Why `recipe` is not run again over the CLI it installs, when it is `installed` here: a
/// [Recipe::self_updating] installer would end at once and change nothing.
pub fn reinstall_refusal(recipe: &Recipe, installed: bool) -> Option<String> {
    (recipe.self_updating && installed).then(|| {
        format!(
            "{name} updates itself when it runs, and its installer does not reinstall over an existing copy. To install it again, delete {binary} first, then Install.",
            name = recipe.display_name,
            binary = recipe.binary,
        )
    })
}

/// Single-quote `value` for POSIX sh.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The POSIX sh script that installs `recipe`. Fixed text: nothing a person or a peer sends is
/// part of it. Arguments: `$1` a private work folder, `$2` an npm prefix to repair into (or empty).
/// Exit codes: 0 done, 90 a missing prerequisite (its name on the last line).
pub fn script(recipe: &Recipe) -> String {
    let mut out = super::fence_install::path_line()
        + ("set -eu\nmissing() { printf 'GOAT2_MISSING\\t%s\\n' \"$1\"; exit 90; }\n");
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
            // `$2`: the prefix of the install being repaired (see [npm_prefix_of]), else empty.
            out.push_str(&format!(
                "if [ -n \"${{2:-}}\" ]; then\n  npm install -g --prefix \"$2\" {pkg}{extra}\n  exit 0\nfi\n"
            ));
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

/// The prefix of the npm global install of `package` that `found` (the executable the check found)
/// belongs to: its real path is `<prefix>/lib/node_modules/<package>/...` and that package's
/// `package.json` is there. Anything else (a native installer, Homebrew, another package, a
/// project's `node_modules`) is not proven npm's, and the recipe's usual install runs instead.
pub fn npm_prefix_of(found: &Path, package: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        windows::windows_npm_prefix_of(found, package)
    }
    #[cfg(not(windows))]
    {
        let real = std::fs::canonicalize(found).ok()?;
        let parts: Vec<&str> = package.split('/').collect();
        let mut suffix = PathBuf::from("lib/node_modules");
        suffix.extend(&parts);
        let root = real.ancestors().find(|a| a.ends_with(&suffix))?;
        let prefix = root.ancestors().nth(parts.len() + 2)?;
        (prefix.is_absolute() && root.join("package.json").is_file()).then(|| prefix.to_path_buf())
    }
}

/// The repair prefix for `recipe` when the check found its CLI at `found` ([npm_prefix_of]).
pub fn repair_prefix(recipe: &Recipe, found: Option<&str>) -> Option<PathBuf> {
    let Method::Npm { package, .. } = &recipe.method else {
        return None;
    };
    let found = Path::new(found?);
    found
        .is_absolute()
        .then(|| npm_prefix_of(found, package))
        .flatten()
}

/// The POSIX sh script that removes `recipe`'s npm package from the global prefix `$1` (an install
/// this host made, see providers/lifecycle.rs). Fixed text, as [script]; None for a vendor installer.
pub fn remove_script(recipe: &Recipe) -> Option<String> {
    let Method::Npm { package, .. } = &recipe.method else {
        return None;
    };
    Some(
        super::fence_install::path_line()
            + &format!(
                "set -eu\ncommand -v npm >/dev/null 2>&1 || {{ printf 'GOAT2_MISSING\\tnpm\\n'; exit 90; }}\nnpm uninstall -g --prefix \"${{1:?}}\" {}\n",
                sh_quote(package)
            ),
    )
}

// `describe_remove_failure` and `describe_failure` live in `install_recipes_windows.rs` and are
// re-exported at the bottom of this module to keep this file under the 1,000-line ratchet.

/// The folders searched for the installed binary after an install: the host's PATH, then the user
/// folders the installers above write to and those of the Node managers a person may use
/// ([goat2_engine_acp::probe::support::USER_BIN_DIRS]).
pub fn search_dirs(path: Option<&std::ffi::OsStr>, home: Option<&Path>) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        windows::windows_search_dirs(
            path,
            home.or(goat2_engine_api::home::home_dir().as_deref()),
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .as_deref(),
            std::env::var_os("APPDATA").map(PathBuf::from).as_deref(),
        )
    }
    #[cfg(not(windows))]
    {
        let mut dirs: Vec<PathBuf> = path
            .map(|p| goat2_engine_api::path_env::executable_folders(p).collect())
            .unwrap_or_default();
        if let Some(home) = home {
            let user = goat2_engine_acp::probe::support::USER_BIN_DIRS;
            for extra in user.iter().chain(&[".opencode/bin"]) {
                let dir = home.join(extra);
                if !dirs.contains(&dir) {
                    dirs.push(dir);
                }
            }
        }
        dirs
    }
}

/// Where `recipe`'s binary (or an alias) is now, if anywhere in `dirs`.
pub fn find_installed(recipe: &Recipe, dirs: &[PathBuf]) -> Option<PathBuf> {
    super::binary_identity::select(recipe.driver, installed_files(recipe, dirs))
}

// Ownership uses presence before installation, even if every shim is broken.
// A successful repair must never make a pre-existing install removable.
pub(super) fn installed_files<'a>(
    recipe: &'a Recipe,
    dirs: &'a [PathBuf],
) -> impl Iterator<Item = PathBuf> + 'a {
    #[cfg(windows)]
    return windows::installed_files(recipe.binary, recipe.aliases, dirs);
    #[cfg(not(windows))]
    std::iter::once(recipe.binary)
        .chain(recipe.aliases.iter().copied())
        .flat_map(|name| dirs.iter().map(move |d| d.join(name)))
        .filter(|p| is_executable(p))
}

#[cfg(not(windows))]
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
pub struct RecipeInstalls {
    running: Mutex<HashMap<String, watch::Sender<bool>>>,
    /// How the last few installs ended, for a cancel that comes after the end.
    finished: Mutex<VecDeque<ProviderInstallState>>,
    /// One npm install at a time on this host.
    npm: Arc<Semaphore>,
    /// The machine's npm install lock, shared with the fleet updater and every other GOAT on this
    /// machine (goat2_engine_api::install_lock, #4769). None when there is no home folder.
    npm_lock: Option<PathBuf>,
}

impl Default for RecipeInstalls {
    fn default() -> Self {
        Self {
            running: Mutex::default(),
            finished: Mutex::default(),
            npm: Arc::new(Semaphore::new(1)),
            npm_lock: goat2_engine_api::install_lock::user_home()
                .map(|home| goat2_engine_api::install_lock::npm_global_path(&home)),
        }
    }
}

impl RecipeInstalls {
    /// These installs with the machine's npm install lock at `path` (tests: a scratch file).
    #[must_use]
    pub fn with_npm_lock(mut self, path: Option<PathBuf>) -> Self {
        self.npm_lock = path;
        self
    }

    /// Ask the install `operation_id` to stop (its process group is killed; a queued one never
    /// starts). False when it is not running here.
    pub fn cancel(&self, operation_id: &str) -> bool {
        let sender = self
            .running
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(operation_id)
            .cloned();
        sender.is_some_and(|s| s.send(true).is_ok())
    }

    /// How install `operation_id` ended, when it ran here and ended lately.
    pub fn finished(&self, operation_id: &str) -> Option<ProviderInstallState> {
        self.finished
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|s| s.operation_id.as_deref() == Some(operation_id))
            .cloned()
    }

    /// Remove `recipe`'s npm package from `prefix`: `program` + `args` run the [remove_script] (tests
    /// pass a fake) with `prefix` as `$1`, in npm's turn on this host and under the machine's npm lock,
    /// as an npm install runs. Its whole process group ends with it, also after `timeout`.
    pub async fn remove_npm(
        &self,
        recipe: &Recipe,
        program: &Path,
        args: &[String],
        prefix: &Path,
        timeout: Duration,
    ) -> Result<(), String> {
        let name = recipe.display_name;
        let _turn = self
            .npm
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| format!("Could not remove {name}."))?;
        let _machine = match self.npm_lock.as_deref() {
            Some(path) => Some(
                goat2_engine_api::install_lock::acquire(path, NPM_LOCK_WAIT)
                    .await
                    .map_err(|_| {
                        format!("Another install on this machine is still running. Remove {name} again when it ends.")
                    })?,
            ),
            None => None,
        };
        let mut command = std::process::Command::new(program);
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            command.no_console_window();
        }
        command.args(args);
        #[cfg(not(windows))]
        command.arg("goat2-remove").arg(prefix);
        #[cfg(windows)]
        let _ = prefix;
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        #[cfg(windows)]
        windows::windows_prepare_suspended(&mut command);
        let mut command = tokio::process::Command::from(command);
        command.kill_on_drop(true);
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|e| format!("Could not start removing {name}: {e}."))?;
        #[cfg(windows)]
        let _job = windows::windows_own_and_resume(&mut child, name).await?;
        #[cfg(unix)]
        let mut group = child.id().map(group::Group::new);
        let mut stderr = child.stderr.take();
        let mut output = Output::default();
        let ran = tokio::time::timeout(timeout, async {
            let read = async {
                let mut buf = [0u8; 4096];
                while let Some(pipe) = stderr.as_mut()
                    && let Ok(n) = pipe.read(&mut buf).await
                    && n > 0
                {
                    output.stderr.push(&buf[..n]);
                }
            };
            tokio::join!(child.wait(), read).0
        })
        .await;
        let ended = match ran {
            Ok(Ok(status)) => Ok(status.code()),
            Ok(Err(e)) => Err(format!("Could not remove {name}: {e}.")),
            Err(_) => {
                #[cfg(unix)]
                if let Some(group) = &group {
                    group.kill();
                }
                #[cfg(not(unix))]
                {
                    let _ = child.start_kill();
                }
                let _ = child.wait().await;
                Ok(None)
            }
        };
        #[cfg(unix)]
        if let Some(group) = group.as_mut() {
            group.reaped();
        }
        match ended? {
            Some(0) => Ok(()),
            code => Err(report(
                &Failed {
                    driver: recipe.driver,
                    operation: None,
                    action: "remove",
                    exit: code,
                },
                describe_remove_failure(recipe, code, &output.raw()),
                &output,
            )),
        }
    }

    /// Start `recipe` (`program` + `args` run the script; tests pass a fake) and return its first
    /// state; later phases go to `updates`. `repair_prefix`: the npm prefix to repair into
    /// ([repair_prefix]), passed to the script as its second argument.
    pub fn start(
        self: &Arc<Self>,
        recipe: &'static Recipe,
        program: PathBuf,
        args: Vec<String>,
        repair_prefix: Option<PathBuf>,
        updates: mpsc::UnboundedSender<ProviderInstallState>,
        timeout: Duration,
    ) -> Result<ProviderInstallState, String> {
        let operation_id = uuid::Uuid::new_v4().to_string();
        // A private folder for this install (the downloaded vendor script), removed by this host
        // when the install ends however it ends; the script gets it as its first argument.
        let work = std::env::temp_dir().join(format!("goat2-install-{operation_id}"));
        {
            #[cfg_attr(not(unix), allow(unused_mut))]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            builder.create(&work).map_err(|e| {
                format!(
                    "Could not start the {} installer: {e}.",
                    recipe.display_name
                )
            })?;
        }
        let (cancel_tx, cancel_rx) = watch::channel(false);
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
        let run = Run {
            recipe,
            program,
            args,
            repair_prefix,
            work,
            timeout,
            cancel: cancel_rx,
            updates: updates.clone(),
        };
        let first_message = first.message.clone();
        tokio::spawn(async move {
            let next = run
                .go(&installs, &state, first_message, &operation_id)
                .await;
            let mut finished = installs.finished.lock().unwrap_or_else(|p| p.into_inner());
            finished.push_back(next.clone());
            while finished.len() > FINISHED_KEPT {
                finished.pop_front();
            }
            drop(finished);
            installs
                .running
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .remove(&operation_id);
            let _ = updates.send(next);
        });
        Ok(first)
    }
}

/// One install, from its turn in the npm queue to its end.
struct Run {
    recipe: &'static Recipe,
    program: PathBuf,
    args: Vec<String>,
    repair_prefix: Option<PathBuf>,
    work: PathBuf,
    timeout: Duration,
    cancel: watch::Receiver<bool>,
    updates: mpsc::UnboundedSender<ProviderInstallState>,
}

impl Run {
    async fn go(
        mut self,
        installs: &RecipeInstalls,
        state: &(impl Fn(ProviderInstallPhase, Option<String>) -> ProviderInstallState + Sync),
        first_message: Option<String>,
        operation_id: &str,
    ) -> ProviderInstallState {
        let recipe = self.recipe;
        let failed = |exit: Option<i32>, summary: String, output: &Output| {
            let run = Failed {
                driver: recipe.driver,
                operation: Some(operation_id),
                action: "install",
                exit,
            };
            state(
                ProviderInstallPhase::Failed,
                Some(report(&run, summary, output)),
            )
        };
        // GOAT owns only a CLI it put on a machine that had none: a repair or update of an existing
        // install (any copy the search finds before) never becomes GOAT's to remove.
        let fresh = self.repair_prefix.is_none()
            && installed_files(
                recipe,
                &search_dirs(
                    std::env::var_os("PATH").as_deref(),
                    goat2_engine_api::home::home_dir().as_deref(),
                ),
            )
            .next()
            .is_none();
        let ended = self.run(installs, state, first_message).await;
        let _ = std::fs::remove_dir_all(&self.work);
        match ended {
            Ended::Cancelled => state(
                ProviderInstallPhase::Cancelled,
                Some("Install cancelled.".into()),
            ),
            Ended::TimedOut(output) => failed(None, describe_failure(recipe, None, ""), &output),
            Ended::NotStarted(why) => failed(
                None,
                format!(
                    "Could not start the {} installer: {why}.",
                    recipe.display_name
                ),
                &Output::default(),
            ),
            Ended::Exited(Some(0), output) => {
                let _ = self.updates.send(state(
                    ProviderInstallPhase::Verifying,
                    Some(format!("Checking {}.", recipe.display_name)),
                ));
                let mut dirs = search_dirs(
                    std::env::var_os("PATH").as_deref(),
                    goat2_engine_api::home::home_dir().as_deref(),
                );
                if let Some(prefix) = &self.repair_prefix {
                    dirs.push(prefix.join("bin"));
                }
                match find_installed(recipe, &dirs) {
                    // A fresh npm install this host made is recorded as its own (`source: managed`),
                    // so it may later remove it (`provider_install_remove`, providers/lifecycle.rs).
                    Some(found) => {
                        let mut done = state(ProviderInstallPhase::Succeeded, None);
                        if let Method::Npm { package, .. } = &recipe.method
                            && fresh
                            && npm_prefix_of(&found, package).is_some()
                        {
                            done.executable_path = Some(Some(found.display().to_string()));
                            done.source =
                                Some(Some(goat2_contracts::ProviderInstallSource::Managed));
                            done.can_remove = true;
                        }
                        done
                    }
                    None => failed(
                        Some(0),
                        format!(
                            "The installer finished, but GOAT cannot find {} on its PATH here. Add the install folder to PATH and restart GOAT.",
                            recipe.binary
                        ),
                        &output,
                    ),
                }
            }
            Ended::Exited(code, output) => failed(
                code,
                describe_failure(recipe, Some(code.unwrap_or(-1)), &output.raw()),
                &output,
            ),
        }
    }

    async fn run(
        &mut self,
        installs: &RecipeInstalls,
        state: &(impl Fn(ProviderInstallPhase, Option<String>) -> ProviderInstallState + Sync),
        first_message: Option<String>,
    ) -> Ended {
        // npm installs take turns: two `npm install -g` into one prefix at once can corrupt it.
        let _turn = match self.recipe.method {
            Method::Npm { .. } => {
                let gate = installs.npm.clone();
                let permit = match gate.clone().try_acquire_owned() {
                    Ok(permit) => permit,
                    Err(_) => {
                        let _ = self.updates.send(state(
                            ProviderInstallPhase::Downloading,
                            Some(WAITING.into()),
                        ));
                        let mut cancel = self.cancel.clone();
                        let permit = tokio::select! {
                            permit = gate.acquire_owned() => match permit {
                                Ok(permit) => permit,
                                Err(e) => return Ended::NotStarted(e.to_string()),
                            },
                            _ = cancel.wait_for(|c| *c) => return Ended::Cancelled,
                        };
                        // Its turn came: it installs now.
                        let _ = self
                            .updates
                            .send(state(ProviderInstallPhase::Downloading, first_message));
                        permit
                    }
                };
                Some(permit)
            }
            Method::VendorScript { .. } => None,
        };
        // Then the machine's npm lock, which the fleet updater and other GOATs on this machine
        // take too (#4769): held until the installer ends.
        let _machine = match (&self.recipe.method, installs.npm_lock.as_deref()) {
            (Method::Npm { .. }, Some(path)) => match self.machine_npm_lock(path, state).await {
                Ok(held) => Some(held),
                Err(ended) => return ended,
            },
            _ => None,
        };
        if *self.cancel.borrow() {
            return Ended::Cancelled;
        }
        self.spawn_and_wait().await
    }

    async fn machine_npm_lock(
        &mut self,
        path: &Path,
        state: &(impl Fn(ProviderInstallPhase, Option<String>) -> ProviderInstallState + Sync),
    ) -> Result<goat2_engine_api::install_lock::InstallLock, Ended> {
        use goat2_engine_api::install_lock::{InstallLockError, acquire};
        let failed = |e: InstallLockError| Ended::NotStarted(e.to_string());
        match acquire(path, Duration::ZERO).await {
            Ok(held) => return Ok(held),
            Err(InstallLockError::TimedOut(_)) => {}
            Err(e) => return Err(failed(e)),
        }
        let _ = self.updates.send(state(
            ProviderInstallPhase::Downloading,
            Some(WAITING.into()),
        ));
        let mut cancel = self.cancel.clone();
        tokio::select! {
            held = acquire(path, NPM_LOCK_WAIT) => held.map_err(failed),
            _ = cancel.wait_for(|c| *c) => Err(Ended::Cancelled),
        }
    }

    async fn spawn_and_wait(&mut self) -> Ended {
        let mut command = std::process::Command::new(&self.program);
        {
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            command.no_console_window();
        }
        let repair = self.repair_prefix.clone().unwrap_or_default();
        #[cfg(windows)]
        {
            let mut ps_args = self.args.clone();
            if ps_args.len() >= 2 && ps_args[ps_args.len() - 2] == "-File" {
                let wrapper = self.work.join("wrapper.ps1");
                if let Err(e) = std::fs::write(&wrapper, &ps_args[ps_args.len() - 1]) {
                    return Ended::NotStarted(e.to_string());
                }
                let last = ps_args.len() - 1;
                ps_args[last] = wrapper.display().to_string();
            }
            command
                .args(&ps_args)
                .arg("-WorkDir")
                .arg(&self.work)
                .arg("-RepairPrefix")
                .arg(&repair);
            use std::os::windows::process::CommandExt;
            const CREATE_SUSPENDED: u32 = 0x0000_0004;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
        }
        #[cfg(not(windows))]
        command
            .args(&self.args)
            .arg("goat2-install")
            .arg(&self.work)
            .arg(repair);
        command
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
            Err(e) => return Ended::NotStarted(e.to_string()),
        };
        #[cfg(windows)]
        let _win_job = match goat2_engine_api::windows_job::own(&child)
            .and_then(|job| goat2_engine_api::windows_job::resume_suspended(&child).map(|()| job))
        {
            Ok(job) => job,
            Err(e) => {
                let _ = child.start_kill();
                let _ = child.wait().await;
                return Ended::NotStarted(e.to_string());
            }
        };
        #[cfg(unix)]
        let mut group = child.id().map(group::Group::new);
        // Both pipes drain at once into bounded tails, so an installer that fills one pipe
        // while the other stays open never blocks (review R1 P1).
        let output = Arc::new(Mutex::new(Output::default()));
        let readers = [
            drain(child.stdout.take(), &output, |o| &mut o.stdout),
            drain(child.stderr.take(), &output, |o| &mut o.stderr),
        ];
        let deadline = tokio::time::sleep(self.timeout);
        tokio::pin!(deadline);
        let mut cancel = self.cancel.clone();
        // The leader's exit is seen without reaping it, so the group can be killed afterwards too:
        // its id stays this installer's until the reap below (review R2 P1 of #4352 kept it alive).
        let stopped = loop {
            #[cfg(unix)]
            let exited = group.as_mut().is_none_or(group::Group::leader_exited);
            #[cfg(not(unix))]
            let exited = matches!(child.try_wait(), Ok(Some(_)));
            if exited {
                break None;
            }
            tokio::select! {
                _ = tokio::time::sleep(POLL) => {}
                _ = &mut deadline => break Some(Stopped::TimedOut),
                _ = cancel.wait_for(|c| *c) => break Some(Stopped::Cancelled),
            }
        };
        // Cancelled, past its deadline, or ended with something it started still running
        // (npm lifecycle scripts, a vendor helper): nothing of the install outlives it.
        #[cfg(unix)]
        if let Some(group) = &group {
            group.kill();
        }
        #[cfg(not(unix))]
        if stopped.is_some() {
            let _ = child.start_kill();
        }
        let status = child.wait().await;
        #[cfg(unix)]
        if let Some(group) = group.as_mut() {
            group.reaped();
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
        let output = std::mem::take(&mut *output.lock().unwrap_or_else(|p| p.into_inner()));
        match stopped {
            Some(Stopped::Cancelled) => Ended::Cancelled,
            Some(Stopped::TimedOut) => Ended::TimedOut(output),
            None => Ended::Exited(status.ok().and_then(|s| s.code()), output),
        }
    }
}

/// How often an installer's exit is looked for.
const POLL: Duration = Duration::from_millis(50);

/// How an installer ended.
enum Ended {
    Exited(Option<i32>, Output),
    Cancelled,
    TimedOut(Output),
    /// The system's reason.
    NotStarted(String),
}

/// Why this host ended an installer that still ran.
enum Stopped {
    Cancelled,
    TimedOut,
}

pub use windows::{describe_failure, describe_remove_failure, remove_for_host, start_for_host};

#[path = "install_recipes_windows.rs"]
pub mod windows;

#[cfg(unix)]
#[path = "install_recipes_group.rs"]
mod group;

#[cfg(test)]
#[path = "install_recipes_tests.rs"]
mod tests;
