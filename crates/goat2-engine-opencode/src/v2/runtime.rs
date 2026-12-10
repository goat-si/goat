//! Server startup and the single OpenCode 2 event stream.
//!
//! Ported from `apps/engine-helper/src/engines/opencode2/runtime.ts:179-396`.

use std::{path::PathBuf, sync::Arc, time::Duration};

use goat2_engine_api::{LaunchSpec, agent_memory_limit::MemoryLimit};
use serde_json::Value;

use crate::{
    runtime::{
        http::{Http, HttpError, Request},
        server::{self, ExternalHandle, OwnedLaunch, SharedServer},
        sse::{SseEvent, SseStream},
    },
    seam::ExternalServer,
};

use super::config_content;

const STARTUP: Duration = Duration::from_secs(15);
const SILENCE: Duration = Duration::from_secs(45);

pub(super) struct Options {
    pub cwd: PathBuf,
    pub launch: Option<LaunchSpec>,
    pub external: Option<ExternalServer>,
    pub skill_dirs: Vec<String>,
    pub session: bool,
}

pub(super) struct Runtime {
    pub server: SharedServer,
    pub http: Http,
    pub version: String,
    stream: Option<SseStream>,
    failed: bool,
}

/// `classify` is the core slice's version selector; requiring the exact returned version prevents
/// accepting text around a version in `/api/info`.
pub(super) async fn connect(
    options: Options,
    classify: fn(&str) -> Option<(bool, String)>,
) -> Result<Runtime, String> {
    let pending = async {
        let server: SharedServer = if let Some(external) = options.external {
            Arc::new(ExternalHandle::new(external.url, external.password))
        } else {
            let password = server::random_password();
            let mut env_set = vec![("OPENCODE_PASSWORD".into(), password.clone())];
            if options.skill_dirs.iter().any(|dir| !dir.trim().is_empty()) {
                let base = options
                    .launch
                    .as_ref()
                    .and_then(|launch| launch.env.get("OPENCODE_CONFIG_CONTENT"))
                    .cloned()
                    .or_else(|| std::env::var("OPENCODE_CONFIG_CONTENT").ok())
                    .unwrap_or_else(|| "{}".into());
                env_set.push((
                    "OPENCODE_CONFIG_CONTENT".into(),
                    config_content::resolve(&base, &options.skill_dirs),
                ));
            }
            Arc::new(
                server::launch_owned(OwnedLaunch {
                    cwd: options.cwd,
                    launch: options.launch,
                    env_remove: vec!["OPENCODE_SERVER_PASSWORD".into()],
                    env_set,
                    password,
                    strict_announcement: true,
                    startup_timeout: STARTUP,
                    memory_limit: if options.session {
                        MemoryLimit::Own
                    } else {
                        MemoryLimit::None
                    },
                })
                .await
                .map_err(|error| error.to_string())?,
            )
        };
        let http =
            Http::new(server.url(), Some(server.password())).map_err(|error| error.to_string())?;
        let started = async {
            let info = http
                .send(Request::get("/api/info"))
                .await
                .map_err(|error| error.to_string())?;
            if info.status != 200 || info.content_type.as_deref() != Some("application/json") {
                return Err("OpenCode 2 server version could not be verified".into());
            }
            let info = info
                .json()
                .map_err(|_| "OpenCode 2 server version could not be verified".to_owned())?;
            let version = info
                .get("version")
                .and_then(Value::as_str)
                .ok_or_else(|| "OpenCode 2 server version could not be verified".to_owned())?;
            if !classify(version).is_some_and(|(is_v2, classified)| is_v2 && classified == version)
            {
                return Err("OpenCode 2 server version could not be verified".into());
            }
            let stream = http
                .sse_strict(Request::get("/api/event"))
                .await
                .map_err(|error| error.to_string())?;
            Ok((version.to_owned(), stream))
        };
        let result = tokio::select! {
            result = started => result,
            _ = server.exited() => Err("OpenCode 2 server exited unexpectedly".into()),
        };
        match result {
            Ok((version, stream)) => Ok(Runtime {
                server,
                http,
                version,
                stream: Some(stream),
                failed: false,
            }),
            Err(error) => {
                server.close().await;
                Err(error)
            }
        }
    };
    tokio::time::timeout(STARTUP, pending)
        .await
        .map_err(|_| "OpenCode 2 startup cancelled or timed out".to_owned())?
}

impl Runtime {
    /// Wait for the next event, failing on EOF, process exit or a 45-second wait. This is not yet
    /// the helper's continuously armed raw-activity timer; the session must not wire it as parity.
    pub(super) async fn next(&mut self) -> Result<SseEvent, String> {
        let Some(stream) = self.stream.as_mut() else {
            return Err("OpenCode 2 event stream is not active".into());
        };
        let result = tokio::select! {
            _ = self.server.exited() => Err("OpenCode 2 server exited unexpectedly".to_owned()),
            next = tokio::time::timeout(SILENCE, stream.next()) => match next {
                Ok(Some(Ok(event))) => Ok(event),
                Ok(Some(Err(_))) | Err(_) => Err("OpenCode 2 event stream failed".into()),
                Ok(None) => Err("OpenCode 2 event stream ended unexpectedly".into()),
            },
        };
        if result.is_err() {
            self.stream = None;
            self.failed = true;
        }
        result
    }

    /// A new subscription is legal only after the preceding stream failed.
    pub(super) async fn reconnect(&mut self) -> Result<(), HttpError> {
        if !self.failed || self.stream.is_some() {
            return Err(HttpError::Connect);
        }
        let stream = tokio::select! {
            result = self.http.sse_strict(Request::get("/api/event").timeout(STARTUP)) => result?,
            _ = self.server.exited() => return Err(HttpError::Connect),
        };
        self.stream = Some(stream);
        self.failed = false;
        Ok(())
    }

    pub(super) async fn close(&mut self) {
        self.stream = None;
        self.failed = false;
        self.server.close().await;
    }

    /// The session found the stream unusable (an event that is not JSON: the SDK's decoder threw
    /// `MalformedResponse`), so stop reading it; a reconnect is then allowed.
    pub(super) fn abandon_stream(&mut self) {
        self.stream = None;
        self.failed = true;
    }
}

#[cfg(test)]
#[path = "runtime_tests.rs"]
mod tests;
