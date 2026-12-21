package si.goat.mobile.features.richcontent.livehtml

import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentOutput
import si.goat.mobile.features.richcontent.Wave2LiveHtmlDocumentRequest

data class MobileLiveVisualShellOptions(
    val compact: Boolean = false,
    val maxBytes: Int = WIDGET_STREAM_MAX_BYTES,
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
 * Builds a CSP-hardened, sanitized LiveHTML/SVG document via Rust Wave-2
 * `rich_build_live_html_document_json`. Fails closed (`null`) when Rust Wave-2 is unbound so
 * callers never emit unsanitized HTML without page-world egress lockdown; Android's live-visual
 * WebView uses [buildLiveVisualBootstrapShell] with its hardened patch runtime until Beta .7 binds.
 */
fun buildLiveVisualDocument(
    fragment: String,
    request: Wave2LiveHtmlDocumentRequest = Wave2LiveHtmlDocumentRequest(),
): Wave2LiveHtmlDocumentOutput? =
    RustWave2RichContentAdapter.buildLiveHtmlDocumentOrNull(fragment, request)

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
        maxBytes = options.maxBytes,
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

private val HOST_BOOTSTRAP_STYLE_IDS = setOf(
    "goat-viz-theme",
    "goat-viz-theme-overrides",
    "goat-viz-kit",
    "goat-theme",
)

private val HTML_DOCUMENT_OPEN_REGEX = Regex("""<(?:!doctype\s+html|html\b|head\b|body\b)""", RegexOption.IGNORE_CASE)
private val HEAD_OPEN_REGEX = Regex("""<head\b[^>]*>""", RegexOption.IGNORE_CASE)
private val HEAD_CLOSE_REGEX = Regex("""</head\s*>""", RegexOption.IGNORE_CASE)
private val BODY_OPEN_REGEX = Regex("""<body\b[^>]*>""", RegexOption.IGNORE_CASE)
private val BODY_CLOSE_REGEX = Regex("""</body\s*>""", RegexOption.IGNORE_CASE)
private val STYLE_BLOCK_REGEX = Regex("""<style\b([^>]*)>([\s\S]*?)</style\s*>""", RegexOption.IGNORE_CASE)
private val SCRIPT_BLOCK_REGEX = Regex("""<script\b([^>]*)>([\s\S]*?)</script\s*>""", RegexOption.IGNORE_CASE)
private val STYLE_ID_ATTR_REGEX = Regex("""\bid\s*=\s*(?:"([^"]*)"|'([^']*)'|([^\s>]+))""", RegexOption.IGNORE_CASE)
private val VIZ_ROOT_OPEN_REGEX = Regex("""^<div\b[^>]*\bid\s*=\s*(?:"goat-viz-root"|'goat-viz-root'|goat-viz-root)[^>]*>""", RegexOption.IGNORE_CASE)

private fun isHostBootstrapStyleAttrs(attrs: String): Boolean {
    val match = STYLE_ID_ATTR_REGEX.find(attrs) ?: return false
    val id = match.groupValues.drop(1).firstOrNull { it.isNotEmpty() }?.trim()?.lowercase() ?: return false
    return id in HOST_BOOTSTRAP_STYLE_IDS
}

private fun isHostBootstrapScript(body: String): Boolean =
    body.contains("__goatTakeBridgeSecret") ||
        body.contains("goat-viz-theme-overrides") ||
        body.contains("window.__goatVizPatch") ||
        body.contains(""""__goatVizPatch"""")

/**
 * Prepares a host-stored `html.render` attachment document for injection into Android's
 * sandboxed [LiveVisualWebViewSurface] shell:
 * - Plain HTML/SVG fragments pass through unchanged.
 * - Full host-bootstrapped documents (`<!doctype html><html>...`) strip ONLY the host's
 *   `html_bootstrap.html` styles/scripts while preserving author `<style>`, `<body>` markup,
 *   inlined `data:` images, and author `<script>` blocks.
 */
fun extractHtmlRenderVisualFragment(rawHtml: String): String {
    if (rawHtml.isBlank()) return ""
    if (!HTML_DOCUMENT_OPEN_REGEX.containsMatchIn(rawHtml)) return rawHtml

    val headOpen = HEAD_OPEN_REGEX.find(rawHtml)
    val headClose = headOpen?.let { HEAD_CLOSE_REGEX.find(rawHtml, it.range.last + 1) }
    val authorHeadStyles = if (headOpen != null && headClose != null) {
        val headContent = rawHtml.substring(headOpen.range.last + 1, headClose.range.first)
        buildString {
            for (match in STYLE_BLOCK_REGEX.findAll(headContent)) {
                if (!isHostBootstrapStyleAttrs(match.groupValues[1])) {
                    append(match.value)
                }
            }
        }
    } else {
        ""
    }

    val bodyOpen = BODY_OPEN_REGEX.find(rawHtml)
    val bodyClose = bodyOpen?.let { BODY_CLOSE_REGEX.find(rawHtml, it.range.last + 1) }
    val rawBody = when {
        bodyOpen != null && bodyClose != null -> rawHtml.substring(bodyOpen.range.last + 1, bodyClose.range.first)
        bodyOpen != null -> rawHtml.substring(bodyOpen.range.last + 1)
        else -> rawHtml
    }

    val cleanedBody = rawBody
        .replace(STYLE_BLOCK_REGEX) { match ->
            if (isHostBootstrapStyleAttrs(match.groupValues[1])) "" else match.value
        }
        .replace(SCRIPT_BLOCK_REGEX) { match ->
            if (isHostBootstrapScript(match.groupValues[2])) "" else match.value
        }
        .trim()

    val unwrappedBody = unwrapLoneVizRootDiv(cleanedBody)

    return buildString(authorHeadStyles.length + unwrappedBody.length + 1) {
        if (authorHeadStyles.isNotEmpty()) {
            append(authorHeadStyles)
        }
        append(unwrappedBody)
    }.trim()
}

private val DIV_TAG_REGEX = Regex("""<(/?)div\b[^>]*>""", RegexOption.IGNORE_CASE)

private fun unwrapLoneVizRootDiv(html: String): String {
    val openMatch = VIZ_ROOT_OPEN_REGEX.find(html) ?: return html
    if (!html.endsWith("</div>", ignoreCase = true)) return html
    var depth = 1
    var cursor = openMatch.range.last + 1
    while (cursor < html.length) {
        val next = DIV_TAG_REGEX.find(html, cursor) ?: break
        val isClosing = next.groupValues[1] == "/"
        if (isClosing) {
            depth -= 1
            if (depth == 0) {
                return if (next.range.last == html.lastIndex) {
                    html.substring(openMatch.range.last + 1, next.range.first).trim()
                } else {
                    html
                }
            }
        } else {
            depth += 1
        }
        cursor = next.range.last + 1
    }
    return html
}
