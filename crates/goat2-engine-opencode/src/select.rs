//! Runtime identification, ported from `apps/engine-helper/src/engines/opencode2/select.ts:1-130`.

use std::sync::OnceLock;
use std::time::Duration;

use regex::Regex;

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

/// The installed CLI's generation: `<binary> <args> --version` in `cwd` with the instance env,
/// 10 s, 64 KiB of stdout (local branch of `selectOpenCodeRuntime`, select.ts:72-94; the helper's
/// fixed error text so neither the command line nor its output leaks).
pub(crate) async fn local(
    launch: Option<&goat2_engine_api::LaunchSpec>,
    cwd: Option<&std::path::Path>,
) -> Result<Probed, &'static str> {
    let program = launch
        .and_then(|spec| spec.binary.clone())
        .filter(|binary| !binary.as_os_str().is_empty())
        .unwrap_or_else(|| "opencode".into());
    let mut command = goat2_engine_sdk::process::Launch::new(program).without_host_identity();
    if let Some(spec) = launch {
        command.args.extend(spec.args.iter().map(Into::into));
        command
            .env_set
            .extend(spec.env.iter().map(|(k, v)| (k.into(), v.into())));
    }
    command.args.push("--version".into());
    command.cwd = cwd.map(std::path::Path::to_path_buf);
    cached_local(&command, probe_local(&command)).await
}

async fn cached_local(
    command: &goat2_engine_sdk::process::Launch,
    probe: impl Future<Output = Result<Probed, &'static str>>,
) -> Result<Probed, &'static str> {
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
            FAILED,
            probe,
        )
        .await
}

const FAILED: &str = "Unable to determine OpenCode version from `opencode --version` output.";

async fn probe_local(command: &goat2_engine_sdk::process::Launch) -> Result<Probed, &'static str> {
    use tokio::io::AsyncReadExt as _;
    let mut child = goat2_engine_sdk::process::ChildProcess::spawn(command).map_err(|_| FAILED)?;
    let Some(stdout) = child.take_stdout() else {
        child.kill_group();
        return Err(FAILED);
    };
    let read = async {
        let mut bytes = Vec::new();
        stdout
            .take(64 * 1024)
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| FAILED)?;
        if !child.wait().await.is_ok_and(|status| status.success()) {
            return Err(FAILED);
        }
        Ok::<_, &'static str>(String::from_utf8_lossy(&bytes).into_owned())
    };
    let stdout = tokio::time::timeout(Duration::from_secs(10), read).await;
    child.shutdown().await;
    let stdout = stdout.map_err(|_| FAILED)??;
    classify_cli(&stdout)
        .or_else(|| classify_cli(&child.stderr_tail()))
        .ok_or(FAILED)
}

#[cfg(test)]
#[path = "select_tests.rs"]
mod tests;
