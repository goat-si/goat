package si.goat.mobile.features.richcontent.mermaid

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Runnable
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.R
import kotlin.coroutines.CoroutineContext

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MermaidRobustnessTest {
    // Compose state written here posts to the main looper once Compose's snapshot observer runs. Run it
    // before Robolectric's reset drops it and leaves Compose's main dispatcher stuck for later classes.
    @org.junit.After
    fun drainMainLooper() {
        org.robolectric.Shadows.shadowOf(android.os.Looper.getMainLooper()).idleFor(java.time.Duration.ofMillis(16))
    }

    @Test
    fun exceedsEdgeBudget_preventsOverflowAndEnforcesExactBoundary() {
        assertTrue(exceedsEdgeBudget(currentEdges = 0, leftGroupSize = 2_000, rightGroupSize = 2_000))
        // 50,000 * 50,000 = 2,500,000,000 overflows 32-bit Int; must still report exceeded.
        assertTrue(exceedsEdgeBudget(currentEdges = 0, leftGroupSize = 50_000, rightGroupSize = 50_000))

        assertFalse(exceedsEdgeBudget(currentEdges = 0, leftGroupSize = 25, rightGroupSize = 20, maxEdges = 500))
        assertTrue(exceedsEdgeBudget(currentEdges = 0, leftGroupSize = 25, rightGroupSize = 21, maxEdges = 500))
        assertFalse(exceedsEdgeBudget(currentEdges = 499, leftGroupSize = 1, rightGroupSize = 1, maxEdges = 500))
        assertTrue(exceedsEdgeBudget(currentEdges = 500, leftGroupSize = 1, rightGroupSize = 1, maxEdges = 500))
        assertTrue(exceedsEdgeBudget(currentEdges = 499, leftGroupSize = 1, rightGroupSize = 2, maxEdges = 500))
    }

    @Test
    fun exceedsNodeBudget_enforcesExactBoundary() {
        assertFalse(exceedsNodeBudget(currentNodes = MAX_MERMAID_NODES - 1, additionalNodes = 1))
        assertTrue(exceedsNodeBudget(currentNodes = MAX_MERMAID_NODES, additionalNodes = 1))
        assertTrue(exceedsNodeBudget(currentNodes = MAX_MERMAID_NODES - 5, additionalNodes = 6))
    }

    @Test
    fun hostileGroupedCartesianProduct_returnsErrorWithoutAllocatingProduct() {
        val left = (0 until 2_000).joinToString(" & ") { "a$it" }
        val right = (0 until 2_000).joinToString(" & ") { "b$it" }
        val source = "flowchart TD\n$left --> $right"
        assertTrue(
            "Hostile input must be under source limit (${source.length} < $MAX_MERMAID_SOURCE_CHARACTERS)",
            source.length < MAX_MERMAID_SOURCE_CHARACTERS,
        )

        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val counters = MermaidParseCounters()
        val result = MermaidParser.parse(source, counters)
        assertTrue("Expected Error for 4,000,000-edge Cartesian product, got $result", result is MermaidParseResult.Error)
        val message = (result as MermaidParseResult.Error).formatMessage(resources)
        assertTrue("Expected limit error message, got '$message'", message.contains("limit", ignoreCase = true))
        assertEquals("Parser must reject before allocating any product edges", 0, counters.edgesAllocated)
        assertEquals("Parser must reject before registering product nodes", 0, counters.nodesRegistered)
    }

    @Test
    fun flowchart_atExactEdgeCap_parsesSuccessfullyAndRejectsOneMoreEdge() {
        val left = (0 until 25).joinToString(" & ") { "l$it" }
        val right = (0 until 20).joinToString(" & ") { "r$it" }
        val atCapSource = "flowchart LR\n$left --> $right"

        val atCapCounters = MermaidParseCounters()
        val atCapResult = MermaidParser.parse(atCapSource, atCapCounters)
        assertTrue("Expected Ready at exact edge cap ($MAX_MERMAID_EDGES), got $atCapResult", atCapResult is MermaidParseResult.Ready)
        val diagram = (atCapResult as MermaidParseResult.Ready).diagram
        assertEquals(MAX_MERMAID_EDGES, diagram.edges.size)
        assertEquals(45, diagram.nodes.size)
        assertEquals(MAX_MERMAID_EDGES, atCapCounters.edgesAllocated)

        val overCapSource = "$atCapSource\nr0 --> extra"
        val overCapCounters = MermaidParseCounters()
        val overCapResult = MermaidParser.parse(overCapSource, overCapCounters)
        assertTrue("Expected Error at MAX_MERMAID_EDGES + 1, got $overCapResult", overCapResult is MermaidParseResult.Error)
        assertEquals(MAX_MERMAID_EDGES, overCapCounters.edgesAllocated)
    }

    @Test
    fun flowchart_chainAtExactEdgeCap_parsesSuccessfully() {
        val lines = buildString {
            append("flowchart TD\n")
            for (i in 0 until MAX_MERMAID_EDGES) {
                append("n$i --> n${i + 1}\n")
            }
        }
        assertTrue(lines.length < MAX_MERMAID_SOURCE_CHARACTERS)

        val result = MermaidParser.parse(lines)
        assertTrue("Expected Ready for $MAX_MERMAID_EDGES-edge chain, got $result", result is MermaidParseResult.Ready)
        val diagram = (result as MermaidParseResult.Ready).diagram
        assertEquals(MAX_MERMAID_EDGES, diagram.edges.size)
        assertEquals(MAX_MERMAID_EDGES + 1, diagram.nodes.size)
    }

    @Test
    fun flowchart_standaloneNodeFlood_enforcesNodeCap() {
        val atCap = "flowchart TD\n" + (0 until MAX_MERMAID_NODES).joinToString(";") { "n$it" }
        assertTrue(atCap.length < MAX_MERMAID_SOURCE_CHARACTERS)
        val atCapResult = MermaidParser.parse(atCap)
        assertTrue("Expected Ready at exact node cap, got $atCapResult", atCapResult is MermaidParseResult.Ready)
        assertEquals(MAX_MERMAID_NODES, (atCapResult as MermaidParseResult.Ready).diagram.nodes.size)

        val overCap = "flowchart TD\n" + (0..MAX_MERMAID_NODES + 500).joinToString(";") { "n$it" }
        assertTrue(overCap.length < MAX_MERMAID_SOURCE_CHARACTERS)
        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val counters = MermaidParseCounters()
        val overCapResult = MermaidParser.parse(overCap, counters)
        assertTrue("Expected Error above node cap, got $overCapResult", overCapResult is MermaidParseResult.Error)
        assertTrue((overCapResult as MermaidParseResult.Error).formatMessage(resources).contains("limit", ignoreCase = true))
        assertEquals(MAX_MERMAID_NODES, counters.nodesRegistered)
    }

    @Test
    fun otherDiagramFamilies_enforceEdgeAndPointCaps() {
        val seqOver = buildString {
            append("sequenceDiagram\n")
            repeat(MAX_MERMAID_EDGES + 1) { i -> append("A->>B: m$i\n") }
        }
        assertTrue(MermaidParser.parse(seqOver) is MermaidParseResult.Error)

        val stateOver = buildString {
            append("stateDiagram-v2\n")
            repeat(MAX_MERMAID_EDGES + 1) { i -> append("S0 --> S1 : t$i\n") }
        }
        assertTrue(MermaidParser.parse(stateOver) is MermaidParseResult.Error)

        val classOver = buildString {
            append("classDiagram\n")
            repeat(MAX_MERMAID_EDGES + 1) { i -> append("A --> B : r$i\n") }
        }
        assertTrue(MermaidParser.parse(classOver) is MermaidParseResult.Error)

        val erOver = buildString {
            append("erDiagram\n")
            repeat(MAX_MERMAID_EDGES + 1) { i -> append("USER ||--o{ ORDER : e$i\n") }
        }
        assertTrue(MermaidParser.parse(erOver) is MermaidParseResult.Error)

        val xyOver = "xychart-beta\n  bar [${(0..MAX_MERMAID_NODES).joinToString(",") { "1" }}]"
        assertTrue(MermaidParser.parse(xyOver) is MermaidParseResult.Error)
    }

    @Test
    fun layoutEngine_boundsLayersRelaxationsAndCrossingPassesOnMaxCapAndCyclicGraphs() {
        val chainSource = buildString {
            append("flowchart TD\n")
            for (i in 0 until MAX_MERMAID_EDGES) {
                append("n$i --> n${i + 1}\n")
            }
        }
        val chainDiagram = (MermaidParser.parse(chainSource) as MermaidParseResult.Ready).diagram
        val chainStats = MermaidLayoutStats()
        val chainLayout = MermaidLayoutEngine.layout(chainDiagram, chainStats)
        assertTrue(chainLayout.width > 0f && chainLayout.width.isFinite())
        assertTrue(chainLayout.height > 0f && chainLayout.height.isFinite())
        assertTrue("Layers (${chainStats.layers}) exceeded cap", chainStats.layers <= MAX_MERMAID_LAYOUT_LAYERS)
        assertTrue(
            "Relaxations (${chainStats.relaxations}) exceeded cap",
            chainStats.relaxations <= MAX_MERMAID_LAYOUT_RELAXATIONS,
        )
        assertTrue(
            "Crossing passes (${chainStats.crossingPasses}) exceeded cap",
            chainStats.crossingPasses <= MAX_MERMAID_LAYOUT_CROSSING_PASSES,
        )

        val cyclicSource = buildString {
            append("flowchart LR\n")
            val nodeCount = 50
            for (i in 0 until MAX_MERMAID_EDGES) {
                val from = i % nodeCount
                val to = (from + 1 + (i / nodeCount)) % nodeCount
                append("c$from --> c$to\n")
            }
        }
        val cyclicDiagram = (MermaidParser.parse(cyclicSource) as MermaidParseResult.Ready).diagram
        val cyclicStats = MermaidLayoutStats()
        val cyclicLayout = MermaidLayoutEngine.layout(cyclicDiagram, cyclicStats)
        assertTrue(cyclicLayout.width > 0f && cyclicLayout.width.isFinite())
        assertTrue(cyclicLayout.height > 0f && cyclicLayout.height.isFinite())
        assertTrue(cyclicStats.layers <= MAX_MERMAID_LAYOUT_LAYERS)
        assertTrue(cyclicStats.relaxations <= MAX_MERMAID_LAYOUT_RELAXATIONS)
        assertTrue(cyclicStats.crossingPasses <= MAX_MERMAID_LAYOUT_CROSSING_PASSES)
    }

    @Test
    fun layoutEngine_defensivelyCapsDirectSyntheticDiagram() {
        val syntheticNodes = (0 until MAX_MERMAID_NODES + 200).map { MermaidNode("n$it", "n$it") }
        val syntheticEdges = (0 until MAX_MERMAID_EDGES + 200).map {
            MermaidEdge("e$it", "n${it % MAX_MERMAID_NODES}", "n${(it + 1) % MAX_MERMAID_NODES}")
        }
        val diagram = ParsedMermaidDiagram(
            diagramType = MermaidDiagramType.FLOWCHART,
            nodes = syntheticNodes,
            edges = syntheticEdges,
            rawSource = "",
        )
        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.GraphLayout
        assertEquals(MAX_MERMAID_NODES, layout.nodes.size)
        assertEquals(MAX_MERMAID_EDGES, layout.edges.size)
    }

    @Test
    fun computeMermaidRenderState_runsOnProvidedDispatcherAndHandlesErrors() = runTest {
        val testDispatcher = StandardTestDispatcher(testScheduler)
        var dispatchedBlocks = 0
        val trackingDispatcher = object : CoroutineDispatcher() {
            override fun dispatch(context: CoroutineContext, block: Runnable) {
                dispatchedBlocks++
                testDispatcher.dispatch(context, block)
            }
        }

        val ready = computeMermaidRenderState("flowchart LR\n  A --> B", trackingDispatcher)
        assertTrue("Expected Ready, got $ready", ready is MermaidRenderState.Ready)
        assertTrue("Expected parse/layout to dispatch onto worker dispatcher", dispatchedBlocks > 0)

        val resources = ApplicationProvider.getApplicationContext<Context>().resources
        val hostileLeft = (0 until 2_000).joinToString(" & ") { "x$it" }
        val hostileRight = (0 until 2_000).joinToString(" & ") { "y$it" }
        val error = computeMermaidRenderState("flowchart TD\n$hostileLeft --> $hostileRight", trackingDispatcher)
        assertTrue("Expected Error, got $error", error is MermaidRenderState.Error)
        assertTrue((error as MermaidRenderState.Error).error.formatMessage(resources).contains("limit", ignoreCase = true))
    }

    @Test
    fun renderCache_cachesSettledStatesAndEvictsOldestBeyondLimit() {
        MermaidRenderCache.clear()
        MermaidRenderCache.put("loading-key", MermaidRenderState.Loading)
        assertNull("Loading state must not be cached", MermaidRenderCache.get("loading-key"))

        for (i in 0 until MAX_MERMAID_RENDER_CACHE_ENTRIES + 5) {
            MermaidRenderCache.put(
                "code-$i",
                MermaidRenderState.Error(MermaidParseResult.Error(R.string.mermaid_error_unsupported_type, listOf("err-$i"))),
            )
        }
        assertNull("Oldest entry should have been evicted", MermaidRenderCache.get("code-0"))
        assertEquals(
            MermaidRenderState.Error(
                MermaidParseResult.Error(
                    R.string.mermaid_error_unsupported_type,
                    listOf("err-${MAX_MERMAID_RENDER_CACHE_ENTRIES + 4}"),
                ),
            ),
            MermaidRenderCache.get("code-${MAX_MERMAID_RENDER_CACHE_ENTRIES + 4}"),
        )
        MermaidRenderCache.clear()
    }
}
