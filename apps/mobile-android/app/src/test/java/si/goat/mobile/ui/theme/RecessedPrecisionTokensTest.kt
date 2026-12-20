package si.goat.mobile.ui.theme

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Wave 7B: Recessed Precision palette parity (DESIGN.md §2.1, §2.2, §10.2) and WCAG 2.2 AA floors.
 *
 * The contrast math is written out here (WCAG 2.x relative luminance on sRGB) so the test does not
 * depend on Compose's own luminance helper.
 */
class RecessedPrecisionTokensTest {

    @Test
    fun darkSurfacesMatchRecessedPrecisionCanon() {
        val dark = GoatTokens.DarkColors
        assertHex(0xFF0B0B0D, dark.screen, "dark screen (obsidian well)")
        assertHex(0xFF24262C, dark.card, "dark card (iOS GoatTokens.swift:145)")
        assertHex(0xFF2B2E35, dark.groupedCard, "dark grouped surface (iOS GoatTokens.swift:146)")
        assertHex(0xFF2D3038, dark.border, "dark hairline (iOS GoatTokens.swift:147)")
        assertHex(0xFF0B0B0D, GoatTokens.DarkScreen, "DarkScreen constant")
        assertTrue("dark screen must never be pure black", dark.screen != Color.Black)
        assertTrue("dark terminal canvas must never be pure black", dark.terminalCanvas != Color.Black)
    }

    @Test
    fun lightSurfacesMatchRecessedPrecisionCanon() {
        val light = GoatTokens.LightColors
        assertHex(0xFFF1F2F4, light.screen, "light screen (porcelain well)")
        assertHex(0xFFFDFDFE, light.card, "light card (iOS GoatTokens.swift:108)")
        assertHex(0xFFEAECF0, light.groupedCard, "light grouped surface (iOS GoatTokens.swift:109)")
        assertHex(0xFFDCDFE5, light.border, "light hairline (iOS GoatTokens.swift:110)")
    }

    @Test
    fun surfacesStepInOneDirectionFromTheWell() {
        // Dark: the well is the darkest layer and every raised layer is lighter.
        val dark = GoatTokens.DarkColors
        assertTrue(luminance(dark.screen) < luminance(dark.card))
        assertTrue(luminance(dark.card) < luminance(dark.groupedCard))
        assertTrue(luminance(dark.groupedCard) < luminance(dark.border))
        // Light: the white card rests in the porcelain well; subtle and hairline step darker.
        val light = GoatTokens.LightColors
        assertTrue(luminance(light.card) > luminance(light.screen))
        assertTrue(luminance(light.screen) > luminance(light.groupedCard))
        assertTrue(luminance(light.groupedCard) > luminance(light.border))
    }

    @Test
    fun textTokensKeepWcagAaOnEverySurfaceInBothThemes() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            val theme = if (palette.isDark) "dark" else "light"
            val surfaces = mapOf(
                "screen" to palette.screen,
                "card" to palette.card,
                "groupedCard" to palette.groupedCard,
            )
            val textTokens = mapOf(
                "foreground" to palette.foreground,
                "foregroundMuted" to palette.foregroundMuted,
                "foregroundTertiary" to palette.foregroundTertiary,
                "link" to palette.link,
                "danger" to palette.danger,
                "warning" to palette.warning,
                "attention" to palette.attention,
                "statusOnline" to palette.statusOnline,
                "prMerged" to palette.prMerged,
                "prDraft" to palette.prDraft,
            )
            textTokens.forEach { (textName, ink) ->
                surfaces.forEach { (surfaceName, surface) ->
                    val ratio = contrast(ink, surface)
                    assertTrue(
                        "$theme $textName on $surfaceName is ${"%.2f".format(ratio)}:1, below 4.5:1",
                        ratio >= 4.5,
                    )
                }
            }
            val onPrimary = contrast(palette.onPrimary, palette.primary)
            assertTrue("$theme onPrimary on primary is $onPrimary", onPrimary >= 4.5)
            assertTrue(
                "$theme terminal foreground",
                contrast(palette.terminalForeground, palette.terminalCanvas) >= 4.5,
            )
            assertTrue(
                "$theme terminal muted",
                contrast(palette.terminalMuted, palette.terminalCanvas) >= 4.5,
            )
        }
    }

    @Test
    fun controlTokensKeepThreeToOneAgainstTheirSurfaces() {
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            val theme = if (palette.isDark) "dark" else "light"
            listOf(palette.screen, palette.card, palette.groupedCard).forEach { surface ->
                assertTrue("$theme primary ink control", contrast(palette.primary, surface) >= 3.0)
                assertTrue("$theme focus ring", contrast(palette.focus, surface) >= 3.0)
            }
            assertTrue(
                "$theme active switch thumb",
                contrast(palette.switchActiveThumb, palette.switchActiveTrack) >= 3.0,
            )
            assertTrue(
                "$theme inactive switch thumb",
                contrast(palette.switchInactiveThumb, palette.switchInactiveTrack) >= 3.0,
            )
        }
    }

    @Test
    fun selectionChromeStaysNeutralMonochrome() {
        // PHIL-03: active and selected fills stay neutral grey (no hue louder than a cool tint).
        listOf(GoatTokens.LightColors, GoatTokens.DarkColors).forEach { palette ->
            listOf(
                palette.primary,
                palette.switchActiveTrack,
                palette.navSelectedIndicator,
                palette.groupedCard,
                palette.screen,
                palette.card,
            ).forEach { color ->
                assertTrue("chroma of $color must stay neutral", chroma(color) <= 0.06f)
            }
        }
    }

    private fun assertHex(expected: Long, actual: Color, label: String) {
        assertEquals(label, Color(expected), actual)
    }

    private fun channel(value: Float): Double {
        val c = value.toDouble()
        return if (c <= 0.04045) c / 12.92 else ((c + 0.055) / 1.055).pow(2.4)
    }

    private fun luminance(color: Color): Double =
        0.2126 * channel(color.red) + 0.7152 * channel(color.green) + 0.0722 * channel(color.blue)

    private fun contrast(a: Color, b: Color): Double {
        val la = luminance(a)
        val lb = luminance(b)
        return (max(la, lb) + 0.05) / (min(la, lb) + 0.05)
    }

    private fun chroma(color: Color): Float =
        maxOf(color.red, color.green, color.blue) - minOf(color.red, color.green, color.blue)
}
