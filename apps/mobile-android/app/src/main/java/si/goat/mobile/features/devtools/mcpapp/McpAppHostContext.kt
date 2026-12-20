package si.goat.mobile.features.devtools.mcpapp

import java.util.Locale
import java.util.TimeZone
import si.goat.mobile.BuildConfig
import si.goat.mobile.core.media.McpAppHostContext
import si.goat.mobile.core.media.McpAppHostDisplayMode
import si.goat.mobile.features.richcontent.livehtml.MobileWidgetVisibility
import si.goat.mobile.features.richcontent.livehtml.mobileHtmlRenderTheme
import si.goat.mobile.designsystem.theme.GoatColorTokens

private val MCP_APP_STYLE_VARIABLE_PAIRS: List<Pair<String, String>> = listOf(
    "--color-background-primary" to "--background",
    "--color-background-secondary" to "--card",
    "--color-background-tertiary" to "--muted",
    "--color-background-inverse" to "--foreground",
    "--color-background-info" to "--info",
    "--color-background-danger" to "--destructive-surface",
    "--color-background-warning" to "--warning-surface",
    "--color-text-primary" to "--foreground",
    "--color-text-secondary" to "--muted-foreground",
    "--color-text-tertiary" to "--muted-foreground",
    "--color-text-inverse" to "--background",
    "--color-text-info" to "--info-foreground",
    "--color-text-danger" to "--destructive-foreground",
    "--color-text-success" to "--success-foreground",
    "--color-text-warning" to "--warning-foreground",
    "--color-border-primary" to "--border",
    "--color-border-secondary" to "--input",
    "--color-border-danger" to "--destructive",
    "--color-ring-primary" to "--ring",
    "--font-sans" to "--font-sans",
    "--font-mono" to "--font-mono",
    "--border-radius-md" to "--radius",
)

private val MOBILE_AVAILABLE_DISPLAY_MODES: List<McpAppHostDisplayMode> = listOf(
    McpAppHostDisplayMode.INLINE,
    McpAppHostDisplayMode.FULLSCREEN,
)

/**
 * Maps live-HTML theme CSS variables (`LiveVisualTheme.kt`) to MCP Apps protocol style variables.
 * Exact port of `packages/client-runtime/src/mcpApps/host.ts:mcpAppStyleVariables`.
 */
internal fun mcpAppStyleVariables(themeVariables: Map<String, String>): Map<String, String> {
    val result = LinkedHashMap<String, String>(MCP_APP_STYLE_VARIABLE_PAIRS.size)
    for ((mcpKey, themeKey) in MCP_APP_STYLE_VARIABLE_PAIRS) {
        val value = themeVariables[themeKey]
        if (!value.isNullOrEmpty()) {
            result[mcpKey] = value
        }
    }
    return result
}

/** RN `userAgent` (`McpAppWebView.tsx:469`): `t3-code/<appVersion>`. */
internal fun mcpAppUserAgent(versionName: String = BuildConfig.VERSION_NAME): String {
    val normalized = versionName.trim().ifEmpty { "0.0.0" }
    return "t3-code/$normalized"
}

/**
 * Builds a fresh [McpAppHostContext] from current surface state (`McpAppWebView.tsx:452-470`).
 * Called on every [si.goat.mobile.core.media.McpAppBridge.hostContext] invocation so theme, dimensions,
 * locale and time zone updates take effect without tearing down the session.
 */
internal fun buildMcpAppHostContext(
    displayMode: McpAppHostDisplayMode,
    containerWidthDp: Int,
    containerHeightDp: Int?,
    colors: GoatColorTokens,
    fontScale: Float = 1f,
    locale: Locale = Locale.getDefault(),
    timeZone: TimeZone = TimeZone.getDefault(),
    appVersion: String = BuildConfig.VERSION_NAME,
): McpAppHostContext {
    val renderTheme = mobileHtmlRenderTheme(
        colors = colors,
        fontScale = fontScale,
    )
    val isFullscreen = displayMode == McpAppHostDisplayMode.FULLSCREEN
    val safeWidth = containerWidthDp.coerceAtLeast(0)
    return McpAppHostContext(
        displayMode = displayMode,
        availableDisplayModes = MOBILE_AVAILABLE_DISPLAY_MODES,
        containerWidth = safeWidth,
        containerHeight = if (isFullscreen) {
            containerHeightDp?.coerceAtLeast(0) ?: MCP_APP_INLINE_MAX_HEIGHT_DP
        } else {
            null
        },
        containerMaxHeight = if (isFullscreen) null else MCP_APP_INLINE_MAX_HEIGHT_DP,
        theme = renderTheme.appearance,
        styleVariables = mcpAppStyleVariables(renderTheme.variables),
        locale = locale.toLanguageTag(),
        timeZone = timeZone.id,
        userAgent = mcpAppUserAgent(appVersion),
        platform = "mobile",
        touch = true,
        hover = false,
    )
}

/** Desired LRU pool registration state for an inline MCP app slot (`McpAppWebView.tsx:248-256`). */
internal data class McpAppInlineSlotState(
    val enabled: Boolean,
    val visible: Boolean,
    val sizeVisible: Float?,
)

internal fun computeMcpAppInlineSlotState(
    phase: McpAppBodyPhase,
    presentedFullscreen: Boolean,
    routeFocused: Boolean,
    activityForeground: Boolean,
    feedVisibility: MobileWidgetVisibility?,
): McpAppInlineSlotState {
    val enabled = phase is McpAppBodyPhase.Active && !presentedFullscreen
    val visible = enabled &&
        routeFocused &&
        activityForeground &&
        (feedVisibility?.visible ?: true)
    val sizeVisible = when {
        !enabled -> null
        !visible -> 0f
        else -> feedVisibility?.sizeVisible
    }
    return McpAppInlineSlotState(
        enabled = enabled,
        visible = visible,
        sizeVisible = sizeVisible,
    )
}
