//! The `forge.providers` answer (`apps/forge-helper/src/drivers/registry.ts` `getProviderStatus`): every provider
//! the helper knows, in its registry order, with the admitted provider's own entry and every other
//! provider's entry as its adapter answers without a credential.
//!
//! Those other entries belong to other lanes' providers; this reproduces what the helper answered:
//! static entries, and the `gh`, `glab` and `origin` version probes run with the helper child's
//! environment allowlist, a 5 second limit and bounded output. One difference is deliberate: the
//! helper's GitLab adapter said "credentialed reads are unavailable until redirect safety is verified"
//! until a redirect proof run against `glab` passed, because its reads went through `glab`. Native
//! GitLab reads go over HTTP and need no such proof, so the GitLab entry carries no detail here, as
//! the native GitLab backend's own entry does (`gitlab/status.rs`).

use crate::forge::fenced_starts;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;

use super::super::super::NativeProvider;
use crate::forge::ForgeError;

const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// One finished version probe.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::forge::native::providers) struct ProbeOutput {
    /// The program ran and exited 0 within the limit.
    pub success: bool,
    pub stdout: String,
}

/// Runs a program the way the helper's process port did; injectable for tests.
#[async_trait]
pub(in crate::forge::native::providers) trait Prober:
    Send + Sync
{
    async fn run(
        &self,
        program: &Path,
        args: &[&str],
        cwd: &Path,
        env: &[(&str, &str)],
        max_output: usize,
    ) -> ProbeOutput;
    /// The executable a bare command name resolves to on `PATH` (GitLab's binary lookup).
    fn resolve(&self, command: &str) -> Option<PathBuf>;
}

/// The real process port.
pub(in crate::forge::native::providers) struct SystemProber;

/// No CLI installed (contract replays: the helper was recorded with an empty PATH).
#[cfg(test)]
pub(in crate::forge::native::providers) struct NoCli;

#[cfg(test)]
#[async_trait]
impl Prober for NoCli {
    async fn run(
        &self,
        _program: &Path,
        _args: &[&str],
        _cwd: &Path,
        _env: &[(&str, &str)],
        _max: usize,
    ) -> ProbeOutput {
        ProbeOutput::default()
    }
    fn resolve(&self, _command: &str) -> Option<PathBuf> {
        None
    }
}

fn allowed_env() -> Vec<(String, String)> {
    crate::forge::child_env::ALLOWED_ENV_VARS
        .iter()
        .filter_map(|name| {
            std::env::var(name)
                .ok()
                .map(|value| ((*name).to_owned(), value))
        })
        .collect()
}

#[async_trait]
impl Prober for SystemProber {
    async fn run(
        &self,
        program: &Path,
        args: &[&str],
        cwd: &Path,
        env: &[(&str, &str)],
        max_output: usize,
    ) -> ProbeOutput {
        let configure = |command: &mut std::process::Command| {
            command
                .args(args)
                .current_dir(cwd)
                .env_clear()
                .envs(allowed_env())
                .envs(env.iter().copied());
            goat2_engine_api::spawn_guard::NoConsoleWindow::no_console_window(command);
        };
        let plain = |command: &mut tokio::process::Command| {
            command
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
                .map(|child| (child, goat2_engine_api::spawn_guard::ProcessTree::default()))
        };
        let started = fenced_starts::start(program, cwd, &[], false, configure, plain).await;
        let Ok(started) = started else {
            return ProbeOutput::default();
        };
        let mut child = started.ignore_errors().child;
        let run = async {
            let mut stdout = Vec::new();
            if let Some(pipe) = child.stdout.take() {
                let mut limited = pipe.take(max_output as u64);
                let _ = limited.read_to_end(&mut stdout).await;
            }
            let status = child.wait().await.ok();
            (status, stdout)
        };
        match tokio::time::timeout(PROBE_TIMEOUT, run).await {
            Ok((Some(status), stdout)) => ProbeOutput {
                success: status.success(),
                stdout: String::from_utf8_lossy(&stdout).into_owned(),
            },
            _ => ProbeOutput::default(),
        }
    }

    fn resolve(&self, command: &str) -> Option<PathBuf> {
        resolve_in(&std::env::var_os("PATH")?, command, cfg!(windows))
    }
}

/// The executable ~command~ names on the search path ~path~: an executable regular file named
/// ~command~, or ~command.exe~ on Windows (where ~glab~ installs as ~glab.exe~, as the native GitLab
/// resolver ~gitlab/cli_auth.rs~ ~Glab::resolve~ already expects).
fn resolve_in(path: &std::ffi::OsStr, command: &str, windows: bool) -> Option<PathBuf> {
    let names: Vec<String> = if windows && !command.to_ascii_lowercase().ends_with(".exe") {
        vec![format!("{command}.exe"), command.to_owned()]
    } else {
        vec![command.to_owned()]
    };
    goat2_engine_api::path_env::split_paths(path)
        .filter(|dir| !dir.as_os_str().is_empty())
        .find_map(|dir| {
            names.iter().find_map(|name| {
                let candidate = dir.join(name);
                let metadata = std::fs::metadata(&candidate).ok()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if metadata.permissions().mode() & 0o111 == 0 {
                        return None;
                    }
                }
                if !metadata.is_file() {
                    return None;
                }
                std::fs::canonicalize(&candidate).ok()
            })
        })
}

fn unauthenticated_entry(kind: &str, label: &str, hint: &str) -> Value {
    json!({"kind": kind, "label": label, "status": "available", "version": null, "installHint": hint, "detail": null,
        "auth": {"status": "unauthenticated", "account": null, "host": null, "detail": null}})
}

fn unknown_auth(host: Option<&str>) -> Value {
    json!({"status": "unknown", "account": null, "host": host, "detail": null})
}

async fn github(prober: &dyn Prober, cwd: &Path) -> Value {
    let probe = prober
        .run(
            Path::new("gh"),
            &["--version"],
            cwd,
            &[("GH_PROMPT_DISABLED", "1")],
            8_000,
        )
        .await;
    let text = if probe.success {
        probe.stdout.as_str()
    } else {
        ""
    };
    let version =
        regex::Regex::new(r"^gh version (\d+(?:\.\d+){1,3}(?:[-+][a-zA-Z0-9.-]+)?)(?:\s|$)")
            .ok()
            .and_then(|pattern| pattern.captures(text))
            .and_then(|captures| captures.get(1))
            .map(|version| version.as_str().to_owned());
    json!({"kind": "github", "label": "GitHub", "executable": "gh",
        "status": if probe.success { "available" } else { "missing" }, "version": version,
        "installHint": "Install GitHub CLI from https://cli.github.com/.", "detail": null, "auth": unknown_auth(None)})
}

async fn cursor_origin(prober: &dyn Prober, cwd: &Path) -> Value {
    let probe = prober
        .run(Path::new("origin"), &["--version"], cwd, &[], 4_096)
        .await;
    json!({"kind": "cursor-origin", "label": "Cursor Origin", "executable": "origin",
        "status": if probe.success { "available" } else { "missing" }, "version": null,
        "installHint": "Install the Origin CLI.", "detail": null, "auth": unknown_auth(Some("origin.cursor.com"))})
}

async fn gitlab(prober: &dyn Prober) -> Value {
    let mut version: Option<String> = None;
    let mut installed = false;
    if let Some(path) = prober.resolve("glab") {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let probe = prober.run(&path, &["--version"], &cwd, &[], 4_096).await;
        let text = probe.stdout.trim().to_owned();
        if probe.success && !text.is_empty() {
            installed = true;
            let pattern = regex::Regex::new(r"(?i)^glab version [\w. +()-]{1,100}$").ok();
            version = pattern
                .filter(|pattern| pattern.is_match(&text))
                .map(|_| text);
        }
    }
    json!({"kind": "gitlab", "label": "GitLab", "executable": "glab",
        "status": if installed { "available" } else { "missing" }, "version": version,
        "installHint": "Install the GitLab command-line tool (`glab`).", "detail": null, "auth": unknown_auth(None)})
}

/// The full provider list with `own` in `kind`'s place.
pub(in crate::forge::native::providers) async fn list_with(
    prober: &dyn Prober,
    kind: NativeProvider,
    own: Value,
    cwd: Option<&str>,
) -> Result<Value, ForgeError> {
    let cwd = match cwd {
        Some(cwd) => PathBuf::from(cwd),
        None => std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/")),
    };
    let mut entries = Vec::with_capacity(7);
    for provider in [
        NativeProvider::Github,
        NativeProvider::CursorOrigin,
        NativeProvider::Gitlab,
        NativeProvider::Gitcafe,
        NativeProvider::Forgejo,
        NativeProvider::Bitbucket,
        NativeProvider::AzureDevops,
    ] {
        if provider == kind {
            entries.push(own.clone());
            continue;
        }
        entries.push(match provider {
            NativeProvider::Github => github(prober, &cwd).await,
            NativeProvider::CursorOrigin => cursor_origin(prober, &cwd).await,
            NativeProvider::Gitlab => gitlab(prober).await,
            NativeProvider::Gitcafe => json!({"kind": "gitcafe", "label": "GitCafe", "status": "available", "version": null,
                "installHint": "Configure a GitCafe token.", "detail": null, "auth": unknown_auth(None)}),
            NativeProvider::Forgejo => unauthenticated_entry("forgejo", "Forgejo / Gitea", "Add a Forgejo or Gitea token for this server."),
            NativeProvider::Bitbucket => unauthenticated_entry("bitbucket", "Bitbucket", "Add a Bitbucket token for this server."),
            NativeProvider::AzureDevops => unauthenticated_entry(
                "azure-devops",
                "Azure DevOps",
                "Run `az login`, set AZURE_DEVOPS_EXT_PAT, or add an Azure DevOps token for this server.",
            ),
        });
    }
    Ok(Value::Array(entries))
}

/// A recorded helper entry as native forge answers it: the GitLab entry without the helper's
/// redirect-safety detail (see the module comment). Recorded fixtures stay byte-identical.
#[cfg(test)]
pub(super) fn native_view(recorded: &Value) -> Value {
    let mut entry = recorded.clone();
    if entry["kind"] == "gitlab" {
        entry["detail"] = Value::Null;
    }
    entry
}

#[cfg(test)]
pub(in crate::forge::native::providers) mod test_support {
    use super::*;

    pub struct Scripted(pub bool);

    #[async_trait]
    impl Prober for Scripted {
        async fn run(
            &self,
            program: &Path,
            _: &[&str],
            _: &Path,
            _: &[(&str, &str)],
            _: usize,
        ) -> ProbeOutput {
            if !self.0 {
                return ProbeOutput::default();
            }
            let stdout = match program.file_name().and_then(|s| s.to_str()) {
                Some("gh") => "gh version 2.42.1\n",
                Some("glab") => "glab version 1.42.0\n",
                _ => "origin 1.2.3\n",
            };
            ProbeOutput {
                success: true,
                stdout: stdout.to_owned(),
            }
        }
        fn resolve(&self, command: &str) -> Option<PathBuf> {
            self.0.then(|| PathBuf::from(format!("/fake/{command}")))
        }
    }

    pub fn assert_list(list: &Value, own_kind: &str, installed: bool) {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../tests/fixtures/forge-contract/v1-wire/provider-statuses.json"
        ))
        .unwrap();
        let expected = fixture[if installed { "installed" } else { "missing" }]
            .as_array()
            .unwrap();
        let actual = list.as_array().expect("status list");
        assert_eq!(actual.len(), 7);
        for (item, reference) in actual.iter().zip(expected) {
            assert_eq!(item["kind"], reference["kind"]);
            if item["kind"] != own_kind {
                assert_eq!(item, &super::native_view(reference), "{}", item["kind"]);
            }
        }
    }
}

#[cfg(test)]
#[path = "statuses_tests.rs"]
mod tests;
