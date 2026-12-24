package si.goat.mobile.designsystem.theme

import android.content.Context
import androidx.compose.runtime.Immutable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.graphics.luminance
import java.lang.ref.WeakReference
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.settings.readSavedAccessibilityColors

/** How added and removed lines are told apart (web `diffColorScheme`). */
enum class GoatDiffColors { RED_GREEN, BLUE_ORANGE }

/** The reader's color choices of Web's Appearance page that hold in every theme (web `appearanceContrast`, `diffColorScheme`). */
@Immutable
data class GoatAccessibilityColors(
    val highContrast: Boolean = false,
    val diffColors: GoatDiffColors = GoatDiffColors.RED_GREEN,
) {
    fun applyTo(tokens: GoatColorTokens): GoatColorTokens {
        val diff = if (diffColors == GoatDiffColors.BLUE_ORANGE) tokens.withBlueOrangeDiff() else tokens
        return if (highContrast) diff.withHighContrast() else diff
    }
}

private fun GoatColorTokens.withBlueOrangeDiff(): GoatColorTokens = if (isDark) {
    copy(
        diffAddForeground = GoatTokens.DarkDiffBlue,
        diffAddSurface = GoatTokens.DarkDiffBlueSurface,
        diffRemoveForeground = GoatTokens.DarkDiffOrange,
        diffRemoveSurface = GoatTokens.DarkDiffOrangeSurface,
    )
} else {
    copy(
        diffAddForeground = GoatTokens.LightDiffBlue,
        diffAddSurface = GoatTokens.LightDiffBlueSurface,
        diffRemoveForeground = GoatTokens.LightDiffOrange,
        diffRemoveSurface = GoatTokens.LightDiffOrangeSurface,
    )
}

/** WCAG 2.2: 7:1 for text (1.4.6) and 3:1 for the edges of controls (1.4.11), on every surface text sits on. */
private const val HIGH_TEXT_CONTRAST = 7f
private const val HIGH_EDGE_CONTRAST = 3f
private const val MIX_STEPS = 20

private fun GoatColorTokens.withHighContrast(): GoatColorTokens {
    val surfaces = listOf(screen, card, groupedCard)
    val extreme = if (isDark) Color.White else Color.Black
    val ink = foreground.reaching(HIGH_TEXT_CONTRAST, surfaces, extreme)
    fun text(color: Color, own: Color? = null) = color.reaching(HIGH_TEXT_CONTRAST, surfaces + listOfNotNull(own), extreme)
    val edge = border.reaching(HIGH_EDGE_CONTRAST, surfaces, extreme)
    return copy(
        foreground = ink,
        foregroundMuted = text(foregroundMuted),
        foregroundTertiary = text(foregroundTertiary),
        border = edge,
        divider = edge,
        switchInactiveTrack = edge,
        focus = text(focus),
        link = text(link),
        attention = text(attention, attentionSurface),
        statusOnline = text(statusOnline, statusOnlineSurface),
        warning = text(warning, warningSurface),
        warningBorder = warningBorder.reaching(HIGH_EDGE_CONTRAST, surfaces, extreme),
        danger = text(danger, dangerSurface),
        dangerBorder = dangerBorder.reaching(HIGH_EDGE_CONTRAST, surfaces, extreme),
        prOpen = text(prOpen, prOpenSurface),
        prClosed = text(prClosed, prClosedSurface),
        prMerged = text(prMerged, prMergedSurface),
        prDraft = text(prDraft, prDraftSurface),
        diffAddForeground = text(diffAddForeground, diffAddSurface),
        diffRemoveForeground = text(diffRemoveForeground, diffRemoveSurface),
        diffHunkForeground = text(diffHunkForeground, diffHunkSurface),
        terminalMuted = terminalMuted.reaching(HIGH_TEXT_CONTRAST, listOf(terminalCanvas), Color.White),
    )
}

/** This color, moved toward [extreme] only as far as [ratio] on every one of [surfaces] needs. */
internal fun Color.reaching(ratio: Float, surfaces: List<Color>, extreme: Color): Color {
    val solid = compositeOver(surfaces.first())
    if (surfaces.all { goatContrast(solid, it) >= ratio }) return solid
    for (step in 0..MIX_STEPS) {
        val mixed = lerp(solid, extreme, step / MIX_STEPS.toFloat())
        if (surfaces.all { goatContrast(mixed, it) >= ratio }) return mixed
    }
    return extreme
}

internal fun goatContrast(first: Color, second: Color): Float {
    val a = first.luminance() + 0.05f
    val b = second.luminance() + 0.05f
    return maxOf(a, b) / minOf(a, b)
}

/** Process-wide holder of the reader's color choices: Settings writes them and the root theme reads them. */
internal object GoatAccessibilityColorsStore {
    private val state = MutableStateFlow(GoatAccessibilityColors())
    private var themedApp = WeakReference<Context>(null)

    /** Loads the saved choices on the first themed frame, so the app never starts in the other colors. */
    @Synchronized
    fun attach(context: Context): StateFlow<GoatAccessibilityColors> {
        val app = context.applicationContext ?: context
        if (themedApp.get() !== app) {
            themedApp = WeakReference(app)
            state.value = readSavedAccessibilityColors(app)
        }
        return state.asStateFlow()
    }

    /** [readSaved] runs under the lock, so of two overlapping changes the newest one stays. */
    @Synchronized
    fun publish(context: Context?, readSaved: () -> GoatAccessibilityColors): GoatAccessibilityColors {
        val saved = readSaved()
        if (context != null && themedApp.get() === (context.applicationContext ?: context)) state.value = saved
        return saved
    }

    @Synchronized
    internal fun resetForTests() {
        themedApp = WeakReference(null)
        state.value = GoatAccessibilityColors()
    }
}
