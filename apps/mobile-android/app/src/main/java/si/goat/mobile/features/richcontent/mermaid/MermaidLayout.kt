package si.goat.mobile.features.richcontent.mermaid

import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/** Internal layout work counters for unit tests verifying layout stays within hard bounds. */
internal class MermaidLayoutStats(
    var relaxations: Int = 0,
    var layers: Int = 0,
    var crossingPasses: Int = 0,
)

/**
 * Pure-Kotlin deterministic layout engine producing intrinsic coordinates in logical units for
 * all supported Mermaid diagram families. Both inline Compose Canvas and 3072px Bitmap export
 * scale this layout uniformly while keeping exact aspect ratio.
 */
object MermaidLayoutEngine {
    private const val CANVAS_PAD = 24f
    private const val CHAR_WIDTH_ESTIMATE = 7.6f
    private const val NODE_MIN_W = 86f
    private const val NODE_MAX_W = 240f
    private const val NODE_H = 42f
    private const val DIAMOND_H = 68f
    private const val CIRCLE_MIN_SIZE = 54f
    private const val LAYER_GAP = 64f
    private const val SIBLING_GAP = 28f

    fun layout(diagram: ParsedMermaidDiagram): MermaidLayout = layout(diagram, stats = null)

    internal fun layout(
        diagram: ParsedMermaidDiagram,
        stats: MermaidLayoutStats?,
    ): MermaidLayout = when (diagram.diagramType) {
        MermaidDiagramType.SEQUENCE -> layoutSequence(diagram)
        MermaidDiagramType.XY_CHART -> layoutXYChart(diagram)
        else -> layoutGraph(diagram, stats)
    }

    private fun layoutGraph(
        diagram: ParsedMermaidDiagram,
        stats: MermaidLayoutStats?,
    ): MermaidLayout.GraphLayout {
        val nodes = diagram.nodes.take(MAX_MERMAID_NODES)
        val edges = diagram.edges.take(MAX_MERMAID_EDGES)
        if (nodes.isEmpty()) {
            stats?.layers = 0
            return MermaidLayout.GraphLayout(
                width = 200f,
                height = 80f,
                direction = diagram.direction,
                nodes = emptyList(),
                edges = emptyList(),
            )
        }

        val ranks = computeRanks(nodes, edges, stats)
        val maxRank = (ranks.values.maxOrNull() ?: 0).coerceAtMost(MAX_MERMAID_LAYOUT_LAYERS - 1)
        val nodesByRank = nodes.groupBy { (ranks[it.id] ?: 0).coerceIn(0, maxRank) }
        val layerIndices = if (
            diagram.direction == MermaidFlowDirection.BOTTOM_TOP ||
            diagram.direction == MermaidFlowDirection.RIGHT_LEFT
        ) {
            (maxRank downTo 0).toList()
        } else {
            (0..maxRank).toList()
        }

        val rawGrouped = layerIndices.mapNotNull { rank ->
            nodesByRank[rank]?.takeIf { it.isNotEmpty() }
        }
        val grouped = reduceLayerCrossings(rawGrouped, edges, stats)
        stats?.layers = grouped.size

        val nodeSizes = nodes.associate { it.id to measureNode(it) }
        val isHorizontal = diagram.direction.isHorizontal
        val maxEdgeLabelW = edges.mapNotNull { it.label?.takeIf(String::isNotBlank) }
            .maxOfOrNull { estimateTextWidth(it, 6.8f) } ?: 0f
        val layerGap = if (maxEdgeLabelW > 0f) {
            max(LAYER_GAP, maxEdgeLabelW + 32f).coerceAtMost(128f)
        } else {
            LAYER_GAP
        }

        val positionedById = LinkedHashMap<String, PositionedNode>(nodes.size)
        val totalWidth: Float
        val totalHeight: Float

        if (isHorizontal) {
            val layerWidths = grouped.map { layer -> layer.maxOf { nodeSizes.getValue(it.id).first } }
            val layerHeights = grouped.map { layer ->
                layer.sumOf { nodeSizes.getValue(it.id).second.toDouble() }.toFloat() +
                    SIBLING_GAP * max(0, layer.size - 1)
            }
            val contentH = layerHeights.maxOrNull() ?: NODE_H
            val contentW = layerWidths.sum() + layerGap * max(0, grouped.size - 1)
            totalWidth = contentW + CANVAS_PAD * 2f
            totalHeight = contentH + CANVAS_PAD * 2f

            var cursorX = CANVAS_PAD
            for (layerIdx in grouped.indices) {
                val layer = grouped[layerIdx]
                val colW = layerWidths[layerIdx]
                val colH = layerHeights[layerIdx]
                var cursorY = CANVAS_PAD + (contentH - colH) / 2f
                for (node in layer) {
                    val (w, h) = nodeSizes.getValue(node.id)
                    val left = cursorX + (colW - w) / 2f
                    positionedById[node.id] = PositionedNode(
                        node = node,
                        rect = MermaidRect(left, cursorY, left + w, cursorY + h),
                    )
                    cursorY += h + SIBLING_GAP
                }
                cursorX += colW + layerGap
            }
        } else {
            val layerHeights = grouped.map { layer -> layer.maxOf { nodeSizes.getValue(it.id).second } }
            val layerWidths = grouped.map { layer ->
                layer.sumOf { nodeSizes.getValue(it.id).first.toDouble() }.toFloat() +
                    SIBLING_GAP * max(0, layer.size - 1)
            }
            val contentW = layerWidths.maxOrNull() ?: NODE_MIN_W
            val contentH = layerHeights.sum() + layerGap * max(0, grouped.size - 1)
            totalWidth = contentW + CANVAS_PAD * 2f
            totalHeight = contentH + CANVAS_PAD * 2f

            var cursorY = CANVAS_PAD
            for (layerIdx in grouped.indices) {
                val layer = grouped[layerIdx]
                val rowH = layerHeights[layerIdx]
                val rowW = layerWidths[layerIdx]
                var cursorX = CANVAS_PAD + (contentW - rowW) / 2f
                for (node in layer) {
                    val (w, h) = nodeSizes.getValue(node.id)
                    val top = cursorY + (rowH - h) / 2f
                    positionedById[node.id] = PositionedNode(
                        node = node,
                        rect = MermaidRect(cursorX, top, cursorX + w, top + h),
                    )
                    cursorX += w + SIBLING_GAP
                }
                cursorY += rowH + layerGap
            }
        }

        val positionedEdges = edges.mapNotNull { edge ->
            val from = positionedById[edge.fromId]?.rect ?: return@mapNotNull null
            val to = positionedById[edge.toId]?.rect ?: return@mapNotNull null
            routeEdge(edge, from, to, diagram.direction)
        }

        return MermaidLayout.GraphLayout(
            width = max(totalWidth, 160f),
            height = max(totalHeight, 96f),
            direction = diagram.direction,
            nodes = positionedById.values.toList(),
            edges = positionedEdges,
        )
    }

    /**
     * Computes deterministic layer ranks in bounded O(V + E) time:
     * 1. Kahn's topological sort relaxes every acyclic edge once.
     * 2. Any remaining cyclic components are swept by bounded BFS so each node is settled at most
     *    once and total edge relaxations never exceed [MAX_MERMAID_LAYOUT_RELAXATIONS].
     */
    private fun computeRanks(
        nodes: List<MermaidNode>,
        edges: List<MermaidEdge>,
        stats: MermaidLayoutStats?,
    ): Map<String, Int> {
        val rank = LinkedHashMap<String, Int>(nodes.size)
        val inDegree = LinkedHashMap<String, Int>(nodes.size)
        val outgoing = LinkedHashMap<String, MutableList<String>>(nodes.size)
        for (node in nodes) {
            rank[node.id] = 0
            inDegree[node.id] = 0
            outgoing[node.id] = mutableListOf()
        }
        for (edge in edges) {
            if (edge.fromId == edge.toId) continue
            if (edge.fromId in outgoing && edge.toId in inDegree) {
                outgoing.getValue(edge.fromId).add(edge.toId)
                inDegree[edge.toId] = inDegree.getValue(edge.toId) + 1
            }
        }

        val maxRankAllowed = min(max(0, nodes.size - 1), MAX_MERMAID_LAYOUT_LAYERS - 1)
        val settled = HashSet<String>(nodes.size)
        val queue = ArrayDeque<String>()
        for ((id, deg) in inDegree) {
            if (deg == 0) queue.addLast(id)
        }

        var relaxations = 0
        while (queue.isNotEmpty() && relaxations < MAX_MERMAID_LAYOUT_RELAXATIONS) {
            val current = queue.removeFirst()
            if (!settled.add(current)) continue
            val curRank = rank.getValue(current)
            for (next in outgoing[current].orEmpty()) {
                if (relaxations >= MAX_MERMAID_LAYOUT_RELAXATIONS) break
                relaxations++
                val candidate = min(curRank + 1, maxRankAllowed)
                if (candidate > rank.getValue(next)) {
                    rank[next] = candidate
                }
                val nextDeg = inDegree.getValue(next) - 1
                inDegree[next] = nextDeg
                if (nextDeg == 0) queue.addLast(next)
            }
        }

        while (settled.size < nodes.size && relaxations < MAX_MERMAID_LAYOUT_RELAXATIONS) {
            var seed: String? = null
            var bestRank = -1
            for (node in nodes) {
                if (node.id !in settled) {
                    val nodeRank = rank.getValue(node.id)
                    if (nodeRank > bestRank) {
                        bestRank = nodeRank
                        seed = node.id
                    }
                }
            }
            if (seed == null) break
            settled.add(seed)
            queue.addLast(seed)
            while (queue.isNotEmpty() && relaxations < MAX_MERMAID_LAYOUT_RELAXATIONS) {
                val current = queue.removeFirst()
                val curRank = rank.getValue(current)
                for (next in outgoing[current].orEmpty()) {
                    if (relaxations >= MAX_MERMAID_LAYOUT_RELAXATIONS) break
                    relaxations++
                    if (settled.add(next)) {
                        val candidate = min(curRank + 1, maxRankAllowed)
                        if (candidate > rank.getValue(next)) {
                            rank[next] = candidate
                        }
                        queue.addLast(next)
                    }
                }
            }
        }

        stats?.relaxations = relaxations
        return rank
    }

    /**
     * Bounded barycenter sibling ordering across adjacent layers, capped at
     * [MAX_MERMAID_LAYOUT_CROSSING_PASSES] passes so crossing reduction always finishes in
     * bounded time.
     */
    private fun reduceLayerCrossings(
        layers: List<List<MermaidNode>>,
        edges: List<MermaidEdge>,
        stats: MermaidLayoutStats?,
    ): List<List<MermaidNode>> {
        if (layers.size < 2 || edges.isEmpty()) {
            stats?.crossingPasses = 0
            return layers
        }

        val neighbors = HashMap<String, MutableList<String>>(edges.size)
        for (edge in edges) {
            if (edge.fromId == edge.toId) continue
            neighbors.getOrPut(edge.fromId) { mutableListOf() }.add(edge.toId)
            neighbors.getOrPut(edge.toId) { mutableListOf() }.add(edge.fromId)
        }

        val mutableLayers = layers.map { it.toMutableList() }
        var passesRun = 0
        for (pass in 0 until MAX_MERMAID_LAYOUT_CROSSING_PASSES) {
            passesRun++
            var changed = false
            val forward = pass % 2 == 0
            val range = if (forward) 1 until mutableLayers.size else (mutableLayers.size - 2) downTo 0
            for (layerIdx in range) {
                val layer = mutableLayers[layerIdx]
                if (layer.size < 2) continue
                val refLayer = mutableLayers[if (forward) layerIdx - 1 else layerIdx + 1]
                val refPos = HashMap<String, Int>(refLayer.size)
                for (i in refLayer.indices) refPos[refLayer[i].id] = i

                val keyed = layer.mapIndexed { originalIndex, node ->
                    var sum = 0f
                    var count = 0
                    for (neighborId in neighbors[node.id].orEmpty()) {
                        val pos = refPos[neighborId]
                        if (pos != null) {
                            sum += pos
                            count++
                        }
                    }
                    val barycenter = if (count > 0) sum / count else originalIndex.toFloat()
                    Triple(node, barycenter, originalIndex)
                }
                val sorted = keyed.sortedWith(compareBy<Triple<MermaidNode, Float, Int>> { it.second }.thenBy { it.third })
                for (i in layer.indices) {
                    val nextNode = sorted[i].first
                    if (layer[i].id != nextNode.id) {
                        layer[i] = nextNode
                        changed = true
                    }
                }
            }
            if (!changed) break
        }

        stats?.crossingPasses = passesRun
        return mutableLayers
    }

    private fun estimateTextWidth(text: String, narrowCharWidth: Float = CHAR_WIDTH_ESTIMATE): Float {
        var total = 0f
        for (ch in text) {
            total += if (ch.code >= 0x1100) narrowCharWidth * 1.75f else narrowCharWidth
        }
        return total
    }

    private fun measureNode(node: MermaidNode): Pair<Float, Float> {
        val textW = estimateTextWidth(node.label)
        return when (node.shape) {
            MermaidNodeShape.DIAMOND -> {
                val w = (textW + 64f).coerceIn(112f, NODE_MAX_W + 28f)
                w to DIAMOND_H
            }
            MermaidNodeShape.CIRCLE -> {
                val size = (textW + 28f).coerceIn(CIRCLE_MIN_SIZE, 108f)
                size to size
            }
            else -> {
                val w = (textW + 32f).coerceIn(NODE_MIN_W, NODE_MAX_W)
                w to NODE_H
            }
        }
    }

    private fun routeEdge(
        edge: MermaidEdge,
        from: MermaidRect,
        to: MermaidRect,
        direction: MermaidFlowDirection,
    ): PositionedEdge {
        if (edge.fromId == edge.toId) {
            val start = MermaidPoint(from.right, from.centerY - 8f)
            val end = MermaidPoint(from.right, from.centerY + 8f)
            val control = MermaidPoint(from.right + 44f, from.centerY)
            return PositionedEdge(
                edge = edge,
                start = start,
                control = control,
                end = end,
                labelCenter = edge.label?.let { MermaidPoint(from.right + 36f, from.centerY) },
            )
        }

        val isHorizontal = direction.isHorizontal
        val forward = when (direction) {
            MermaidFlowDirection.LEFT_RIGHT -> to.centerX >= from.centerX
            MermaidFlowDirection.RIGHT_LEFT -> to.centerX <= from.centerX
            MermaidFlowDirection.TOP_DOWN -> to.centerY >= from.centerY
            MermaidFlowDirection.BOTTOM_TOP -> to.centerY <= from.centerY
        }

        val start: MermaidPoint
        val end: MermaidPoint
        if (isHorizontal) {
            if (to.centerX >= from.centerX) {
                start = MermaidPoint(from.right, from.centerY)
                end = MermaidPoint(to.left, to.centerY)
            } else {
                start = MermaidPoint(from.left, from.centerY)
                end = MermaidPoint(to.right, to.centerY)
            }
        } else {
            if (to.centerY >= from.centerY) {
                start = MermaidPoint(from.centerX, from.bottom)
                end = MermaidPoint(to.centerX, to.top)
            } else {
                start = MermaidPoint(from.centerX, from.top)
                end = MermaidPoint(to.centerX, to.bottom)
            }
        }

        val midX = (start.x + end.x) / 2f
        val midY = (start.y + end.y) / 2f
        val bend = if (!forward) 28f else 0f
        val control = if (isHorizontal) {
            MermaidPoint(midX, midY - bend)
        } else {
            MermaidPoint(midX + bend, midY)
        }
        val labelPt = edge.label?.let {
            MermaidPoint(
                x = 0.25f * start.x + 0.5f * control.x + 0.25f * end.x,
                y = 0.25f * start.y + 0.5f * control.y + 0.25f * end.y,
            )
        }

        return PositionedEdge(
            edge = edge,
            start = start,
            control = control,
            end = end,
            labelCenter = labelPt,
        )
    }

    private fun layoutSequence(diagram: ParsedMermaidDiagram): MermaidLayout.SequenceLayout {
        val participants = diagram.participants.take(MAX_MERMAID_NODES).ifEmpty { listOf("Actor") }
        val messages = diagram.sequenceMessages.take(MAX_MERMAID_EDGES)
        val boxW = participants.maxOf { (it.length * CHAR_WIDTH_ESTIMATE + 28f).coerceIn(88f, 150f) }
        val boxH = 38f
        val colGap = 36f
        val rowStep = 44f
        val topY = CANVAS_PAD
        val messagesStartY = topY + boxH + 30f
        val bottomBoxY = messagesStartY + max(1, messages.size) * rowStep + 14f

        val positionedParticipants = participants.mapIndexed { idx, name ->
            val left = CANVAS_PAD + idx * (boxW + colGap)
            val topRect = MermaidRect(left, topY, left + boxW, topY + boxH)
            val bottomRect = MermaidRect(left, bottomBoxY, left + boxW, bottomBoxY + boxH)
            PositionedParticipant(
                name = name,
                topRect = topRect,
                bottomRect = bottomRect,
                lifelineX = topRect.centerX,
            )
        }

        val lifelineByName = positionedParticipants.associate { it.name to it.lifelineX }
        val positionedMessages = messages.mapIndexed { idx, msg ->
            val fromX = lifelineByName[msg.sender] ?: positionedParticipants.first().lifelineX
            val toX = lifelineByName[msg.receiver] ?: positionedParticipants.last().lifelineX
            PositionedSequenceMessage(
                message = msg,
                fromX = fromX,
                toX = toX,
                y = messagesStartY + idx * rowStep,
                isSelf = msg.sender == msg.receiver,
            )
        }

        val width = CANVAS_PAD * 2f + participants.size * boxW + max(0, participants.size - 1) * colGap
        val height = bottomBoxY + boxH + CANVAS_PAD
        return MermaidLayout.SequenceLayout(
            width = max(width, 220f),
            height = max(height, 140f),
            participants = positionedParticipants,
            messages = positionedMessages,
        )
    }

    private fun layoutXYChart(diagram: ParsedMermaidDiagram): MermaidLayout.XYChartLayout {
        val xyLabels = diagram.xyLabels.take(MAX_MERMAID_NODES)
        val xySeries = diagram.xySeries.take(MAX_MERMAID_NODES).map { series ->
            if (series.values.size > MAX_MERMAID_NODES) {
                series.copy(values = series.values.take(MAX_MERMAID_NODES))
            } else {
                series
            }
        }
        val pointCount = max(
            xyLabels.size,
            xySeries.maxOfOrNull { it.values.size } ?: 1,
        ).coerceIn(1, MAX_MERMAID_NODES)

        val leftAxisW = 48f
        val rightPad = 24f
        val titleSpace = if (!diagram.title.isNullOrBlank()) 32f else 0f
        val topPad = CANVAS_PAD + titleSpace
        val bottomAxisH = 34f
        val plotW = max(240f, pointCount * 64f)
        val plotH = 160f
        val plotRect = MermaidRect(
            left = CANVAS_PAD + leftAxisW,
            top = topPad,
            right = CANVAS_PAD + leftAxisW + plotW,
            bottom = topPad + plotH,
        )

        val allValues = xySeries.flatMap { it.values }
        val rawMin = min(0.0, allValues.minOrNull() ?: 0.0)
        val rawMax = max(1.0, allValues.maxOrNull() ?: 1.0)
        val span = max(1e-6, rawMax - rawMin)

        fun valueToY(v: Double): Float {
            val norm = ((v - rawMin) / span).toFloat().coerceIn(0f, 1f)
            return plotRect.bottom - norm * plotRect.height
        }

        val tickCount = 4
        val yTicks = (0..tickCount).map { step ->
            val frac = step.toDouble() / tickCount
            val value = rawMin + frac * span
            val label = if (abs(value - value.toLong()) < 1e-6) {
                value.toLong().toString()
            } else {
                String.format(java.util.Locale.US, "%.1f", value)
            }
            PositionedXYTick(label = label, y = valueToY(value))
        }

        val stepX = plotRect.width / pointCount
        val xLabels = (0 until pointCount).map { idx ->
            val label = xyLabels.getOrElse(idx) { "#${idx + 1}" }
            label to (plotRect.left + (idx + 0.5f) * stepX)
        }

        val barSeries = xySeries.withIndex().filter { it.value.kind == MermaidXYSeriesKind.BAR }
        val lineSeries = xySeries.withIndex().filter { it.value.kind == MermaidXYSeriesKind.LINE }
        val zeroY = valueToY(0.0)
        val bars = mutableListOf<PositionedXYBar>()

        if (barSeries.isNotEmpty()) {
            val groupW = stepX * 0.68f
            val singleW = (groupW / barSeries.size).coerceAtLeast(6f)
            for ((slotIdx, indexedSeries) in barSeries.withIndex()) {
                for ((i, value) in indexedSeries.value.values.withIndex()) {
                    val groupLeft = plotRect.left + (i + 0.5f) * stepX - groupW / 2f
                    val barLeft = groupLeft + slotIdx * singleW
                    val barY = valueToY(value)
                    val top = min(zeroY, barY)
                    val bottom = max(zeroY, barY).coerceAtLeast(top + 3f)
                    bars.add(
                        PositionedXYBar(
                            rect = MermaidRect(barLeft + 1.5f, top, barLeft + singleW - 1.5f, bottom),
                            seriesIndex = indexedSeries.index,
                        ),
                    )
                }
            }
        }

        val lines = lineSeries.map { indexedSeries ->
            val pts = indexedSeries.value.values.mapIndexed { i, value ->
                MermaidPoint(
                    x = plotRect.left + (i + 0.5f) * stepX,
                    y = valueToY(value),
                )
            }
            PositionedXYLineSeries(seriesIndex = indexedSeries.index, points = pts)
        }

        return MermaidLayout.XYChartLayout(
            width = plotRect.right + rightPad,
            height = plotRect.bottom + bottomAxisH + CANVAS_PAD,
            title = diagram.title,
            titleY = CANVAS_PAD + 14f,
            plotRect = plotRect,
            yTicks = yTicks,
            xLabels = xLabels,
            bars = bars,
            lines = lines,
        )
    }
}
