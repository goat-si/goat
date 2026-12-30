package si.goat.mobile.features.richcontent.chart

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

/** The last valid chart stays while its JSON streams, invalid final JSON falls back, and CSS hex colors are parsed. */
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
