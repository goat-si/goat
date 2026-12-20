package si.goat.mobile.features.richcontent.chart

import android.content.Context
import androidx.compose.ui.graphics.Color
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Port of `apps/mobile/src/features/threads/NativeChartCard.test.tsx` covering:
 * - Streaming skeleton (240px height), last-valid-spec retention across unparseable mid-token frames,
 *   and invalid final JSON fallback
 * - Touch tap hit testing (>= 44 hit floor + radial pie/donut) and `formatReadoutText`
 * - Legend series visibility toggles & all-hidden hint copy
 * - Light & Dark theme color token resolution and CSS hex color parsing
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NativeChartCardLogicTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }


    @Test
    fun streamingSkeletonHoldsLastValidSpecAndFallsBackOnInvalidFinalJson() {
        assertEquals(240, NATIVE_CHART_SKELETON_HEIGHT)

        // 1. Early unreadable streaming chunk -> fixed 240px skeleton
        val step1 = resolveChartCardState(
            rawJson = """{"type":"bar"""",
            isFinal = false,
            previousValidSpec = null,
        )
        assertEquals(ChartCardRenderMode.SKELETON, step1.mode)
        assertNull(step1.activeSpec)
        assertNull(step1.nextLastValidSpec)

        // 2. Partial JSON with enough data -> repaired & rendered natively
        val step2 = resolveChartCardState(
            rawJson = """{"type":"bar","title":"Live Metrics","labels":["A","B"],"values":[10,20""",
            isFinal = false,
            previousValidSpec = step1.nextLastValidSpec,
        )
        assertEquals(ChartCardRenderMode.CHART, step2.mode)
        assertNotNull(step2.activeSpec)
        assertNotNull(step2.nextLastValidSpec)
        val layout2 = computeChartLayout(step2.activeSpec!!, NATIVE_CHART_DEFAULT_WIDTH)
        assertEquals(2, layout2.bars.size)

        // 3. Unparseable mid-token frame -> holds last valid spec (zero flicker!)
        val step3 = resolveChartCardState(
            rawJson = "not-json-yet",
            isFinal = false,
            previousValidSpec = step2.nextLastValidSpec,
        )
        assertEquals(ChartCardRenderMode.CHART, step3.mode)
        assertEquals(step2.activeSpec, step3.activeSpec)
        assertEquals(step2.nextLastValidSpec, step3.nextLastValidSpec)
        val layout3 = computeChartLayout(step3.activeSpec!!, NATIVE_CHART_DEFAULT_WIDTH)
        assertEquals(2, layout3.bars.size)

        // 4. Invalid final JSON -> clean fallback code block
        val step4 = resolveChartCardState(
            rawJson = "{broken json",
            isFinal = true,
            previousValidSpec = step3.nextLastValidSpec,
        )
        assertEquals(ChartCardRenderMode.FALLBACK, step4.mode)
        assertNull(step4.activeSpec)
    }

    @Test
    fun supportsTouchTapReadoutLegendSeriesToggleAndThemePaletteSwitch() {
        val rawSpec = """
            {
              "type": "grouped-bar",
              "title": "Mobile Adoption",
              "labels": ["Jan", "Feb"],
              "series": [
                {"name": "iOS", "values": [40, 65]},
                {"name": "Android", "values": [30, 55]}
              ]
            }
        """.trimIndent()
        val parsed = parseChartJson(rawSpec, streaming = false) as ChartJsonParseResult.Ok

        // Initially 4 bars (2 series x 2 points) and 2 column hit targets
        val layout = computeChartLayout(parsed.spec, NATIVE_CHART_DEFAULT_WIDTH)
        assertEquals(4, layout.bars.size)
        assertEquals(2, layout.hitTargets.size)

        // Tap first hit target -> displays readout for Jan (iOS: 40, Android: 30)
        val firstTarget = layout.hitTargets[0]
        val hit = findHitTargetAt(layout, firstTarget.focusX, firstTarget.focusY)
        assertNotNull(hit)
        assertEquals("col-0", hit!!.id)
        val readout = formatReadoutText(hit)
        assertEquals("Jan | iOS: 40, Android: 30", readout)

        // Hiding iOS (series 0) reduces bars from 4 to 2
        val hiddenIos = computeChartLayout(
            parsed.spec,
            NATIVE_CHART_DEFAULT_WIDTH,
            ChartLayoutOptions(hiddenSeries = setOf(0)),
        )
        assertEquals(2, hiddenIos.bars.size)

        // Restoring iOS restores all 4 bars
        val restored = computeChartLayout(
            parsed.spec,
            NATIVE_CHART_DEFAULT_WIDTH,
            ChartLayoutOptions(hiddenSeries = emptySet()),
        )
        assertEquals(4, restored.bars.size)

        // All series hidden -> exact RN hint copy
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        assertEquals(
            "All series hidden. Tap a legend item to restore.",
            resolveReadoutHint(parsed.spec, allHidden = true, resources = resources),
        )
        assertEquals(
            "Tap a data point to inspect",
            resolveReadoutHint(parsed.spec, allHidden = false, resources = resources),
        )

        // Dark and Light theme color resolution both produce valid distinct 6-color palettes
        val darkColors = resolveChartThemeColors(GoatTokens.DarkColors)
        val lightColors = resolveChartThemeColors(GoatTokens.LightColors)
        assertEquals(CHART_COLOR_TOKENS.size, darkColors.palette.size)
        assertEquals(CHART_COLOR_TOKENS.size, lightColors.palette.size)
        assertEquals(GoatTokens.DarkColors.focus, darkColors.palette[0])
        assertEquals(GoatTokens.LightColors.focus, lightColors.palette[0])
        assertEquals(GoatTokens.DarkColors.foreground, darkColors.foreground)
        assertEquals(GoatTokens.LightColors.foreground, lightColors.foreground)
        assertEquals(GoatTokens.DarkColors.border, darkColors.grid)
        assertEquals(GoatTokens.LightColors.border, lightColors.grid)
        assertEquals(GoatTokens.DarkColors.card, darkColors.card)
        assertEquals(GoatTokens.LightColors.card, lightColors.card)
        assertNotEquals(darkColors.palette[0], lightColors.palette[0])
        assertNotEquals(darkColors.palette[1], lightColors.palette[1])
    }

    @Test
    fun hitTestingRespectsRadialDonutGeometryAndScatterTouchFloor() {
        val donut = parseChartJson(
            """{"type":"donut","labels":["Desktop","Mobile"],"values":[50,50],"unit":"%"}""",
        ) as ChartJsonParseResult.Ok
        val donutLayout = computeChartLayout(donut.spec, 320)
        val center = donutLayout.donutCenter!!
        // Tap inside donut hole -> null
        assertNull(findHitTargetAt(donutLayout, center.x, center.y))
        // Tap right half (first slice 0..180 deg clockwise from 12 o'clock) -> slice-0
        val slice0 = donutLayout.slices[0]
        val hit0 = findHitTargetAt(donutLayout, slice0.centroidX, slice0.centroidY)
        assertEquals("slice-0", hit0?.id)
        assertEquals("Desktop | 50% (50%)", formatReadoutText(hit0!!))

        // Scatter point hit test honors >= 44 touch floor even around small 28x28 target
        val scatter = parseChartJson(
            """{"type":"scatter","series":[{"name":"Runs","points":[{"x":10,"y":20,"label":"P1"},{"x":90,"y":80,"label":"P2"}]}]}""",
        ) as ChartJsonParseResult.Ok
        val scatterLayout = computeChartLayout(scatter.spec, 320)
        val p1 = scatterLayout.hitTargets[0]
        val nearHit = findHitTargetAt(scatterLayout, p1.focusX + 18.0, p1.focusY)
        assertEquals(p1.id, nearHit?.id)
        assertEquals("P1 | Runs: (10, 20)", formatReadoutText(nearHit!!))
    }

    @Test
    fun cssHexColorParserHandles3468DigitFormatsAndRejectsInvalidLengths() {
        assertEquals(Color(0xAA, 0xBB, 0xCC, 0xFF), parseCssHexColor("#abc"))
        assertEquals(Color(0xAA, 0xBB, 0xCC, 0xDD), parseCssHexColor("#abcd"))
        assertEquals(Color(0x10, 0xB9, 0x81, 0xFF), parseCssHexColor("#10b981"))
        assertEquals(Color(0x10, 0xB9, 0x81, 0x80), parseCssHexColor("#10b98180"))
        assertNull(parseCssHexColor("#12345"))
        assertNull(parseCssHexColor("#1234567"))
        assertNull(parseCssHexColor("url(https://evil.example)"))
    }
}
