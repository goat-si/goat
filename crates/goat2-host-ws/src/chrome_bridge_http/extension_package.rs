//! The browser extension as a file, for a browser that does not take it from the store: saved unpacked in the Downloads
//! folder of this computer, or sent as a ZIP to a window on another one. The caller names no path.

use axum::http::header;
use goat2_host_screen::chrome_bridge::extension_package::{
    ExtensionPackage, MAX_PACKAGE_BYTES, PACKAGE_FILE,
};
use goat2_host_service::update::fetch_release_asset;

use super::*;

const DOWNLOAD_PATH: &str = "/api/browser/chrome-bridge/download-extension";
const ZIP_PATH: &str = "/api/browser/chrome-bridge/extension.zip";
const OUTDATED: &str = "Update GOAT 2 on that machine to get the browser extension from it.";
/// Long enough to fetch the release file once. A peer gets a little longer, so that its own answer arrives.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
const PEER_TIMEOUT: Duration = Duration::from_secs(70);

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedExtension {
    /// For reading, with the home folder as `~`.
    display_path: String,
    /// For opening and copying. Another machine gets the `~` form.
    path: String,
    version: String,
}

/// Loads the package off the async runtime and hands it to `then` there.
async fn with_package<T: Send + 'static>(
    state: &ChromeBridgeHttpState,
    then: impl FnOnce(&InstallEnv, ExtensionPackage) -> Result<T, String> + Send + 'static,
) -> Result<T, (&'static str, String)> {
    let data_dir = state.data_dir.clone();
    let factory = state.env_factory.clone();
    let work = tokio::task::spawn_blocking(move || {
        let env = factory(&data_dir).map_err(|e| ("chrome_bridge_error", e))?;
        let package = match ExtensionPackage::bundled(&env.host_binary) {
            Some(package) => package,
            None => fetch_release_asset(PACKAGE_FILE, MAX_PACKAGE_BYTES, &env.data_dir)
                .and_then(ExtensionPackage::parse)
                .map_err(|e| ("extension_package_unavailable", e))?,
        };
        then(&env, package).map_err(|e| {
            (
                "extension_not_saved",
                redact_home_in_text(&e, &env.home_dir),
            )
        })
    });
    match tokio::time::timeout(LOAD_TIMEOUT, work).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) => Err(("chrome_bridge_error", "The extension task aborted.".into())),
        Err(_) => Err((
            "extension_package_unavailable",
            "The extension download took too long.".into(),
        )),
    }
}

fn refused(
    state: &ChromeBridgeHttpState,
    headers: &HeaderMap,
    (code, message): (&'static str, String),
) -> Response {
    // Never 404: the asking machine reads that as a GOAT without this route.
    let status = match code {
        "extension_package_unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    error_json(state, headers, status, code, &message)
}

pub(super) async fn post_download(
    State(state): State<ChromeBridgeHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    let remote = resolve_remote_machine(&state, &headers, query.as_deref())?;
    read_bounded(&state, &headers, body, MAX_BODY_BYTES).await?;
    if let Some(machine_id) = remote {
        let request = PeerHttpRequest {
            method: "POST",
            path_and_query: DOWNLOAD_PATH,
            content_type: Some("application/json"),
            body: b"{}",
            max_response_bytes: MAX_RESPONSE_BYTES,
            timeout: PEER_TIMEOUT,
        };
        return Ok(relay_request(&state, &headers, &machine_id, request, OUTDATED).await);
    }
    let is_peer = state.is_peer;
    let saved = with_package(&state, move |env, package| {
        let folder = package.unpack(&env.home_dir)?.display().to_string();
        let display_path = redact_home_path(&folder, &env.home_dir);
        Ok(SavedExtension {
            path: if is_peer {
                display_path.clone()
            } else {
                folder
            },
            display_path,
            version: package.version().to_owned(),
        })
    })
    .await;
    Ok(match saved {
        Ok(saved) => ok_json(&state, &headers, saved),
        Err(error) => refused(&state, &headers, error),
    })
}

pub(super) async fn get_zip(
    State(state): State<ChromeBridgeHttpState>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> HttpAnswer {
    check_bearer_auth(&state, &headers)?;
    if let Some(machine_id) = resolve_remote_machine(&state, &headers, query.as_deref())? {
        let request = PeerHttpRequest {
            method: "GET",
            path_and_query: ZIP_PATH,
            content_type: None,
            body: &[],
            max_response_bytes: MAX_PACKAGE_BYTES as usize,
            timeout: PEER_TIMEOUT,
        };
        let policy = PeerPolicy {
            body: PeerBody::AsSent,
            ..peer_policy(OUTDATED)
        };
        return Ok(relay_peer_json(
            &state,
            &headers,
            &*state.host,
            &machine_id,
            request,
            &policy,
        )
        .await);
    }
    Ok(
        match with_package(&state, |_, package| Ok(package.into_zip())).await {
            Ok(zip) => {
                let disposition = format!("attachment; filename=\"{PACKAGE_FILE}\"");
                let response = (
                    [
                        (header::CONTENT_TYPE, "application/zip".to_owned()),
                        (header::CONTENT_DISPOSITION, disposition),
                    ],
                    zip,
                );
                finish_no_store(&state, &headers, response.into_response())
            }
            Err(error) => refused(&state, &headers, error),
        },
    )
}

#[cfg(test)]
#[path = "extension_package_tests.rs"]
mod tests;
