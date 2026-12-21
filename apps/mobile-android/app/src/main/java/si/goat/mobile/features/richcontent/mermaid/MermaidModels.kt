package si.goat.mobile.features.richcontent.mermaid

import android.content.res.Resources
import androidx.annotation.StringRes
import androidx.compose.ui.graphics.Color
import si.goat.mobile.designsystem.theme.GoatColorTokens

/**
 * Source character limit matching Mermaid's default `maxTextSize = 50000` and Pele's 50,000
 * character guard (`apps/mobile/src/native/mermaidDiagrams.test.ts`; RN does not override it).
 */
const val MAX_MERMAID_SOURCE_CHARACTERS: Int = 50_000

/**
 * Maximum edges / transitions / sequence messages per diagram, matching Mermaid's default
 * `maxEdges = 500` (RN `apps/mobile/src/native/mermaidDiagrams.ts` does not override it).
 */
const val MAX_MERMAID_EDGES: Int = 500

/**
 * Maximum nodes / participants / XY points per diagram (`2 * MAX_MERMAID_EDGES = 1,000`),
 * accommodating any valid [MAX_MERMAID_EDGES]-edge graph (chains of 501 nodes, stars, or 500
 * disjoint pairs) while capping standalone node floods and layout memory.
 */
const val MAX_MERMAID_NODES: Int = 1_000

/** Maximum flowchart subgraphs or sequence control blocks per diagram. */
const val MAX_MERMAID_SUBGRAPHS: Int = 128

/** Maximum nesting depth for flowchart subgraphs or sequence control blocks. */
const val MAX_MERMAID_SUBGRAPH_DEPTH: Int = 16

/** Maximum graph layers produced by [MermaidLayoutEngine] so layered layout stays bounded. */
const val MAX_MERMAID_LAYOUT_LAYERS: Int = 128

/** Maximum edge relaxations performed by [MermaidLayoutEngine] rank computation. */
const val MAX_MERMAID_LAYOUT_RELAXATIONS: Int = 4_096

/** Maximum crossing-reduction passes performed by [MermaidLayoutEngine]. */
const val MAX_MERMAID_LAYOUT_CROSSING_PASSES: Int = 4

/** Fullscreen export longest side in pixels matching RN `EXPORT_LONGEST_SIDE = 3072` (`MermaidCodeBlock.tsx:22`). */
const val MERMAID_EXPORT_LONGEST_SIDE_PX: Int = 3072

/** Internal allocation counters for unit tests verifying caps halt before allocating products. */
internal class MermaidParseCounters(
    var nodesRegistered: Int = 0,
    var edgesAllocated: Int = 0,
)

/**
 * Returns `true` when adding `leftGroupSize * rightGroupSize` edges would exceed [maxEdges]
 * given [currentEdges] already allocated. Uses 64-bit multiplication to prevent integer overflow.
 */
internal fun exceedsEdgeBudget(
    currentEdges: Int,
    leftGroupSize: Int,
    rightGroupSize: Int,
    maxEdges: Int = MAX_MERMAID_EDGES,
): Boolean {
    if (currentEdges > maxEdges) return true
    if (leftGroupSize <= 0 || rightGroupSize <= 0) return false
    val remaining = (maxEdges - currentEdges).toLong()
    return leftGroupSize.toLong() * rightGroupSize.toLong() > remaining
}

/** Returns `true` when registering [additionalNodes] new nodes would exceed [maxNodes]. */
internal fun exceedsNodeBudget(
    currentNodes: Int,
    additionalNodes: Int = 1,
    maxNodes: Int = MAX_MERMAID_NODES,
): Boolean {
    if (currentNodes > maxNodes) return true
    if (additionalNodes <= 0) return false
    return additionalNodes.toLong() > (maxNodes - currentNodes).toLong()
}

/** Supported Mermaid diagram families matching iOS `MermaidDiagramView.swift` and DESIGN.md. */
enum class MermaidDiagramType(val displayName: String) {
    FLOWCHART("Flowchart"),
    SEQUENCE("Sequence"),
    STATE("State"),
    CLASS_DIAGRAM("Class"),
    ER_DIAGRAM("ER Diagram"),
    XY_CHART("XY Chart"),
    UNKNOWN("Diagram"),
}

/** Flow direction parsed from `flowchart TD|TB|LR|BT|RL` or `graph ...`. */
enum class MermaidFlowDirection(val code: String) {
    TOP_DOWN("TD"),
    LEFT_RIGHT("LR"),
    BOTTOM_TOP("BT"),
    RIGHT_LEFT("RL"),
    ;

    val isHorizontal: Boolean
        get() = this == LEFT_RIGHT || this == RIGHT_LEFT

    /**
     * Maps horizontal flow directions to vertical equivalents for narrow portrait phone viewports
     * (`LEFT_RIGHT -> TOP_DOWN`, `RIGHT_LEFT -> BOTTOM_TOP`) while keeping vertical directions unchanged.
     */
    fun reflowForPortraitVertical(): MermaidFlowDirection = when (this) {
        LEFT_RIGHT -> TOP_DOWN
        RIGHT_LEFT -> BOTTOM_TOP
        TOP_DOWN -> TOP_DOWN
        BOTTOM_TOP -> BOTTOM_TOP
    }
}

/** Node shape hint parsed from Mermaid flowchart/state node syntax. */
enum class MermaidNodeShape {
    RECTANGLE,
    ROUNDED,
    DIAMOND,
    CIRCLE,
    STADIUM,
    CYLINDER,
    HEXAGON,
}

data class MermaidNode(
    val id: String,
    val label: String,
    val shape: MermaidNodeShape = MermaidNodeShape.RECTANGLE,
)

data class MermaidEdge(
    val id: String,
    val fromId: String,
    val toId: String,
    val label: String? = null,
    val isDashed: Boolean = false,
    val isThick: Boolean = false,
    val hasArrowhead: Boolean = true,
)

data class MermaidSubgraph(
    val id: String,
    val title: String,
    val parentId: String? = null,
    val direction: MermaidFlowDirection? = null,
    val nodeIds: List<String> = emptyList(),
)

data class MermaidSequenceMessage(
    val id: String,
    val sender: String,
    val receiver: String,
    val label: String,
    val isDashed: Boolean = false,
)

data class MermaidSequenceBlockDivider(
    val kind: String,
    val label: String,
    val messageIndex: Int,
)

data class MermaidSequenceBlock(
    val id: String,
    val kind: String,
    val label: String,
    val startMessageIndex: Int,
    val endMessageIndex: Int,
    val depth: Int = 0,
    val dividers: List<MermaidSequenceBlockDivider> = emptyList(),
)

data class MermaidSequenceNote(
    val id: String,
    val placement: String,
    val participants: List<String>,
    val text: String,
    val messageIndex: Int,
    val blockId: String? = null,
)

sealed interface MermaidSequenceEvent {
    data class BlockOpen(val blockId: String) : MermaidSequenceEvent
    data class BlockDivider(val blockId: String, val dividerIndex: Int) : MermaidSequenceEvent
    data class BlockClose(val blockId: String) : MermaidSequenceEvent
    data class Note(val noteIndex: Int) : MermaidSequenceEvent
    data class Message(val messageIndex: Int) : MermaidSequenceEvent
}

enum class MermaidXYSeriesKind {
    BAR,
    LINE,
}

data class MermaidXYSeries(
    val id: String,
    val kind: MermaidXYSeriesKind,
    val values: List<Double>,
)

data class ParsedMermaidDiagram(
    val diagramType: MermaidDiagramType,
    val direction: MermaidFlowDirection = MermaidFlowDirection.TOP_DOWN,
    val title: String? = null,
    val nodes: List<MermaidNode> = emptyList(),
    val edges: List<MermaidEdge> = emptyList(),
    val subgraphs: List<MermaidSubgraph> = emptyList(),
    val participants: List<String> = emptyList(),
    val sequenceMessages: List<MermaidSequenceMessage> = emptyList(),
    val sequenceBlocks: List<MermaidSequenceBlock> = emptyList(),
    val sequenceNotes: List<MermaidSequenceNote> = emptyList(),
    val sequenceEvents: List<MermaidSequenceEvent> = emptyList(),
    val xyLabels: List<String> = emptyList(),
    val xySeries: List<MermaidXYSeries> = emptyList(),
    val rawSource: String,
) {
    val xyValues: List<Double>
        get() = xySeries.firstOrNull()?.values.orEmpty()
}

/** Parse outcome mirroring RN `mermaidDiagrams.ts` (`ready` vs `error` with localized string resource). */
sealed interface MermaidParseResult {
    data class Ready(val diagram: ParsedMermaidDiagram) : MermaidParseResult
    data class Error(
        @StringRes val messageRes: Int,
        val formatArgs: List<Any> = emptyList(),
    ) : MermaidParseResult {
        fun formatMessage(resources: Resources): String =
            if (formatArgs.isEmpty()) {
                resources.getString(messageRes)
            } else {
                resources.getString(messageRes, *formatArgs.toTypedArray())
            }
    }
}

/**
 * Pele CSS theme variables mapped from [GoatColorTokens] matching RN `MermaidCodeBlock.tsx:67-75`:
 * - `--pele-bg` = code block background (`groupedCard`)
 * - `--pele-fg` = text (`foreground`)
 * - `--pele-muted` = foreground @ 0.65 alpha
 * - `--pele-line` = foreground @ 0.55 alpha
 * - `--pele-surface` = foreground @ 0.06 alpha
 * - `--pele-surface-alt` = foreground @ 0.12 alpha
 * - `--pele-border` = foreground @ 0.28 alpha
 * - `--pele-accent` = link color (`link`)
 */
data class MermaidThemePalette(
    val background: Color,
    val foreground: Color,
    val muted: Color,
    val line: Color,
    val surface: Color,
    val surfaceAlt: Color,
    val border: Color,
    val accent: Color,
    val secondarySeries: Color,
    val tertiarySeries: Color,
) {
    companion object {
        fun from(colors: GoatColorTokens): MermaidThemePalette = MermaidThemePalette(
            background = colors.groupedCard,
            foreground = colors.foreground,
            muted = colors.foreground.copy(alpha = 0.65f),
            line = colors.foreground.copy(alpha = 0.55f),
            surface = colors.foreground.copy(alpha = 0.06f),
            surfaceAlt = colors.foreground.copy(alpha = 0.12f),
            border = colors.foreground.copy(alpha = 0.28f),
            accent = colors.link,
            secondarySeries = colors.statusOnline,
            tertiarySeries = colors.attention,
        )
    }
}

data class MermaidPoint(
    val x: Float,
    val y: Float,
)

data class MermaidRect(
    val left: Float,
    val top: Float,
    val right: Float,
    val bottom: Float,
) {
    val width: Float get() = right - left
    val height: Float get() = bottom - top
    val centerX: Float get() = (left + right) / 2f
    val centerY: Float get() = (top + bottom) / 2f

    fun offsetBy(dx: Float, dy: Float): MermaidRect =
        MermaidRect(left + dx, top + dy, right + dx, bottom + dy)
}

data class PositionedNode(
    val node: MermaidNode,
    val rect: MermaidRect,
    val wrappedLines: List<String> = emptyList(),
)

data class PositionedSubgraph(
    val subgraph: MermaidSubgraph,
    val rect: MermaidRect,
    val titlePos: MermaidPoint,
    val titleLines: List<String> = emptyList(),
    val depth: Int = 0,
)

data class PositionedEdge(
    val edge: MermaidEdge,
    val start: MermaidPoint,
    val control: MermaidPoint,
    val end: MermaidPoint,
    val labelCenter: MermaidPoint?,
)

data class PositionedParticipant(
    val name: String,
    val topRect: MermaidRect,
    val bottomRect: MermaidRect,
    val lifelineX: Float,
)

data class PositionedSequenceMessage(
    val message: MermaidSequenceMessage,
    val fromX: Float,
    val toX: Float,
    val y: Float,
    val isSelf: Boolean,
)

data class PositionedSequenceBlockDivider(
    val kind: String,
    val label: String,
    val y: Float,
)

data class PositionedSequenceBlock(
    val block: MermaidSequenceBlock,
    val rect: MermaidRect,
    val dividers: List<PositionedSequenceBlockDivider> = emptyList(),
)

data class PositionedSequenceNote(
    val note: MermaidSequenceNote,
    val rect: MermaidRect,
    val wrappedLines: List<String> = emptyList(),
)

data class PositionedXYBar(
    val rect: MermaidRect,
    val seriesIndex: Int,
)

data class PositionedXYLineSeries(
    val seriesIndex: Int,
    val points: List<MermaidPoint>,
)

data class PositionedXYTick(
    val label: String,
    val y: Float,
)

sealed interface MermaidLayout {
    val width: Float
    val height: Float

    data class GraphLayout(
        override val width: Float,
        override val height: Float,
        val direction: MermaidFlowDirection,
        val nodes: List<PositionedNode>,
        val edges: List<PositionedEdge>,
        val subgraphs: List<PositionedSubgraph> = emptyList(),
    ) : MermaidLayout

    data class SequenceLayout(
        override val width: Float,
        override val height: Float,
        val participants: List<PositionedParticipant>,
        val messages: List<PositionedSequenceMessage>,
        val blocks: List<PositionedSequenceBlock> = emptyList(),
        val notes: List<PositionedSequenceNote> = emptyList(),
    ) : MermaidLayout

    data class XYChartLayout(
        override val width: Float,
        override val height: Float,
        val title: String?,
        val titleY: Float,
        val plotRect: MermaidRect,
        val yTicks: List<PositionedXYTick>,
        val xLabels: List<Pair<String, Float>>,
        val bars: List<PositionedXYBar>,
        val lines: List<PositionedXYLineSeries>,
    ) : MermaidLayout
}
