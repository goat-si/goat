use super::*;

pub(super) fn default_cwd() -> Result<String, String> {
    if cfg!(windows) {
        windows_default_cwd(crate::config::home_dir(), std::env::current_dir)
    } else {
        Ok(std::env::var("HOME").unwrap_or_else(|_| "/".to_owned()))
    }
}

fn windows_default_cwd(
    home: Option<PathBuf>,
    current_dir: impl FnOnce() -> std::io::Result<PathBuf>,
) -> Result<String, String> {
    let qualified = |path: PathBuf| {
        path.to_str()
            .filter(|_| path.is_absolute())
            .map(str::to_owned)
    };
    // A slash without a drive prefix is not an absolute Windows working directory.
    home.and_then(qualified)
        .or_else(|| current_dir().ok().and_then(qualified))
        .ok_or_else(|| "Could not find an absolute Windows working directory.".to_owned())
}

#[cfg(all(test, windows))]
mod default_cwd_tests {
    use super::*;

    #[test]
    fn uses_the_qualified_windows_profile_for_the_default_cwd() {
        let profile = r"C:\Users\QA User";
        let cwd = windows_default_cwd(Some(PathBuf::from(profile)), || {
            panic!("a valid profile should not need a fallback")
        });
        assert_eq!(cwd.as_deref(), Ok(profile));
    }

    #[test]
    fn falls_back_to_the_process_directory_when_the_home_lacks_a_drive() {
        let process_dir = r"D:\GOAT QA";
        let cwd = windows_default_cwd(Some(PathBuf::from("/")), || Ok(PathBuf::from(process_dir)));
        assert_eq!(cwd.as_deref(), Ok(process_dir));
    }
}

/// Authenticated endpoint serving ephemeral, line-preserving redacted code cell scripts
/// referenced by `RequestOpened.code_cell_approval.script_blob_id` (`D-2026-12-01-R` §9.5 #3).
/// Returns 401 without valid UI bearer token, 200 `{ "script": "..." }` while the approval is
/// open, and 404 immediately once the approval resolves/cancels/expires.
pub(crate) fn code_cell_scripts_router(
    host: Host,
    http_guard: crate::http_guard::HttpGuard,
) -> Router {
    use axum::extract::{Path as UrlPath, State};
    use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
    use axum::response::{IntoResponse, Response};

    #[derive(Clone)]
    struct ScriptState {
        host: Host,
        http_guard: crate::http_guard::HttpGuard,
    }

    async fn preflight(State(state): State<ScriptState>, headers: HeaderMap) -> Response {
        cors_preflight_response(&state.http_guard, &headers, "GET, OPTIONS", "authorization")
    }

    async fn get_script(
        State(state): State<ScriptState>,
        UrlPath((thread_id, blob_id)): UrlPath<(String, String)>,
        headers: HeaderMap,
    ) -> Response {
        let expected = crate::api::WsHost::ui_token(&state.host);
        let authed = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.strip_prefix("Bearer "))
            .is_some_and(|presented| crate::util::token_eq(presented, &expected));
        if !authed {
            let mut resp = StatusCode::UNAUTHORIZED.into_response();
            attach_origin_cors(&state.http_guard, &headers, &mut resp);
            return resp;
        }
        let mut resp = match state
            .host
            .ephemeral_script_store()
            .get(&thread_id, &blob_id)
        {
            Some(script) => (
                StatusCode::OK,
                [
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (header::PRAGMA, HeaderValue::from_static("no-cache")),
                    (
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    ),
                ],
                axum::Json(json!({ "script": script })),
            )
                .into_response(),
            None => (
                StatusCode::NOT_FOUND,
                [
                    (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
                    (
                        header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    ),
                ],
                axum::Json(json!({ "error": "script_not_found" })),
            )
                .into_response(),
        };
        attach_origin_cors(&state.http_guard, &headers, &mut resp);
        resp
    }

    Router::new()
        .route(
            "/api/threads/{thread_id}/code-cell-scripts/{blob_id}",
            get(get_script).options(preflight),
        )
        .with_state(ScriptState { host, http_guard })
}

/// Driver kind (v1 ProviderDriverKind slug) -> factory; each gets a default instance named after
/// it. The fake engine stands in for Codex alone.
pub(super) fn built_in_factories(
    cfg: &HostConfig,
    data_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, Arc<dyn EngineFactory>> {
    let mut factories: std::collections::BTreeMap<String, Arc<dyn EngineFactory>> =
        std::collections::BTreeMap::new();
    match cfg.engine {
        EngineChoice::Codex => {
            factories.insert(
                "codex".to_owned(),
                Arc::new(codex_factory(data_dir, cfg.codex_bin.as_deref())),
            );
            factories.insert(
                goat2_engine_claude::engine::DRIVER.to_owned(),
                claude_engine(data_dir, cfg.claude_bin.as_deref()),
            );
            for (driver, factory) in crate::engine::acp::acp_factories(
                data_dir,
                cfg.grok_bin.as_deref(),
                cfg.fx_bin.as_deref(),
                cfg.antigravity_bin.as_deref(),
            ) {
                factories.insert(driver, Arc::new(factory));
            }
            // SDK engines: Pi, OmO and the native Cursor, Muse and OpenCode drivers (Node Exit EH-2 deleted
            // the engine helper). A retired GOAT2_*_NATIVE switch that asks for it is refused: logged here,
            // and that engine (or Slack) answers the same message until the variable is unset.
            for message in goat2_engine_api::retired_switch::refusals_from_env() {
                tracing::warn!("{message}");
            }
            let sdk = crate::engine::sdk::host_sdk_factories(data_dir);
            factories.extend(sdk);
        }
        EngineChoice::Fake => {
            factories.insert(
                "codex".to_owned(),
                Arc::new(FakeEngine::new(FakeScript {
                    turn_ms: 400,
                    ..FakeScript::default()
                })),
            );
        }
    }
    factories
}

/// The computer use engine's permission guide over the screen relay (G36 H3 part 2).
pub(super) struct RelayGuide(pub(super) std::sync::Arc<crate::screen::relay::TabRelay>);

#[async_trait::async_trait]
impl crate::cua::engine::PermissionGuide for RelayGuide {
    async fn show(
        &self,
        _thread: &goat2_contracts::ThreadId,
        permission: &'static str,
        app: &std::path::Path,
        name: &'static str,
        deadline: tokio::time::Instant,
    ) -> Option<String> {
        use goat2_contracts::screen_relay::{
            PermissionGuideBundlePath, PermissionGuideName, PermissionGuidePermission,
            PermissionGuideTarget,
        };
        let permission = match permission {
            "accessibility" => PermissionGuidePermission::Accessibility,
            "screen_recording" => PermissionGuidePermission::ScreenRecording,
            _ => return None,
        };
        let target = PermissionGuideTarget {
            bundle_path: PermissionGuideBundlePath::new(app.to_str()?.to_owned())?,
            name: PermissionGuideName::new(name)?,
        };
        self.0
            .show_permission_guide(permission, target, deadline)
            .await
            .open_id()
            .map(String::from)
    }

    async fn close(&self, id: &str) {
        self.0.close_permission_guide(id);
    }
}

/// `GOAT2_MAX_RUNS` parsed: unset or empty = None; otherwise 1..=MAX_CONCURRENT_RUNS.
pub(super) fn max_runs_from_env() -> Result<Option<usize>, String> {
    parse_max_runs(std::env::var("GOAT2_MAX_RUNS").ok().as_deref())
}

pub(super) fn parse_max_runs(value: Option<&str>) -> Result<Option<usize>, String> {
    let max = goat2_contracts::limits::MAX_CONCURRENT_RUNS;
    match value.map(str::trim) {
        None | Some("") => Ok(None),
        Some(v) => match v.parse::<usize>() {
            Ok(n) if (1..=max).contains(&n) => Ok(Some(n)),
            _ => Err(format!("GOAT2_MAX_RUNS: expected 1..={max}")),
        },
    }
}

/// `GOAT2_AUTO_SETTLE_AFTER_SECS` parsed: unset or empty = None (keep the default); `off` =
/// Some(None) (automatic settlement off); a positive whole number of seconds = that quiet time.
pub(super) fn auto_settle_after_from_env() -> Result<Option<Option<std::time::Duration>>, String> {
    parse_auto_settle_after(std::env::var_os("GOAT2_AUTO_SETTLE_AFTER_SECS").as_deref())
}

/// A non-UTF-8 value is refused too (never read as unset).
pub(super) fn parse_auto_settle_after(
    raw: Option<&std::ffi::OsStr>,
) -> Result<Option<Option<std::time::Duration>>, String> {
    let refuse =
        || "GOAT2_AUTO_SETTLE_AFTER_SECS: expected a positive number of seconds or off".to_owned();
    let value = match raw {
        None => return Ok(None),
        Some(raw) => raw.to_str().ok_or_else(refuse)?,
    };
    match value.trim() {
        "" => Ok(None),
        "off" => Ok(Some(None)),
        v => match v.parse::<u64>() {
            Ok(secs) if secs > 0 => Ok(Some(Some(std::time::Duration::from_secs(secs)))),
            _ => Err(refuse()),
        },
    }
}
