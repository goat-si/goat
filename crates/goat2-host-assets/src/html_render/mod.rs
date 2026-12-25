//! html.render (lane P3-R): publish a finished HTML page into the calling thread. The page is kept
//! through the asset service as a text/html thread blob, with v1's theme bootstrap placed in its
//! head and its local images inlined as data: URLs, and the agent gets v1's htmlRender reference.
//!
//! v1: apps/server/src/htmlRender/HtmlRender.ts @916b5ccc1b2 (publish :558-617, prepare :484-496,
//! readPageFile :498-553, rejectViewportHeight :111-126, inlineLocalImages :318-405, errors
//! :55-137) and apps/server/src/htmlRender/htmlPagePath.ts (resolveLocalPagePath).
//!
//! Not ported: measuring published pages at multiple widths (GOAT 2 publishes without measured
//! heights) and v1's recordHtmlRender reconciliation (the MCP layer's clientRequestId replay
//! answers a retry with the first result).

pub mod browser_capture;
pub mod browser_install;
pub mod preview;
pub mod public_proxy;
pub mod recover;
mod scan;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Pages prepared at once (inlining can hold about 80 MiB per page: source, data URIs, result).
pub const RENDERS_AT_ONCE: usize = 2;
/// How long a call waits for its page to be read and prepared before it gives up.
pub const RENDER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(60);

use goat2_contracts::{ThreadId, WidgetDisplayMode};
use goat2_host_kit::data_folders::{Access, CheckedFile, FolderRefusal};
use goat2_host_kit::fenced_files::{FenceRule, FencedFiles, VAULT_FENCE_REASON};
use serde::Serialize;

use crate::api::{ErrorCode, SurfaceResult};
use crate::assets::AssetService;

const MIB: usize = 1024 * 1024;
/// v1 HtmlRender.ts:48.
pub const MAX_IMAGE_BYTES: usize = 10 * MIB;
/// v1 HtmlRender.ts:49.
pub const MAX_PAGE_BYTES: usize = 25 * MIB;
/// Inline HTML fragment byte cap (aligned with `WIDGET_STREAM_MAX_BYTES` = 256 KiB).
pub const MAX_HTML_LENGTH: usize = goat2_contracts::limits::WIDGET_STREAM_MAX_BYTES;
/// v1 packages/shared/src/htmlRender.ts:19-21.
pub const MIN_HEIGHT: i64 = 80;
pub const MAX_HEIGHT: i64 = 2000;
pub const MAX_TITLE_LENGTH: usize = 200;
/// Longest path argument (GOAT 2 cap; v1 had none).
pub const MAX_PATH_LENGTH: usize = 4096;

pub use scan::{needs_chart_runtime, rewrite_muted_text_color, strip_external_chart_scripts};

/// Canonical GOAT 2 Visualize bootstrap markup (tokens, mobile-first UI kit, incremental DOM
/// patcher, hardened MessageChannel/RN bridge, vh-loop clamp, and oscillation breaker).
pub const BOOTSTRAP: &str = include_str!("../assets/html_bootstrap.html");

/// Zero-dependency offline chart/icon runtime (`window.GoatViz` + `window.Chart` Canvas 2D subset),
/// injected lazily in `<head>` ONLY when `needs_chart_runtime(html)` is true.
pub const CHART_RUNTIME_JS: &str = include_str!("../assets/goat_viz_chart_runtime.min.js");

/// Build a 1-time empty streaming shell document around [BOOTSTRAP] for Web `srcdoc` / Mobile WebView.
pub fn bootstrap_shell() -> String {
    scan::inject_bootstrap("", BOOTSTRAP)
}

/// v1 apps/server/src/mcp/toolkits/html/handlers.ts:91-92.
pub const MESSAGE: &str = "Shown to the reader above your reply. Don't mention or describe the page; reply with only what it doesn't already say.";

/// v1 HtmlRender.ts:50.
fn format_mib(bytes: usize) -> String {
    format!("{:.1} MiB", bytes as f64 / MIB as f64)
}

/// v1 HtmlRender.ts:55-137, with v1's messages.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HtmlRenderError {
    #[error(
        "{path} is not a readable HTML file. Pass an absolute path to a regular .html file containing HTML markup, or pass html instead."
    )]
    File { path: String },
    #[error("{path} is {}; a page must be at most {}.", format_mib(*.size), format_mib(MAX_PAGE_BYTES))]
    FileTooLarge { path: String, size: usize },
    #[error(
        "Inline HTML fragment is {size} bytes; the limit is {} bytes (256 KiB).",
        MAX_HTML_LENGTH
    )]
    TooLarge { size: usize },
    #[error("These local images could not be read: {}. Use absolute paths to existing image files, or remove them.", .paths.join(", "))]
    ImagesNotFound { paths: Vec<String> },
    #[error("{path} is {}; each local image must be at most {}.", format_mib(*.size), format_mib(MAX_IMAGE_BYTES))]
    ImageTooLarge { path: String, size: usize },
    #[error("With its images inlined the page is {}; the limit is {}. Use smaller images.", format_mib(*.size), format_mib(MAX_PAGE_BYTES))]
    PageTooLarge { size: usize },
    #[error("The HTML render could not be saved.")]
    Store,
    /// For an agent behind the Vault fence. It does not say which file, or whether it is there.
    #[error("The page or one of its images was not read, because {0}")]
    Fence(FenceRule),
}

impl HtmlRenderError {
    /// v1 apps/server/src/mcp/toolkits/html/handlers.ts:10-24: a page the caller can fix is invalid_request, a failed save
    /// orchestration_error.
    pub fn into_result(self) -> SurfaceResult {
        match self {
            HtmlRenderError::Store => SurfaceResult::err(
                ErrorCode::Internal,
                "orchestration_error",
                self.to_string(),
                false,
            ),
            HtmlRenderError::Fence(_) => SurfaceResult::err(
                ErrorCode::PermissionDenied,
                VAULT_FENCE_REASON,
                self.to_string(),
                false,
            ),
            _ => SurfaceResult::err(
                ErrorCode::InvalidRequest,
                "invalid_request",
                self.to_string(),
                false,
            ),
        }
    }
}

/// Where the page comes from (v1 HtmlRenderSource).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Html(String),
    Path(String),
}

/// Which files a page can take in.
#[derive(Debug, Clone, Copy)]
pub struct Reach<'a> {
    /// The host's data folder, which is never read.
    pub internal: Option<&'a Path>,
    /// For an agent behind the Vault fence. Its guard then opens the files.
    pub fenced: Option<&'a FencedFiles>,
}

impl<'a> Reach<'a> {
    pub fn unfenced(internal: Option<&'a Path>) -> Self {
        Self {
            internal,
            fenced: None,
        }
    }
}

fn is_default_mode(mode: &WidgetDisplayMode) -> bool {
    *mode == WidgetDisplayMode::Inline
}

/// Clean-slate `HtmlRenderReference` emitted by `html.render`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HtmlRenderReference {
    pub attachment_id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<i64>,
    #[serde(default, skip_serializing_if = "is_default_mode")]
    pub mode: WidgetDisplayMode,
}

/// v1 clampHtmlRenderHeight (packages/shared/src/htmlRender.ts:142-144).
pub fn clamp_height(height: f64) -> i64 {
    let rounded = (height + 0.5).floor();
    if rounded.is_nan() {
        return MIN_HEIGHT;
    }
    (rounded.clamp(MIN_HEIGHT as f64, MAX_HEIGHT as f64)) as i64
}

/// v1 HtmlRender.ts:558-617 (publish): trimmed, at most 200 UTF-16 units, "HTML" when empty. A cut never
/// splits a surrogate pair (v1's slice could leave half of one).
pub fn page_title(title: &str) -> String {
    let trimmed = title.trim_matches(scan::js_space);
    let mut units = 0;
    let mut end = 0;
    for (i, c) in trimmed.char_indices() {
        if units + c.len_utf16() > MAX_TITLE_LENGTH {
            break;
        }
        units += c.len_utf16();
        end = i + c.len_utf8();
    }
    let title = trimmed[..end].trim_end_matches(scan::js_space);
    if title.is_empty() {
        "HTML".to_string()
    } else {
        title.to_string()
    }
}

/// Normalize a raw HTML fragment or document, inject [BOOTSTRAP] v2 (plus [CHART_RUNTIME_JS]
/// lazily ONLY when `needs_chart_runtime(html)` is true, stripping external CDN Chart.js script
/// tags offline), and inline local images (`internal` is the host's data folder and is never
/// inlined). Viewport-height units are handled at runtime by `tracksViewportHeight` rather than
/// hard-failing the turn.
pub fn prepare(html: &str, internal: Option<&Path>) -> Result<String, HtmlRenderError> {
    prepare_for(html, Reach::unfenced(internal))
}

fn prepare_for(html: &str, reach: Reach<'_>) -> Result<String, HtmlRenderError> {
    let normalized = scan::rewrite_muted_text_color(html);
    let html = normalized.as_str();
    let bootstrapped = if scan::needs_chart_runtime(html) {
        let cleaned = scan::strip_external_chart_scripts(html);
        let mut head_injection =
            String::with_capacity(BOOTSTRAP.len() + CHART_RUNTIME_JS.len() + 48);
        head_injection.push_str(BOOTSTRAP);
        head_injection.push_str(r#"<script id="goat-viz-chart-runtime">"#);
        head_injection.push_str(CHART_RUNTIME_JS);
        head_injection.push_str("</script>");
        scan::inject_bootstrap(&cleaned, &head_injection)
    } else {
        scan::inject_bootstrap(html, BOOTSTRAP)
    };
    let (page, missing) = inline_local_images(&bootstrapped, reach)?;
    if !missing.is_empty() {
        return Err(HtmlRenderError::ImagesNotFound { paths: missing });
    }
    Ok(page)
}

/// v1 HtmlRender.ts:256-257 filePathFor: inside a JS string a Windows path's backslashes are
/// escaped.
fn file_path_for(reference: &str) -> String {
    let b = reference.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        reference.replace("\\\\", "\\")
    } else {
        reference.to_string()
    }
}

/// v1 HtmlRender.ts:259-260 dataUriPrefix.
fn data_uri_prefix(path: &str) -> String {
    let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    let mime = scan::IMAGE_MIME_TYPES
        .iter()
        .find(|(e, _)| *e == ext)
        .map_or("application/octet-stream", |(_, m)| m);
    format!("data:{mime};base64,")
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A local image reference's file: its canonical path and size when it is a regular file outside
/// the host's own folders (v1 stats through links; GOAT 2 also refuses the host data folder and
/// /dev/fd here, as for pages).
fn image_file(reference: &str, internal: Option<&Path>) -> Option<(PathBuf, usize)> {
    let real = std::fs::canonicalize(file_path_for(reference)).ok()?;
    if within_internal(&real, internal) {
        return None;
    }
    let meta = std::fs::metadata(&real)
        .ok()
        .filter(std::fs::Metadata::is_file)?;
    Some((real, usize::try_from(meta.len()).unwrap_or(usize::MAX)))
}

/// [image_file] by the guard of the Vault fence.
fn fenced_image_file(
    reference: &str,
    files: &FencedFiles,
) -> Result<Option<(PathBuf, usize)>, FolderRefusal> {
    let real = files.resolve(Path::new(&file_path_for(reference)))?;
    let file = files
        .open_resolved(&real, Access::Read)
        .map(CheckedFile::into_file)?;
    let size = usize::try_from(file.metadata()?.len()).unwrap_or(usize::MAX);
    Ok(Some((real, size)))
}

/// Read at most MAX_IMAGE_BYTES + 1 bytes of an image. Opened non-blocking and checked on the
/// handle, so a FIFO or device swapped in after the stat is skipped instead of blocking the read.
fn read_image(real: &Path) -> Option<Vec<u8>> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(real).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    image_bytes(file)
}

fn image_bytes(file: std::fs::File) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(MAX_IMAGE_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(bytes)
}

/// None for a refusal that an unfenced agent gets as well, such as a missing file.
fn or_fence<T>(opened: Result<T, FolderRefusal>) -> Result<Option<T>, HtmlRenderError> {
    match opened {
        Ok(file) => Ok(Some(file)),
        Err(refusal) => match FenceRule::of(&refusal) {
            Some(rule) => Err(HtmlRenderError::Fence(rule)),
            None => Ok(None),
        },
    }
}

/// v1 HtmlRender.ts:318-405 inlineLocalImages: the page with every readable local image as a
/// data: URL, and the referenced paths that are not a readable image (first-seen order). Linear
/// in the references: each distinct path is looked at once.
fn inline_local_images(
    html: &str,
    reach: Reach<'_>,
) -> Result<(String, Vec<String>), HtmlRenderError> {
    let internal = (reach.internal)
        .map(|dir| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    let references = scan::find_local_images(html);
    let mut order: Vec<&str> = Vec::new();
    let mut files: HashMap<&str, Option<(PathBuf, usize)>> = HashMap::new();
    for &(start, end) in &references {
        let path = &html[start..end];
        if !files.contains_key(path) {
            order.push(path);
            let file = match reach.fenced {
                None => image_file(path, internal.as_deref()),
                Some(fenced) => or_fence(fenced_image_file(path, fenced))?.flatten(),
            };
            files.insert(path, file);
        }
    }
    let size_of = |path: &str| {
        files
            .get(path)
            .and_then(|f| f.as_ref().map(|(_, size)| *size))
    };
    if let Some((path, size)) = order
        .iter()
        .find_map(|p| size_of(p).filter(|s| *s > MAX_IMAGE_BYTES).map(|s| (*p, s)))
    {
        return Err(HtmlRenderError::ImageTooLarge {
            path: path.to_string(),
            size,
        });
    }
    let page_bytes = references.iter().fold(html.len(), |total, &(start, end)| {
        let path = &html[start..end];
        match size_of(path) {
            None => total,
            Some(size) => (total + data_uri_prefix(path).len() + size.div_ceil(3) * 4)
                .saturating_sub(path.len()),
        }
    });
    if page_bytes > MAX_PAGE_BYTES {
        return Err(HtmlRenderError::PageTooLarge { size: page_bytes });
    }
    // Files can grow after stat: bound each read and stop when the images cannot fit.
    let mut read_bytes = 0usize;
    let mut data_uris: HashMap<&str, String> = HashMap::new();
    for &path in &order {
        let Some(Some((real, _))) = files.get(path) else {
            continue;
        };
        let bytes = match reach.fenced {
            None => read_image(real),
            // The guard checks this opening like the first one, and the bytes come from it alone.
            Some(fenced) => or_fence(fenced.open_resolved(real, Access::Read))?
                .and_then(|file| image_bytes(file.into_file())),
        };
        let Some(bytes) = bytes.filter(|b| scan::is_image_bytes(b)) else {
            continue;
        };
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(HtmlRenderError::ImageTooLarge {
                path: path.to_string(),
                size: bytes.len(),
            });
        }
        read_bytes += bytes.len().div_ceil(3) * 4;
        if read_bytes > MAX_PAGE_BYTES {
            return Err(HtmlRenderError::PageTooLarge { size: read_bytes });
        }
        data_uris.insert(path, data_uri_prefix(path) + &base64(&bytes));
    }
    let mut inlined = String::with_capacity(page_bytes.min(MAX_PAGE_BYTES));
    let mut cursor = 0;
    for &(start, end) in &references {
        let Some(uri) = data_uris.get(&html[start..end]) else {
            continue;
        };
        inlined.push_str(&html[cursor..start]);
        inlined.push_str(uri);
        cursor = end;
    }
    inlined.push_str(&html[cursor..]);
    if inlined.len() > MAX_PAGE_BYTES {
        return Err(HtmlRenderError::PageTooLarge {
            size: inlined.len(),
        });
    }
    let missing = order
        .into_iter()
        .filter(|path| !data_uris.contains_key(path))
        .map(str::to_string)
        .collect();
    Ok((inlined, missing))
}

/// v1 packages/shared/src/path.ts:14 isNetworkPath.
fn is_network_path(value: &str) -> bool {
    let b = value.as_bytes();
    b.len() >= 2 && matches!(b[0], b'/' | b'\\') && matches!(b[1], b'/' | b'\\')
}

/// v1 HtmlRender.ts:51 HTML_FILE_EXTENSION `/\.html?$/i`.
fn has_html_extension(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.ends_with(".html") || lower.ends_with(".htm")
}

/// Node's path.normalize for an absolute POSIX path (lexical . and ..).
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    format!("/{}", parts.join("/"))
}

fn dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(i) => &path[..i],
    }
}

fn is_windows_absolute(value: &str) -> bool {
    let b = value.as_bytes();
    is_network_path(value)
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

enum Link {
    Network,
    Next(String),
}

/// v1 htmlPagePath.ts firstLink: the first link in an absolute path, as the absolute path it
/// names with the rest appended.
fn first_link(file_path: &str) -> Option<Link> {
    let segments: Vec<&str> = file_path
        .split(['/', '\\'])
        .filter(|s| !s.is_empty())
        .collect();
    let mut prefix = "/".to_string();
    for (index, segment) in segments.iter().enumerate() {
        prefix = normalize(&format!("{prefix}/{segment}"));
        if is_network_path(&prefix) {
            return Some(Link::Network);
        }
        let Ok(target) = std::fs::read_link(&prefix) else {
            continue;
        };
        let target = target.to_string_lossy().into_owned();
        let absolute = if is_windows_absolute(&target) || target.starts_with('/') {
            target
        } else {
            normalize(&format!("{}/{target}", dirname(&prefix)))
        };
        let rest = &segments[index + 1..];
        return Some(Link::Next(if rest.is_empty() {
            absolute
        } else {
            normalize(&format!("{absolute}/{}", rest.join("/")))
        }));
    }
    None
}

/// v1 htmlPagePath.ts resolveLocalPagePath: link targets are read, never followed, so a path that
/// names or links to a network share is refused before anything opens it.
fn resolve_local_page_path(file_path: &str) -> Option<String> {
    let mut current = file_path.to_string();
    for _ in 0..=40 {
        if is_network_path(&current) {
            return None;
        }
        match first_link(&current) {
            None => return Some(current),
            Some(Link::Network) => return None,
            Some(Link::Next(next)) => current = next,
        }
    }
    None
}

/// v1 apps/server/src/auth/serverInternalPaths.ts:11-29: the host's own data folder (tokens, keys, thread stores) and
/// /dev/fd are never read for a caller.
fn is_internal(real: &Path, internal: Option<&Path>) -> bool {
    let internal =
        internal.map(|dir| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf()));
    within_internal(real, internal.as_deref())
}

/// [is_internal] with the data folder already canonical.
fn within_internal(real: &Path, internal: Option<&Path>) -> bool {
    real.starts_with("/dev/fd") || internal.is_some_and(|dir| real.starts_with(dir))
}

/// v1 apps/server/src/assets/MediaFile.ts:93-150 openMediaFile (no workspace root): open without following links and
/// check the opened file is the regular file the path still names.
fn open_media_file(real: &Path) -> std::io::Result<Option<(std::fs::File, std::fs::Metadata)>> {
    let before = std::fs::symlink_metadata(real)?;
    if !before.is_file() {
        return Ok(None);
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(real)?;
    let info = file.metadata()?;
    if !info.is_file() || !same_file(&info, &before) {
        return Ok(None);
    }
    if std::fs::canonicalize(real)? != real {
        return Ok(None);
    }
    // The checks above name the path; this one asks the open file where it is.
    #[cfg(windows)]
    if !crate::files::search_stream::opened_at(&file, real) {
        return Ok(None);
    }
    let after = std::fs::symlink_metadata(real)?;
    if !after.is_file() || !same_file(&info, &after) {
        return Ok(None);
    }
    Ok(Some((file, info)))
}

#[cfg(unix)]
fn same_file(a: &std::fs::Metadata, b: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    a.dev() == b.dev() && a.ino() == b.ino()
}
#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    true
}

/// Unlike client reads, the caller may be sandboxed: a second hard link could give any file an
/// .html name (v1 HtmlRender.ts:498-553, readPageFile).
#[cfg(unix)]
fn single_link(info: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    info.nlink() == 1
}
/// Windows says it only of the open file; a file that does not say is refused.
#[cfg(windows)]
fn single_link(file: &std::fs::File) -> bool {
    crate::files::search_stream::windows_handle_info(file)
        .is_ok_and(|info| info.nNumberOfLinks == 1)
}

/// v1 HtmlRender.ts:498-553 readPageFile. internal is the host's data folder.
pub fn read_page_file(file_path: &str, internal: Option<&Path>) -> Result<String, HtmlRenderError> {
    read_page_file_for(file_path, Reach::unfenced(internal))
}

fn read_page_file_for(file_path: &str, reach: Reach<'_>) -> Result<String, HtmlRenderError> {
    let unreadable = || HtmlRenderError::File {
        path: file_path.to_string(),
    };
    if !Path::new(file_path).is_absolute()
        || is_network_path(file_path)
        || !has_html_extension(file_path)
    {
        return Err(unreadable());
    }
    // Check the resolved file, so a link named .html cannot reach another file.
    let real: PathBuf = match reach.fenced {
        None => {
            let local = resolve_local_page_path(file_path).ok_or_else(unreadable)?;
            std::fs::canonicalize(&local).map_err(|_| unreadable())?
        }
        Some(files) => or_fence(files.resolve(Path::new(file_path)))?.ok_or_else(unreadable)?,
    };
    // Without the verbatim prefix canonicalize adds on Windows, which reads as a network path; a
    // share stays one.
    let real_text = crate::assets::agent_files::strip_verbatim(&real.to_string_lossy());
    if !has_html_extension(&real_text)
        || is_network_path(&real_text)
        || is_internal(&real, reach.internal)
    {
        return Err(unreadable());
    }
    let (mut file, info) = match reach.fenced {
        None => match open_media_file(&real) {
            Ok(Some(opened)) => opened,
            Ok(None) | Err(_) => return Err(unreadable()),
        },
        Some(files) => {
            let file = or_fence(files.open_resolved(&real, Access::Read))?;
            let file = file.ok_or_else(unreadable)?.into_file();
            let info = file.metadata().map_err(|_| unreadable())?;
            (file, info)
        }
    };
    #[cfg(unix)]
    let single = single_link(&info);
    #[cfg(windows)]
    let single = single_link(&file);
    if !single {
        return Err(unreadable());
    }
    let size = usize::try_from(info.len()).unwrap_or(usize::MAX);
    if size > MAX_PAGE_BYTES {
        return Err(HtmlRenderError::FileTooLarge {
            path: file_path.to_string(),
            size,
        });
    }
    // One read may return fewer bytes: fill up to the checked size; growth past it is ignored.
    let mut buffer = vec![0u8; size];
    let mut filled = 0;
    while filled < size {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(unreadable()),
        }
    }
    let html = String::from_utf8_lossy(&buffer[..filled]).into_owned();
    // Like the image check, judge the bytes: accept both HTML fragments and full documents, while
    // still refusing renamed .env or key files.
    if scan::starts_like_html_fragment(&html) {
        Ok(html)
    } else {
        Err(unreadable())
    }
}

/// First half of `html.render`: validate/read the source and prepare the normalized page.
/// Enforces [MAX_HTML_LENGTH] (256 KiB) on inline fragments while keeping [MAX_PAGE_BYTES]
/// (25 MiB) for local files and post-image-inlining output.
pub fn render(source: Source, internal: Option<&Path>) -> Result<String, HtmlRenderError> {
    render_for(source, Reach::unfenced(internal))
}

/// [render] with the files that the caller can reach.
pub fn render_for(source: Source, reach: Reach<'_>) -> Result<String, HtmlRenderError> {
    let html = match source {
        Source::Html(html) => {
            if html.len() > MAX_HTML_LENGTH {
                return Err(HtmlRenderError::TooLarge { size: html.len() });
            }
            html
        }
        Source::Path(path) => read_page_file_for(&path, reach)?,
    };
    prepare_for(&html, reach)
}

/// Second half of `html.render`: persist the prepared page under a fresh attachment id.
pub fn keep(
    assets: &AssetService,
    thread: &ThreadId,
    page: &str,
    title: &str,
    height: Option<f64>,
    mode: WidgetDisplayMode,
) -> Result<HtmlRenderReference, HtmlRenderError> {
    let attachment_id = format!("html-{:016x}", rand::random::<u64>());
    assets
        .put_thread_blob(thread, &attachment_id, "text/html", page.as_bytes())
        .map_err(|e| {
            tracing::warn!(error = %e, "an HTML render could not be kept");
            HtmlRenderError::Store
        })?;
    Ok(HtmlRenderReference {
        attachment_id,
        title: page_title(title),
        height: height.map(clamp_height),
        mode,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd, 0x00]), "//79AA==");
    }

    #[test]
    fn titles_and_heights_follow_v1() {
        assert_eq!(page_title("  Chart \n"), "Chart");
        assert_eq!(page_title(" \u{a0} "), "HTML");
        assert_eq!(page_title(&"x".repeat(250)).len(), 200);
        assert_eq!(clamp_height(5.0), 80);
        assert_eq!(clamp_height(640.0), 640);
        assert_eq!(clamp_height(99_999.0), 2000);
        assert_eq!(clamp_height(-3.0), 80);
    }

    #[test]
    fn messages_are_v1s() {
        assert_eq!(
            HtmlRenderError::FileTooLarge {
                path: "/p.html".into(),
                size: 30 * MIB
            }
            .to_string(),
            "/p.html is 30.0 MiB; a page must be at most 25.0 MiB."
        );
        assert_eq!(
            HtmlRenderError::ImagesNotFound {
                paths: vec!["/a.png".into(), "/b.png".into()]
            }
            .to_string(),
            "These local images could not be read: /a.png, /b.png. Use absolute paths to existing image files, or remove them."
        );
    }

    #[test]
    fn link_resolution_is_lexical_and_refuses_shares() {
        assert_eq!(normalize("/a/./b/../c//d"), "/a/c/d");
        assert_eq!(normalize("/../x"), "/x");
        assert!(resolve_local_page_path("//server/share/p.html").is_none());
        assert_eq!(
            resolve_local_page_path("/no-such-dir-goat2/p.html").as_deref(),
            Some("/no-such-dir-goat2/p.html")
        );
    }
}

#[cfg(all(test, unix))]
mod fenced_tests;
