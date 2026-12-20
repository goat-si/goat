package si.goat.mobile.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.designsystem.theme.GoatGlass
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.glassTint
import si.goat.mobile.designsystem.theme.icon
import si.goat.mobile.designsystem.theme.iconMuted

/**
 * Contrast of translucent chrome after compositing: the floating glass (underlay + iOS tint) over
 * any content behind it, and the PR state badges on their washes over the card.
 */
class ChromeContrastTest {

    private fun ratio(a: Color, b: Color): Double {
        val la = a.luminance() + 0.05
        val lb = b.luminance() + 0.05
        return (maxOf(la, lb) / minOf(la, lb)).toDouble()
    }

    private val backdrops = listOf(Color.White, Color.Black, Color(0xFF808080), Color(0xFFB4B4B4), Color(0xFF505050))

    @Test
    fun floatingGlassKeepsMutedLabelsAndIconsReadableOverAnyBackdrop() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { colors ->
            val theme = if (colors.isDark) "dark" else "light"
            backdrops.forEach { backdrop ->
                val underlay = colors.screen.copy(alpha = GoatGlass.UnderlayAlpha).compositeOver(backdrop)
                val surface = colors.glassTint.compositeOver(underlay)
                val label = ratio(colors.foregroundMuted, surface)
                val icon = ratio(colors.iconMuted, surface)
                assertTrue("$theme dock label over $backdrop is $label", label >= 4.5)
                assertTrue("$theme dock icon over $backdrop is $icon", icon >= 3.0)
            }
        }
    }

    @Test
    fun withoutTheUnderlayTheDarkDockFailsOverWhite() {
        // Guards the reason the underlay exists: the iOS tint alone relies on the backdrop blur.
        val colors = GoatTokens.DarkColors
        val surface = colors.glassTint.compositeOver(Color.White)
        assertTrue(ratio(colors.foregroundMuted, surface) < 4.5)
    }

    @Test
    fun prBadgesMeetAaOnTheirWashesOverTheCard() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { colors ->
            val theme = if (colors.isDark) "dark" else "light"
            listOf(
                "open" to (colors.prOpen to colors.prOpenSurface),
                "closed" to (colors.prClosed to colors.prClosedSurface),
                "merged" to (colors.prMerged to colors.prMergedSurface),
                "draft" to (colors.prDraft to colors.prDraftSurface),
            ).forEach { (state, pair) ->
                val (ink, wash) = pair
                val value = ratio(ink, wash.compositeOver(colors.card))
                assertTrue("$theme $state badge is $value", value >= 4.5)
            }
        }
    }
}
