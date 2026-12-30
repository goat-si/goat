//! Canonical LiveHTML security policy & CSP-wrapped document builder.
//!
//! The only source of the documents, scripts and styles the WebViews of both native apps show a visual with.

mod sanitize;
mod scripts;
mod surface;

pub use scripts::{LiveHtmlScript, build_live_html_script, needs_chart_runtime};
pub use surface::{
    LiveHtmlSurface, LiveHtmlTooLarge, MAX_ARTIFACT_DOCUMENT_BYTES, MAX_HOST_RENDER_BYTES,
};

use sanitize::sanitize_fragment;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use surface::{ARTIFACT_CHART_CSS, ARTIFACT_DOCUMENT_CSS, has_doctype};
use url::Url;

/// Maximum UTF-8 byte budget for a single LiveHTML/SVG fragment (256 KiB).
pub const MAX_FRAGMENT_BYTES: usize = 256 * 1024;

/// Default height bounds matching mobile live visual WebViews.
pub const MIN_CONTENT_HEIGHT: u32 = 64;
pub const DEFAULT_MAX_CONTENT_HEIGHT: u32 = 20_000;
pub const STREAM_HEIGHT_STEP_PX: u32 = 64;

/// Strict zero-egress CSP for interactive `live-html` / `html.render` / `mcp-app` documents.
pub const STRICT_INTERACTIVE_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; img-src data: blob:; font-src data:; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; webrtc 'block'";

/// Strict non-scriptable CSP for static `.svg` documents (`script-src 'none'`).
pub const STRICT_STATIC_SVG_CSP: &str = "default-src 'none'; style-src 'unsafe-inline'; script-src 'none'; img-src data: blob:; font-src data:; connect-src 'none'; worker-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'; form-action 'none'; webrtc 'block'";

const DEFAULT_SANS_FONT: &str = r#"-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", system-ui, sans-serif"#;
const DEFAULT_MONO_FONT: &str = r#""SF Mono", "SFMono-Regular", Menlo, Consolas, monospace"#;

/// The kit of the web's live visuals. It sits in cascade layers, so every rule of an author wins.
const KIT_CSS: &str = include_str!("assets/kit.css");

/// Sandbox rendering mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveHtmlRenderMode {
    LiveHtml,
    HtmlRender,
    Svg,
    McpApp,
}

/// Appearance scheme for theme token injection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveHtmlThemeMode {
    Light,
    Dark,
}

/// Fail-closed navigation verdict for WebView navigation delegates.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum LiveHtmlNavigationDecision {
    Allow,
    OpenExternal { url: String },
    Block,
}

/// KitCSS theme token inputs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LiveHtmlThemeTokens {
    pub mode: LiveHtmlThemeMode,
    pub font_scale: f32,
    pub high_contrast: bool,
    pub reduced_motion: bool,
    pub tokens: BTreeMap<String, String>,
}

impl Default for LiveHtmlThemeTokens {
    fn default() -> Self {
        Self {
            mode: LiveHtmlThemeMode::Dark,
            font_scale: 1.0,
            high_contrast: false,
            reduced_motion: false,
            tokens: BTreeMap::new(),
        }
    }
}

impl LiveHtmlThemeTokens {
    fn clamped_font_scale(&self) -> f32 {
        if self.font_scale.is_finite() {
            self.font_scale.clamp(0.85, 1.35)
        } else {
            1.0
        }
    }
}

/// Options for [`build_live_html_document`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveHtmlDocumentOptions {
    pub mode: LiveHtmlRenderMode,
    /// Decides the byte limit and the page layout. `fullscreen` only changes inline fragments.
    #[serde(default)]
    pub surface: LiveHtmlSurface,
    pub theme: LiveHtmlThemeTokens,
    /// The nonce of the native bridge in the page world (Android). Empty on iOS, whose bridge is
    /// [`LiveHtmlScript::IsolatedBridge`].
    pub bridge_nonce: String,
    /// The title of an inline document that is saved as a page of its own.
    pub title: Option<String>,
    pub fullscreen: bool,
    pub compact: bool,
    pub is_final: bool,
}

/// Returns the strict zero-external-egress CSP for `mode`.
pub fn csp_for_mode(mode: LiveHtmlRenderMode) -> &'static str {
    match mode {
        LiveHtmlRenderMode::Svg => STRICT_STATIC_SVG_CSP,
        LiveHtmlRenderMode::LiveHtml
        | LiveHtmlRenderMode::HtmlRender
        | LiveHtmlRenderMode::McpApp => STRICT_INTERACTIVE_CSP,
    }
}

/// Escapes characters that can break out of inline `<script>` blocks or JS string literals.
pub fn escape_for_inline_script(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("\\u0026"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Sanitizes CSS property values to prevent rule, comment, `url()`, control-char, or `<style>` breakout injection.
pub fn sanitize_css_value(raw: &str) -> String {
    let mut current: String = raw
        .chars()
        .filter(|&c| {
            !matches!(c, ';' | '{' | '}' | '<' | '>' | '\r' | '\n' | '\0')
                && ((c as u32) >= 0x20 || c == '\t')
        })
        .collect();
    for _ in 0..4 {
        let next =
            strip_ascii_case_insensitive(&current.replace("/*", "").replace("*/", ""), "url(");
        if next == current {
            break;
        }
        current = next;
    }
    current
}

/// Validates a custom CSS variable name (`^--[a-z0-9-]+$`).
pub fn is_valid_css_var_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("--") else {
        return false;
    };
    !rest.is_empty()
        && rest
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Constant-time string comparison for per-instance bridge token validation.
pub fn constant_time_eq(left: &str, right: &str) -> bool {
    let a = left.as_bytes();
    let b = right.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Returns `true` when `raw` targets an external network scheme (`http:`, `https:`, `ws:`, `wss:`,
/// or protocol-relative `//`) after stripping ASCII control/whitespace characters.
pub fn is_blocked_egress_url(raw: &str) -> bool {
    let normalized: String = raw
        .chars()
        .filter(|&c| (c as u32) > 0x20)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    normalized.starts_with("//")
        || normalized.starts_with("http:")
        || normalized.starts_with("https:")
        || normalized.starts_with("ws:")
        || normalized.starts_with("wss:")
}

/// Validates that `raw` is a clean `https://` URL without userinfo credentials or control chars.
pub fn is_safe_external_https_url(raw: &str) -> bool {
    if raw.is_empty() || contains_control_chars(raw) {
        return false;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    parsed.scheme().eq_ignore_ascii_case("https")
        && parsed.host_str().is_some_and(|h| !h.is_empty())
        && parsed.username().is_empty()
        && parsed.password().is_none()
}

/// Fail-closed WebView navigation policy (port of `LiveHtmlSecurityPolicy.navigationDecision`).
pub fn navigation_decision(
    url: &str,
    is_main_frame: bool,
    is_user_link_activated: bool,
    mode: LiveHtmlRenderMode,
    source_url: Option<&str>,
    allowed_frame_domains: &[String],
) -> LiveHtmlNavigationDecision {
    if url.is_empty() || contains_control_chars(url) {
        return LiveHtmlNavigationDecision::Block;
    }

    let target_no_frag = strip_fragment(url);
    if target_no_frag.eq_ignore_ascii_case("about:blank") {
        return LiveHtmlNavigationDecision::Allow;
    }

    if matches!(
        mode,
        LiveHtmlRenderMode::HtmlRender | LiveHtmlRenderMode::McpApp
    ) && let Some(src) = source_url
        && is_valid_asset_source_url(src)
        && target_no_frag == strip_fragment(src)
    {
        return LiveHtmlNavigationDecision::Allow;
    }

    if !is_main_frame
        && mode == LiveHtmlRenderMode::McpApp
        && matches_allowed_https_frame_domain(url, allowed_frame_domains)
    {
        return LiveHtmlNavigationDecision::Allow;
    }

    if is_main_frame && is_user_link_activated && is_safe_external_https_url(url) {
        return LiveHtmlNavigationDecision::OpenExternal {
            url: url.to_owned(),
        };
    }

    LiveHtmlNavigationDecision::Block
}

/// Clamps measured WebView content height safely into `[min_height, max_height]`.
pub fn clamp_content_height(raw_height: f64, min_height: u32, max_height: u32) -> u32 {
    let safe_min = min_height.max(1);
    let safe_max = max_height.max(safe_min);
    if !raw_height.is_finite() || raw_height <= 0.0 {
        return safe_min;
    }
    let ceiled = raw_height.ceil();
    if ceiled >= f64::from(safe_max) {
        safe_max
    } else if ceiled <= f64::from(safe_min) {
        safe_min
    } else {
        ceiled as u32
    }
}

/// Quantizes height monotonically in 64px steps while streaming, snapping cleanly on final.
pub fn compute_stepped_stream_height(
    current_height: u32,
    measured_height: f64,
    is_final: bool,
) -> u32 {
    let clamped = clamp_content_height(
        measured_height,
        MIN_CONTENT_HEIGHT,
        DEFAULT_MAX_CONTENT_HEIGHT,
    );
    if is_final {
        return clamped;
    }
    let stepped = clamped
        .div_ceil(STREAM_HEIGHT_STEP_PX)
        .saturating_mul(STREAM_HEIGHT_STEP_PX);
    stepped.max(current_height).min(DEFAULT_MAX_CONTENT_HEIGHT)
}

/// Builds a complete document: the CSP and the network lockdown come before the sanitized fragment and every other script.
///
/// On [`LiveHtmlSurface::ArtifactDocument`] the source is the page itself and `theme`, `fullscreen` and
/// `compact` do not apply. Load the result as a document. It has no `#goat-viz-root` (SVG excepted).
///
/// Returns [`LiveHtmlTooLarge`] when `fragment` is over the limit of `options.surface`; it is never truncated.
pub fn build_live_html_document(
    fragment: &str,
    options: &LiveHtmlDocumentOptions,
) -> Result<String, LiveHtmlTooLarge> {
    options.surface.check_size(fragment)?;
    let is_document = options.surface == LiveHtmlSurface::ArtifactDocument;
    let is_page = is_document && options.mode != LiveHtmlRenderMode::Svg;
    // Past the start of a file a byte order mark is a character, which would open the page's body early.
    let fragment = match fragment.strip_prefix('\u{feff}') {
        Some(rest) if is_page => rest,
        _ => fragment,
    };
    let appearance = match options.theme.mode {
        LiveHtmlThemeMode::Light => "light",
        LiveHtmlThemeMode::Dark => "dark",
    };
    let sanitized_body = sanitize_fragment(fragment, options.mode, !options.is_final);
    // On an artifact page the host tags carry no class or theme: the parser would then drop the
    // author's own `<html>` and `<body>` attributes of the same name.
    let is_svg = options.mode == LiveHtmlRenderMode::Svg;
    let has_charts = !is_svg && options.is_final && needs_chart_runtime(fragment);
    let (html_attrs, styles) = if is_document {
        let chart_css = if has_charts { ARTIFACT_CHART_CSS } else { "" };
        (
            String::new(),
            format!(r#"<style id="goat-document">{ARTIFACT_DOCUMENT_CSS}{chart_css}</style>"#),
        )
    } else {
        let theme = &options.theme;
        let mut attrs = format!(r#" class="{appearance}" data-theme="{appearance}""#);
        if theme.high_contrast {
            attrs.push_str(r#" data-high-contrast="true""#);
        }
        if theme.reduced_motion {
            attrs.push_str(r#" data-reduced-motion="true""#);
        }
        let theme_css = build_root_theme_css(theme);
        (
            attrs,
            format!(
                "<style id=\"goat-theme\">{theme_css}</style>\n<style id=\"goat-viz-kit\">{KIT_CSS}</style>"
            ),
        )
    };
    let title = match &options.title {
        Some(title) if !is_document => format!("<title>{}</title>\n", escape_html_text(title)),
        _ => String::new(),
    };
    let csp = csp_for_mode(options.mode);
    let density_attr = if options.compact {
        r#" data-density="compact""#
    } else {
        ""
    };
    let body_class = if options.fullscreen && !is_document {
        r#" class="goat-fullscreen""#
    } else {
        ""
    };

    let head_script = if is_svg {
        String::new()
    } else {
        let bridge = match options.surface {
            LiveHtmlSurface::StreamShell => String::new(),
            LiveHtmlSurface::ArtifactDocument if !options.bridge_nonce.is_empty() => {
                scripts::page_bridge(&options.bridge_nonce)
            }
            LiveHtmlSurface::ArtifactDocument if !scripts::needs_goat_bridge(fragment) => {
                String::new()
            }
            _ => scripts::goat_bridge(appearance),
        };
        let charts = if has_charts {
            format!(
                "<script id=\"goat-viz-chart-runtime\">{}</script>",
                scripts::CHART_RUNTIME
            )
        } else {
            String::new()
        };
        format!("<script>{}{bridge}</script>{charts}", scripts::LOCKDOWN)
    };

    let doctype = if is_page && !has_doctype(fragment) {
        ""
    } else {
        "<!doctype html>\n"
    };
    let head = format!(
        "{doctype}\
         <html{html_attrs} data-goat-live-visual=\"1\">\n\
         <head>\n\
         <meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1,viewport-fit=cover\">\n\
         <meta http-equiv=\"x-dns-prefetch-control\" content=\"off\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"{csp}\">\n\
         {title}{styles}\n\
         {head_script}\n\
         </head>\n"
    );

    if is_page {
        // The author's page follows the host head directly, so the parser puts its head content in
        // `<head>`, opens its own `<body>`, and `body` keeps the children the author gave it.
        return Ok(format!("{head}{sanitized_body}"));
    }

    let runtime = if options.surface == LiveHtmlSurface::StreamShell && !is_svg {
        format!(
            "<script>{}</script>",
            scripts::stream_runtime(&options.bridge_nonce)
        )
    } else {
        String::new()
    };
    let rendered_content = if is_svg {
        format!(r#"<div class="goat-svg-stage">{sanitized_body}</div>"#)
    } else {
        sanitized_body
    };

    Ok(format!(
        "{head}\
         <body{body_class}><div id=\"goat-viz-root\"{density_attr}>{rendered_content}</div>{runtime}</body>\n\
         </html>"
    ))
}

fn build_root_theme_css(theme: &LiveHtmlThemeTokens) -> String {
    let mode_name = match theme.mode {
        LiveHtmlThemeMode::Light => "light",
        LiveHtmlThemeMode::Dark => "dark",
    };
    let scale = theme.clamped_font_scale();
    let mut css = format!(
        ":root{{color-scheme:{mode_name};--font-sans:{DEFAULT_SANS_FONT};--font-mono:{DEFAULT_MONO_FONT};--goat-font-scale:{scale:.2};"
    );
    for (name, value) in safe_theme_tokens(theme) {
        css.push_str(name);
        css.push(':');
        css.push_str(&value);
        css.push(';');
    }
    css.push('}');
    css
}

/// The theme variables with a valid name, each with a value that cannot leave its declaration.
fn safe_theme_tokens(theme: &LiveHtmlThemeTokens) -> BTreeMap<&str, String> {
    theme
        .tokens
        .iter()
        .filter(|(name, _)| is_valid_css_var_name(name))
        .map(|(name, value)| (name.as_str(), sanitize_css_value(value)))
        .collect()
}

fn escape_html_text(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn contains_control_chars(raw: &str) -> bool {
    raw.chars().any(|c| (c as u32) < 0x20 || (c as u32) == 0x7F)
}

fn strip_fragment(url: &str) -> &str {
    url.split('#').next().unwrap_or(url)
}

fn strip_ascii_case_insensitive(input: &str, needle_lower: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find(needle_lower) {
        let start = cursor + rel;
        out.push_str(&input[cursor..start]);
        cursor = start + needle_lower.len();
    }
    out.push_str(&input[cursor..]);
    out
}

fn is_valid_asset_source_url(raw: &str) -> bool {
    if raw.is_empty() || contains_control_chars(raw) {
        return false;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if parsed.scheme().eq_ignore_ascii_case("https") {
        return !host.is_empty();
    }
    parsed.scheme().eq_ignore_ascii_case("http")
        && matches!(
            host.to_ascii_lowercase().as_str(),
            "127.0.0.1" | "localhost" | "[::1]" | "::1"
        )
}

/// Matches an `https://` subframe URL strictly against MCP App `frameDomains` entries.
///
/// Supports `https://host[:port]`, `https://*.domain[:port]`, `host[:port]`, and `*.domain[:port]`.
/// Exact host entries NEVER match subdomains unless an explicit `*.` wildcard prefix is present.
fn matches_allowed_https_frame_domain(raw: &str, allowed_domains: &[String]) -> bool {
    if !is_safe_external_https_url(raw) {
        return false;
    }
    let Ok(parsed) = Url::parse(raw) else {
        return false;
    };
    let Some(target_host) = parsed.host_str().map(str::to_ascii_lowercase) else {
        return false;
    };
    let target_port = parsed.port_or_known_default().unwrap_or(443);

    allowed_domains.iter().any(|entry| {
        let Some((wildcard, allowed_host, allowed_port)) = parse_allowed_frame_domain(entry) else {
            return false;
        };
        if target_port != allowed_port {
            return false;
        }
        if wildcard {
            target_host.ends_with(&format!(".{allowed_host}"))
        } else {
            target_host == allowed_host
        }
    })
}

fn parse_allowed_frame_domain(raw: &str) -> Option<(bool, String, u16)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || contains_control_chars(trimmed) {
        return None;
    }
    let without_scheme = if let Some(rest) = trimmed.strip_prefix("https://") {
        rest
    } else if let Some(rest) = trimmed.strip_prefix("HTTPS://") {
        rest
    } else if trimmed.contains("://") {
        // Reject non-https schemes (`http://`, `ws://`, etc.).
        return None;
    } else {
        trimmed
    };

    // Reject path, query, fragment, or userinfo in domain pattern.
    if without_scheme.contains('/')
        || without_scheme.contains('?')
        || without_scheme.contains('#')
        || without_scheme.contains('@')
    {
        return None;
    }

    let (wildcard, host_port) = if let Some(rest) = without_scheme.strip_prefix("*.") {
        (true, rest)
    } else {
        (false, without_scheme)
    };

    let (host, port) = if let Some((h, p)) = host_port.rsplit_once(':') {
        let parsed_port = p.parse::<u16>().ok()?;
        (h, parsed_port)
    } else {
        (host_port, 443)
    };

    let host_lower = host.to_ascii_lowercase();
    if host_lower.is_empty()
        || host_lower.starts_with('.')
        || host_lower.ends_with('.')
        || host_lower.contains('*')
    {
        return None;
    }
    Some((wildcard, host_lower, port))
}

#[cfg(test)]
mod surface_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enforces_strict_csp_and_zero_egress_navigation() {
        assert!(csp_for_mode(LiveHtmlRenderMode::LiveHtml).contains("connect-src 'none'"));
        assert!(csp_for_mode(LiveHtmlRenderMode::Svg).contains("script-src 'none'"));

        assert!(is_blocked_egress_url("https://evil.example/x"));
        assert!(is_blocked_egress_url("  \t//evil.example/x"));
        assert!(is_blocked_egress_url("wss://evil.example/ws"));
        assert!(!is_blocked_egress_url("about:blank"));

        assert_eq!(
            navigation_decision(
                "about:blank#section",
                true,
                false,
                LiveHtmlRenderMode::LiveHtml,
                None,
                &[]
            ),
            LiveHtmlNavigationDecision::Allow
        );
        assert_eq!(
            navigation_decision(
                "https://docs.example.com/guide",
                true,
                true,
                LiveHtmlRenderMode::LiveHtml,
                None,
                &[]
            ),
            LiveHtmlNavigationDecision::OpenExternal {
                url: "https://docs.example.com/guide".to_owned()
            }
        );
        assert_eq!(
            navigation_decision(
                "https://docs.example.com/guide",
                true,
                false,
                LiveHtmlRenderMode::LiveHtml,
                None,
                &[]
            ),
            LiveHtmlNavigationDecision::Block
        );
        // Exact frame domain allows exact host + port only; arbitrary subdomain is BLOCKED.
        assert_eq!(
            navigation_decision(
                "https://app.example.com/embed",
                false,
                false,
                LiveHtmlRenderMode::McpApp,
                None,
                &["https://app.example.com".to_owned()]
            ),
            LiveHtmlNavigationDecision::Allow
        );
        assert_eq!(
            navigation_decision(
                "https://evil.app.example.com/embed",
                false,
                false,
                LiveHtmlRenderMode::McpApp,
                None,
                &["https://app.example.com".to_owned()]
            ),
            LiveHtmlNavigationDecision::Block
        );
        // Explicit wildcard + port matching.
        assert_eq!(
            navigation_decision(
                "https://sub.allowed.example:8443/frame",
                false,
                false,
                LiveHtmlRenderMode::McpApp,
                None,
                &["https://*.allowed.example:8443".to_owned()]
            ),
            LiveHtmlNavigationDecision::Allow
        );
        assert_eq!(
            navigation_decision(
                "https://sub.allowed.example:9443/frame",
                false,
                false,
                LiveHtmlRenderMode::McpApp,
                None,
                &["https://*.allowed.example:8443".to_owned()]
            ),
            LiveHtmlNavigationDecision::Block
        );
        assert_eq!(
            navigation_decision(
                "http://127.0.0.1:41234/render/1#top",
                true,
                false,
                LiveHtmlRenderMode::HtmlRender,
                Some("http://127.0.0.1:41234/render/1"),
                &[]
            ),
            LiveHtmlNavigationDecision::Allow
        );
        let with_userinfo = format!("https://{}:{}@docs.example.com", "alice", "demo");
        assert!(!is_safe_external_https_url(&with_userinfo));
        assert!(!is_safe_external_https_url("javascript:alert(1)"));
        assert!(constant_time_eq("abc123", "abc123"));
        assert!(!constant_time_eq("abc123", "abc124"));
    }

    #[test]
    fn sanitizes_all_p0_html5_svg_splice_and_unclosed_tag_bypasses() {
        // Basic + streaming dangerous tags.
        let hostile = r#"<base href="https://evil.example"><meta title=">" http-equiv="refresh" content="0"><iframe src="x"></iframe ><div onclick="alert(1)" data-ok="yes">Hello</div><script>evil()</script >"#;
        let clean = sanitize_fragment(hostile, LiveHtmlRenderMode::LiveHtml, true);
        assert!(!clean.contains("<base"));
        assert!(!clean.contains("http-equiv"));
        assert!(!clean.contains("<iframe"));
        assert!(!clean.contains("onclick"));
        assert!(!clean.contains("<script"));
        assert!(clean.contains("data-ok=\"yes\""));
        assert!(clean.contains("Hello"));

        // P0 #1: Unclosed streaming script & unclosed base fail closed to EOF.
        let unclosed_script = "<p>ok</p><script>steal()";
        let clean_unclosed = sanitize_fragment(unclosed_script, LiveHtmlRenderMode::LiveHtml, true);
        assert_eq!(clean_unclosed, "<p>ok</p>");
        let unclosed_base = "<p>ok</p><base href=\"https://evil.example\"";
        assert_eq!(
            sanitize_fragment(unclosed_base, LiveHtmlRenderMode::LiveHtml, false),
            "<p>ok</p>"
        );

        // P0 #2: Non-whitespace HTML5 attribute separators (`/` and post-quote).
        let slash_attr = r#"<img/onerror=alert(1)><svg/onload=alert(1)><div class="x"onclick="alert(1)">ok</div>"#;
        let clean_slash = sanitize_fragment(slash_attr, LiveHtmlRenderMode::LiveHtml, true);
        assert!(!clean_slash.to_ascii_lowercase().contains("onerror"));
        assert!(!clean_slash.to_ascii_lowercase().contains("onload"));
        assert!(!clean_slash.to_ascii_lowercase().contains("onclick"));
        assert!(clean_slash.contains("ok"));

        // P0 #3: Nested & deep splice bypasses cannot reconstruct forbidden tags or live event-bearing tags.
        for splice in [
            "<scr<script></script>ipt>alert(1)</script>",
            "<<<<<<script></script>script>alert(1)</script>",
            "<ba<script></script>se href=\"https://evil.example\">",
            "<if<iframe/>rame src=\"x\"></iframe>",
            "<div on<script></script>click=\"alert(1)\">x</div>",
        ] {
            let out = sanitize_fragment(splice, LiveHtmlRenderMode::LiveHtml, true);
            let low = out.to_ascii_lowercase();
            assert!(!low.contains("<script"), "splice survived: {out}");
            assert!(!low.contains("<base"), "splice survived: {out}");
            assert!(!low.contains("<iframe"), "splice survived: {out}");
            // Any malformed outer `<div` around a spliced `<script>` is neutralized to `&lt;div` (no live tag).
            assert!(
                !low.contains("<div") || !low.contains("onclick"),
                "live onclick tag survived: {out}"
            );
        }

        // Allowed final `<script>` preserves JS `<` and `<<` operators intact.
        let final_js = "<script>const x = (1 << 2) < 10;</script>";
        assert_eq!(
            sanitize_fragment(final_js, LiveHtmlRenderMode::LiveHtml, false),
            final_js
        );

        // Round 2 P0 #1: HTML5 abrupt comments (`<!-->`, `<!--->`) and `--!>` cannot smuggle tags.
        for comment_attack in [
            "<!--><script>alert(1)</script><!-- -->",
            "<!---><img src=x onerror=alert(1)><!-- -->",
            "<!-- x --!><iframe src=\"https://evil.example\"></iframe><!-- -->",
        ] {
            let out = sanitize_fragment(comment_attack, LiveHtmlRenderMode::LiveHtml, true);
            let low = out.to_ascii_lowercase();
            assert!(!low.contains("<script"), "comment bypass: {out}");
            assert!(!low.contains("onerror"), "comment bypass: {out}");
            assert!(!low.contains("<iframe"), "comment bypass: {out}");
        }

        // Round 2 P0 #2: Foreign-content `<svg><style>` is tokenized (not RAWTEXT) in both Svg and LiveHtml modes.
        let svg_style_script = "<svg><style><script>alert(1)</script><foreignObject><div>x</div></foreignObject></style></svg>";
        let cleaned_svg_style = sanitize_fragment(svg_style_script, LiveHtmlRenderMode::Svg, false);
        assert!(!cleaned_svg_style.to_ascii_lowercase().contains("<script"));
        assert!(
            !cleaned_svg_style
                .to_ascii_lowercase()
                .contains("foreignobject")
        );

        let live_svg_style = "<svg><style><iframe src=\"https://evil.example\"></iframe><base href=\"https://evil.example\"></style></svg>";
        let cleaned_live_svg_style =
            sanitize_fragment(live_svg_style, LiveHtmlRenderMode::LiveHtml, false);
        assert!(
            !cleaned_live_svg_style
                .to_ascii_lowercase()
                .contains("<iframe")
        );
        assert!(
            !cleaned_live_svg_style
                .to_ascii_lowercase()
                .contains("<base")
        );

        // Round 2 P0 #3: Leading-zero numeric HTML character references decode per HTML5.
        let leading_zero_svg =
            r#"<svg><a href="&#00000000106;avascript&#00000000058;alert(1)">x</a></svg>"#;
        let cleaned_lz = sanitize_fragment(leading_zero_svg, LiveHtmlRenderMode::Svg, false);
        assert!(!cleaned_lz.to_ascii_lowercase().contains("href"));

        // Round 2 P2: CSS `u/*r*/l(` splice stripped at fixed point.
        assert!(!sanitize_css_value("u/*r*/l(https://evil.example)").contains("url("));

        // P0 #4: SVG unquoted links, HTML entity-encoded schemes, svg+xml, and unmatched quote in text.
        let svg = r##"<svg><foreignObject><div>x</div></foreignObject ><text>href="</text><a href=javascript:alert(1)>1</a><a xlink:href="&#106;avascript:alert(1)">2</a><a href="java&#x09;script:alert(1)">3</a><a href="data:image/svg+xml,<svg/>">4</a><a href="#ok">5</a></svg>"##;
        let clean_svg = sanitize_fragment(svg, LiveHtmlRenderMode::Svg, false);
        let low_svg = clean_svg.to_ascii_lowercase();
        assert!(!low_svg.contains("foreignobject"));
        assert!(!low_svg.contains("javascript"));
        assert!(!low_svg.contains("&#106;"));
        assert!(!low_svg.contains("data:image/svg"));
        assert!(clean_svg.contains("href=\"#ok\""));

        // Linear-time stress check on 20,000 spaces.
        let spaces = format!("<div{}onclick=\"x\">ok</div>", " ".repeat(20_000));
        let cleaned = sanitize_fragment(&spaces, LiveHtmlRenderMode::LiveHtml, true);
        assert!(!cleaned.contains("onclick"));
    }

    #[test]
    fn builds_csp_wrapped_document_with_hardened_bridge_and_kit_css() {
        let mut tokens = BTreeMap::new();
        tokens.insert("--color-screen".to_owned(), "#111214".to_owned());
        tokens.insert(
            "--color-foreground".to_owned(),
            "#f5f5f5;/*comment*/url(https://x)}</style><script>x".to_owned(),
        );
        tokens.insert("bad-name".to_owned(), "#fff".to_owned());

        let opts = LiveHtmlDocumentOptions {
            mode: LiveHtmlRenderMode::LiveHtml,
            surface: LiveHtmlSurface::InlineFragment,
            theme: LiveHtmlThemeTokens {
                mode: LiveHtmlThemeMode::Dark,
                font_scale: 1.0,
                high_contrast: true,
                reduced_motion: true,
                tokens,
            },
            bridge_nonce: "</script><script>alert(1)".to_owned(),
            title: Some("a <b> & c".to_owned()),
            fullscreen: false,
            compact: true,
            is_final: true,
        };
        let doc = build_live_html_document("<div class=\"card\">Metrics</div>", &opts).unwrap();
        assert!(doc.starts_with("<!doctype html>"));
        assert!(doc.contains(STRICT_INTERACTIVE_CSP));
        assert!(doc.contains("<title>a &lt;b&gt; &amp; c</title>"));
        assert!(doc.contains("data-high-contrast=\"true\" data-reduced-motion=\"true\""));
        assert!(doc.contains("window,\"goat\""));
        assert!(doc.contains("__goatSandboxEgressLocked"));
        assert!(doc.contains("--hairline-width"));
        assert!(doc.contains("data-density=\"compact\""));
        assert!(!doc.contains("/*"));
        assert!(!doc.contains("url("));
        assert!(!doc.contains("</style><script>x"));
        assert!(!doc.contains("bad-name"));
        assert!(!doc.contains("alert(1)"), "a page has no nonce");

        // The only document with a runtime of its own holds the nonce, as an escaped literal.
        let shell_opts = LiveHtmlDocumentOptions {
            surface: LiveHtmlSurface::StreamShell,
            ..opts.clone()
        };
        let shell = build_live_html_document("", &shell_opts).unwrap();
        assert!(shell.contains("__goatVizPatch"));
        assert!(shell.contains("<style id=\"goat-theme\">"));
        assert!(shell.contains("themeStyle=document.getElementById(\"goat-theme\")"));
        assert!(shell.contains("id=\"goat-viz-root\" data-density=\"compact\"></div><script>"));
        assert!(shell.contains(r"\u003c/script\u003e\u003cscript\u003ealert(1)"));
        assert!(shell.find("__goatSandboxEgressLocked") < shell.find("GoatLiveVisualBridge"));

        let svg_opts = LiveHtmlDocumentOptions {
            mode: LiveHtmlRenderMode::Svg,
            ..opts
        };
        let svg_doc =
            build_live_html_document("<svg viewBox=\"0 0 10 10\"></svg>", &svg_opts).unwrap();
        assert!(svg_doc.contains(STRICT_STATIC_SVG_CSP));
        assert!(!svg_doc.contains("<script"));
    }
}
