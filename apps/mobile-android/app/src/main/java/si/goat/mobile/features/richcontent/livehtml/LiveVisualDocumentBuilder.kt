package si.goat.mobile.features.richcontent.livehtml

import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentOutput
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentRequest
import si.goat.mobile.features.richcontent.Wave2LiveHtmlRenderMode

data class MobileLiveVisualShellOptions(
    val compact: Boolean = false,
)

private val CSS_VAR_NAME_REGEX = Regex("""^--[a-z0-9-]+$""")
private val CSS_URL_OR_COMMENT_REGEX = Regex("""/\*|\*/|url\(""", RegexOption.IGNORE_CASE)

private fun sanitizeCssValue(value: String): String {
    var current = buildString(value.length) {
        for (ch in value) {
            val code = ch.code
            if (ch !in ";{}<>\r\n\u0000" && (code >= 0x20 || ch == '\t')) append(ch)
        }
    }
    repeat(4) {
        val next = CSS_URL_OR_COMMENT_REGEX.replace(current, "")
        if (next == current) return current
        current = next
    }
    return current
}

private fun buildRootThemeCss(mode: String, tokens: Map<String, String>): String {
    val sb = StringBuilder(":root{color-scheme:")
    sb.append(if (mode == "light") "light" else "dark")
    sb.append(';')
    for ((name, value) in tokens) {
        if (CSS_VAR_NAME_REGEX.matches(name)) {
            sb.append(name).append(':').append(sanitizeCssValue(value)).append(';')
        }
    }
    sb.append('}')
    return sb.toString()
}

private fun buildInitialThemeCss(theme: GoatVizThemePayload?): String =
    if (theme == null) ":root{color-scheme:dark;}" else buildRootThemeCss(theme.mode, theme.tokens)

/**
 * Builds a CSP-hardened LiveHTML/SVG document via Rust Wave-2 `rich_build_live_html_document_json`
 * when bound, with a fail-closed local CSP wrapper fallback when running unbound in JVM tests.
 */
fun buildLiveVisualDocument(
    fragment: String,
    request: Wave2LiveHtmlDocumentRequest = Wave2LiveHtmlDocumentRequest(),
): Wave2LiveHtmlDocumentOutput? {
    if (RustWave2RichContentAdapter.isBound()) {
        return RustWave2RichContentAdapter.buildLiveHtmlDocumentOrNull(fragment, request)
    }
    val modeClass = if (request.darkTheme) "dark" else "light"
    val csp = if (request.mode == Wave2LiveHtmlRenderMode.SVG) {
        LIVE_VISUAL_STATIC_SVG_CSP
    } else {
        LIVE_VISUAL_CSP
    }
    val themeCss = buildRootThemeCss(modeClass, request.themeTokens)
    val densityAttr = if (request.compact) """ data-density="compact"""" else ""
    val bodyClass = if (request.fullscreen) """ class="goat-fullscreen"""" else ""
    val content = if (request.mode == Wave2LiveHtmlRenderMode.SVG) {
        """<div class="goat-svg-stage">$fragment</div>"""
    } else {
        fragment
    }
    val html = "<!doctype html>" +
        """<html class="$modeClass" data-theme="$modeClass" data-goat-live-visual="1">""" +
        "<head><meta charset=\"utf-8\">" +
        """<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">""" +
        """<meta http-equiv="x-dns-prefetch-control" content="off">""" +
        """<meta http-equiv="Content-Security-Policy" content="$csp">""" +
        """<style id="goat-theme">$themeCss$LIVE_VISUAL_KIT_CSS</style></head>""" +
        """<body$bodyClass><div id="goat-viz-root"$densityAttr>$content</div></body></html>"""
    return Wave2LiveHtmlDocumentOutput(html = html, csp = csp)
}

/**
 * Builds the 1-time static bootstrap shell loaded into the WebView at `about:blank`.
 * Streaming chunks are injected via `window.__goatVizPatch(...)` without reloading.
 */
fun buildLiveVisualBootstrapShell(
    bridgeSecret: String,
    initialTheme: GoatVizThemePayload? = null,
    fullscreen: Boolean = false,
    options: MobileLiveVisualShellOptions = MobileLiveVisualShellOptions(),
): String {
    val modeClass = if (initialTheme?.mode == "light") "light" else "dark"
    val highContrastAttr = if (initialTheme?.highContrast == true) """ data-high-contrast="true"""" else ""
    val reducedMotionAttr = if (initialTheme?.reducedMotion == true) """ data-reduced-motion="true"""" else ""
    val densityAttr = if (options.compact) """ data-density="compact"""" else ""
    val bodyClass = if (fullscreen) """ class="goat-fullscreen"""" else ""
    val themeCss = buildInitialThemeCss(initialTheme)
    val encodedSecret = serializeScriptValue(bridgeSecret)
    val encodedContrastFallbacks = serializeScriptValue(LIVE_VISUAL_CONTRAST_FALLBACKS)
    val runtimeScript = buildLiveVisualRuntimeScript(
        encodedSecret = encodedSecret,
        encodedContrastFallbacks = encodedContrastFallbacks,
    )

    return "<!doctype html>" +
        """<html class="$modeClass" data-goat-live-visual="1"$highContrastAttr$reducedMotionAttr>""" +
        "<head>" +
        """<meta charset="utf-8">""" +
        """<meta name="viewport" content="width=device-width,initial-scale=1,viewport-fit=cover">""" +
        """<meta http-equiv="x-dns-prefetch-control" content="off">""" +
        """<meta http-equiv="Content-Security-Policy" content="$LIVE_VISUAL_CSP">""" +
        """<style id="goat-viz-theme">$themeCss</style>""" +
        """<style id="goat-viz-kit">$LIVE_VISUAL_KIT_CSS</style>""" +
        "</head>" +
        """<body$bodyClass><div id="goat-viz-root"$densityAttr></div><script>$runtimeScript</script></body>""" +
        "</html>"
}
