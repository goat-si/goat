package si.goat.mobile.ui.theme

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Row dividers stay visible where they are drawn: on the card and on the page, in Light and Dark,
 * for the default palette and every curated palette. The divider mirrors iOS `hairlineColor`
 * (the border at 70%, GoatTokens.swift:181-184).
 */
class DividerContrastTest {

    private fun ratio(a: Color, b: Color): Double {
        val la = a.luminance() + 0.05
        val lb = b.luminance() + 0.05
        return (maxOf(la, lb) / minOf(la, lb)).toDouble()
    }

    private fun allTokens(): List<Pair<String, GoatColorTokens>> =
        listOf("default light" to GoatTokens.LightColors, "default dark" to GoatTokens.DarkColors) +
            GoatThemePaletteId.entries.flatMap { id ->
                listOf(
                    "${id.id} light" to GoatThemePalettes.tokensFor(id, darkTheme = false),
                    "${id.id} dark" to GoatThemePalettes.tokensFor(id, darkTheme = true),
                )
            }

    @Test
    fun dividerIsTheIosHairlineColor() {
        allTokens().forEach { (name, colors) ->
            assertEquals("$name divider", colors.border.copy(alpha = 0.7f), colors.divider)
        }
    }

    @Test
    fun dividerStaysVisibleOnTheCardAndThePage() {
        allTokens().forEach { (name, colors) ->
            val onCard = ratio(colors.divider.compositeOver(colors.card), colors.card)
            val onPage = ratio(colors.divider.compositeOver(colors.screen), colors.screen)
            assertTrue("$name divider on card is $onCard", onCard >= MIN_DIVIDER_RATIO)
            assertTrue("$name divider on page is $onPage", onPage >= MIN_DIVIDER_RATIO)
        }
    }

    @Test
    fun theOldDarkDividerFailedOnTheIosDarkCard() {
        val old = Color(0xFF23262D)
        assertTrue(ratio(old, GoatTokens.DarkColors.card) < MIN_DIVIDER_RATIO)
    }

    private companion object {
        // The weakest iOS-derived case (a curated dark card) measures 1.084:1; the bug measured 1.00:1.
        const val MIN_DIVIDER_RATIO = 1.08
    }
}
