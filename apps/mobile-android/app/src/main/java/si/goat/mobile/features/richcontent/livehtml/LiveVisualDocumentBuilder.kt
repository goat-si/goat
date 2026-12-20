package si.goat.mobile.features.richcontent.livehtml

data class MobileLiveVisualShellOptions(
    val compact: Boolean = false,
)

private val CSS_VAR_NAME_REGEX = Regex("""^--[a-z0-9-]+$""")
private val UNSAFE_CSS_VALUE_CHARS = Regex("""[;{}<>]""")

private fun sanitizeCssValue(value: String): String =
    value.replace(UNSAFE_CSS_VALUE_CHARS, "")

private fun buildInitialThemeCss(theme: GoatVizThemePayload?): String {
    if (theme == null) return ":root{color-scheme:dark;}"
    val sb = StringBuilder(":root{color-scheme:")
    sb.append(if (theme.mode == "light") "light" else "dark")
    sb.append(';')
    for ((name, value) in theme.tokens) {
        if (CSS_VAR_NAME_REGEX.matches(name)) {
            sb.append(name)
            sb.append(':')
            sb.append(sanitizeCssValue(value))
            sb.append(';')
        }
    }
    sb.append('}')
    return sb.toString()
}

/**
 * Builds the 1-time static bootstrap shell loaded into the WebView at `about:blank`.
 * Streaming chunks are injected via `window.__goatVizPatch(...)` without reloading.
 * Mirrors `apps/mobile/src/features/threads/LiveVisualWebView.tsx:buildLiveVisualBootstrapShell`.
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
