//! Runtime identification, ported from `apps/engine-helper/src/engines/opencode2/select.ts:1-130`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use goat2_engine_api::LaunchSpec;
use goat2_engine_sdk::process::Launch;
use regex::Regex;

use crate::common::failures::{FailureSignal, failure_category};
use crate::runtime::http::{Http, HttpError, Reply, Request};
use crate::seam::ExternalServer;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Generation {
    V1,
    V2,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Probed {
    pub generation: Generation,
    pub version: String,
}

fn parse_version(version: &str) -> Option<Probed> {
    static SEMVER: OnceLock<Option<Regex>> = OnceLock::new();
    let re = SEMVER.get_or_init(|| Regex::new(r"^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$").ok()).as_ref()?;
    let trimmed = version.trim().strip_prefix('v').unwrap_or(version.trim());
    let suffix = trimmed.find(['-', '+']).unwrap_or(trimmed.len());
    let mut parts: Vec<_> = trimmed[..suffix]
        .split('.')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect();
    while !parts.is_empty() && parts.len() < 3 {
        parts.push("0");
    }
    let normalized = format!("{}{}", parts.join("."), &trimmed[suffix..]);
    let captures = re.captures(&normalized)?;
    if captures.get(4).is_some_and(|s| {
        s.as_str().split('.').any(|part| {
            part.len() > 1 && part.starts_with('0') && part.bytes().all(|b| b.is_ascii_digit())
        })
    }) {
        return None;
    }
    let mut numbers = [0_u64; 3];
    for (index, number) in numbers.iter_mut().enumerate() {
        *number = captures.get(index + 1)?.as_str().parse().ok()?;
        if *number > 9_007_199_254_740_991 {
            return None;
        }
    }
    Some(Probed {
        generation: if numbers[0] >= 2 {
            Generation::V2
        } else {
            Generation::V1
        },
        version: version.to_owned(),
    })
}

/// Implements `classifyOpenCodeCliVersion` (`select.ts:28-32`).
pub(crate) fn classify_cli(output: &str) -> Option<Probed> {
    static TOKEN: OnceLock<Option<Regex>> = OnceLock::new();
    let re = TOKEN.get_or_init(|| Regex::new(r"v?(\d+\.\d+\.\d+(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?)").ok()).as_ref()?;
    for capture in re.captures_iter(output) {
        let full = capture.get(0)?;
        let before = output[..full.start()].chars().next_back();
        let after = &output[full.end()..];
        if before.is_some_and(|c| c.is_ascii_alphanumeric() || "_.+-".contains(c)) {
            continue;
        }
        let mut chars = after.chars();
        if chars.next().is_some_and(|c| {
            c.is_ascii_alphanumeric()
                || "_+-".contains(c)
                || (c == '.' && chars.next().is_some_and(|c| c.is_ascii_alphanumeric()))
        }) {
            continue;
        }
        return parse_version(capture.get(1)?.as_str());
    }
    None
}

/// Implements `classifyOpenCodeProbeResponse` (`select.ts:34-44`).
fn classify_response(path: &str, reply: &Reply) -> Option<Probed> {
    if reply.status != 200 || reply.content_type.as_deref() != Some("application/json") {
        return None;
    }
    let data = reply.json().ok()?;
    let valid = if path == "/api/info" {
        data.get("pid")
            .and_then(serde_json::Value::as_i64)
            .is_some()
            || data
                .get("pid")
                .and_then(serde_json::Value::as_u64)
                .is_some()
    } else {
        data.get("healthy").and_then(serde_json::Value::as_bool) == Some(true)
    };
    if !valid {
        return None;
    }
    parse_version(data.get("version")?.as_str()?)
}

/// External branch of `selectOpenCodeRuntime` (`select.ts:97-130`); errors never include server data.
pub(crate) async fn external(server: &ExternalServer) -> Result<Probed, &'static str> {
    let http = Http::new(&server.url, Some(&server.password)).map_err(|err| match err {
        crate::runtime::http::HttpError::InsecureCredentials => {
            "Refusing to send OpenCode server credentials over plaintext http:// to a non-loopback host; use https://."
        }
        _ => "The OpenCode server URL is not a valid http:// or https:// URL.",
    })?;
    for path in ["/api/info", "/global/health"] {
        let request = Request::get(path)
            .stop_at_unauthorized()
            .timeout(Duration::from_secs(5))
            .max_bytes(4 * 1024 * 1024);
        match http.send(request).await {
            Ok(reply) if reply.status == 401 => {
                return Err("401 Unauthorized: the OpenCode server rejected the password.");
            }
            Ok(reply) => {
                if let Some(version) = classify_response(path, &reply) {
                    return Ok(version);
                }
            }
            Err(HttpError::TooLarge) => continue,
            Err(_) => return Err("Couldn't reach the OpenCode server."),
        }
    }
    Err("The server did not identify itself as OpenCode.")
}

/// The selected executable and the untried portion of the same child PATH.
/// A configured path has no alternatives. Never restart a launch from the top
/// of PATH after the version check, even when the server uses a scratch cwd.
#[derive(Clone, Default)]
pub(crate) struct Cli {
    pub spec: LaunchSpec,
    selected: Option<Probed>,
    remaining: std::collections::VecDeque<PathBuf>,
    version_cwd: Option<PathBuf>,
    /// A check passes over later copies that macOS would ask about.
    pub is_check: bool,
}

impl std::fmt::Debug for Cli {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Cli")
            .field("selected", &self.selected.is_some())
            .finish_non_exhaustive()
    }
}

impl From<LaunchSpec> for Cli {
    fn from(spec: LaunchSpec) -> Self {
        Self {
            spec,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Failure {
    Missing,
    Broken(Option<String>),
    Rejected,
    Timeout,
}

impl Failure {
    pub fn installed(&self) -> bool {
        !matches!(self, Self::Missing)
    }

    pub fn message(&self, fallback: &str) -> String {
        match self {
            Self::Broken(Some(cause)) => format!("{fallback}\n{cause}"),
            _ => fallback.to_owned(),
        }
    }
}

/// A provider refusal (including authentication) is not a broken shim.
pub(crate) fn rejected(text: &str) -> bool {
    !text.is_empty()
        && failure_category(&FailureSignal {
            text: Some(text),
            ..Default::default()
        })
        .is_some()
}

/// The factory and standalone probes share the same version check. A failed
/// selection ends the probe, including on timeout (never try a second probe).
pub(crate) async fn local(launch: &mut Option<Cli>, cwd: Option<&Path>) -> Result<Probed, Failure> {
    let cli = launch.get_or_insert_with(Cli::default);
    if let Some(selected) = &cli.selected {
        return Ok(selected.clone());
    }
    cli.version_cwd = cwd.map(Path::to_path_buf);
    cli.advance().await
}

impl Cli {
    pub fn first_program(&self) -> Option<PathBuf> {
        self.version_command().cli_candidates().next()
    }

    fn version_command(&self) -> Launch {
        let program = self
            .spec
            .binary
            .clone()
            .filter(|binary| !binary.as_os_str().is_empty())
            .unwrap_or_else(|| "opencode".into());
        let mut command = Launch::new(program).without_host_identity();
        command.args.extend(self.spec.args.iter().map(Into::into));
        command
            .env_set
            .extend(self.spec.env.iter().map(|(k, v)| (k.into(), v.into())));
        command.args.push("--version".into());
        command.cwd.clone_from(&self.version_cwd);
        crate::runtime::suppress_linux_dbus_autolaunch(&mut command);
        command
    }

    /// On a pre-announcement exit a new candidate must speak the generation
    /// already chosen for this server's configuration and authentication.
    async fn advance(&mut self) -> Result<Probed, Failure> {
        let mut failure = Failure::Missing;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let mut command = self.version_command();
        if self.selected.is_none() {
            let copies = command.cli_candidates();
            self.remaining = if self.is_check {
                goat2_engine_api::macos_asks::for_a_check(copies).collect()
            } else {
                copies.collect()
            };
        }
        if self.selected.is_some() || self.remaining.len() > 1 {
            // An unselected executable gets only the version request. Preserve
            // the child PATH and cwd, never the instance's argument values.
            command.args = vec!["--version".into()];
            goat2_engine_api::cli::scrub_probe_credentials(
                &mut command.env_set,
                &mut command.env_remove,
            );
        }
        while let Some(program) = self.remaining.pop_front() {
            if tokio::time::Instant::now() >= deadline {
                return Err(Failure::Timeout);
            }
            command.program = program;
            match cached_local(&command, probe_local(&command, deadline)).await {
                Ok(found)
                    if self
                        .selected
                        .as_ref()
                        .is_none_or(|s| s.generation == found.generation) =>
                {
                    self.spec.binary = Some(command.program);
                    self.selected = Some(found.clone());
                    return Ok(found);
                }
                Ok(_) | Err(Failure::Missing) => continue,
                Err(error @ (Failure::Rejected | Failure::Timeout)) => return Err(error),
                Err(error @ Failure::Broken(_)) => {
                    if !matches!(failure, Failure::Broken(Some(_))) {
                        failure = error;
                    }
                }
            }
        }
        Err(failure)
    }
}

async fn cached_local(
    command: &Launch,
    probe: impl Future<Output = Result<Probed, Failure>>,
) -> Result<Probed, Failure> {
    use goat2_engine_api::version_cache::VersionCache;
    static VERSIONS: VersionCache<Probed> = VersionCache::empty();
    let resolve = || {
        if command.args.len() == 1 {
            command.direct_executable()
        } else {
            None
        }
    };
    VERSIONS
        .probe(
            resolve,
            (&command.program, &command.env_set, &command.cwd),
            Failure::Broken(None),
            probe,
        )
        .await
}

async fn probe_local(command: &Launch, deadline: tokio::time::Instant) -> Result<Probed, Failure> {
    use tokio::io::AsyncReadExt as _;
    const MAX_OUTPUT: u64 = 64 * 1024;
    let mut child = goat2_engine_sdk::process::ChildProcess::spawn(command).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            Failure::Missing
        } else {
            Failure::Broken(None)
        }
    })?;
    let read = async {
        let stdout = child.take_stdout()?;
        let mut bytes = Vec::new();
        stdout
            .take(MAX_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .await
            .ok()?;
        if bytes.len() as u64 > MAX_OUTPUT {
            return None;
        }
        Some((bytes, child.wait().await.ok()?.success()))
    };
    let output = tokio::time::timeout_at(deadline, read).await;
    child.shutdown().await;
    let stderr = child.stderr_tail();
    let output = output.map_err(|_| Failure::Timeout)?;
    let failed = Failure::Broken(goat2_engine_api::cli::node_startup_cause(&stderr));
    let Some((bytes, success)) = output else {
        return Err(failed);
    };
    let stdout = String::from_utf8_lossy(&bytes);
    if rejected(&stderr) || rejected(&stdout) {
        return Err(Failure::Rejected);
    }
    if !success || matches!(failed, Failure::Broken(Some(_))) {
        return Err(failed);
    }
    classify_cli(&stdout)
        .or_else(|| classify_cli(&stderr))
        .ok_or(failed)
}

pub(crate) fn with_startup_cause(fallback: &str, detail: &str) -> String {
    goat2_engine_api::cli::node_startup_cause(detail).map_or_else(
        || fallback.to_owned(),
        |cause| format!("{fallback}\n{cause}"),
    )
}

impl Cli {
    /// Direct launches (without factory selection) use the final server environment.
    pub fn prepare_server(&mut self, command: &mut Launch) -> Option<()> {
        if self.selected.is_none() {
            let mut paths = command.cli_candidates();
            command.program = paths.next()?;
            self.remaining = paths.collect();
        }
        Some(())
    }

    pub async fn next_server(&mut self) -> Result<PathBuf, Failure> {
        if self.selected.is_none() {
            return self.remaining.pop_front().ok_or(Failure::Missing);
        }
        self.advance().await?;
        self.spec.binary.clone().ok_or(Failure::Missing)
    }
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
