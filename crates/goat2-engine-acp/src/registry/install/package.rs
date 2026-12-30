//! npm and uv packages installed into GOAT's managed prefix.

use std::path::{Path, PathBuf};

use super::super::command_path::{self, Environment};
use super::super::contracts::AcpRegistryOperationErrorReason as Reason;
use super::super::index::Agent;
use super::super::package::{
    decode_npm_manifest, npm_command_name, package_manager_for, parse_npx_package_spec,
    parse_uvx_package_spec,
};
use super::super::package_command_candidates;

use super::{
    Installer, MAX_PACKAGE_MANIFEST_BYTES, PACKAGE_INSTALL_TIMEOUT, PACKAGE_QUERY_TIMEOUT,
    PackageInstallReceipt, PackageKind, RegistryError, RunOptions, install_homes, run_command,
};

/// The real program behind Volta's `npm`: it installs into Volta's own toolchain and ignores
/// `--prefix`, so GOAT's managed prefix would stay empty (#4769).
fn is_volta_shim(manager: &Path) -> bool {
    std::fs::canonicalize(manager)
        .ok()
        .and_then(|real| real.file_name().map(|n| n.to_string_lossy().to_lowercase()))
        .is_some_and(|name| name == "volta-shim" || name == "volta-shim.exe")
}

/// A uv package name without its `[extras]`: `uv tool list` names the distribution alone.
fn without_extras(name: &str) -> &str {
    name.split_once('[').map_or(name, |(base, _)| base).trim()
}

impl Installer {
    /// v1 `AcpRegistrySupport.ts:883-897`.
    pub(super) fn parse_package_manager_path(
        manager: &str,
        output: &str,
    ) -> Result<PathBuf, RegistryError> {
        let lines: Vec<&str> = output
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).trim())
            .filter(|l| !l.is_empty())
            .collect();
        match lines.as_slice() {
            [line] if Path::new(line).is_absolute() => Ok(PathBuf::from(line)),
            _ => Err(RegistryError::install_failed(format!(
                "ACP Registry package manager '{manager}' returned an invalid global path."
            ))),
        }
    }

    fn query_options<'a>(env: &'a Environment, label: &'a str) -> RunOptions<'a> {
        RunOptions {
            env: Some(env),
            timeout: Some(PACKAGE_QUERY_TIMEOUT),
            truncated_reason: Reason::InstallFailed,
            label: Some(label),
            ..RunOptions::default()
        }
    }

    /// The receipt of a command a package manager reported, without what only npm knows.
    fn found_command(
        agent: &Agent,
        kind: PackageKind,
        package_spec: &str,
        manager: &str,
        bin_directory: &Path,
        executable: &Path,
    ) -> PackageInstallReceipt {
        PackageInstallReceipt {
            agent_id: agent.id.clone(),
            agent_version: agent.version.clone(),
            distribution: kind,
            package_spec: package_spec.into(),
            manager_path: manager.into(),
            bin_directory: bin_directory.to_string_lossy().into_owned(),
            executable_path: executable.to_string_lossy().into_owned(),
            package_root: None,
            package_version: None,
        }
    }

    /// v1 `AcpRegistrySupport.ts:917-986`: an npm install of this exact package under the managed
    /// prefix, found through npm's own `root`/`prefix`. Messages name the manager `npm` and show
    /// prefixes under the home directory from `~` (final review 6 finding C2).
    async fn discover_npm_global_package(
        &self,
        agent: &Agent,
        package_spec: &str,
        manager: &str,
        managed_prefix: &Path,
        env: &Environment,
    ) -> Result<Option<PackageInstallReceipt>, RegistryError> {
        let identity = parse_npx_package_spec(package_spec);
        let prefix_args = |verb: &str| {
            vec![
                verb.to_owned(),
                "--global".into(),
                "--prefix".into(),
                managed_prefix.to_string_lossy().into_owned(),
            ]
        };
        let label = "npm";
        let root_out = run_command(
            manager,
            &prefix_args("root"),
            Self::query_options(env, label),
        )
        .await?;
        let global_root = Self::parse_package_manager_path(label, &root_out)?;
        let prefix_out = run_command(
            manager,
            &prefix_args("prefix"),
            Self::query_options(env, label),
        )
        .await?;
        let global_prefix = Self::parse_package_manager_path(label, &prefix_out)?;
        if !command_path::is_same_resolved_path(&global_prefix, managed_prefix, &self.platform) {
            let homes = install_homes(Some(env));
            let shown = |path: &Path| {
                crate::probe::support::redact_home(&path.display().to_string(), &homes)
            };
            return Err(RegistryError::install_failed(format!(
                "'{label}' reported global prefix {} instead of GOAT's managed prefix {}. It may be a shim that ignores --prefix; put a real npm first on PATH.",
                shown(&global_prefix),
                shown(managed_prefix)
            )));
        }
        let package_root = identity.name.split('/').fold(global_root, |p, s| p.join(s));
        let manifest_path = package_root.join("package.json");
        match tokio::fs::metadata(&manifest_path).await {
            Ok(m) if m.len() <= MAX_PACKAGE_MANIFEST_BYTES => {}
            _ => return Ok(None),
        }
        let Some(manifest) = tokio::fs::read_to_string(&manifest_path)
            .await
            .ok()
            .and_then(|t| decode_npm_manifest(&t))
        else {
            return Ok(None);
        };
        if manifest.name != identity.name || manifest.version != identity.version {
            return Ok(None);
        }
        let Some(command_name) = npm_command_name(&agent.id, &identity.name, &manifest) else {
            return Ok(None);
        };
        let bin_directory = if self.platform == "win32" {
            global_prefix.clone()
        } else {
            global_prefix.join("bin")
        };
        let candidate = bin_directory.join(&command_name);
        let Some(executable) = self.resolve_executable(&candidate.to_string_lossy(), env) else {
            return Ok(None);
        };
        Ok(Some(PackageInstallReceipt {
            package_root: Some(package_root.to_string_lossy().into_owned()),
            package_version: Some(manifest.version),
            ..Self::found_command(
                agent,
                PackageKind::Npx,
                package_spec,
                manager,
                &bin_directory,
                &executable,
            )
        }))
    }

    /// v1 `AcpRegistrySupport.ts:988-1034`: `uv tool list` shows this exact version, and one of the
    /// command candidates is in `uv tool dir --bin`.
    async fn discover_uv_global_package(
        &self,
        agent: &Agent,
        package_spec: &str,
        manager: &str,
        env: &Environment,
    ) -> Result<Option<PackageInstallReceipt>, RegistryError> {
        let identity = parse_uvx_package_spec(package_spec);
        let name = without_extras(&identity.name);
        let label = "uv";
        let listed = run_command(
            manager,
            &["tool".into(), "list".into()],
            Self::query_options(env, label),
        )
        .await?;
        let separators = regex::Regex::new(r"[._-]+").expect("static regex");
        let normalize = |s: &str| separators.replace_all(&s.to_lowercase(), "-").into_owned();
        let wanted = normalize(name);
        let line = regex::Regex::new(r"^(\S+) v(\S+)(?:\s|$)").expect("static regex");
        let installed = listed.split('\n').any(|l| {
            let l = l.strip_suffix('\r').unwrap_or(l);
            line.captures(l)
                .is_some_and(|c| normalize(&c[1]) == wanted && c[2] == identity.version)
        });
        if !installed {
            return Ok(None);
        }
        let dir_out = run_command(
            manager,
            &["tool".into(), "dir".into(), "--bin".into()],
            Self::query_options(env, label),
        )
        .await?;
        let bin_directory = Self::parse_package_manager_path(label, &dir_out)?;
        let mut bin_env = env.clone();
        bin_env.insert("PATH".into(), bin_directory.to_string_lossy().into_owned());
        let executable = package_command_candidates(&agent.id, name)
            .iter()
            .find_map(|c| self.resolve_executable(c, &bin_env));
        Ok(executable.map(|executable| PackageInstallReceipt {
            package_version: Some(identity.version),
            ..Self::found_command(
                agent,
                PackageKind::Uvx,
                package_spec,
                manager,
                &bin_directory,
                &executable,
            )
        }))
    }

    /// v1 `AcpRegistrySupport.ts:1036-1151`: install the package into GOAT's managed prefix (npm
    /// `install --global <spec> --prefix <root>`, uv `tool install --force <spec>` with
    /// `UV_TOOL_DIR`/`UV_TOOL_BIN_DIR`), reusing a matching receipt or existing install.
    pub async fn ensure_global_package(
        &self,
        agent: &Agent,
        kind: PackageKind,
        package_spec: &str,
        env: &Environment,
    ) -> Result<PackageInstallReceipt, RegistryError> {
        let manager_name = package_manager_for(kind.distribution()).unwrap_or("npm");
        let Some(manager_path) = self.resolve_executable(manager_name, env) else {
            return Err(RegistryError::new(
                Reason::RunnerUnavailable,
                format!(
                    "ACP Registry agent {} requires '{manager_name}', but it is not available on this environment's PATH.",
                    agent.id
                ),
            ));
        };
        let manager = manager_path.to_string_lossy().into_owned();
        if kind == PackageKind::Npx && is_volta_shim(&manager_path) {
            return Err(RegistryError::new(
                Reason::RunnerUnavailable,
                format!(
                    "ACP Registry agent {} needs a real npm: the npm on PATH is Volta's shim, which installs into Volta's own toolchain and ignores GOAT's managed prefix. Put a real npm first on PATH.",
                    agent.id
                ),
            ));
        }
        // One install of this agent's package at a time, across its versions (they share the
        // receipt and prefix) and across GOAT processes. The receipt is read under the lock, so a
        // matching one is never returned while another spec installs into the same tree.
        let _lock = self
            .lock_install(agent, &format!("package\0{}\0{}", agent.id, kind.as_str()))
            .await?;
        let receipt = self
            .read_package_receipt(agent, kind, package_spec, &manager)
            .await;
        if kind == PackageKind::Npx
            && let Some(receipt) = receipt.clone()
        {
            return Ok(receipt);
        }
        let package_root = self.package_install_root(agent, kind);
        tokio::fs::create_dir_all(&package_root)
            .await
            .map_err(|_| {
                RegistryError::install_failed(format!(
                    "Could not create the managed install directory for {}.",
                    agent.id
                ))
            })?;
        let package_env = match kind {
            PackageKind::Npx => {
                let mut env = command_path::without_npm_prefix(env, &self.platform);
                env.insert(
                    "npm_config_prefix".into(),
                    package_root.to_string_lossy().into_owned(),
                );
                env
            }
            PackageKind::Uvx => {
                let mut env = env.clone();
                env.insert(
                    "UV_TOOL_DIR".into(),
                    package_root.to_string_lossy().into_owned(),
                );
                env.insert(
                    "UV_TOOL_BIN_DIR".into(),
                    self.package_bin_directory(agent, kind)
                        .to_string_lossy()
                        .into_owned(),
                );
                env
            }
        };
        if receipt.is_some()
            && let Some(installed) = self
                .discover_uv_global_package(agent, package_spec, &manager, &package_env)
                .await?
        {
            return Ok(installed);
        }
        let discover = || async {
            match kind {
                PackageKind::Npx => {
                    self.discover_npm_global_package(
                        agent,
                        package_spec,
                        &manager,
                        &package_root,
                        &package_env,
                    )
                    .await
                }
                PackageKind::Uvx => {
                    self.discover_uv_global_package(agent, package_spec, &manager, &package_env)
                        .await
                }
            }
        };
        if let Some(existing) = discover().await? {
            self.write_package_receipt(&existing).await?;
            return Ok(existing);
        }
        let manager_directory = command_path::manager_bin_directory(&manager_path);
        let install_env =
            command_path::with_preferred_path(&package_env, &manager_directory, &self.platform);
        let args: Vec<String> = match kind {
            PackageKind::Npx => vec![
                "install".into(),
                "--global".into(),
                package_spec.into(),
                "--prefix".into(),
                package_root.to_string_lossy().into_owned(),
            ],
            PackageKind::Uvx => vec![
                "tool".into(),
                "install".into(),
                "--force".into(),
                package_spec.into(),
            ],
        };
        run_command(
            &manager,
            &args,
            RunOptions {
                env: Some(&install_env),
                timeout: Some(PACKAGE_INSTALL_TIMEOUT),
                truncated_reason: Reason::InstallFailed,
                label: Some(manager_name),
                ..RunOptions::default()
            },
        )
        .await?;
        let Some(installed) = discover().await? else {
            return Err(RegistryError::install_failed(format!(
                "ACP Registry installed {package_spec}, but could not resolve its global command."
            )));
        };
        self.write_package_receipt(&installed).await?;
        Ok(installed)
    }
}
