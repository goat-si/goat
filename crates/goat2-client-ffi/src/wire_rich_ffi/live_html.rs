//! LiveHTML/SVG document builder of the wire/rich JSON facade.

use std::collections::BTreeMap;

use goat2_client_rich::live_html::{
    LiveHtmlDocumentOptions, LiveHtmlRenderMode, LiveHtmlSurface, LiveHtmlThemeMode,
    LiveHtmlThemeTokens, LiveHtmlTooLarge, build_isolated_bridge_script, build_live_html_document,
    csp_for_mode,
};
use serde::{Deserialize, Serialize};

use super::{
    decode_object_json, default_live_html_mode, default_schema_version, default_true, encode_error,
    encode_ok, validate_schema_version,
};

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LiveHtmlThemeTokensInput {
    mode: LiveHtmlThemeMode,
    font_scale: f32,
    tokens: BTreeMap<String, String>,
}

impl Default for LiveHtmlThemeTokensInput {
    fn default() -> Self {
        Self {
            mode: LiveHtmlThemeMode::Dark,
            font_scale: 1.0,
            tokens: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LiveHtmlOptionsInput {
    #[serde(default = "default_schema_version", alias = "schema_version")]
    schema_version: i32,
    #[serde(default = "default_live_html_mode")]
    mode: LiveHtmlRenderMode,
    /// `"inline-fragment"` (default, 256 KiB) or `"artifact-document"` (1 MiB, the page itself).
    #[serde(default)]
    surface: LiveHtmlSurface,
    #[serde(default)]
    theme: LiveHtmlThemeTokensInput,
    #[serde(default)]
    bridge_nonce: String,
    #[serde(default)]
    fullscreen: bool,
    #[serde(default)]
    compact: bool,
    #[serde(default = "default_true")]
    is_final: bool,
    /// When `true` on non-SVG modes with a non-empty `bridgeNonce`, omits the page-world bridge
    /// from the HTML document and returns `isolatedBridgeScript` for `WKContentWorld.defaultClient`.
    #[serde(default)]
    include_isolated_bridge_script: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LiveHtmlDocumentData {
    html: String,
    csp: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    isolated_bridge_script: Option<String>,
}

/// The `error` object of an over-limit source: the usual `code` and `message` plus the sizes a
/// "too large to preview" state shows.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct TooLargeError {
    code: &'static str,
    message: String,
    exceeded_limit: bool,
    actual_bytes: i64,
    max_bytes: i64,
}

impl From<LiveHtmlTooLarge> for TooLargeError {
    fn from(err: LiveHtmlTooLarge) -> Self {
        Self {
            code: "too_large",
            message: err.to_string(),
            exceeded_limit: true,
            actual_bytes: i64::try_from(err.actual_bytes).unwrap_or(i64::MAX),
            max_bytes: i64::try_from(err.max_bytes).unwrap_or(i64::MAX),
        }
    }
}

/// Builds a CSP-hardened LiveHTML/SVG document with KitCSS tokens and egress lockdown.
/// A source over its surface's limit is refused with error code `too_large` (`exceededLimit`,
/// `actualBytes`, `maxBytes`); it is never truncated.
#[uniffi::export]
pub fn rich_build_live_html_document_json(fragment: String, options_json: String) -> String {
    let input: LiveHtmlOptionsInput = match decode_object_json(&options_json) {
        Ok(parsed) => parsed,
        Err(err_json) => return err_json,
    };
    if let Err(err_json) = validate_schema_version(input.schema_version) {
        return err_json;
    }

    let use_isolated_bridge = input.include_isolated_bridge_script
        && input.mode != LiveHtmlRenderMode::Svg
        && !input.bridge_nonce.is_empty();
    let isolated_bridge_script = if use_isolated_bridge {
        Some(build_isolated_bridge_script(&input.bridge_nonce))
    } else {
        None
    };

    let options = LiveHtmlDocumentOptions {
        mode: input.mode,
        surface: input.surface,
        theme: LiveHtmlThemeTokens {
            mode: input.theme.mode,
            font_scale: input.theme.font_scale,
            tokens: input.theme.tokens,
        },
        bridge_nonce: if input.include_isolated_bridge_script
            || input.mode == LiveHtmlRenderMode::Svg
        {
            String::new()
        } else {
            input.bridge_nonce
        },
        fullscreen: input.fullscreen,
        compact: input.compact,
        is_final: input.is_final,
    };

    let html = match build_live_html_document(&fragment, &options) {
        Ok(html) => html,
        Err(err) => return encode_error(TooLargeError::from(err)),
    };
    let csp = csp_for_mode(options.mode);
    encode_ok(LiveHtmlDocumentData {
        html,
        csp,
        isolated_bridge_script,
    })
}
