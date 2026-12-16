//! OpenCode 1.x server connection and health verification.

use std::{path::PathBuf, sync::Arc, time::Duration};

use goat2_engine_api::{EngineError, agent_memory_limit::MemoryLimit};
use regex::Regex;

use crate::{
    runtime::{
        http::{Http, Request},
        server::{
            DEFAULT_STARTUP_TIMEOUT, ExternalHandle, OwnedLaunch, SharedServer, launch_owned,
        },
    },
    seam::ExternalServer,
};

pub(crate) struct V1Server {
    pub server: SharedServer,
    pub http: Http,
    pub version: String,
}

// encodeURIComponent as used by @opencode-ai/sdk's createOpencodeClient.
fn directory_header(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            use std::fmt::Write;
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

/// Port of `apps/engine-helper/src/engines/opencode/runtime.ts:74-239`.
pub(crate) async fn open(
    cwd: PathBuf,
    launch: Option<crate::select::Cli>,
    external: Option<ExternalServer>,
    skill_dirs: &[String],
    memory_limit: MemoryLimit,
) -> Result<V1Server, EngineError> {
    let server: SharedServer =
        if let Some(target) = external.filter(|target| !target.url.trim().is_empty()) {
            let url = target.url.trim();
            Http::new(url, None).map_err(|error| EngineError::StartFailed(error.to_string()))?;
            Arc::new(ExternalHandle::new(url, target.password))
        } else {
            let from_launch = |key: &str| {
                launch
                    .as_ref()
                    .and_then(|cli| cli.spec.env.get(key))
                    .cloned()
            };
            let inherited_password = std::env::var("OPENCODE_SERVER_PASSWORD").ok();
            let password = from_launch("OPENCODE_SERVER_PASSWORD")
                .or(inherited_password)
                .filter(|value| !value.is_empty());
            let config = from_launch("OPENCODE_CONFIG_CONTENT");
            let inherited_config = std::env::var("OPENCODE_CONFIG_CONTENT").ok();
            let content = super::config::resolve_config_content(
                config.as_deref(),
                inherited_config.as_deref(),
                skill_dirs,
            );
            let options = OwnedLaunch {
                cwd: cwd.clone(),
                launch,
                env_remove: vec![],
                env_set: vec![("OPENCODE_CONFIG_CONTENT".into(), content)],
                password,
                password_env: "OPENCODE_SERVER_PASSWORD",
                strict_announcement: true,
                startup_timeout: DEFAULT_STARTUP_TIMEOUT,
                memory_limit,
            };
            Arc::new(
                launch_owned(options)
                    .await
                    .map_err(|error| EngineError::StartFailed(error.to_string()))?,
            )
        };
    let result = async {
        let http = Http::new(server.url(), Some(server.password()))
            .and_then(|http| {
                http.with_header(
                    "x-opencode-directory",
                    &directory_header(&cwd.to_string_lossy()),
                )
            })
            .map_err(|error| EngineError::StartFailed(error.to_string()))?;
        let health = http
            .call(Request::get("/global/health").timeout(Duration::from_secs(5)))
            .await
            .map_err(|error| {
                let message = if error.is_auth() {
                    "OpenCode server rejected authentication. Check the server URL and password."
                } else {
                    "OpenCode 1.x server version could not be verified"
                };
                EngineError::StartFailed(message.into())
            })?;
        let version = health
            .get("version")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let valid = Regex::new(r"^1\.\d+\.\d+(?:[-+][\w.-]+)?$")
            .is_ok_and(|pattern| pattern.is_match(version));
        if health.get("healthy").and_then(|value| value.as_bool()) != Some(true) || !valid {
            return Err(EngineError::StartFailed(
                "OpenCode 1.x server version could not be verified".into(),
            ));
        }
        Ok((http, version.to_owned()))
    }
    .await;
    match result {
        Ok((http, version)) => Ok(V1Server {
            server,
            http,
            version,
        }),
        Err(error) => {
            server.close().await;
            Err(error)
        }
    }
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod tests;
