package si.goat.mobile.features.richcontent.mermaid

import kotlin.math.abs
import kotlin.math.ceil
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
    private const val NODE_MIN_W = 88f

    /** A longer participant name or alias ends with an ellipsis instead of pushing every lifeline apart. */
    private const val MAX_PARTICIPANT_BOX_WIDTH = 260f
    private const val NODE_H = 42f
    private const val LAYER_GAP = 64f
    private const val SIBLING_GAP = 28f

    fun layout(diagram: ParsedMermaidDiagram): MermaidLayout = layout(diagram, stats = null)

    fun layout(
        diagram: ParsedMermaidDiagram,
        preferPortraitVertical: Boolean,
    ): MermaidLayout {
        val effective = if (preferPortraitVertical) {
            MermaidOrientationPolicy.reflowForPortraitVertical(diagram)
        } else {
            diagram
        }
        return layout(effective, stats = null)
    }

    fun layoutForViewport(
        diagram: ParsedMermaidDiagram,
        viewportWidthDp: Float,
        orientationOverride: MermaidOrientationOverride = MermaidOrientationOverride.AUTO,
    ): MermaidLayout = layout(
        diagram = diagram,
        preferPortraitVertical = MermaidOrientationPolicy.shouldUsePortraitVertical(
            diagram = diagram,
            viewportWidthDp = viewportWidthDp,
            override = orientationOverride,
        ),
    )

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
        if (nodes.isEmpty() && diagram.subgraphs.isEmpty()) {
            stats?.layers = 0
            return MermaidLayout.GraphLayout(
                width = 200f,
                height = 80f,
                direction = diagram.direction,
                nodes = emptyList(),
                edges = emptyList(),
            )
        }

        if (diagram.subgraphs.isNotEmpty()) {
            return MermaidSubgraphLayout.layoutCompoundGraph(diagram, nodes, edges, stats)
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

        val measuredById = nodes.associate { it.id to MermaidTextMeasure.measureNode(it) }
        val isHorizontal = diagram.direction.isHorizontal
        val maxEdgeLabelW = edges.mapNotNull { it.label?.takeIf(String::isNotBlank) }
            .maxOfOrNull { lbl ->
                lbl.split('\n').maxOfOrNull {
                    MermaidTextMeasure.estimateTextWidth(it, MermaidTextMeasure.EDGE_LABEL_FONT_SIZE)
                } ?: 0f
            } ?: 0f
        val layerGap = if (maxEdgeLabelW > 0f) {
            max(LAYER_GAP, maxEdgeLabelW + 32f).coerceAtMost(128f)
        } else {
            LAYER_GAP
        }

        val positionedById = LinkedHashMap<String, PositionedNode>(nodes.size)

        if (isHorizontal) {
            val layerWidths = grouped.map { layer -> layer.maxOf { measuredById.getValue(it.id).width } }
            val layerHeights = grouped.map { layer ->
                layer.sumOf { measuredById.getValue(it.id).height.toDouble() }.toFloat() +
                    SIBLING_GAP * max(0, layer.size - 1)
            }
            val contentH = layerHeights.maxOrNull() ?: NODE_H

            var cursorX = CANVAS_PAD
            for (layerIdx in grouped.indices) {
                val layer = grouped[layerIdx]
                val colW = layerWidths[layerIdx]
                val colH = layerHeights[layerIdx]
                var cursorY = CANVAS_PAD + (contentH - colH) / 2f
                for (node in layer) {
                    val m = measuredById.getValue(node.id)
                    val left = cursorX + (colW - m.width) / 2f
                    positionedById[node.id] = PositionedNode(
                        node = node,
                        rect = MermaidRect(left, cursorY, left + m.width, cursorY + m.height),
                        wrappedLines = m.wrappedLines,
                    )
                    cursorY += m.height + SIBLING_GAP
                }
                cursorX += colW + layerGap
            }
        } else {
            val layerHeights = grouped.map { layer -> layer.maxOf { measuredById.getValue(it.id).height } }
            val layerWidths = grouped.map { layer ->
                layer.sumOf { measuredById.getValue(it.id).width.toDouble() }.toFloat() +
                    SIBLING_GAP * max(0, layer.size - 1)
            }
            val contentW = layerWidths.maxOrNull() ?: NODE_MIN_W

            var cursorY = CANVAS_PAD
            for (layerIdx in grouped.indices) {
                val layer = grouped[layerIdx]
                val rowH = layerHeights[layerIdx]
                val rowW = layerWidths[layerIdx]
                var cursorX = CANVAS_PAD + (contentW - rowW) / 2f
                for (node in layer) {
                    val m = measuredById.getValue(node.id)
                    val top = cursorY + (rowH - m.height) / 2f
                    positionedById[node.id] = PositionedNode(
                        node = node,
                        rect = MermaidRect(cursorX, top, cursorX + m.width, top + m.height),
                        wrappedLines = m.wrappedLines,
                    )
                    cursorX += m.width + SIBLING_GAP
                }
                cursorY += rowH + layerGap
            }
        }

        val pairTotals = HashMap<Pair<String, String>, Int>()
        for (edge in edges) {
            if (edge.fromId == edge.toId) continue
            val key = if (edge.fromId <= edge.toId) edge.fromId to edge.toId else edge.toId to edge.fromId
            pairTotals[key] = (pairTotals[key] ?: 0) + 1
        }
        val pairSeen = HashMap<Pair<String, String>, Int>()

        val positionedEdges = edges.mapNotNull { edge ->
            val from = positionedById[edge.fromId]?.rect ?: return@mapNotNull null
            val to = positionedById[edge.toId]?.rect ?: return@mapNotNull null
            val key = if (edge.fromId <= edge.toId) edge.fromId to edge.toId else edge.toId to edge.fromId
            val totalForPair = pairTotals[key] ?: 1
            val slotIndex = pairSeen[key] ?: 0
            pairSeen[key] = slotIndex + 1
            MermaidSubgraphLayout.routeSmartEdge(
                edge = edge,
                from = from,
                to = to,
                direction = diagram.direction,
                parallelIndex = slotIndex,
                parallelCount = totalForPair,
            )
        }

        return MermaidSubgraphLayout.normalizeBounds(
            direction = diagram.direction,
            nodes = positionedById.values.toList(),
            edges = positionedEdges,
            subgraphs = emptyList(),
        )
    }

    /**
     * Computes deterministic layer ranks in bounded O(V + E) time:
     * 1. Kahn's topological sort relaxes every acyclic edge once.
     * 2. Any remaining cyclic components are swept by bounded BFS so each node is settled at most
     *    once and total edge relaxations never exceed [MAX_MERMAID_LAYOUT_RELAXATIONS].
     */
    internal fun computeRanks(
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
    internal fun reduceLayerCrossings(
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

    private fun layoutSequence(diagram: ParsedMermaidDiagram): MermaidLayout.SequenceLayout {
        val participants = diagram.participants.take(MAX_MERMAID_NODES).ifEmpty { listOf("Actor") }
        val messages = diagram.sequenceMessages.take(MAX_MERMAID_EDGES)
        val blocks = diagram.sequenceBlocks.take(MAX_MERMAID_SUBGRAPHS)
        val notes = diagram.sequenceNotes.take(MAX_MERMAID_EDGES)

        val labels = participants.map { diagram.participantLabels[it] ?: it }
        val boxW = labels.maxOf { label ->
            (MermaidTextMeasure.estimateTextWidth(label, 12.5f) + 28f).coerceIn(92f, MAX_PARTICIPANT_BOX_WIDTH)
        }
        val boxH = 38f

        val participantIdx = participants.withIndex().associate { it.value to it.index }
        var maxLabelPerSpan = 0f
        for (msg in messages) {
            if (msg.sender == msg.receiver) continue
            val fromIdx = participantIdx[msg.sender] ?: 0
            val toIdx = participantIdx[msg.receiver] ?: 0
            val span = max(1, abs(toIdx - fromIdx)).toFloat()
            val maxLineW = msg.label.split('\n').maxOfOrNull {
                MermaidTextMeasure.estimateTextWidth(it, 12f)
            } ?: 0f
            maxLabelPerSpan = max(maxLabelPerSpan, (maxLineW + 32f) / span)
        }
        val colGap = max(40f, maxLabelPerSpan - boxW + 24f)

        val maxBlockDepth = blocks.maxOfOrNull { it.depth } ?: 0
        val blockInsetStep = 10f
        val leftMargin = CANVAS_PAD + (if (blocks.isNotEmpty()) (maxBlockDepth + 1) * blockInsetStep + 10f else 0f)
        val topY = CANVAS_PAD
        val lifelineByName = LinkedHashMap<String, Float>(participants.size)
        val topRects = participants.mapIndexed { idx, name ->
            val left = leftMargin + idx * (boxW + colGap)
            val rect = MermaidRect(left, topY, left + boxW, topY + boxH)
            lifelineByName[name] = rect.centerX
            rect
        }
        val firstLeft = topRects.first().left
        val lastRight = topRects.last().right

        val positionedMessages = ArrayList<PositionedSequenceMessage>(messages.size)
        val positionedNotes = ArrayList<PositionedSequenceNote>(notes.size)
        val selfMessageExtents = mutableListOf<Triple<Float, Float, Float>>() // (topY, bottomY, rightX)
        val blockById = blocks.associateBy { it.id }
        val blockTopY = HashMap<String, Float>()
        val blockBottomY = HashMap<String, Float>()
        val blockDividerYs = HashMap<String, MutableList<PositionedSequenceBlockDivider>>()
        val openBlockIds = LinkedHashSet<String>()

        var cursorY = topY + boxH + 24f
        var extraLeft = 0f
        var extraRight = 0f

        fun placeNote(note: MermaidSequenceNote) {
            val targetXs = note.participants.mapNotNull { lifelineByName[it] }
            val minX = targetXs.minOrNull() ?: topRects.first().centerX
            val maxX = targetXs.maxOrNull() ?: topRects.last().centerX
            val wrapMaxW = max(140f, (maxX - minX) + boxW * 0.8f).coerceAtMost(240f)
            val lines = MermaidTextMeasure.wrapLabel(note.text, 12f, wrapMaxW)
            val textW = lines.maxOfOrNull { MermaidTextMeasure.estimateTextWidth(it, 12f) } ?: 64f
            val noteW = max(textW + 20f, if (targetXs.size > 1) (maxX - minX) + 40f else 88f)
            val noteH = max(28f, lines.size * 16f + 12f)

            val noteLeft = when (note.placement) {
                "left of" -> minX - noteW - 14f
                "right of" -> maxX + 14f
                else -> (minX + maxX) / 2f - noteW / 2f
            }
            val rect = MermaidRect(noteLeft, cursorY, noteLeft + noteW, cursorY + noteH)
            if (rect.left < CANVAS_PAD) extraLeft = max(extraLeft, CANVAS_PAD - rect.left)
            extraRight = max(extraRight, rect.right)
            positionedNotes.add(PositionedSequenceNote(note = note, rect = rect, wrappedLines = lines))
            cursorY += noteH + 14f
        }

        fun placeMessage(msg: MermaidSequenceMessage) {
            val fromX = lifelineByName[msg.sender] ?: topRects.first().centerX
            val toX = lifelineByName[msg.receiver] ?: topRects.last().centerX
            val isSelf = msg.sender == msg.receiver
            val msgLines = msg.label.split('\n')
            val labelTopOffset = max(0, msgLines.size - 1) * 15.5f + 16f
            cursorY += labelTopOffset
            val msgY = cursorY
            if (isSelf) {
                val labelW = msgLines.maxOfOrNull { MermaidTextMeasure.estimateTextWidth(it, 12f) } ?: 40f
                val selfRight = fromX + 44f + labelW
                extraRight = max(extraRight, selfRight)
                selfMessageExtents.add(Triple(msgY - labelTopOffset, msgY + 18f, selfRight))
            }
            positionedMessages.add(
                PositionedSequenceMessage(
                    message = msg,
                    fromX = fromX,
                    toX = toX,
                    y = msgY,
                    isSelf = isSelf,
                ),
            )
            cursorY += if (isSelf) 38f else 28f
        }

        val timelineEvents = diagram.sequenceEvents.ifEmpty {
            buildList {
                for (i in messages.indices) add(MermaidSequenceEvent.Message(i))
                for (i in notes.indices) add(MermaidSequenceEvent.Note(i))
            }
        }

        for (event in timelineEvents) {
            when (event) {
                is MermaidSequenceEvent.BlockOpen -> {
                    if (event.blockId in blockById) {
                        blockTopY[event.blockId] = cursorY
                        openBlockIds.add(event.blockId)
                        cursorY += 28f
                    }
                }
                is MermaidSequenceEvent.BlockDivider -> {
                    val block = blockById[event.blockId]
                    val div = block?.dividers?.getOrNull(event.dividerIndex)
                    if (block != null && div != null) {
                        blockDividerYs.getOrPut(block.id) { mutableListOf() }.add(
                            PositionedSequenceBlockDivider(div.kind, div.label, cursorY),
                        )
                        cursorY += 24f
                    }
                }
                is MermaidSequenceEvent.BlockClose -> {
                    if (event.blockId in openBlockIds) {
                        blockBottomY[event.blockId] = cursorY
                        openBlockIds.remove(event.blockId)
                        cursorY += 12f
                    }
                }
                is MermaidSequenceEvent.Note -> {
                    notes.getOrNull(event.noteIndex)?.let { placeNote(it) }
                }
                is MermaidSequenceEvent.Message -> {
                    messages.getOrNull(event.messageIndex)?.let { placeMessage(it) }
                }
            }
        }

        // Close any still-open block defensively.
        for (block in blocks.sortedByDescending { it.depth }) {
            if (block.id in openBlockIds) {
                blockBottomY[block.id] = cursorY
                openBlockIds.remove(block.id)
                cursorY += 10f
            }
        }

        val bottomBoxY = max(cursorY + 10f, topY + boxH + 64f)
        val positionedBlocks = blocks.mapNotNull { block ->
            val top = blockTopY[block.id] ?: return@mapNotNull null
            val bottom = max(blockBottomY[block.id] ?: (top + 32f), top + 28f)
            val pad = (maxBlockDepth - block.depth + 1) * blockInsetStep
            val depthMargin = 8f + (maxBlockDepth - block.depth) * 4f
            var blockLeft = firstLeft - pad
            var blockRight = lastRight + pad
            for (pn in positionedNotes) {
                val verticallyInside = pn.rect.top >= top && pn.rect.bottom <= bottom
                if (pn.note.blockId == block.id || verticallyInside) {
                    blockLeft = min(blockLeft, pn.rect.left - depthMargin)
                    blockRight = max(blockRight, pn.rect.right + depthMargin)
                }
            }
            for ((msgTop, msgBottom, msgRight) in selfMessageExtents) {
                if (msgTop >= top && msgBottom <= bottom) {
                    blockRight = max(blockRight, msgRight + depthMargin)
                }
            }
            val rect = MermaidRect(
                left = blockLeft,
                top = top,
                right = blockRight,
                bottom = bottom,
            )
            if (rect.left < CANVAS_PAD) extraLeft = max(extraLeft, CANVAS_PAD - rect.left)
            extraRight = max(extraRight, rect.right)
            PositionedSequenceBlock(
                block = block,
                rect = rect,
                dividers = blockDividerYs[block.id].orEmpty(),
            )
        }.sortedBy { it.block.depth }

        val shiftX = extraLeft
        val positionedParticipants = participants.mapIndexed { idx, name ->
            val baseTop = topRects[idx].offsetBy(shiftX, 0f)
            val bottomRect = MermaidRect(baseTop.left, bottomBoxY, baseTop.right, bottomBoxY + boxH)
            PositionedParticipant(
                name = name,
                label = labels[idx],
                topRect = baseTop,
                bottomRect = bottomRect,
                lifelineX = baseTop.centerX,
            )
        }
        val finalMessages = if (shiftX > 0f) {
            positionedMessages.map { it.copy(fromX = it.fromX + shiftX, toX = it.toX + shiftX) }
        } else {
            positionedMessages
        }
        val finalBlocks = if (shiftX > 0f) {
            positionedBlocks.map { it.copy(rect = it.rect.offsetBy(shiftX, 0f)) }
        } else {
            positionedBlocks
        }
        val finalNotes = if (shiftX > 0f) {
            positionedNotes.map { it.copy(rect = it.rect.offsetBy(shiftX, 0f)) }
        } else {
            positionedNotes
        }

        val rightmost = max(lastRight + shiftX, extraRight + shiftX)
        val width = ceil(max(rightmost + CANVAS_PAD, 240f))
        val height = ceil(max(bottomBoxY + boxH + CANVAS_PAD, 148f))
        return MermaidLayout.SequenceLayout(
            width = width,
            height = height,
            participants = positionedParticipants,
            messages = finalMessages,
            blocks = finalBlocks,
            notes = finalNotes,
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
