package si.goat.mobile.features.richcontent.livehtml

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt
import si.goat.mobile.designsystem.theme.GoatColorTokens

const val MOBILE_FONT_SCALE_MIN: Float = 0.85f
const val MOBILE_FONT_SCALE_MAX: Float = 1.35f

internal const val HTML_RENDER_DEFAULT_FONT_SANS: String =
    """-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic", "Segoe UI", system-ui, sans-serif"""
internal const val HTML_RENDER_DEFAULT_FONT_MONO: String =
    """"SF Mono", "SFMono-Regular", Menlo, Consolas, "Liberation Mono", monospace"""

private val LIGHT_CHART_EXTRAS = listOf("#0d9488", "#d97706", "#9333ea", "#e11d48", "#65a30d")
private val DARK_CHART_EXTRAS = listOf("#2dd4bf", "#fbbf24", "#c084fc", "#fb7185", "#a3e635")

internal val LIVE_VISUAL_CONTRAST_FALLBACKS: Map<String, Map<String, String>> = mapOf(
    "light" to mapOf(
        "mutedForeground" to "#555e6b",
        "foreground" to "#15171b",
    ),
    "dark" to mapOf(
        "mutedForeground" to "#9ba3b3",
        "foreground" to "#f1f2f5",
    ),
)

data class LiveVisualSafeAreaInsets(
    val top: Int = 0,
    val right: Int = 0,
    val bottom: Int = 0,
    val left: Int = 0,
)

data class MobileHtmlRenderTheme(
    val appearance: String,
    val mode: String,
    val highContrast: Boolean,
    val reducedMotion: Boolean,
    val fontScale: Float,
    val safeAreaInsets: LiveVisualSafeAreaInsets,
    val variables: Map<String, String>,
)

data class GoatVizThemePayload(
    val type: String = "goat/theme",
    val mode: String,
    val highContrast: Boolean,
    val reducedMotion: Boolean,
    val fontScale: Float,
    val safeAreaInsets: LiveVisualSafeAreaInsets,
    val tokens: Map<String, String>,
)

fun clampMobileFontScale(scale: Float): Float {
    if (!scale.isFinite() || scale <= 0f) return 1f
    return min(MOBILE_FONT_SCALE_MAX, max(MOBILE_FONT_SCALE_MIN, scale))
}

private fun normalizeInset(value: Int): Int = if (value > 0) value else 0

private fun normalizeSafeAreaInsets(insets: LiveVisualSafeAreaInsets?): LiveVisualSafeAreaInsets {
    if (insets == null) return LiveVisualSafeAreaInsets()
    return LiveVisualSafeAreaInsets(
        top = normalizeInset(insets.top),
        right = normalizeInset(insets.right),
        bottom = normalizeInset(insets.bottom),
        left = normalizeInset(insets.left),
    )
}

internal fun Color.toCssHex(): String {
    val argb = toArgb()
    val a = (argb ushr 24) and 0xFF
    val r = (argb ushr 16) and 0xFF
    val g = (argb ushr 8) and 0xFF
    val b = argb and 0xFF
    return if (a == 0xFF) {
        String.format("#%02x%02x%02x", r, g, b)
    } else {
        val alpha = ((a / 255.0) * 1000.0).roundToInt() / 1000.0
        "rgba($r,$g,$b,$alpha)"
    }
}

private fun formatFontScaleToken(scale: Float): String {
    val rounded = (scale * 100f).roundToInt() / 100f
    return if (rounded == rounded.toInt().toFloat()) {
        rounded.toInt().toString()
    } else {
        rounded.toString()
    }
}

/**
 * Derives the sandboxed WebView CSS variables from [GoatColorTokens].
 * Mirrors `apps/mobile/src/lib/htmlRenderTheme.ts:mobileHtmlRenderTheme` and
 * `packages/goat2-client/src/shared/htmlRender.ts:htmlRenderTheme`.
 */
fun mobileHtmlRenderTheme(
    colors: GoatColorTokens,
    fontScale: Float = 1f,
    highContrast: Boolean = false,
    reducedMotion: Boolean = false,
    safeAreaInsets: LiveVisualSafeAreaInsets? = null,
): MobileHtmlRenderTheme {
    val appearance = if (colors.isDark) "dark" else "light"
    val clampedScale = clampMobileFontScale(fontScale)
    val scaleText = formatFontScaleToken(clampedScale)
    val insets = normalizeSafeAreaInsets(safeAreaInsets)
    val chartExtras = if (colors.isDark) DARK_CHART_EXTRAS else LIGHT_CHART_EXTRAS

    val screenHex = colors.screen.toCssHex()
    val cardHex = colors.card.toCssHex()
    val groupedCardHex = colors.groupedCard.toCssHex()
    val borderHex = colors.border.toCssHex()
    val fgHex = colors.foreground.toCssHex()
    val fgMutedHex = colors.foregroundMuted.toCssHex()
    val primaryHex = colors.primary.toCssHex()
    val onPrimaryHex = colors.onPrimary.toCssHex()
    val linkHex = colors.link.toCssHex()

    val vars = LinkedHashMap<String, String>(44).apply {
        put("--background", screenHex)
        put("--foreground", fgHex)
        put("--surface-canvas", screenHex)
        put("--surface-code-well", groupedCardHex)
        put("--surface-card", cardHex)
        put("--surface-card-raised", groupedCardHex)
        put("--surface-overlay", cardHex)
        put("--muted", groupedCardHex)
        put("--muted-foreground", fgMutedHex)
        put("--card", cardHex)
        put("--card-foreground", fgHex)
        put("--popover", cardHex)
        put("--popover-foreground", fgHex)
        put("--secondary", colors.secondarySurface.toCssHex())
        put("--secondary-foreground", colors.onSecondarySurface.toCssHex())
        put("--border", borderHex)
        put("--input", borderHex)
        put("--ring", colors.focus.toCssHex())
        put("--primary", primaryHex)
        put("--primary-foreground", onPrimaryHex)
        put("--accent", primaryHex)
        put("--accent-foreground", onPrimaryHex)
        put("--accent-surface", groupedCardHex)
        put("--accent-surface-foreground", fgHex)
        put("--destructive", colors.danger.toCssHex())
        put("--destructive-foreground", colors.danger.toCssHex())
        put("--destructive-surface", colors.dangerSurface.toCssHex())
        put("--warning", colors.warning.toCssHex())
        put("--warning-foreground", colors.warning.toCssHex())
        put("--warning-surface", colors.warningSurface.toCssHex())
        put("--success", "#10b981")
        put("--success-foreground", colors.statusOnline.toCssHex())
        put("--info", "#3b82f6")
        put("--info-foreground", linkHex)
        put("--code-background", groupedCardHex)
        put("--code-foreground", fgHex)
        put("--chart-1", linkHex)
        chartExtras.forEachIndexed { idx, hex ->
            put("--chart-${idx + 2}", hex)
        }
        put("--radius", "0.625rem")
        put("--font-sans", HTML_RENDER_DEFAULT_FONT_SANS)
        put("--font-mono", HTML_RENDER_DEFAULT_FONT_MONO)
        put("--goat-font-scale", scaleText)
        put("--goat-safe-area-top", "${insets.top}px")
        put("--goat-safe-area-right", "${insets.right}px")
        put("--goat-safe-area-bottom", "${insets.bottom}px")
        put("--goat-safe-area-left", "${insets.left}px")
    }

    return MobileHtmlRenderTheme(
        appearance = appearance,
        mode = appearance,
        highContrast = highContrast,
        reducedMotion = reducedMotion,
        fontScale = clampedScale,
        safeAreaInsets = insets,
        variables = vars,
    )
}

fun createGoatVizThemePayload(theme: MobileHtmlRenderTheme): GoatVizThemePayload =
    GoatVizThemePayload(
        type = "goat/theme",
        mode = if (theme.mode == "light") "light" else "dark",
        highContrast = theme.highContrast,
        reducedMotion = theme.reducedMotion,
        fontScale = clampMobileFontScale(theme.fontScale),
        safeAreaInsets = normalizeSafeAreaInsets(theme.safeAreaInsets),
        tokens = theme.variables,
    )

/**
 * Generates a reload-free script snippet updating theme tokens, font scale, safe-area insets,
 * high-contrast, and reduced-motion flags inside the live WebView.
 * Mirrors `apps/mobile/src/lib/htmlRenderTheme.ts:buildGoatVizThemeInjectScript`.
 */
fun buildGoatVizThemeInjectScript(theme: MobileHtmlRenderTheme): String {
    val payload = createGoatVizThemePayload(theme)
    val payloadMap = linkedMapOf<String, Any?>(
        "type" to payload.type,
        "mode" to payload.mode,
        "highContrast" to payload.highContrast,
        "reducedMotion" to payload.reducedMotion,
        "fontScale" to payload.fontScale,
        "safeAreaInsets" to linkedMapOf(
            "top" to payload.safeAreaInsets.top,
            "right" to payload.safeAreaInsets.right,
            "bottom" to payload.safeAreaInsets.bottom,
            "left" to payload.safeAreaInsets.left,
        ),
        "tokens" to payload.tokens,
    )
    val encodedPayload = serializeScriptValue(payloadMap)
    val hostContextMessage = serializeScriptValue(
        linkedMapOf<String, Any?>(
            "jsonrpc" to "2.0",
            "method" to "ui/notifications/host-context-changed",
            "params" to linkedMapOf<String, Any?>(
                "theme" to payload.mode,
                "styles" to linkedMapOf<String, Any?>("variables" to payload.tokens),
            ),
        ),
    )
    return "(function(){var p=$encodedPayload;if(typeof window.__goatVizApplyTheme===\"function\"){window.__goatVizApplyTheme(p);}else if(typeof window.__goatVizTheme===\"function\"){window.__goatVizTheme(p);}else{window.postMessage(p,\"*\");window.postMessage($hostContextMessage,\"*\");}})();true;"
}
