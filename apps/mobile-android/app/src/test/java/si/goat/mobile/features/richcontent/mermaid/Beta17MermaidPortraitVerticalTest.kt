package si.goat.mobile.features.richcontent.mermaid

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta17MermaidPortraitVerticalTest {
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper())
            .idleFor(java.time.Duration.ofMillis(16))
    }

    @Test
    fun stateDiagram_horizontalDirectionParsesAndReflowsVerticallyOnPhone() {
        val lrState = (MermaidParser.parse(
            """
            stateDiagram-v2
              direction LR
              [*] --> Idle
              Idle --> Running : 시작
              Running --> Done : 완료
            """.trimIndent(),
        ) as MermaidParseResult.Ready).diagram

        assertEquals(MermaidDiagramType.STATE, lrState.diagramType)
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, lrState.direction)
        assertTrue(MermaidOrientationPolicy.supportsPortraitVerticalReflow(lrState))

        val portraitLr = MermaidLayoutEngine.layoutForViewport(lrState, viewportWidthDp = 390f) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.TOP_DOWN, portraitLr.direction)
        val lrNodes = portraitLr.nodes.associateBy { it.node.id }
        assertTrue(lrNodes.getValue("Idle").rect.centerY < lrNodes.getValue("Running").rect.centerY)
        assertTrue(lrNodes.getValue("Running").rect.centerY < lrNodes.getValue("Done").rect.centerY)

        val wideLr = MermaidLayoutEngine.layoutForViewport(lrState, viewportWidthDp = 520f) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, wideLr.direction)

        val rlState = (MermaidParser.parse(
            """
            stateDiagram-v2
              direction RL
              Draft --> Review
              Review --> Published
            """.trimIndent(),
        ) as MermaidParseResult.Ready).diagram

        assertEquals(MermaidFlowDirection.RIGHT_LEFT, rlState.direction)
        val portraitRl = MermaidLayoutEngine.layoutForViewport(rlState, viewportWidthDp = 412f) as MermaidLayout.GraphLayout
        assertEquals(MermaidFlowDirection.BOTTOM_TOP, portraitRl.direction)
        val rlNodes = portraitRl.nodes.associateBy { it.node.id }
        assertTrue(rlNodes.getValue("Draft").rect.centerY > rlNodes.getValue("Review").rect.centerY)
        assertTrue(rlNodes.getValue("Review").rect.centerY > rlNodes.getValue("Published").rect.centerY)
    }
}
