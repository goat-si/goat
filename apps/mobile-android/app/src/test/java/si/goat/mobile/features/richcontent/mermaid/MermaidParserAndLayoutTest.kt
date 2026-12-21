package si.goat.mobile.features.richcontent.mermaid

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.designsystem.theme.GoatTokens

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MermaidParserAndLayoutTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    @Test
    fun parseFlowchart_supportsDirectionsShapesChainingFanoutAndQuotedArrows() {
        val source = """
            ---
            title: Architecture
            ---
            %% comment ignored
            flowchart LR
              A["Client --> App"] -->|ws| B(Server) --> C{Router}
              C -.->|hit| D([Cache]) & E((DB))
        """.trimIndent()

        val result = MermaidParser.parse(source)
        assertTrue("Expected Ready, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram

        assertEquals(MermaidDiagramType.FLOWCHART, diagram.diagramType)
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, diagram.direction)
        assertEquals(5, diagram.nodes.size)
        assertEquals(4, diagram.edges.size)

        val byId = diagram.nodes.associateBy { it.id }
        assertEquals("Client --> App", byId["A"]?.label)
        assertEquals(MermaidNodeShape.RECTANGLE, byId["A"]?.shape)
        assertEquals(MermaidNodeShape.ROUNDED, byId["B"]?.shape)
        assertEquals(MermaidNodeShape.DIAMOND, byId["C"]?.shape)
        assertEquals(MermaidNodeShape.STADIUM, byId["D"]?.shape)
        assertEquals(MermaidNodeShape.CIRCLE, byId["E"]?.shape)

        assertEquals("ws", diagram.edges[0].label)
        assertFalse(diagram.edges[0].isDashed)
        assertTrue(diagram.edges[2].isDashed)
        assertEquals("hit", diagram.edges[2].label)
    }

    @Test
    fun parseFlowchart_supportsSemicolonHeaderAndAllFourDirections() {
        val lr = MermaidParser.parse("flowchart LR; A --> B;") as MermaidParseResult.Ready
        assertEquals(MermaidFlowDirection.LEFT_RIGHT, lr.diagram.direction)
        assertEquals(2, lr.diagram.nodes.size)
        assertEquals(1, lr.diagram.edges.size)

        val rl = MermaidParser.parse("graph RL\nA --> B") as MermaidParseResult.Ready
        assertEquals(MermaidFlowDirection.RIGHT_LEFT, rl.diagram.direction)

        val bt = MermaidParser.parse("graph BT\nA --> B") as MermaidParseResult.Ready
        assertEquals(MermaidFlowDirection.BOTTOM_TOP, bt.diagram.direction)

        val td = MermaidParser.parse("graph TB\nA --> B") as MermaidParseResult.Ready
        assertEquals(MermaidFlowDirection.TOP_DOWN, td.diagram.direction)
    }

    @Test
    fun parseSequenceStateClassErAndXYChart() {
        val seq = MermaidParser.parse(
            """
            sequenceDiagram
              participant App as Mobile App
              participant Host
              App->>Host: Pair request
              Host-->>App: Session token
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(MermaidDiagramType.SEQUENCE, seq.diagram.diagramType)
        assertEquals(listOf("App", "Host"), seq.diagram.participants)
        assertEquals(2, seq.diagram.sequenceMessages.size)
        assertFalse(seq.diagram.sequenceMessages[0].isDashed)
        assertTrue(seq.diagram.sequenceMessages[1].isDashed)

        val state = MermaidParser.parse(
            """
            stateDiagram-v2
              [*] --> Idle
              Idle --> Running : start
              Running --> [*]
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(MermaidDiagramType.STATE, state.diagram.diagramType)
        assertEquals(3, state.diagram.nodes.size)
        assertEquals(3, state.diagram.edges.size)

        val cls = MermaidParser.parse(
            """
            classDiagram
              Animal <|-- Dog : inherits
              Dog ..> Toy : plays
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(MermaidDiagramType.CLASS_DIAGRAM, cls.diagram.diagramType)
        assertEquals(3, cls.diagram.nodes.size)
        assertEquals(2, cls.diagram.edges.size)
        assertTrue(cls.diagram.edges[1].isDashed)

        val er = MermaidParser.parse(
            """
            erDiagram
              USER ||--o{ ORDER : places
              ORDER }|..|| ITEM : contains
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(MermaidDiagramType.ER_DIAGRAM, er.diagram.diagramType)
        assertEquals(3, er.diagram.nodes.size)
        assertEquals(2, er.diagram.edges.size)

        val xy = MermaidParser.parse(
            """
            xychart-beta
              title "Latency (ms)"
              x-axis [Mon, Tue, Wed]
              bar [12, 18, 9]
              line [10, 15, 11]
            """.trimIndent(),
        ) as MermaidParseResult.Ready
        assertEquals(MermaidDiagramType.XY_CHART, xy.diagram.diagramType)
        assertEquals("Latency (ms)", xy.diagram.title)
        assertEquals(listOf("Mon", "Tue", "Wed"), xy.diagram.xyLabels)
        assertEquals(2, xy.diagram.xySeries.size)
        assertEquals(MermaidXYSeriesKind.BAR, xy.diagram.xySeries[0].kind)
        assertEquals(MermaidXYSeriesKind.LINE, xy.diagram.xySeries[1].kind)
    }

    @Test
    fun parseErrors_reportUnknownMalformedUnsupportedAndOverLimit() {
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val empty = MermaidParser.parse("   ")
        assertTrue(empty is MermaidParseResult.Error)

        val unknown = MermaidParser.parse("gantt\n  title A Gantt Diagram")
        assertTrue(unknown is MermaidParseResult.Error)
        assertTrue((unknown as MermaidParseResult.Error).formatMessage(resources).isNotBlank())

        val malformed = MermaidParser.parse("flowchart LR\n  A[Client --> ")
        assertTrue(malformed is MermaidParseResult.Error)
        assertTrue((malformed as MermaidParseResult.Error).formatMessage(resources).contains("Parse error", ignoreCase = true))

        val hugeLabel = "x".repeat(60_000)
        val overLimit = MermaidParser.parse("flowchart LR\n  A[$hugeLabel] --> B")
        assertTrue(overLimit is MermaidParseResult.Error)
        assertTrue((overLimit as MermaidParseResult.Error).formatMessage(resources).contains("limit", ignoreCase = true))

        val supportedSubgraph = MermaidParser.parse("flowchart TD\n  subgraph S\n    A --> B\n  end")
        assertTrue("Expected subgraph to parse cleanly, got $supportedSubgraph", supportedSubgraph is MermaidParseResult.Ready)
        val sgDiagram = (supportedSubgraph as MermaidParseResult.Ready).diagram
        assertEquals(1, sgDiagram.subgraphs.size)
        assertEquals("S", sgDiagram.subgraphs[0].id)
        assertEquals(listOf("A", "B"), sgDiagram.subgraphs[0].nodeIds)
    }

    @Test
    fun layoutEngine_respectsFlowDirectionAndHandlesCycles() {
        fun layoutFor(dir: String): MermaidLayout.GraphLayout {
            val parsed = MermaidParser.parse("flowchart $dir\n  A --> B --> C") as MermaidParseResult.Ready
            return MermaidLayoutEngine.layout(parsed.diagram) as MermaidLayout.GraphLayout
        }

        val td = layoutFor("TD")
        val tdById = td.nodes.associateBy { it.node.id }
        assertTrue(tdById.getValue("A").rect.centerY < tdById.getValue("B").rect.centerY)
        assertTrue(tdById.getValue("B").rect.centerY < tdById.getValue("C").rect.centerY)

        val bt = layoutFor("BT")
        val btById = bt.nodes.associateBy { it.node.id }
        assertTrue(btById.getValue("A").rect.centerY > btById.getValue("B").rect.centerY)

        val lr = layoutFor("LR")
        val lrById = lr.nodes.associateBy { it.node.id }
        assertTrue(lrById.getValue("A").rect.centerX < lrById.getValue("B").rect.centerX)
        assertTrue(lrById.getValue("B").rect.centerX < lrById.getValue("C").rect.centerX)

        val rl = layoutFor("RL")
        val rlById = rl.nodes.associateBy { it.node.id }
        assertTrue(rlById.getValue("A").rect.centerX > rlById.getValue("B").rect.centerX)

        val cyclic = MermaidParser.parse("flowchart TD\n  A --> B\n  B --> A") as MermaidParseResult.Ready
        val cyclicLayout = MermaidLayoutEngine.layout(cyclic.diagram)
        assertTrue(cyclicLayout.width > 0f && cyclicLayout.width.isFinite())
        assertTrue(cyclicLayout.height > 0f && cyclicLayout.height.isFinite())
    }

    @Test
    fun themePalette_mapsRnPeleAlphasFromGoatTokens() {
        val light = MermaidThemePalette.from(GoatTokens.LightColors)
        assertEquals(GoatTokens.LightColors.groupedCard, light.background)
        assertEquals(GoatTokens.LightColors.foreground, light.foreground)
        assertEquals(GoatTokens.LightColors.link, light.accent)
        assertEquals(0.65f, light.muted.alpha, 0.01f)
        assertEquals(0.55f, light.line.alpha, 0.01f)
        assertEquals(0.06f, light.surface.alpha, 0.01f)
        assertEquals(0.12f, light.surfaceAlt.alpha, 0.01f)
        assertEquals(0.28f, light.border.alpha, 0.01f)
    }
}
