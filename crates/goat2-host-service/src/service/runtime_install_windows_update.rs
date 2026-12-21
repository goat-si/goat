//! Build native Windows runtime update commands and read installed versions.

use super::*;

// ---------------------------------------------------------------------------------------------
// Updates
// ---------------------------------------------------------------------------------------------

/// A native program an update starts, with the PATH it runs under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeUpdate {
    pub label: String,
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub path: OsString,
    /// Variables set for this child only.
    pub env: Vec<(OsString, OsString)>,
    /// Variables removed for this child only.
    pub env_remove: Vec<&'static str>,
}

impl NativeUpdate {
    /// The command to spawn (no window, no stdin, output captured).
    #[must_use]
    pub fn command(&self) -> Command {
        let mut cmd = native_command(&self.program);
        cmd.args(&self.args).env("PATH", &self.path);
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        for key in &self.env_remove {
            cmd.env_remove(key);
        }
        cmd
    }
}

/// OpenCodex's read-only plan for a native Windows `ocx.exe` (`ocx.exe update --plan --json --version <v>`).
#[must_use]
pub fn plan_command(install: &RuntimeInstall, login_path: &str, version: &str) -> NativeUpdate {
    NativeUpdate {
        label: format!("ocx update --plan --json --version {version}"),
        program: PathBuf::from(&install.command),
        args: ["update", "--plan", "--json", "--version", version]
            .into_iter()
            .map(OsString::from)
            .collect(),
        path: OsString::from(login_path),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

/// The native command updating `install` to `version` under `login_path`; Err with the reason
/// for an install GOAT does not update.
pub fn update_command(
    install: &RuntimeInstall,
    login_path: &str,
    version: &str,
) -> Result<NativeUpdate, String> {
    update_command_with_plan(install, login_path, version, None)
}

/// [update_command] with an optional OpenCodex plan token for native Windows `ocx.exe` updates.
pub fn update_command_with_plan(
    install: &RuntimeInstall,
    login_path: &str,
    version: &str,
    plan_token: Option<&str>,
) -> Result<NativeUpdate, String> {
    if let Some(why) = install.refusal() {
        return Err(why);
    }
    let name = program_of(&install.runtime).unwrap_or(&install.runtime);
    match &install.kind {
        InstallKind::WindowsNpm {
            prefix,
            package,
            node,
            npm_cli,
        } => {
            let spec = format!("{package}@{version}");
            let node = PathBuf::from(node);
            Ok(NativeUpdate {
                label: format!("npm install -g {spec} (the npm of {prefix})"),
                path: with_first(node.parent(), OsStr::new(login_path)),
                program: node,
                args: [
                    npm_cli.as_str(),
                    "install",
                    "-g",
                    "--prefix",
                    prefix.as_str(),
                    "--include=optional",
                    &format!("--allow-scripts={package}"),
                    &spec,
                ]
                .into_iter()
                .map(OsString::from)
                .collect(),
                env: Vec::new(),
                env_remove: Vec::new(),
            })
        }
        InstallKind::BunGlobal {
            root, bun, package, ..
        } => {
            let spec = if install.runtime == OPENCODEX {
                format!("{package}@{version}")
            } else {
                format!("{package}@latest")
            };
            let bun_path = PathBuf::from(bun);
            Ok(NativeUpdate {
                label: format!("bun add -g {spec} (BUN_INSTALL={root})"),
                path: with_first(bun_path.parent(), OsStr::new(login_path)),
                program: bun_path,
                args: ["add", "-g", spec.as_str()]
                    .into_iter()
                    .map(OsString::from)
                    .collect(),
                env: vec![(OsString::from("BUN_INSTALL"), OsString::from(root))],
                env_remove: Vec::new(),
            })
        }
        InstallKind::VitePlusGlobal { vp, package } => {
            let spec = if install.runtime == OPENCODEX {
                format!("{package}@{version}")
            } else {
                format!("{package}@latest")
            };
            let vp_path = PathBuf::from(vp);
            Ok(NativeUpdate {
                label: format!("vp install -g {spec}"),
                path: with_first(vp_path.parent(), OsStr::new(login_path)),
                program: vp_path,
                args: ["install", "-g", spec.as_str()]
                    .into_iter()
                    .map(OsString::from)
                    .collect(),
                env: Vec::new(),
                env_remove: Vec::new(),
            })
        }
        InstallKind::OpenCodexPackage { installer, .. } => {
            let Some(token) = plan_token.filter(|t| is_plan_token(t)) else {
                return Err("an OpenCodex update needs the token of its plan".to_owned());
            };
            Ok(NativeUpdate {
                label: format!("ocx update --yes --json --version {version} ({installer} install)"),
                program: PathBuf::from(&install.command),
                args: [
                    "update",
                    "--yes",
                    "--json",
                    "--version",
                    version,
                    "--expect-plan",
                    token,
                ]
                .into_iter()
                .map(OsString::from)
                .collect(),
                path: OsString::from(login_path),
                env: Vec::new(),
                env_remove: Vec::new(),
            })
        }
        InstallKind::SelfUpdating { args, codex_home } => Ok(NativeUpdate {
            label: format!("{name} {}", args.join(" ")),
            program: PathBuf::from(&install.command),
            args: args.iter().map(OsString::from).collect(),
            path: OsString::from(login_path),
            // A standalone Codex updates the install its CODEX_HOME names (runtime_install).
            env: codex_home
                .iter()
                .map(|home| (OsString::from("CODEX_HOME"), OsString::from(home)))
                .collect(),
            env_remove: Vec::new(),
        }),
        InstallKind::OpenCodexDesktopHeadless => Ok(desktop_headless(install, login_path, false)),
        kind => Err(kind
            .refusal()
            .unwrap_or("GOAT does not update this install on Windows.")
            .to_owned()),
    }
}

/// `ocx.exe update --desktop [--check] --json` for a Windows OpenCodex Desktop install's own
/// `ocx.exe` (OpenCodex src/desktop-update/cli.ts), started natively.
#[must_use]
pub fn desktop_headless(install: &RuntimeInstall, login_path: &str, check: bool) -> NativeUpdate {
    let mut args = vec![OsString::from("update"), OsString::from("--desktop")];
    if check {
        args.push(OsString::from("--check"));
    }
    args.push(OsString::from("--json"));
    NativeUpdate {
        label: "ocx update --desktop --json (OpenCodex Desktop)".to_owned(),
        program: PathBuf::from(&install.command),
        args,
        path: OsString::from(login_path),
        env: Vec::new(),
        env_remove: Vec::new(),
    }
}

/// Windows twin of [super::super::runtime_install::claude_direct_retry]: `claude.exe update` again with
/// `CLAUDE_CONFIG_DIR` set to `config_dir` (a fresh temporary folder the caller owns and removes)
/// and no proxy variables (#4748).
#[must_use]
pub fn claude_direct_retry(
    install: &RuntimeInstall,
    login_path: &str,
    config_dir: &Path,
) -> Option<NativeUpdate> {
    if install.runtime != "claude" || !matches!(install.kind, InstallKind::SelfUpdating { .. }) {
        return None;
    }
    Some(NativeUpdate {
        label: "claude update (again, without the proxy in its settings)".to_owned(),
        program: PathBuf::from(&install.command),
        args: vec![OsString::from("update")],
        path: OsString::from(login_path),
        env: vec![(
            OsString::from("CLAUDE_CONFIG_DIR"),
            config_dir.as_os_str().to_owned(),
        )],
        env_remove: vec![
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "ALL_PROXY",
            "https_proxy",
            "http_proxy",
            "all_proxy",
        ],
    })
}

/// `install`'s version now: its package's `package.json` for an npm install (while the command it
/// was found by, npm's `.cmd` shim, is still there), else all of `--version`'s stdout.
pub async fn current_version(install: &RuntimeInstall, login_path: &str) -> Result<String, String> {
    let text = match &install.kind {
        InstallKind::WindowsNpm {
            prefix, package, ..
        } => {
            if !Path::new(&install.command).is_file() {
                return Err(format!("{} is gone", install.command));
            }
            package_version(Path::new(prefix), package).unwrap_or_default()
        }
        InstallKind::BunGlobal { root, package, .. } => {
            if !Path::new(&install.command).is_file() {
                return Err(format!("{} is gone", install.command));
            }
            match package_version(&Path::new(root).join("install").join("global"), package) {
                Some(ver) => ver,
                None => native_output(Path::new(&install.command), OsStr::new(login_path))
                    .await
                    .filter(|out| !out.trim().is_empty())
                    .unwrap_or_default(),
            }
        }
        // All of stdout, as the POSIX version_command reads it: the version reader looks at every
        // line (a `{"version":..}` line, a version under a banner).
        _ => native_output(Path::new(&install.command), OsStr::new(login_path))
            .await
            .filter(|out| !out.trim().is_empty())
            .unwrap_or_default(),
    };
    if text.is_empty() {
        Err("it printed no version".to_owned())
    } else {
        Ok(text)
    }
}
