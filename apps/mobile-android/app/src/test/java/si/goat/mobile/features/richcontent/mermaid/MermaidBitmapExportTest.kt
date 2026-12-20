package si.goat.mobile.features.richcontent.mermaid

import androidx.compose.ui.graphics.toArgb
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatTokens
import kotlin.math.abs
import kotlin.math.max

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MermaidBitmapExportTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    @Test
    fun renderMermaidToBitmap_exportsAtRequestedLongestSideWithCodeBackground() {
        val parsed = MermaidParser.parse(
            """
            flowchart LR
              A[Client] -->|ws| B(Server)
              B --> C{Store}
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val layout = MermaidLayoutEngine.layout(parsed.diagram)
        val theme = MermaidThemePalette.from(GoatTokens.DarkColors)

        assertEquals(3072, MERMAID_EXPORT_LONGEST_SIDE_PX)
        val bitmap = renderMermaidToBitmap(layout, theme, longestSidePx = 512)
        assertEquals(512, max(bitmap.width, bitmap.height))

        val expectedRatio = layout.width / layout.height
        val actualRatio = bitmap.width.toFloat() / bitmap.height.toFloat()
        assertTrue(abs(expectedRatio - actualRatio) < 0.02f)

        // Corner pixel carries the code block background fill so exported diagrams read on any backdrop.
        assertEquals(theme.background.toArgb(), bitmap.getPixel(0, 0))
    }

    @Test
    fun renderMermaidToBitmap_supportsSequenceAndXYChartInLightAndDark() {
        val seqParsed = MermaidParser.parse(
            """
            sequenceDiagram
              Client->>Server: Hello
              Server-->>Client: World
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val seqBitmap = renderMermaidToBitmap(
            layout = MermaidLayoutEngine.layout(seqParsed.diagram),
            theme = MermaidThemePalette.from(GoatTokens.LightColors),
            longestSidePx = 512,
        )
        assertEquals(512, max(seqBitmap.width, seqBitmap.height))
        assertEquals(GoatTokens.LightColors.groupedCard.toArgb(), seqBitmap.getPixel(0, 0))

        val xyParsed = MermaidParser.parse(
            """
            xychart-beta
              title "Throughput"
              x-axis [Q1, Q2, Q3]
              bar [40, 65, 55]
              line [30, 50, 70]
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        val xyBitmap = renderMermaidToBitmap(
            layout = MermaidLayoutEngine.layout(xyParsed.diagram),
            theme = MermaidThemePalette.from(GoatTokens.DarkColors),
            longestSidePx = 512,
        )
        assertEquals(512, max(xyBitmap.width, xyBitmap.height))
        assertEquals(GoatTokens.DarkColors.groupedCard.toArgb(), xyBitmap.getPixel(0, 0))
    }
}
