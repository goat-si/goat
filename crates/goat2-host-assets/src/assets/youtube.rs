//! Validated public/unlisted YouTube URL detection and multimodal pass-through.
//!
//! Accepts only canonicalizable single-video YouTube URLs (`youtube.com/watch?v=`, `youtu.be/`,
//! `youtube.com/shorts/`) over `http`/`https`, always canonicalizing to
//! `https://www.youtube.com/watch?v=<video_id>` without fetching network bytes on the host.
//! Rejects spoofed hosts, credentialed authorities, non-http(s) schemes, SSRF/private/IP hosts,
//! explicit non-default ports, playlists-only, and file-only byte/line slice options.

use goat2_contracts::workspace_files::WorkspaceFileRange;
use goat2_contracts::{AgentSurfaceErrorCode, CommandError};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::{Host, Url};

pub const YOUTUBE_URL_MAX_BYTES: usize = 2048;
pub const YOUTUBE_VIDEO_ID_LEN: usize = 11;
pub const YOUTUBE_MULTIMODAL_MIME: &str = "video/*";

/// Allowed public/unlisted YouTube URL syntax forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum YouTubeUrlForm {
    Watch,
    ShortLink,
    Shorts,
}

/// Strictly validated single-video YouTube URL canonicalized for multimodal pass-through.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidatedYouTubeUrl {
    pub video_id: String,
    pub canonical_url: String,
    pub form: YouTubeUrlForm,
    pub mime_type: String,
}

/// Typed validation errors for candidate YouTube URLs.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum YouTubeUrlError {
    #[error("YouTube URL is empty or exceeds the maximum allowed length.")]
    EmptyOrTooLong,
    #[error("YouTube URL must not contain control characters or backslashes.")]
    ControlOrBackslash,
    #[error("YouTube URL is malformed.")]
    MalformedUrl,
    #[error(
        "URL scheme '{scheme}' is not allowed; only http and https YouTube URLs are supported."
    )]
    UnsupportedScheme { scheme: String },
    #[error("Credentialed URLs (username or password in URL authority) are not allowed.")]
    CredentialsNotAllowed,
    #[error("Explicit non-default ports are not allowed on YouTube URLs.")]
    ExplicitPortNotAllowed,
    #[error("Private, loopback, link-local, or IP literal hosts are blocked.")]
    PrivateOrIpHost,
    #[error("Host is not an allowed YouTube video host.")]
    DisallowedHost,
    #[error("YouTube playlist-only URLs without a single video ID are not supported.")]
    PlaylistOnlyNotSupported,
    #[error("YouTube URL path is not a supported single-video watch, shortlink, or shorts URL.")]
    UnsupportedPath,
    #[error("YouTube URL is missing a video ID.")]
    MissingVideoId,
    #[error("YouTube URL specifies multiple video IDs.")]
    AmbiguousVideoId,
    #[error("YouTube video ID is invalid; expected an 11-character video identifier.")]
    InvalidVideoId,
}

impl YouTubeUrlError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::EmptyOrTooLong => "youtube_url_invalid_length",
            Self::ControlOrBackslash => "youtube_url_invalid_chars",
            Self::MalformedUrl => "youtube_url_malformed",
            Self::UnsupportedScheme { .. } => "youtube_url_unsupported_scheme",
            Self::CredentialsNotAllowed => "youtube_url_credentials_not_allowed",
            Self::ExplicitPortNotAllowed => "youtube_url_explicit_port_not_allowed",
            Self::PrivateOrIpHost => "youtube_url_ssrf_blocked",
            Self::DisallowedHost => "youtube_url_disallowed_host",
            Self::PlaylistOnlyNotSupported => "youtube_url_playlist_only",
            Self::UnsupportedPath => "youtube_url_unsupported_path",
            Self::MissingVideoId => "youtube_url_missing_video_id",
            Self::AmbiguousVideoId => "youtube_url_ambiguous_video_id",
            Self::InvalidVideoId => "youtube_url_invalid_video_id",
        }
    }
}

/// File-only byte and line slicing options that cannot be applied to a YouTube video URL.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileSliceOptions {
    #[serde(default)]
    pub start_line: Option<u64>,
    #[serde(default)]
    pub end_line: Option<u64>,
    #[serde(default)]
    pub byte_offset: Option<u64>,
    #[serde(default)]
    pub start_byte: Option<u64>,
    #[serde(default)]
    pub max_bytes: Option<u64>,
    #[serde(default)]
    pub max_lines: Option<u64>,
    #[serde(default)]
    pub byte_length: Option<u64>,
}

impl FileSliceOptions {
    pub fn from_workspace_range(range: WorkspaceFileRange) -> Self {
        Self {
            byte_offset: Some(range.offset),
            byte_length: Some(u64::from(range.length)),
            ..Self::default()
        }
    }

    pub fn merge_workspace_range(&self, range: Option<WorkspaceFileRange>) -> Self {
        let mut merged = self.clone();
        if let Some(r) = range {
            if merged.byte_offset.is_none() {
                merged.byte_offset = Some(r.offset);
            }
            if merged.byte_length.is_none() {
                merged.byte_length = Some(u64::from(r.length));
            }
        }
        merged
    }

    /// Return the exact camelCase wire names of all file-only slice options set on this request.
    pub fn set_field_names(&self) -> Vec<&'static str> {
        let mut fields = Vec::new();
        if self.start_line.is_some() {
            fields.push("startLine");
        }
        if self.end_line.is_some() {
            fields.push("endLine");
        }
        if self.byte_offset.is_some() {
            fields.push("byteOffset");
        }
        if self.start_byte.is_some() {
            fields.push("startByte");
        }
        if self.max_bytes.is_some() {
            fields.push("maxBytes");
        }
        if self.max_lines.is_some() {
            fields.push("maxLines");
        }
        if self.byte_length.is_some() {
            fields.push("byteLength");
        }
        fields
    }

    pub fn is_empty(&self) -> bool {
        self.set_field_names().is_empty()
    }
}

/// Target route classification controlling whether native YouTube multimodal pass-through is allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MultimodalRouteKind {
    MultimodalRead,
    AssetReference,
    MediaAnalysis,
    WorkspaceTextFile,
    WorkspaceWrite,
}

impl MultimodalRouteKind {
    pub fn supports_youtube_passthrough(self) -> bool {
        matches!(
            self,
            Self::MultimodalRead | Self::AssetReference | Self::MediaAnalysis
        )
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MultimodalRead => "multimodal_read",
            Self::AssetReference => "asset_reference",
            Self::MediaAnalysis => "media_analysis",
            Self::WorkspaceTextFile => "workspace_text_file",
            Self::WorkspaceWrite => "workspace_write",
        }
    }
}

/// Canonical pass-through descriptor handed to multimodal-compatible routes without downloading.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct YouTubeMultimodalPassThrough {
    pub video_id: String,
    pub canonical_url: String,
    pub source_form: YouTubeUrlForm,
    pub mime_type: String,
    pub route: MultimodalRouteKind,
    pub requires_download: bool,
}

/// Typed validation error for YouTube multimodal pass-through resolution.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum YouTubeMultimodalError {
    #[error(transparent)]
    InvalidUrl(#[from] YouTubeUrlError),
    #[error(
        "File-only slice options ({}) cannot be used with a YouTube URL.",
        fields.join(", ")
    )]
    FileSliceOptionsUnsupported { fields: Vec<&'static str> },
    #[error("Route '{route}' does not support native YouTube URL multimodal pass-through.")]
    RouteIncompatible { route: &'static str },
}

impl YouTubeMultimodalError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidUrl(err) => err.code(),
            Self::FileSliceOptionsUnsupported { .. } => "youtube_slice_options_unsupported",
            Self::RouteIncompatible { .. } => "youtube_route_incompatible",
        }
    }

    pub fn to_command_error(&self) -> CommandError {
        let code = match self {
            Self::RouteIncompatible { .. } => AgentSurfaceErrorCode::FailedPrecondition,
            Self::InvalidUrl(_) | Self::FileSliceOptionsUnsupported { .. } => {
                AgentSurfaceErrorCode::InvalidRequest
            }
        };
        let details = match self {
            Self::FileSliceOptionsUnsupported { fields } => {
                Some(serde_json::json!({ "rejectedFields": fields }))
            }
            Self::RouteIncompatible { route } => Some(serde_json::json!({ "route": route })),
            Self::InvalidUrl(_) => None,
        };
        CommandError {
            code,
            reason: self.code().to_owned(),
            message: self.to_string(),
            retryable: false,
            details,
        }
    }
}

/// True when `raw` carries a multi-character URL scheme (excluding `git://`, UNC paths, and
/// single-letter Windows drive prefixes such as `C://...`) that should be routed through YouTube
/// URL validation on multimodal entry points instead of local filesystem lookup.
pub fn is_youtube_candidate(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with("git://")
        || trimmed.starts_with("\\\\")
        || trimmed.starts_with("//")
    {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let Some((scheme, _)) = lower.split_once("://") else {
        return false;
    };
    scheme.len() >= 2 && is_rfc3986_scheme(scheme) && scheme != "git"
}

/// True only when `raw` is an `http://` or `https://` URL targeting an allowed YouTube host.
/// Used by local workspace file readers so ordinary local paths (such as `C://...`,
/// `data:export.csv`, or unrelated `https://example.com/...`) keep their existing behavior.
pub fn is_youtube_host_http_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    let Ok(parsed) = Url::parse(trimmed) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    matches!(
        parsed.host_str().map(str::to_ascii_lowercase).as_deref(),
        Some(
            "youtu.be" | "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
        )
    )
}

fn is_rfc3986_scheme(scheme: &str) -> bool {
    let mut bytes = scheme.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn raw_authority_has_userinfo(raw: &str) -> bool {
    let Some((_, after_colon)) = raw.split_once(':') else {
        return false;
    };
    let after_slashes = after_colon.trim_start_matches('/');
    let authority_end = after_slashes
        .find(['/', '?', '#'])
        .unwrap_or(after_slashes.len());
    after_slashes[..authority_end].contains('@')
}

fn is_private_or_local_domain(host: &str) -> bool {
    let trimmed = host.trim_end_matches('.');
    matches!(
        trimmed,
        "localhost" | "localhost.localdomain" | "ip6-localhost" | "ip6-loopback"
    ) || trimmed.ends_with(".localhost")
        || trimmed.ends_with(".local")
        || trimmed.ends_with(".internal")
        || trimmed.ends_with(".home.arpa")
        || trimmed.ends_with(".lan")
        || trimmed.ends_with(".corp")
}

fn is_valid_video_id(id: &str) -> bool {
    id.len() == YOUTUBE_VIDEO_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Strictly validate and canonicalize a public/unlisted single-video YouTube URL.
pub fn validate_youtube_url(raw: &str) -> Result<ValidatedYouTubeUrl, YouTubeUrlError> {
    if raw.chars().any(char::is_control) || raw.contains('\\') {
        return Err(YouTubeUrlError::ControlOrBackslash);
    }
    let trimmed = raw.trim_matches(' ');
    if trimmed.is_empty() || trimmed.len() > YOUTUBE_URL_MAX_BYTES {
        return Err(YouTubeUrlError::EmptyOrTooLong);
    }
    let parsed = Url::parse(trimmed).map_err(|_| YouTubeUrlError::MalformedUrl)?;
    let scheme = parsed.scheme();
    if !matches!(scheme, "http" | "https") {
        return Err(YouTubeUrlError::UnsupportedScheme {
            scheme: scheme.to_owned(),
        });
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || raw_authority_has_userinfo(trimmed)
    {
        return Err(YouTubeUrlError::CredentialsNotAllowed);
    }
    if parsed.port().is_some() {
        return Err(YouTubeUrlError::ExplicitPortNotAllowed);
    }

    let host = match parsed.host() {
        None => return Err(YouTubeUrlError::MalformedUrl),
        Some(Host::Ipv4(_) | Host::Ipv6(_)) => return Err(YouTubeUrlError::PrivateOrIpHost),
        Some(Host::Domain(domain)) => domain.to_ascii_lowercase(),
    };
    if is_private_or_local_domain(&host) {
        return Err(YouTubeUrlError::PrivateOrIpHost);
    }

    let is_short_host = host == "youtu.be";
    let is_watch_host = matches!(
        host.as_str(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com" | "music.youtube.com"
    );
    if !is_short_host && !is_watch_host {
        return Err(YouTubeUrlError::DisallowedHost);
    }

    let has_playlist_param = parsed
        .query_pairs()
        .any(|(k, v)| k == "list" && !v.trim().is_empty());

    let (video_id, form) = if is_short_host {
        let stripped = parsed.path().trim_start_matches('/');
        let seg = stripped.strip_suffix('/').unwrap_or(stripped);
        if seg.is_empty() {
            return Err(if has_playlist_param {
                YouTubeUrlError::PlaylistOnlyNotSupported
            } else {
                YouTubeUrlError::MissingVideoId
            });
        }
        if seg.contains('/') {
            return Err(YouTubeUrlError::UnsupportedPath);
        }
        if seg.eq_ignore_ascii_case("playlist") {
            return Err(YouTubeUrlError::PlaylistOnlyNotSupported);
        }
        if seg.eq_ignore_ascii_case("watch") {
            return Err(YouTubeUrlError::UnsupportedPath);
        }
        if !is_valid_video_id(seg) {
            return Err(YouTubeUrlError::InvalidVideoId);
        }
        (seg.to_owned(), YouTubeUrlForm::ShortLink)
    } else {
        let raw_path = parsed.path();
        let path = if raw_path.len() > 1 {
            raw_path.strip_suffix('/').unwrap_or(raw_path)
        } else {
            raw_path
        };
        if path.eq_ignore_ascii_case("/playlist") {
            return Err(YouTubeUrlError::PlaylistOnlyNotSupported);
        }
        if path == "/watch" {
            let mut v_values = Vec::new();
            for (k, v) in parsed.query_pairs() {
                if k == "v" {
                    v_values.push(v.into_owned());
                }
            }
            if v_values.len() > 1 {
                return Err(YouTubeUrlError::AmbiguousVideoId);
            }
            let Some(v) = v_values.into_iter().next().filter(|v| !v.is_empty()) else {
                return Err(if has_playlist_param {
                    YouTubeUrlError::PlaylistOnlyNotSupported
                } else {
                    YouTubeUrlError::MissingVideoId
                });
            };
            if !is_valid_video_id(&v) {
                return Err(YouTubeUrlError::InvalidVideoId);
            }
            (v, YouTubeUrlForm::Watch)
        } else if let Some(rest) = path.strip_prefix("/shorts") {
            if host == "music.youtube.com" {
                return Err(YouTubeUrlError::UnsupportedPath);
            }
            if rest.is_empty() {
                return Err(YouTubeUrlError::MissingVideoId);
            }
            let Some(seg) = rest.strip_prefix('/') else {
                return Err(YouTubeUrlError::UnsupportedPath);
            };
            if seg.is_empty() {
                return Err(YouTubeUrlError::MissingVideoId);
            }
            if seg.contains('/') {
                return Err(YouTubeUrlError::UnsupportedPath);
            }
            if !is_valid_video_id(seg) {
                return Err(YouTubeUrlError::InvalidVideoId);
            }
            (seg.to_owned(), YouTubeUrlForm::Shorts)
        } else {
            return Err(YouTubeUrlError::UnsupportedPath);
        }
    };

    Ok(ValidatedYouTubeUrl {
        canonical_url: format!("https://www.youtube.com/watch?v={video_id}"),
        video_id,
        form,
        mime_type: YOUTUBE_MULTIMODAL_MIME.to_owned(),
    })
}

/// Explicitly reject any file-only byte/line slice options when targeting a YouTube URL.
pub fn reject_file_slice_options(options: &FileSliceOptions) -> Result<(), YouTubeMultimodalError> {
    let fields = options.set_field_names();
    if fields.is_empty() {
        return Ok(());
    }
    Err(YouTubeMultimodalError::FileSliceOptionsUnsupported { fields })
}

/// Validate a YouTube URL, reject file-only slice options, and produce a canonical multimodal
/// pass-through payload for compatible routes.
pub fn resolve_youtube_multimodal_passthrough(
    raw: &str,
    slice_options: &FileSliceOptions,
    route: MultimodalRouteKind,
) -> Result<YouTubeMultimodalPassThrough, YouTubeMultimodalError> {
    let validated = validate_youtube_url(raw)?;
    reject_file_slice_options(slice_options)?;
    if !route.supports_youtube_passthrough() {
        return Err(YouTubeMultimodalError::RouteIncompatible {
            route: route.as_str(),
        });
    }
    Ok(YouTubeMultimodalPassThrough {
        video_id: validated.video_id,
        canonical_url: validated.canonical_url,
        source_form: validated.form,
        mime_type: validated.mime_type,
        route,
        requires_download: false,
    })
}

#[cfg(test)]
#[path = "youtube_tests.rs"]
mod tests;
