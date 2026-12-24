//! Settings > Appearance over HTTP: a theme's background picture, and theme import from VS Code and Open VSX.
//!
//! Every route takes the UI token, except reading a picture with the random key its url carries (the page's own
//! img and CSS send no header). A paired phone may only read pictures. Imports convert and save nothing; the client
//! saves the result with `update_appearance`.

use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use goat2_contracts::{
    THEME_BACKGROUND_MAX_BYTES, ThemeBackgroundDeleteResult, ThemeBackgroundUploadResult,
    ThemeImportResult,
};
use goat2_host_assets::appearance::AppearanceStore;
use goat2_host_assets::appearance::background_image::BackgroundError;
use goat2_host_assets::appearance::open_vsx::{OpenVsx, OpenVsxError};
use goat2_host_assets::appearance::vscode_import::{
    ThemeImportError, import_theme_value, import_vscode_theme,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::account_http::{
    attach_no_store_headers, attach_origin_cors, auth_ok, cors_preflight_response, json_response,
    read_bounded_body,
};
use crate::api::WsHost;
use crate::http_guard::HttpGuard;

pub const BACKGROUND_PATH: &str = "/api/appearance/themes/{theme_id}/background";
pub const IMPORT_VSCODE_PATH: &str = "/api/appearance/themes/import/vscode";
pub const OPEN_VSX_SEARCH_PATH: &str = "/api/appearance/themes/open-vsx/search";
pub const IMPORT_OPEN_VSX_PATH: &str = "/api/appearance/themes/import/open-vsx";

/// A theme file inside a JSON string can take several times its size.
const MAX_IMPORT_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_REQUEST_BODY_BYTES: usize = 4 * 1024;

#[derive(Clone)]
struct ThemeState {
    host: Arc<dyn WsHost>,
    /// The token and guard of the local window's server. None on the phone router, which knows its phone.
    local: Option<(String, HttpGuard)>,
    open_vsx: Arc<OnceLock<Result<OpenVsx, String>>>,
}

/// A refusal: status, code and words for the person.
type Refusal = (StatusCode, &'static str, String);

pub(crate) fn router(host: Arc<dyn WsHost>, ui_token: String, guard: HttpGuard) -> Router {
    Router::new()
        .route(
            BACKGROUND_PATH,
            put(upload).delete(remove).get(read).options(preflight),
        )
        .route(IMPORT_VSCODE_PATH, post(import_vscode).options(preflight))
        .route(
            OPEN_VSX_SEARCH_PATH,
            get(search_open_vsx).options(preflight),
        )
        .route(
            IMPORT_OPEN_VSX_PATH,
            post(import_open_vsx).options(preflight),
        )
        .with_state(ThemeState {
            host,
            local: Some((ui_token, guard)),
            open_vsx: Arc::default(),
        })
}

/// For a paired phone, behind its read scope.
pub(crate) fn phone_read_router(host: Arc<dyn WsHost>) -> Router {
    Router::new()
        .route(BACKGROUND_PATH, get(read))
        .with_state(ThemeState {
            host,
            local: None,
            open_vsx: Arc::default(),
        })
}

impl ThemeState {
    fn authorized(&self, headers: &HeaderMap) -> bool {
        self.local
            .as_ref()
            .is_none_or(|(token, _)| auth_ok(headers, token))
    }

    /// The store, once the caller proved who it is.
    fn store(&self, headers: &HeaderMap) -> Result<Arc<AppearanceStore>, Refusal> {
        if !self.authorized(headers) {
            return Err((
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "Invalid or missing authorization token.".into(),
            ));
        }
        self.host.appearance_store().ok_or_else(|| {
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "not_available",
                "This host keeps no appearance settings.".into(),
            )
        })
    }

    fn open_vsx(&self) -> Result<&OpenVsx, Refusal> {
        self.open_vsx
            .get_or_init(OpenVsx::new)
            .as_ref()
            .map_err(|_| open_vsx_refusal(OpenVsxError::Unavailable))
    }

    fn cors(&self, headers: &HeaderMap, response: &mut Response) {
        if let Some((_, guard)) = &self.local {
            attach_origin_cors(guard, headers, response);
        }
    }

    fn answer<T: Serialize>(&self, headers: &HeaderMap, result: Result<T, Refusal>) -> Response {
        let mut response = match result {
            Ok(value) => json_response(StatusCode::OK, value),
            Err((status, code, message)) => {
                json_response(status, json!({"error": {"code": code, "message": message}}))
            }
        };
        attach_no_store_headers(&mut response);
        self.cors(headers, &mut response);
        response
    }
}

async fn preflight(State(state): State<ThemeState>, headers: HeaderMap) -> Response {
    match &state.local {
        Some((_, guard)) => cors_preflight_response(
            guard,
            &headers,
            "GET, PUT, POST, DELETE, OPTIONS",
            "authorization, content-type",
        ),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

fn background_refusal(error: BackgroundError) -> Refusal {
    let (status, code, message) = match error {
        BackgroundError::InvalidThemeId => (
            StatusCode::BAD_REQUEST,
            "invalid_theme_id",
            "That is not a theme id.",
        ),
        BackgroundError::ThemeNotFound => (
            StatusCode::NOT_FOUND,
            "theme_not_found",
            "Save the theme first: only a saved theme can have a picture.",
        ),
        BackgroundError::TooLarge => (
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "The picture is larger than 16 MB.",
        ),
        BackgroundError::NotAnImage => (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_image",
            "The file is not a JPEG, PNG or WebP picture.",
        ),
        BackgroundError::TooManyPixels => (
            StatusCode::UNPROCESSABLE_ENTITY,
            "too_many_pixels",
            "The picture has more than 100 megapixels.",
        ),
        BackgroundError::LimitReached => (
            StatusCode::CONFLICT,
            "limit_reached",
            "This machine keeps 32 theme pictures at most. Remove one first.",
        ),
        BackgroundError::NotSaved(error) => {
            tracing::warn!(%error, "theme background not saved");
            (
                StatusCode::SERVICE_UNAVAILABLE,
                "not_saved",
                "The appearance settings could not be saved.",
            )
        }
    };
    (status, code, message.into())
}

fn open_vsx_refusal(error: OpenVsxError) -> Refusal {
    let (status, code) = match error {
        OpenVsxError::InvalidRequest => (StatusCode::BAD_REQUEST, "invalid_request"),
        OpenVsxError::NotFound => (StatusCode::NOT_FOUND, "extension_not_found"),
        OpenVsxError::Unavailable => (StatusCode::BAD_GATEWAY, "open_vsx_unavailable"),
        OpenVsxError::TooLarge => (StatusCode::BAD_GATEWAY, "too_large"),
        OpenVsxError::UnsupportedLicense => {
            (StatusCode::UNPROCESSABLE_ENTITY, "unsupported_license")
        }
        OpenVsxError::ChecksumMismatch => (StatusCode::BAD_GATEWAY, "checksum_mismatch"),
        OpenVsxError::UnsafePackage(_) => (StatusCode::UNPROCESSABLE_ENTITY, "unsafe_package"),
        OpenVsxError::NoThemes => (StatusCode::UNPROCESSABLE_ENTITY, "no_themes"),
    };
    (status, code, error.to_string())
}

fn internal() -> Refusal {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "Something went wrong on this host.".into(),
    )
}

async fn read_body<T: serde::de::DeserializeOwned>(
    headers: &HeaderMap,
    body: Body,
    limit: usize,
) -> Result<T, Refusal> {
    let bytes = read_bounded_body(headers, body, limit).await.map_err(|_| {
        (
            StatusCode::PAYLOAD_TOO_LARGE,
            "payload_too_large",
            "The request is too large.".to_owned(),
        )
    })?;
    serde_json::from_slice(&bytes).map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "invalid_request",
            "The request is not valid.".to_owned(),
        )
    })
}

async fn upload(
    State(state): State<ThemeState>,
    Path(theme_id): Path<String>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let result = async {
        let store = state.store(&headers)?;
        let bytes = read_bounded_body(&headers, body, THEME_BACKGROUND_MAX_BYTES)
            .await
            .map_err(|_| background_refusal(BackgroundError::TooLarge))?;
        tokio::task::spawn_blocking(move || store.save_background(&theme_id, &bytes))
            .await
            .map_err(|_| internal())?
            .map(|background_image| ThemeBackgroundUploadResult { background_image })
            .map_err(background_refusal)
    }
    .await;
    state.answer(&headers, result)
}

async fn remove(
    State(state): State<ThemeState>,
    Path(theme_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        let store = state.store(&headers)?;
        tokio::task::spawn_blocking(move || store.remove_background(&theme_id))
            .await
            .map_err(|_| internal())?
            .map(|removed| ThemeBackgroundDeleteResult { removed })
            .map_err(background_refusal)
    }
    .await;
    state.answer(&headers, result)
}

#[derive(Deserialize)]
struct BackgroundQuery {
    v: Option<String>,
}

async fn read(
    State(state): State<ThemeState>,
    Path(theme_id): Path<String>,
    Query(query): Query<BackgroundQuery>,
    headers: HeaderMap,
) -> Response {
    let by_key = query.v.is_some();
    let found = match state.host.appearance_store() {
        Some(store) if by_key || state.authorized(&headers) => {
            let key = query.v;
            tokio::task::spawn_blocking(move || store.read_background(&theme_id, key.as_deref()))
                .await
                .ok()
                .flatten()
        }
        _ => None,
    };
    // One answer for a missing theme, a missing picture, a wrong key and no token.
    let Some((image, bytes)) = found else {
        return state.answer::<()>(
            &headers,
            Err((
                StatusCode::NOT_FOUND,
                "not_found",
                "There is no such picture.".into(),
            )),
        );
    };
    let mut response = bytes.into_response();
    let set = response.headers_mut();
    set.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(image.mime_type.as_str()),
    );
    set.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    set.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; sandbox"),
    );
    set.insert(
        header::CACHE_CONTROL,
        // A new picture gets a new key, so what one key opens never changes.
        HeaderValue::from_static(if by_key {
            crate::http_wire::IMMUTABLE_CACHE_CONTROL
        } else {
            "no-store"
        }),
    );
    state.cors(&headers, &mut response);
    response
}

#[derive(Deserialize)]
struct ImportVscodeBody {
    /// The file's text, or the object in it.
    json: Value,
    name: Option<String>,
}

async fn import_vscode(
    State(state): State<ThemeState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let result = async {
        state.store(&headers)?;
        let body: ImportVscodeBody = read_body(&headers, body, MAX_IMPORT_BODY_BYTES).await?;
        let now = crate::util::now_rfc3339();
        let name = body.name.as_deref();
        match &body.json {
            Value::String(text) => import_vscode_theme(text, name, &now),
            value => import_theme_value(value, name, &now),
        }
        .map(|theme| ThemeImportResult { theme })
        .map_err(|error| {
            let (status, code) = match error {
                ThemeImportError::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "payload_too_large"),
                ThemeImportError::InvalidJson => (StatusCode::BAD_REQUEST, "invalid_json"),
                ThemeImportError::NotATheme => (StatusCode::UNPROCESSABLE_ENTITY, "not_a_theme"),
                ThemeImportError::NoBackground => {
                    (StatusCode::UNPROCESSABLE_ENTITY, "no_background_color")
                }
            };
            (status, code, error.to_string())
        })
    }
    .await;
    state.answer(&headers, result)
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: u32,
}

async fn search_open_vsx(
    State(state): State<ThemeState>,
    Query(query): Query<SearchQuery>,
    headers: HeaderMap,
) -> Response {
    let result = async {
        state.store(&headers)?;
        let open_vsx = state.open_vsx()?;
        open_vsx
            .search(&query.q, query.offset)
            .await
            .map_err(open_vsx_refusal)
    }
    .await;
    state.answer(&headers, result)
}

#[derive(Deserialize)]
struct ImportOpenVsxBody {
    namespace: String,
    name: String,
    version: Option<String>,
}

async fn import_open_vsx(
    State(state): State<ThemeState>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let result = async {
        state.store(&headers)?;
        let body: ImportOpenVsxBody = read_body(&headers, body, MAX_REQUEST_BODY_BYTES).await?;
        let now = crate::util::now_rfc3339();
        state
            .open_vsx()?
            .import(&body.namespace, &body.name, body.version.as_deref(), &now)
            .await
            .map_err(open_vsx_refusal)
    }
    .await;
    state.answer(&headers, result)
}
