package si.goat.mobile.features.settings.pages

import android.os.Build
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.colorspace.ColorSpaces
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatAccessibilityColorsStore
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.LocalGoatColors
import si.goat.mobile.designsystem.theme.LocalGoatMarks
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsLiveSubscriptionStore
import si.goat.mobile.features.settings.SettingsLocalPrefsStore
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsThemePalette
import si.goat.mobile.features.threads.list.LocalThreadRowSlots
import si.goat.mobile.features.threads.list.ThreadRowSlots

/**
 * The app's own theme preferences (AppPreferences), which MainActivity themes the running app from. RN keeps
 * appearance on the device and applies it at once (AppearancePreferencesProvider.tsx:137-151); the Settings
 * Appearance page reads and writes these instead of the host snapshot (pass-5 N6-302).
 *
 * Themes (Light) and Themes (Dark) read AppPreferences.activeThemeId(false/true) and write each appearance's id
 * with setThemeIdForAppearance, so picking one never overwrites the other (pass-7 N8-507, lane A13's #6646).
 */
interface SettingsAppThemeStore {
    val preferences: StateFlow<AppPreferences>
    val dynamicColorAvailable: Boolean
    suspend fun setThemeMode(mode: AppThemeMode): CoreActionResult
    suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult
}

/** The theme store of a core client; Material You needs Android 12 (AppPreferences.isMaterialYouActive). */
fun GoatCoreClient.settingsAppThemeStore(sdkInt: Int = Build.VERSION.SDK_INT): SettingsAppThemeStore {
    val client = this
    return object : SettingsAppThemeStore {
        override val preferences: StateFlow<AppPreferences> = client.preferences
        override val dynamicColorAvailable: Boolean = sdkInt >= 31
        override suspend fun setThemeMode(mode: AppThemeMode) = client.updateAppTheme(mode)
        override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String) =
            client.setThemeIdForAppearance(darkTheme, themeId)
    }
}

/** What the Appearance page shows from the app: its theme preferences and whether Material You is offered. */
data class SettingsAppTheme(val preferences: AppPreferences, val dynamicColorAvailable: Boolean)

/** One write to the app's theme preferences. */
sealed interface SettingsAppThemeWrite {
    data class Mode(val mode: AppThemeMode) : SettingsAppThemeWrite
    data class Theme(val darkTheme: Boolean, val themeId: String) : SettingsAppThemeWrite
    data class BothThemes(val themeId: String) : SettingsAppThemeWrite
}

/** The app theme write a Settings mutation stands for, or null when the mutation is not a theme control. */
internal fun appThemeWriteFor(mutation: SettingsMutation, dynamicColorAvailable: Boolean): SettingsAppThemeWrite? {
    if (mutation !is SettingsMutation.Choose) return null
    return when (mutation.id) {
        SettingsControlIds.APPEARANCE_SCHEME -> SettingsColorScheme.entries.getOrNull(mutation.index)?.let {
            SettingsAppThemeWrite.Mode(
                when (it) {
                    SettingsColorScheme.SYSTEM -> AppThemeMode.SYSTEM
                    SettingsColorScheme.LIGHT -> AppThemeMode.LIGHT
                    SettingsColorScheme.DARK -> AppThemeMode.DARK
                },
            )
        }
        SettingsControlIds.APPEARANCE_LIGHT_THEME, SettingsControlIds.APPEARANCE_DARK_THEME ->
            SettingsAppearanceModel.availableThemeOptions(dynamicColorAvailable).getOrNull(mutation.index)?.let {
                SettingsAppThemeWrite.Theme(
                    darkTheme = mutation.id == SettingsControlIds.APPEARANCE_DARK_THEME,
                    themeId = AppPreferences.normalizeThemeId(it.id),
                )
            }
        SettingsControlIds.APPEARANCE_BOTH_THEMES ->
            SettingsAppearanceModel.availableThemeOptions(dynamicColorAvailable).getOrNull(mutation.index)?.let {
                SettingsAppThemeWrite.BothThemes(themeId = AppPreferences.normalizeThemeId(it.id))
            }
        else -> null
    }
}

/** Runs [write] against [store]; the error to show, or null when the app accepted it. */
internal suspend fun runAppThemeWrite(store: SettingsAppThemeStore, write: SettingsAppThemeWrite): String? {
    val results = when (write) {
        is SettingsAppThemeWrite.Mode -> listOf(store.setThemeMode(write.mode))
        // AppPreferences.withThemeIdForAppearance keeps the other appearance and settles Material You itself.
        is SettingsAppThemeWrite.Theme -> listOf(store.setThemeIdForAppearance(write.darkTheme, write.themeId))
        is SettingsAppThemeWrite.BothThemes -> listOf(
            store.setThemeIdForAppearance(false, write.themeId),
            store.setThemeIdForAppearance(true, write.themeId),
        )
    }
    return results.firstNotNullOfOrNull {
        when (it) {
            CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> null
            is CoreActionResult.Unavailable -> it.reason
            is CoreActionResult.Rejected -> it.message
        }
    }
}

/** The snapshot with the theme controls showing what the app uses. */
internal fun SettingsSuiteSnapshot.withAppTheme(app: SettingsAppTheme?): SettingsSuiteSnapshot {
    if (app == null) return this
    val prefs = app.preferences
    val sdk = if (app.dynamicColorAvailable) 31 else 0
    fun shown(darkTheme: Boolean): String {
        if (prefs.isMaterialYouActive(darkTheme, sdk)) return SettingsAppearanceModel.MATERIAL_YOU_ID
        val id = prefs.activeThemeId(darkTheme)
        if (id == AppPreferences.DEFAULT_THEME_ID) return SettingsThemePalette.GOAT.id
        return SettingsThemePalette.entries.firstOrNull { it.id == id }?.id ?: SettingsThemePalette.GOAT.id
    }
    val lightThemeId = shown(darkTheme = false)
    val darkThemeId = shown(darkTheme = true)
    val scheme = when (prefs.themeMode) {
        AppThemeMode.SYSTEM -> SettingsColorScheme.SYSTEM
        AppThemeMode.LIGHT -> SettingsColorScheme.LIGHT
        AppThemeMode.DARK -> SettingsColorScheme.DARK
    }
    return copy(
        dynamicColorAvailable = app.dynamicColorAvailable,
        appearance = appearance.copy(
            colorScheme = scheme,
            lightThemeId = lightThemeId,
            darkThemeId = darkThemeId,
            palette = SettingsThemePalette.entries.firstOrNull { it.id == lightThemeId } ?: appearance.palette,
            useMaterialYou = lightThemeId == SettingsAppearanceModel.MATERIAL_YOU_ID ||
                darkThemeId == SettingsAppearanceModel.MATERIAL_YOU_ID,
        ),
    )
}

/** The person's "Use computer theme" choice; null until it was read, so nothing changes colour before that. */
internal object ComputerThemeChoice {
    private val state = MutableStateFlow<Boolean?>(null)
    val follow: StateFlow<Boolean?> = state

    fun set(value: Boolean?) { state.value = value }

    /** The saved choice, on by default (RN AppearancePreferencesProvider syncHostTheme). A choice made meanwhile wins. */
    fun load(store: SettingsLocalPrefsStore) {
        state.compareAndSet(null, store.snapshot().first[SettingsControlIds.APPEARANCE_SYNC_COMPUTER] ?: true)
    }
}

/**
 * Draws the app in the active computer's theme while "Use computer theme" is on (RN HostAppearanceBridge.tsx). It only
 * overrides colours, so turning it off shows the phone's own saved theme again. [content] keeps one place in the
 * composition, so a theme change never resets the screens inside.
 */
@Composable
internal fun ComputerThemedApp(client: GoatCoreClient, preferences: AppPreferences, darkTheme: Boolean, content: @Composable () -> Unit) {
    val context = LocalContext.current.applicationContext
    val follow by ComputerThemeChoice.follow.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) {
        if (ComputerThemeChoice.follow.value == null) withContext(Dispatchers.IO) { ComputerThemeChoice.load(SettingsLocalPrefsStore({ context })) }
    }
    val active by remember(client) {
        client.workspace.map { ws -> ws.hosts.firstOrNull { it.isActive }?.let { it.id to it.isOnline } }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(null)
    val computer = active?.first
    LaunchedEffect(client, active, follow) {
        if (computer != null && active?.second == true && follow == true) {
            for (waitMs in APPEARANCE_RETRY_MS) {
                delay(waitMs)
                val read = SettingsLiveSubscriptionStore.refreshAppearance(computer) {
                    (client.settingsSuite.readAppearance(computer) as? M4CResult.Success)?.value?.raw
                }
                if (read) break
            }
        }
    }
    val byComputer by SettingsLiveSubscriptionStore.appearanceByEnv.collectAsStateWithLifecycle()
    // A lost connection clears the store; keep the last look instead of flashing the phone's theme.
    var last by remember(computer) { mutableStateOf<JSONObject?>(null) }
    val current = byComputer[computer]
    LaunchedEffect(current) { if (current != null) last = current }
    val appearance = (current ?: last).takeIf { follow == true }
    val phoneHasOwnTheme = preferences.activeThemeId(darkTheme) != AppPreferences.DEFAULT_THEME_ID ||
        preferences.isMaterialYouActive(darkTheme, Build.VERSION.SDK_INT)
    val tokens = remember(appearance, darkTheme, phoneHasOwnTheme) { computerThemeTokens(appearance, darkTheme, phoneHasOwnTheme) }
    val accessibility by remember(context) { GoatAccessibilityColorsStore.attach(context) }.collectAsStateWithLifecycle()
    // The phone's own theme below already carries the reader's color choices; a computer's theme gets them here.
    val shown = remember(tokens, accessibility) { tokens?.let(accessibility::applyTo) }
    val colors = shown ?: LocalGoatColors.current
    val marks = remember(appearance, darkTheme) { GoatMarkTheme.decode(selectedCustomTheme(appearance), darkTheme, ::safeThemeColor) }
    val rowSlots = remember(appearance) { ThreadRowSlots.from(appearance?.optJSONObject("layout")?.opt("sidebarRowSlots")) }
    CompositionLocalProvider(
        LocalGoatColors provides colors, LocalContentColor provides colors.foreground,
        LocalGoatMarks provides marks, LocalThreadRowSlots provides rowSlots,
    ) {
        MaterialTheme(
            colorScheme = shown?.toMaterialColorScheme() ?: MaterialTheme.colorScheme,
            typography = MaterialTheme.typography,
            content = content,
        )
    }
}

/** The custom theme of an appearance while it is the selected one. */
internal fun selectedCustomTheme(appearance: JSONObject?): JSONObject? {
    val themeId = (appearance?.opt("themeId") as? String)?.trim()?.takeIf { it.isNotEmpty() } ?: return null
    return appearance.optJSONObject("environmentTheme")?.takeIf { it.optString("id") == themeId }
}

/**
 * The colours a computer's appearance asks for, or null to keep the phone's. A custom theme applies when it is the
 * selected one and has colours for this appearance (RN hostAppearance.ts resolveHostThemeVariables). A built-in palette
 * applies only while the phone has no theme of its own.
 */
internal fun computerThemeTokens(appearance: JSONObject?, darkTheme: Boolean, phoneHasOwnTheme: Boolean): GoatColorTokens? {
    val themeId = appearance?.optString("themeId")?.trim()?.takeIf { it.isNotEmpty() && !appearance.isNull("themeId") } ?: return null
    val custom = appearance.optJSONObject("environmentTheme")
    if (custom != null && custom.optString("id") == themeId) {
        val mode = if (darkTheme) "dark" else "light"
        val colors = custom.optJSONObject("variants")?.optJSONObject(mode)
            ?: custom.optJSONObject("colors")?.takeIf { custom.optString("appearance") == mode }
        return colors?.let { customThemeTokens(it, darkTheme) }
    }
    val palette = GoatThemePalettes.resolve(themeId)
    return if (phoneHasOwnTheme || palette.id == GoatThemePaletteId.STOCK) null else palette.tokens(darkTheme)
}

/** Stock tokens with the theme's surfaces, text and signals. Primary controls stay neutral ink (DESIGN.md §2.2). */
private fun customThemeTokens(colors: JSONObject, darkTheme: Boolean): GoatColorTokens {
    val base = GoatThemePalettes.tokensFor(GoatThemePaletteId.STOCK, darkTheme)
    fun role(name: String, fallback: Color, under: Color = base.screen): Color =
        safeThemeColor(colors.optString(name))?.compositeOver(under) ?: fallback
    val canvas = role("canvas", base.screen)
    val surface = role("surface", if (darkTheme) base.card else base.screen, canvas)
    val raised = role("surfaceRaised", if (darkTheme) base.groupedCard else base.card, canvas)
    val wantedBorder = role("border", base.border, canvas)
    val wanted = listOf(
        if (darkTheme) canvas else surface, if (darkTheme) surface else raised,
        if (darkTheme) raised else lerp(surface, wantedBorder, 0.25f),
    )
    // The theme's own surfaces can be so far apart that no text can be read on all of them (iOS HostThemeColors).
    val isReadable = listOf(Color.Black, Color.White).any { ink -> wanted.all { contrast(ink, it) >= MIN_TEXT_CONTRAST } }
    val surfaces = if (isReadable) wanted else listOf(base.screen, base.card, base.groupedCard)
    val (screen, card, grouped) = surfaces
    val border = if (isReadable) wantedBorder else base.border
    fun ink(name: String, fallback: Color) = readableOn(role(name, fallback, screen), surfaces, fallback)
    val text = ink("text", base.foreground)
    val muted = ink("textMuted", base.foregroundMuted)
    val accent = ink("accent", base.link)
    val danger = ink("error", base.danger)
    val warning = ink("warning", base.warning)
    // A tinted surface its own text cannot be read on falls back to the screen, where that text was checked.
    fun under(wanted: Color, inks: List<Color>) = if (inks.all { contrast(it, wanted) >= MIN_TEXT_CONTRAST }) wanted else screen
    val dangerSurface = under(role("errorSurface", base.dangerSurface, screen), listOf(danger))
    val warningSurface = under(role("warningSurface", base.warningSurface, screen), listOf(warning))
    val terminal = role("terminalBackground", base.terminalCanvas, screen)
    return base.copy(
        screen = screen, card = card, groupedCard = grouped, border = border, divider = border.copy(alpha = 0.7f),
        navSurface = under(role("sidebar", screen, screen), listOf(text, muted)), navSelectedIndicator = grouped,
        foreground = text, foregroundMuted = muted, foregroundTertiary = ink("secondaryLabel", muted),
        secondarySurface = grouped, onSecondarySurface = text,
        focus = ink("focus", accent), link = accent,
        attention = warning, attentionSurface = warningSurface,
        warning = warning, warningSurface = warningSurface, warningBorder = warning.copy(alpha = 0.32f),
        danger = danger, dangerSurface = dangerSurface, dangerBorder = danger.copy(alpha = 0.32f),
        terminalCanvas = terminal,
        terminalForeground = readableOn(role("terminalForeground", base.terminalForeground, terminal), listOf(terminal), base.terminalForeground),
    )
}

private val APPEARANCE_RETRY_MS = listOf(0L, 2_000L, 10_000L)

/** [wanted] when it is readable on every surface, else the most readable of the stock ink, black and white. */
private fun readableOn(wanted: Color, surfaces: List<Color>, stock: Color): Color {
    fun worst(ink: Color) = surfaces.minOf { contrast(ink, it) }
    if (worst(wanted) >= MIN_TEXT_CONTRAST) return wanted
    if (worst(stock) >= MIN_TEXT_CONTRAST) return stock
    return listOf(Color.Black, Color.White).maxBy(::worst)
}

private val HEX_COLOR = Regex("^#([0-9a-fA-F]{3,4}|[0-9a-fA-F]{6}|[0-9a-fA-F]{8})$")
private val FUNCTION_COLOR = Regex("""^(rgba?|hsla?|oklch)\(([^()]*)\)$""", RegexOption.IGNORE_CASE)

/** A plain hex, rgb, hsl or oklch colour. Anything else, such as a variable or nested function, is refused. */
internal fun safeThemeColor(raw: String?): Color? {
    val value = raw?.trim().orEmpty()
    HEX_COLOR.find(value)?.let { match ->
        val digits = match.groupValues[1].let { if (it.length <= 4) it.map { c -> "$c$c" }.joinToString("") else it }
        val argb = if (digits.length == 8) digits.substring(6) + digits.substring(0, 6) else "ff$digits"
        return Color(argb.toLong(16).toInt())
    }
    val (name, body) = FUNCTION_COLOR.find(value)?.destructured ?: return null
    val parts = body.split(Regex("""[\s,/]+""")).filter { it.isNotEmpty() }
    if (parts.size !in 3..4) return null
    fun number(part: String, percentOf: Float): Float? =
        (if (part.endsWith("%")) part.dropLast(1).toFloatOrNull()?.let { it / 100f * percentOf } else part.toFloatOrNull())?.takeIf { it.isFinite() }
    val alpha = if (parts.size == 4) (number(parts[3], 1f) ?: return null).coerceIn(0f, 1f) else 1f
    return when (name.lowercase().take(3)) {
        "rgb" -> {
            val rgb = parts.take(3).map { ((number(it, 255f) ?: return null) / 255f).coerceIn(0f, 1f) }
            Color(rgb[0], rgb[1], rgb[2], alpha)
        }
        "hsl" -> {
            val hue = parts[0].removeSuffix("deg").toFloatOrNull()?.takeIf { it.isFinite() } ?: return null
            val saturation = number(parts[1], 1f)?.takeIf { parts[1].endsWith("%") } ?: return null
            val lightness = number(parts[2], 1f)?.takeIf { parts[2].endsWith("%") } ?: return null
            Color.hsl(((hue % 360f) + 360f) % 360f, saturation.coerceIn(0f, 1f), lightness.coerceIn(0f, 1f), alpha)
        }
        else -> {
            val lightness = number(parts[0], 1f) ?: return null
            val chroma = number(parts[1], 0.4f) ?: return null
            val hue = Math.toRadians((parts[2].removeSuffix("deg").toDoubleOrNull()?.takeIf { it.isFinite() } ?: return null))
            Color(
                lightness.coerceIn(0f, 1f), (chroma * Math.cos(hue)).toFloat().coerceIn(-0.5f, 0.5f),
                (chroma * Math.sin(hue)).toFloat().coerceIn(-0.5f, 0.5f), alpha, ColorSpaces.Oklab,
            ).convert(ColorSpaces.Srgb)
        }
    }
}
