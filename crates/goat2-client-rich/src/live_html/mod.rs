//! Canonical LiveHTML security policy & CSP-wrapped document builder.
//!
//! Provides zero-external-egress CSP, strictly linear-time (`O(n)`) HTML5/SVG sanitization,
//! KitCSS tokens, isolated `WKContentWorld` bridge builder, and hardened page-world lockdown.

mod sanitize;
mod surface;

pub use surface::{LiveHtmlSurface, LiveHtmlTooLarge, MAX_ARTIFACT_DOCUMENT_BYTES};

use sanitize::sanitize_fragment;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use surface::{ARTIFACT_DOCUMENT_CSS, has_doctype};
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

const KIT_CSS: &str = concat!(
    ":root{--hairline-width:1px}",
    "@media (resolution >= 1.5x){:root{--hairline-width:0.5px}}",
    "*,*::before,*::after{box-sizing:border-box}",
    "html{background:transparent;color:var(--color-foreground);font-family:var(--font-sans);font-size:max(12px,calc(14px * var(--goat-font-scale,1)));line-height:1.5;-webkit-font-smoothing:antialiased;-webkit-text-size-adjust:100%;scrollbar-width:none}",
    "html::-webkit-scrollbar{display:none}",
    "body{margin:0;color:var(--color-foreground);overflow-x:hidden}",
    "body.goat-fullscreen{padding:16px;background:var(--color-screen)}",
    "#goat-viz-root{width:100%;min-width:0;overflow-y:hidden}",
    "body.goat-fullscreen #goat-viz-root{overflow-y:visible}",
    ".goat-svg-stage{width:100%;display:flex;align-items:center;justify-content:center;padding:8px}",
    ".goat-svg-stage svg{max-width:100%;height:auto;display:block}",
    "svg,canvas,img{max-width:100%;display:block}",
    "a{color:var(--color-focus);text-decoration:underline;text-underline-offset:2px}",
    "table{width:100%;border-collapse:collapse;font-size:13px;font-variant-numeric:tabular-nums}",
    "th,td{padding:7px 10px;border-bottom:var(--hairline-width) solid var(--color-border);text-align:left}",
    "th{color:var(--color-foreground-muted);background:var(--muted);font-weight:600}",
    "code,pre{font-family:var(--font-mono)}",
    ".card,.stat-card{background:var(--color-card);color:var(--color-foreground);border:var(--hairline-width) solid var(--color-border);border-radius:var(--radius,10px);padding:12px 14px}",
    ".viz-grid,.stat-grid{display:grid;gap:10px;grid-template-columns:repeat(auto-fit,minmax(min(100%,144px),1fr))}"
);

/// Page-world zero-egress lockdown injected before any author script runs.
pub const PAGE_WORLD_EGRESS_LOCKDOWN_SCRIPT: &str = concat!(
    r#"(function(){"use strict";"#,
    r#"var d=Object.getOwnPropertyDescriptor(window,"__goatSandboxEgressLocked");"#,
    r#"if(d&&d.value===true&&d.configurable===false&&d.writable===false)return;"#,
    r#"var def=Object.defineProperty,refApply=Reflect.apply;"#,
    r#"function lock(obj,key,val){if(!obj)return;try{delete obj[key];}catch(_e){}try{def(obj,key,{value:val,writable:false,configurable:false,enumerable:false});}catch(_e){}}"#,
    r#"lock(window,"__goatSandboxEgressLocked",true);"#,
    r#"function isBlocked(u){var s=String(u==null?"":u).replace(/[\u0000-\u0020]+/g,"").toLowerCase();return s.indexOf("//")===0||/^(?:https?:|wss?:)/.test(s);}"#,
    r#"var blocked=["RTCPeerConnection","webkitRTCPeerConnection","mozRTCPeerConnection","RTCDataChannel","Worker","SharedWorker","WebSocket","EventSource"];"#,
    r#"for(var i=0;i<blocked.length;i++){lock(window,blocked[i],undefined);}"#,
    r#"lock(window,"open",function(){return null;});"#,
    r#"if(typeof navigator!=="undefined"&&navigator){lock(navigator,"serviceWorker",undefined);lock(navigator,"mediaDevices",undefined);lock(navigator,"sendBeacon",function(){return false;});}"#,
    r#"if(typeof window.fetch==="function"){var origFetch=window.fetch;lock(window,"fetch",function(input,init){var u=typeof input==="string"?input:(input&&typeof input==="object"&&"url" in input?input.url:String(input));if(isBlocked(u)){return Promise.reject(new TypeError("Sandbox network egress blocked"));}return refApply(origFetch,this,[input,init]);});}"#,
    r#"if(typeof window.XMLHttpRequest==="function"&&window.XMLHttpRequest.prototype&&typeof window.XMLHttpRequest.prototype.open==="function"){var origOpen=window.XMLHttpRequest.prototype.open;lock(window.XMLHttpRequest.prototype,"open",function(m,u){if(isBlocked(u)){throw new TypeError("Sandbox network egress blocked");}return refApply(origOpen,this,arguments);});}"#,
    r#"})();"#
);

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
#[serde(rename_all = "camelCase")]
pub struct LiveHtmlThemeTokens {
    pub mode: LiveHtmlThemeMode,
    pub font_scale: f32,
    pub tokens: BTreeMap<String, String>,
}

impl Default for LiveHtmlThemeTokens {
    fn default() -> Self {
        Self {
            mode: LiveHtmlThemeMode::Dark,
            font_scale: 1.0,
            tokens: BTreeMap::new(),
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
    /// Per-instance bridge token for page-world Android bridge bootstrap.
    /// Pass empty string on iOS when injecting [`build_isolated_bridge_script`] in `WKContentWorld.defaultClient`.
    pub bridge_nonce: String,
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

/// Builds the isolated content-world bridge script (for iOS `WKContentWorld.defaultClient`)
/// so untrusted author scripts in `.page` world never see `webkit.messageHandlers` or the token.
pub fn build_isolated_bridge_script(bridge_nonce: &str) -> String {
    let encoded_nonce = serialize_json_script_literal(bridge_nonce);
    format!(
        r##"(function(){{"use strict";var tok={encoded_nonce};var h=window.webkit&&window.webkit.messageHandlers?window.webkit.messageHandlers:null;function send(name,payload){{var target=h&&h[name]?h[name]:null;if(!target)return;try{{target.postMessage(Object.assign({{secret:tok}},payload));}}catch(_e){{}}}}document.addEventListener("click",function(ev){{if(!ev.isTrusted)return;var a=ev.target&&ev.target.closest?ev.target.closest("a[href]"):null;if(!a)return;var href=a.getAttribute("href")||"";if(/^https:\/\/[^\s@]+$/i.test(href)&&!/[\u0000-\u001f\u007f]/.test(href)){{ev.preventDefault();send("goatOpenLink",{{href:href}});}}else if(href.charAt(0)!=="#"){{ev.preventDefault();}}}},true);}})();"##
    )
}

/// Builds a complete CSP-hardened HTML document with KitCSS tokens, page-world egress lockdown,
/// and (when `bridge_nonce` is non-empty on non-SVG modes) a self-removing `window.goat` bootstrap
/// script that aligns wire payloads to `secret` and removes its `<script>` element before author code runs.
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
    let (html_attrs, style_id, host_css) = if is_document {
        (
            String::new(),
            "goat-document",
            ARTIFACT_DOCUMENT_CSS.to_owned(),
        )
    } else {
        let theme_css = build_root_theme_css(&options.theme);
        (
            format!(r#" class="{appearance}" data-theme="{appearance}""#),
            "goat-theme",
            format!("{theme_css}{KIT_CSS}"),
        )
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

    let head_script = if options.mode == LiveHtmlRenderMode::Svg {
        String::new()
    } else if options.bridge_nonce.is_empty() {
        format!("<script>{PAGE_WORLD_EGRESS_LOCKDOWN_SCRIPT}</script>")
    } else {
        let bridge = build_page_world_window_goat_bridge(&options.bridge_nonce);
        format!("<script>{PAGE_WORLD_EGRESS_LOCKDOWN_SCRIPT}{bridge}</script>")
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
         <style id=\"{style_id}\">{host_css}</style>\n\
         {head_script}\n\
         </head>\n"
    );

    if is_page {
        // The author's page follows the host head directly, so the parser puts its head content in
        // `<head>`, opens its own `<body>`, and `body` keeps the children the author gave it.
        return Ok(format!("{head}{sanitized_body}"));
    }

    let rendered_content = if options.mode == LiveHtmlRenderMode::Svg {
        format!(r#"<div class="goat-svg-stage">{sanitized_body}</div>"#)
    } else {
        sanitized_body
    };

    Ok(format!(
        "{head}\
         <body{body_class}><div id=\"goat-viz-root\"{density_attr}>{rendered_content}</div></body>\n\
         </html>"
    ))
}

fn build_root_theme_css(theme: &LiveHtmlThemeTokens) -> String {
    let mode_name = match theme.mode {
        LiveHtmlThemeMode::Light => "light",
        LiveHtmlThemeMode::Dark => "dark",
    };
    let scale = if theme.font_scale.is_finite() {
        theme.font_scale.clamp(0.85, 1.35)
    } else {
        1.0
    };
    let mut css = format!(
        ":root{{color-scheme:{mode_name};--font-sans:{DEFAULT_SANS_FONT};--font-mono:{DEFAULT_MONO_FONT};--goat-font-scale:{scale:.2};"
    );
    for (name, value) in &theme.tokens {
        if is_valid_css_var_name(name) {
            css.push_str(name);
            css.push(':');
            css.push_str(&sanitize_css_value(value));
            css.push(';');
        }
    }
    css.push('}');
    css
}

/// Self-removing page-world bridge script (for Android WebView where isolated worlds are unavailable;
/// native touch-recency gating + `navigator.userActivation` guard user-initiated actions).
fn build_page_world_window_goat_bridge(bridge_nonce: &str) -> String {
    let encoded_nonce = serialize_json_script_literal(bridge_nonce);
    format!(
        r#"(function(){{"use strict";var tok={encoded_nonce};if(document.currentScript&&document.currentScript.parentNode){{document.currentScript.parentNode.removeChild(document.currentScript);}}var androidBridge=window.GoatLiveVisualBridge;var androidPost=androidBridge&&typeof androidBridge.postMessage==="function"?androidBridge.postMessage:null;try{{delete window.GoatLiveVisualBridge;}}catch(_e){{}}try{{Object.defineProperty(window,"GoatLiveVisualBridge",{{value:undefined,writable:false,configurable:false}});}}catch(_e){{}}function isUserActive(){{return typeof navigator==="undefined"||!navigator.userActivation||navigator.userActivation.isActive===true;}}function isSafeHttps(href){{if(typeof href!=="string"||!/^https:\/\//i.test(href)||/[\u0000-\u001f\u007f]/.test(href))return false;try{{var u=new URL(href);return u.protocol==="https:"&&Boolean(u.hostname)&&!u.username&&!u.password;}}catch(_e){{return false;}}}}function dispatch(payload){{try{{var msg=Object.assign({{secret:tok}},payload);if(androidPost&&androidBridge){{Reflect.apply(androidPost,androidBridge,[JSON.stringify(msg)]);}}}}catch(_e){{}}}}var bridge=Object.freeze({{ready:function(h){{dispatch({{type:"goat/ready",height:Number(h)||0}});}},reportHeight:function(h,isFinal){{dispatch({{type:"goat/size",height:Number(h)||0,isFinal:Boolean(isFinal)}});}},openLink:function(href){{if(isUserActive()&&isSafeHttps(href)){{dispatch({{type:"goat/open-link",href:href}});}}}},sendFollowUp:function(prompt,title){{if(isUserActive()&&typeof prompt==="string"&&prompt.trim().length>0){{dispatch({{type:"goat/follow-up",prompt:prompt.slice(0,4000),title:typeof title==="string"?title.slice(0,120):undefined}});}}}}}});try{{Object.defineProperty(window,"goat",{{value:bridge,writable:false,configurable:false,enumerable:true}});}}catch(_e){{window.goat=bridge;}}}})();"#
    )
}

fn serialize_json_script_literal(raw: &str) -> String {
    let json = serde_json::to_string(raw).unwrap_or_else(|_| "\"\"".to_owned());
    escape_for_inline_script(&json)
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
                tokens,
            },
            bridge_nonce: "</script><script>alert(1)".to_owned(),
            fullscreen: false,
            compact: true,
            is_final: true,
        };
        let doc = build_live_html_document("<div class=\"card\">Metrics</div>", &opts).unwrap();
        assert!(doc.starts_with("<!doctype html>"));
        assert!(doc.contains(STRICT_INTERACTIVE_CSP));
        assert!(doc.contains("window.goat"));
        assert!(doc.contains("currentScript.parentNode.removeChild"));
        assert!(doc.contains("__goatSandboxEgressLocked"));
        assert!(doc.contains("--hairline-width"));
        assert!(doc.contains("data-density=\"compact\""));
        assert!(!doc.contains("/*"));
        assert!(!doc.contains("url("));
        assert!(!doc.contains("</style><script>x"));
        assert!(!doc.contains("bad-name"));
        assert!(!doc.contains("</script><script>alert(1)"));

        // Isolated content-world bridge script (iOS WKContentWorld) keeps page world token-free.
        let isolated_opts = LiveHtmlDocumentOptions {
            bridge_nonce: String::new(),
            ..opts.clone()
        };
        let isolated_doc = build_live_html_document("<div>ok</div>", &isolated_opts).unwrap();
        assert!(isolated_doc.contains("__goatSandboxEgressLocked"));
        assert!(!isolated_doc.contains("GoatLiveVisualBridge"));
        let isolated_bridge = build_isolated_bridge_script("tok123");
        assert!(isolated_bridge.contains("goatOpenLink"));

        let svg_opts = LiveHtmlDocumentOptions {
            mode: LiveHtmlRenderMode::Svg,
            ..opts
        };
        let svg_doc =
            build_live_html_document("<svg viewBox=\"0 0 10 10\"></svg>", &svg_opts).unwrap();
        assert!(svg_doc.contains(STRICT_STATIC_SVG_CSP));
        assert!(!svg_doc.contains("<script"));
    }

    #[test]
    fn stepped_height_quantizes_streaming_and_snaps_on_final() {
        assert_eq!(compute_stepped_stream_height(128, 130.0, false), 192);
        assert_eq!(compute_stepped_stream_height(192, 130.0, false), 192);
        assert_eq!(compute_stepped_stream_height(192, 130.0, true), 130);
    }
}
