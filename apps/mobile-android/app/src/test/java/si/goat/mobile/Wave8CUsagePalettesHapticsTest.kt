package si.goat.mobile

import android.os.Build
import android.view.HapticFeedbackConstants
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedback
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.usage.UsageFormatting
import si.goat.mobile.designsystem.components.ComposeGoatHapticEngine
import si.goat.mobile.designsystem.components.GoatHapticCue
import si.goat.mobile.designsystem.components.GoatHapticMapping
import si.goat.mobile.designsystem.components.GoatHapticPolicy
import si.goat.mobile.designsystem.components.NoOpGoatHapticEngine
import si.goat.mobile.designsystem.components.RecordingGoatHapticEngine
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

class Wave8CUsagePalettesHapticsTest {

    // -------------------------------------------------------------------------
    // 1. Usage UI Source & Formatting Contract (RN-parity A13 Usage screens)
    // -------------------------------------------------------------------------

    @Test
    fun usageUiSourcesEnforceTypographyFloorZeroNestedBordersTabularNumeralsAndLineCap() {
        val usageUiFiles = listOf(
            "features/usage/UsageScreen.kt",
            "features/usage/UsageTokensPane.kt",
            "features/usage/UsageChartViews.kt",
            "features/usage/UsageLimitsPane.kt",
            "features/usage/UsageAccountScreen.kt",
            "features/usage/UsageFleetPane.kt",
        )
        val sub12SpRegex = Regex("""\b([0-9]|10|11)\.sp\b""")
        val allSources = StringBuilder()

        for (relativePath in usageUiFiles) {
            val src = readAndroidMainSource(relativePath)
            allSources.appendLine(src)

            val lineCount = src.lines().size
            assertTrue(
                "$relativePath must stay under 800 lines (was $lineCount)",
                lineCount < 800,
            )
            assertFalse(
                "$relativePath must not use labelSmall (11sp)",
                src.contains("labelSmall"),
            )
            val sub12Matches = sub12SpRegex.findAll(src).map { it.value }.toList()
            assertTrue(
                "$relativePath contains sub-12sp font sizes: $sub12Matches",
                sub12Matches.isEmpty(),
            )
            assertFalse(
                "$relativePath must not use GoatFeedbackBanner with nested bordered actions",
                src.contains("GoatFeedbackBanner"),
            )
            assertFalse(
                "$relativePath must not nest OutlinedButton inside bordered surfaces",
                src.contains("OutlinedButton"),
            )
        }

        val combined = allSources.toString()
        assertTrue(
            "Usage UI sources must use TabularFontFeature for numeric readouts",
            combined.contains("TabularFontFeature"),
        )
    }

    @Test
    fun usageFormattingProducesCanonicalTabularReadouts() {
        assertEquals("0", UsageFormatting.formatTokens(0L))
        assertEquals("842", UsageFormatting.formatTokens(842L))
        assertEquals("12.4K", UsageFormatting.formatTokens(12_400L))
        assertEquals("3.82M", UsageFormatting.formatTokens(3_820_000L))
        assertEquals("$0.00", UsageFormatting.formatUsd(0.0))
        assertEquals("$18.50", UsageFormatting.formatUsd(18.5))
        assertEquals("42%", UsageFormatting.formatPercent(0.42))
        assertEquals("<1%", UsageFormatting.formatPercent(0.003))
        assertEquals("a•••@goat.si", UsageFormatting.maskAccountEmail("alice@goat.si"))
    }

    // -------------------------------------------------------------------------
    // 2. 6-Palette Curated Theme Canon — WCAG AA & zero #181818 legacy canvas
    // -------------------------------------------------------------------------

    @Test
    fun allSixCuratedPalettesExistInCanonicalOrderWithZeroLegacyCanvas() {
        assertEquals(6, GoatThemePalettes.all.size)
        assertEquals(
            listOf(
                GoatThemePaletteId.STOCK,
                GoatThemePaletteId.GOAT_CHAT,
                GoatThemePaletteId.GROVE,
                GoatThemePaletteId.OCEAN,
                GoatThemePaletteId.EMBER,
                GoatThemePaletteId.IRIS,
            ),
            GoatThemePalettes.all.map { it.id },
        )

        assertEquals(GoatThemePaletteId.STOCK, GoatThemePalettes.resolve("goat-code").id)
        assertEquals(GoatThemePaletteId.GOAT_CHAT, GoatThemePalettes.resolve("goat-chat-dark").id)
        assertEquals(GoatThemePaletteId.STOCK, GoatThemePalettes.resolve("unknown-id").id)

        val legacyCanvas = Color(0xFF181818)
        GoatThemePalettes.all.forEach { palette ->
            listOf(palette.light, palette.dark).forEach { tokens ->
                val surfaces = listOf(
                    tokens.screen,
                    tokens.card,
                    tokens.groupedCard,
                    tokens.navSurface,
                    tokens.terminalCanvas,
                )
                surfaces.forEach { color ->
                    assertNotEquals(
                        "${palette.id} (${if (tokens.isDark) "dark" else "light"}) must never use legacy #181818 canvas",
                        legacyCanvas,
                        color,
                    )
                    assertNotEquals(
                        "${palette.id} must never use pure #000000 surface",
                        Color.Black,
                        color,
                    )
                }
            }
        }
    }

    @Test
    fun allSixPalettesMeetWcagAaTextUiAndSelectedMachineRowContrastInLightAndDark() {
        GoatThemePalettes.all.forEach { palette ->
            verifyPaletteContrast("${palette.id.id}-light", palette.light)
            verifyPaletteContrast("${palette.id.id}-dark", palette.dark)
        }
    }

    @Test
    fun allSixPalettesKeepMonochromePrimaryControls() {
        GoatThemePalettes.all.forEach { palette ->
            listOf(palette.light, palette.dark).forEach { tokens ->
                assertTrue(
                    "${palette.id} primary ink must remain monochrome",
                    chroma(tokens.primary) <= 0.06f,
                )
                assertTrue(
                    "${palette.id} switchActiveTrack must remain monochrome",
                    chroma(tokens.switchActiveTrack) <= 0.06f,
                )
            }
        }
    }

    // -------------------------------------------------------------------------
    // 3. GoatHaptics — semantic dispatch, mute, reduce-motion & API mapping
    // -------------------------------------------------------------------------

    @Test
    fun goatHapticsDispatchesAllSemanticCuesAndRespectsMuteAndReduceMotion() {
        val engine = RecordingGoatHapticEngine()
        assertTrue(engine.selection())
        assertTrue(engine.lightTap())
        assertTrue(engine.mediumImpact())
        assertTrue(engine.success())
        assertTrue(engine.warning())
        assertTrue(engine.error())
        assertTrue(engine.longPress())
        assertEquals(
            listOf(
                GoatHapticCue.SELECTION,
                GoatHapticCue.LIGHT_TAP,
                GoatHapticCue.MEDIUM_IMPACT,
                GoatHapticCue.SUCCESS,
                GoatHapticCue.WARNING,
                GoatHapticCue.ERROR,
                GoatHapticCue.LONG_PRESS,
            ),
            engine.dispatchedCues,
        )
        assertTrue(engine.suppressedCues.isEmpty())

        // Muted suppresses everything
        engine.reset()
        engine.policy = GoatHapticPolicy(isMuted = true)
        GoatHapticCue.entries.forEach { cue ->
            assertFalse("muted policy must suppress $cue", engine.perform(cue))
        }
        assertTrue(engine.dispatchedCues.isEmpty())
        assertEquals(GoatHapticCue.entries.toList(), engine.suppressedCues)

        // Reduce motion (default allowEssentialOnReduceMotion = false) suppresses all cues
        engine.reset()
        engine.policy = GoatHapticPolicy(reduceMotionEnabled = true)
        GoatHapticCue.entries.forEach { cue ->
            assertFalse("reduce-motion policy must suppress $cue", engine.perform(cue))
        }
        assertTrue(engine.dispatchedCues.isEmpty())

        // Reduce motion with essential cues allowed dispatches only WARNING & ERROR
        engine.reset()
        engine.policy = GoatHapticPolicy(
            reduceMotionEnabled = true,
            allowEssentialOnReduceMotion = true,
        )
        assertFalse(engine.selection())
        assertFalse(engine.lightTap())
        assertFalse(engine.mediumImpact())
        assertFalse(engine.success())
        assertTrue(engine.warning())
        assertTrue(engine.error())
        assertEquals(listOf(GoatHapticCue.WARNING, GoatHapticCue.ERROR), engine.dispatchedCues)

        // Muted always beats allowEssentialOnReduceMotion
        engine.reset()
        engine.policy = GoatHapticPolicy(
            isMuted = true,
            reduceMotionEnabled = true,
            allowEssentialOnReduceMotion = true,
        )
        assertFalse(engine.error())
        assertTrue(engine.dispatchedCues.isEmpty())
    }

    @Test
    fun composeAndAndroidHapticMappingsCoverApiLevelsCleanly() {
        val dispatched = mutableListOf<HapticFeedbackType>()
        val fakeComposeHaptic = object : HapticFeedback {
            override fun performHapticFeedback(hapticFeedbackType: HapticFeedbackType) {
                dispatched += hapticFeedbackType
            }
        }
        val composeEngine = ComposeGoatHapticEngine(fakeComposeHaptic)
        assertTrue(composeEngine.selection())
        assertTrue(composeEngine.mediumImpact())
        assertEquals(
            listOf(HapticFeedbackType.TextHandleMove, HapticFeedbackType.LongPress),
            dispatched,
        )

        val mutedComposeEngine = ComposeGoatHapticEngine(
            hapticFeedback = fakeComposeHaptic,
            policy = GoatHapticPolicy(isMuted = true),
        )
        assertFalse(mutedComposeEngine.selection())
        assertEquals(2, dispatched.size)

        assertFalse(NoOpGoatHapticEngine.selection())

        assertEquals(
            HapticFeedbackConstants.CLOCK_TICK,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.SELECTION, sdkInt = Build.VERSION_CODES.N),
        )
        assertEquals(
            HapticFeedbackConstants.CONFIRM,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.SUCCESS, sdkInt = Build.VERSION_CODES.R),
        )
        assertEquals(
            HapticFeedbackConstants.REJECT,
            GoatHapticMapping.toAndroidConstant(GoatHapticCue.ERROR, sdkInt = Build.VERSION_CODES.R),
        )
        assertEquals(
            HapticFeedbackConstants.SEGMENT_TICK,
            GoatHapticMapping.toAndroidConstant(
                GoatHapticCue.SELECTION,
                sdkInt = Build.VERSION_CODES.UPSIDE_DOWN_CAKE,
            ),
        )
    }

    // -------------------------------------------------------------------------
    // Helpers
    // -------------------------------------------------------------------------

    private fun verifyPaletteContrast(label: String, palette: GoatColorTokens) {
        val surfaces = mapOf(
            "screen" to palette.screen,
            "card" to palette.card,
            "groupedCard" to palette.groupedCard,
            "navSurface" to palette.navSurface,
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
            "prOpen" to palette.prOpen,
            "prClosed" to palette.prClosed,
            "prMerged" to palette.prMerged,
            "prDraft" to palette.prDraft,
        )
        textTokens.forEach { (textName, ink) ->
            surfaces.forEach { (surfaceName, surface) ->
                val ratio = contrast(ink, surface)
                assertTrue(
                    "$label: $textName on $surfaceName is ${"%.2f".format(ratio)}:1 (< 4.5:1)",
                    ratio >= 4.5,
                )
            }
        }
        assertTrue(
            "$label: onPrimary on primary",
            contrast(palette.onPrimary, palette.primary) >= 4.5,
        )
        assertTrue(
            "$label: terminalForeground on terminalCanvas",
            contrast(palette.terminalForeground, palette.terminalCanvas) >= 4.5,
        )
        assertTrue(
            "$label: terminalMuted on terminalCanvas",
            contrast(palette.terminalMuted, palette.terminalCanvas) >= 4.5,
        )
        assertTrue(
            "$label: warning on warningSurface",
            contrast(palette.warning, palette.warningSurface) >= 4.5,
        )
        assertTrue(
            "$label: danger on dangerSurface",
            contrast(palette.danger, palette.dangerSurface) >= 4.5,
        )

        // UI control contrast >= 3.0:1
        surfaces.forEach { (surfaceName, surface) ->
            assertTrue(
                "$label: primary control on $surfaceName",
                contrast(palette.primary, surface) >= 3.0,
            )
            assertTrue(
                "$label: focus ring on $surfaceName",
                contrast(palette.focus, surface) >= 3.0,
            )
        }
        assertTrue(
            "$label: switchActiveThumb on switchActiveTrack",
            contrast(palette.switchActiveThumb, palette.switchActiveTrack) >= 3.0,
        )
        assertTrue(
            "$label: switchInactiveThumb on switchInactiveTrack",
            contrast(palette.switchInactiveThumb, palette.switchInactiveTrack) >= 3.0,
        )

        // Luminance stepping matches Recessed Precision
        if (palette.isDark) {
            assertTrue("$label: screen < card", luminance(palette.screen) < luminance(palette.card))
            assertTrue("$label: card < groupedCard", luminance(palette.card) < luminance(palette.groupedCard))
        } else {
            assertTrue("$label: card > screen", luminance(palette.card) > luminance(palette.screen))
            assertTrue("$label: screen > groupedCard", luminance(palette.screen) > luminance(palette.groupedCard))
        }
    }

    private fun readAndroidMainSource(relativePath: String): String {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile/$relativePath"),
            File("app/src/main/java/si/goat/mobile/$relativePath"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile/$relativePath"),
        )
        return candidates.firstOrNull { it.isFile }?.readText()
            ?: error("Missing source file $relativePath from ${File(".").absolutePath}")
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
