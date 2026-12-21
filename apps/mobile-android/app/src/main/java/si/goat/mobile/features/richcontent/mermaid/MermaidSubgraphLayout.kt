package si.goat.mobile.features.richcontent.mermaid

import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/**
 * Compound hierarchical Sugiyama layout engine for flowcharts containing `subgraph ... end`
 * blocks (including nested subgraphs and per-subgraph `direction` overrides).
 *
 * Every container (root or subgraph) lays out its direct children (member nodes + recursively
 * laid-out child subgraphs) into disjoint layers and sibling lanes, mathematically guaranteeing
 * zero overlapping sibling subgraph boxes, zero overlapping nodes, and strict parent containment.
 */
internal object MermaidSubgraphLayout {
    private const val CANVAS_PAD = 24f
    private const val NODE_SIBLING_GAP = 28f
    private const val SUBGRAPH_SIBLING_GAP = 34f
    private const val INNER_LAYER_GAP = 54f
    private const val ROOT_LAYER_GAP = 64f
    private const val SUBGRAPH_PAD_X = 20f
    private const val SUBGRAPH_PAD_BOTTOM = 18f
    private const val SUBGRAPH_HEADER_GAP = 10f
    private const val SUBGRAPH_TITLE_INSET_X = 14f
    private const val SUBGRAPH_TITLE_INSET_Y = 10f

    private sealed class LayoutItem {
        abstract val id: String
        abstract val width: Float
        abstract val height: Float
        abstract val orderKey: Int

        class NodeItem(
            val node: MermaidNode,
            val measured: MermaidTextMeasure.MeasuredNode,
            override val orderKey: Int,
        ) : LayoutItem() {
            override val id: String get() = "n:${node.id}"
            override val width: Float get() = measured.width
            override val height: Float get() = measured.height
        }

        class SubgraphItem(
            val subgraph: MermaidSubgraph,
            val block: LaidOutContainer,
            override val orderKey: Int,
        ) : LayoutItem() {
            override val id: String get() = "sg:${subgraph.id}"
            override val width: Float get() = block.width
            override val height: Float get() = block.height
        }
    }

    private class LaidOutContainer(
        val width: Float,
        val height: Float,
        val nodes: List<PositionedNode>,
        val subgraphs: List<PositionedSubgraph>,
    )

    fun layoutCompoundGraph(
        diagram: ParsedMermaidDiagram,
        nodes: List<MermaidNode>,
        edges: List<MermaidEdge>,
        stats: MermaidLayoutStats?,
    ): MermaidLayout.GraphLayout {
        val rawSubgraphs = diagram.subgraphs.take(MAX_MERMAID_SUBGRAPHS)
        val subgraphById = LinkedHashMap<String, MermaidSubgraph>(rawSubgraphs.size)
        for (sg in rawSubgraphs) {
            if (sg.id !in subgraphById) subgraphById[sg.id] = sg
        }

        // Sanitize parent pointers to guarantee a cycle-free forest and bounded depths.
        val parentOf = LinkedHashMap<String, String?>(subgraphById.size)
        val depthOf = LinkedHashMap<String, Int>(subgraphById.size)
        for (sg in subgraphById.values) {
            var cur = sg.parentId
            val visited = HashSet<String>()
            visited.add(sg.id)
            var depth = 0
            while (cur != null && cur in subgraphById && visited.add(cur) && depth < MAX_MERMAID_SUBGRAPH_DEPTH) {
                depth++
                cur = subgraphById.getValue(cur).parentId
            }
            val validParent = sg.parentId?.takeIf { it in subgraphById && it != sg.id && cur == null }
            parentOf[sg.id] = validParent
            depthOf[sg.id] = if (validParent == null) 0 else depth
        }

        val childSubgraphsByParent = LinkedHashMap<String?, MutableList<MermaidSubgraph>>()
        for (sg in subgraphById.values) {
            childSubgraphsByParent.getOrPut(parentOf[sg.id]) { mutableListOf() }.add(sg)
        }

        val nodeById = nodes.associateBy { it.id }
        val nodeOrderIndex = nodes.withIndex().associate { it.value.id to it.index }
        val sgOrderIndex = rawSubgraphs.withIndex().associate { it.value.id to it.index }

        val nodeOwner = LinkedHashMap<String, String>(nodes.size)
        for (sg in subgraphById.values) {
            for (memberId in sg.nodeIds) {
                if (memberId in nodeById && memberId !in nodeOwner) {
                    nodeOwner[memberId] = sg.id
                }
            }
        }

        val directNodesByParent = LinkedHashMap<String?, MutableList<MermaidNode>>()
        for (node in nodes) {
            val owner = nodeOwner[node.id]
            directNodesByParent.getOrPut(owner) { mutableListOf() }.add(node)
        }

        var totalRelaxations = 0
        var maxLayers = 0
        var maxCrossingPasses = 0
        val effectiveDirectionOf = HashMap<String, MermaidFlowDirection>(subgraphById.size)

        fun ancestorChain(entityId: String): List<String> {
            val chain = mutableListOf<String>()
            var curSg = if (entityId in subgraphById) entityId else nodeOwner[entityId]
            var guard = 0
            while (curSg != null && guard++ <= MAX_MERMAID_SUBGRAPH_DEPTH) {
                chain.add(curSg)
                curSg = parentOf[curSg]
            }
            return chain
        }

        fun layoutContainer(
            containerId: String?,
            effectiveDirection: MermaidFlowDirection,
        ): LaidOutContainer {
            if (containerId != null) {
                effectiveDirectionOf[containerId] = effectiveDirection
            }
            val directSubgraphs = childSubgraphsByParent[containerId].orEmpty()
            val directNodes = directNodesByParent[containerId].orEmpty()

            val items = mutableListOf<LayoutItem>()
            for (childSg in directSubgraphs) {
                val childDir = childSg.direction ?: effectiveDirection
                val laidOut = layoutContainer(childSg.id, childDir)
                val order = sgOrderIndex[childSg.id] ?: items.size
                items.add(LayoutItem.SubgraphItem(childSg, laidOut, order))
            }
            for (node in directNodes) {
                val measured = MermaidTextMeasure.measureNode(node)
                val order = (nodeOrderIndex[node.id] ?: items.size) + rawSubgraphs.size
                items.add(LayoutItem.NodeItem(node, measured, order))
            }
            items.sortBy { it.orderKey }

            val itemById = items.associateBy { it.id }
            val entityToDirectItemId = HashMap<String, String>()
            for (item in items) {
                when (item) {
                    is LayoutItem.NodeItem -> entityToDirectItemId[item.node.id] = item.id
                    is LayoutItem.SubgraphItem -> {
                        entityToDirectItemId[item.subgraph.id] = item.id
                        for (pn in item.block.nodes) entityToDirectItemId[pn.node.id] = item.id
                        for (ps in item.block.subgraphs) entityToDirectItemId[ps.subgraph.id] = item.id
                    }
                }
            }

            // Project edges onto direct child items of this container.
            val projectedEdges = mutableListOf<MermaidEdge>()
            val seenPairs = HashSet<Pair<String, String>>()
            var maxProjectedLabelW = 0f
            for (edge in edges) {
                val u = entityToDirectItemId[edge.fromId] ?: continue
                val v = entityToDirectItemId[edge.toId] ?: continue
                if (u == v) continue
                val lbl = edge.label?.takeIf(String::isNotBlank)
                if (lbl != null) {
                    val w = lbl.split('\n').maxOfOrNull {
                        MermaidTextMeasure.estimateTextWidth(it, MermaidTextMeasure.EDGE_LABEL_FONT_SIZE)
                    } ?: 0f
                    maxProjectedLabelW = max(maxProjectedLabelW, w)
                }
                if (seenPairs.add(u to v)) {
                    projectedEdges.add(
                        MermaidEdge(
                            id = "proj-${projectedEdges.size}",
                            fromId = u,
                            toId = v,
                            label = edge.label,
                            isDashed = edge.isDashed,
                        ),
                    )
                }
            }

            val positionedNodes = mutableListOf<PositionedNode>()
            val positionedSubgraphs = mutableListOf<PositionedSubgraph>()
            var contentW = 0f
            var contentH = 0f

            if (items.isNotEmpty()) {
                val pseudoNodes = items.map { MermaidNode(id = it.id, label = it.id) }
                val localStats = MermaidLayoutStats()
                val ranks = MermaidLayoutEngine.computeRanks(pseudoNodes, projectedEdges, localStats)
                totalRelaxations = min(MAX_MERMAID_LAYOUT_RELAXATIONS, totalRelaxations + localStats.relaxations)

                val maxRank = (ranks.values.maxOrNull() ?: 0).coerceAtMost(MAX_MERMAID_LAYOUT_LAYERS - 1)
                val byRank = pseudoNodes.groupBy { (ranks[it.id] ?: 0).coerceIn(0, maxRank) }
                val rankOrder = if (
                    effectiveDirection == MermaidFlowDirection.BOTTOM_TOP ||
                    effectiveDirection == MermaidFlowDirection.RIGHT_LEFT
                ) {
                    (maxRank downTo 0).toList()
                } else {
                    (0..maxRank).toList()
                }
                val rawLayers = rankOrder.mapNotNull { r -> byRank[r]?.takeIf { it.isNotEmpty() } }
                val orderedLayers = MermaidLayoutEngine.reduceLayerCrossings(rawLayers, projectedEdges, localStats)
                maxLayers = max(maxLayers, orderedLayers.size)
                maxCrossingPasses = max(maxCrossingPasses, localStats.crossingPasses)

                val hasChildSubgraphs = items.any { it is LayoutItem.SubgraphItem }
                val siblingGap = if (hasChildSubgraphs) SUBGRAPH_SIBLING_GAP else NODE_SIBLING_GAP
                val baseLayerGap = if (containerId == null) ROOT_LAYER_GAP else INNER_LAYER_GAP
                val layerGap = if (maxProjectedLabelW > 0f) {
                    max(baseLayerGap, maxProjectedLabelW + 32f).coerceAtMost(128f)
                } else {
                    baseLayerGap
                }

                if (effectiveDirection.isHorizontal) {
                    val layerWidths = orderedLayers.map { layer -> layer.maxOf { itemById.getValue(it.id).width } }
                    val layerHeights = orderedLayers.map { layer ->
                        layer.sumOf { itemById.getValue(it.id).height.toDouble() }.toFloat() +
                            siblingGap * max(0, layer.size - 1)
                    }
                    contentW = layerWidths.sum() + layerGap * max(0, orderedLayers.size - 1)
                    contentH = layerHeights.maxOrNull() ?: 0f

                    var cursorX = 0f
                    for (layerIdx in orderedLayers.indices) {
                        val layer = orderedLayers[layerIdx]
                        val colW = layerWidths[layerIdx]
                        val colH = layerHeights[layerIdx]
                        var cursorY = (contentH - colH) / 2f
                        for (pseudo in layer) {
                            val item = itemById.getValue(pseudo.id)
                            val left = cursorX + (colW - item.width) / 2f
                            placeItem(item, left, cursorY, positionedNodes, positionedSubgraphs)
                            cursorY += item.height + siblingGap
                        }
                        cursorX += colW + layerGap
                    }
                } else {
                    val layerHeights = orderedLayers.map { layer -> layer.maxOf { itemById.getValue(it.id).height } }
                    val layerWidths = orderedLayers.map { layer ->
                        layer.sumOf { itemById.getValue(it.id).width.toDouble() }.toFloat() +
                            siblingGap * max(0, layer.size - 1)
                    }
                    contentW = layerWidths.maxOrNull() ?: 0f
                    contentH = layerHeights.sum() + layerGap * max(0, orderedLayers.size - 1)

                    var cursorY = 0f
                    for (layerIdx in orderedLayers.indices) {
                        val layer = orderedLayers[layerIdx]
                        val rowH = layerHeights[layerIdx]
                        val rowW = layerWidths[layerIdx]
                        var cursorX = (contentW - rowW) / 2f
                        for (pseudo in layer) {
                            val item = itemById.getValue(pseudo.id)
                            val top = cursorY + (rowH - item.height) / 2f
                            placeItem(item, cursorX, top, positionedNodes, positionedSubgraphs)
                            cursorX += item.width + siblingGap
                        }
                        cursorY += rowH + layerGap
                    }
                }
            }

            if (containerId == null) {
                return LaidOutContainer(
                    width = contentW,
                    height = contentH,
                    nodes = positionedNodes,
                    subgraphs = positionedSubgraphs,
                )
            }

            val sg = subgraphById.getValue(containerId)
            val maxTitleWrapW = max(contentW, 240f)
            val titleLines = if (sg.title.isBlank()) {
                emptyList()
            } else {
                MermaidTextMeasure.wrapLabel(
                    sg.title,
                    MermaidTextMeasure.SUBGRAPH_TITLE_FONT_SIZE,
                    maxTitleWrapW,
                )
            }
            val titleW = titleLines.maxOfOrNull {
                MermaidTextMeasure.estimateTextWidth(it, MermaidTextMeasure.SUBGRAPH_TITLE_FONT_SIZE)
            } ?: 0f
            val headerH = if (titleLines.isEmpty()) {
                14f
            } else {
                SUBGRAPH_TITLE_INSET_Y + titleLines.size * MermaidTextMeasure.SUBGRAPH_TITLE_LINE_HEIGHT + 6f
            }
            val padTop = headerH + SUBGRAPH_HEADER_GAP
            val boxW = ceil(max(contentW + SUBGRAPH_PAD_X * 2f, max(titleW + SUBGRAPH_TITLE_INSET_X * 2f + 8f, 124f)))
            val boxH = ceil(if (items.isEmpty()) padTop + 34f else padTop + contentH + SUBGRAPH_PAD_BOTTOM)
            val innerOffsetX = SUBGRAPH_PAD_X + (boxW - SUBGRAPH_PAD_X * 2f - contentW) / 2f
            val innerOffsetY = padTop

            val shiftedNodes = positionedNodes.map {
                it.copy(rect = it.rect.offsetBy(innerOffsetX, innerOffsetY))
            }
            val shiftedChildSubgraphs = positionedSubgraphs.map {
                it.copy(
                    rect = it.rect.offsetBy(innerOffsetX, innerOffsetY),
                    titlePos = MermaidPoint(it.titlePos.x + innerOffsetX, it.titlePos.y + innerOffsetY),
                )
            }
            val selfSubgraph = PositionedSubgraph(
                subgraph = sg,
                rect = MermaidRect(0f, 0f, boxW, boxH),
                titlePos = MermaidPoint(SUBGRAPH_TITLE_INSET_X, SUBGRAPH_TITLE_INSET_Y),
                titleLines = titleLines,
                depth = depthOf[sg.id] ?: 0,
            )
            return LaidOutContainer(
                width = boxW,
                height = boxH,
                nodes = shiftedNodes,
                subgraphs = listOf(selfSubgraph) + shiftedChildSubgraphs,
            )
        }

        val root = layoutContainer(containerId = null, effectiveDirection = diagram.direction)
        stats?.relaxations = totalRelaxations
        stats?.layers = maxLayers
        stats?.crossingPasses = maxCrossingPasses

        val positionedNodeById = LinkedHashMap<String, PositionedNode>(root.nodes.size)
        for (pn in root.nodes) {
            positionedNodeById[pn.node.id] = pn.copy(rect = pn.rect.offsetBy(CANVAS_PAD, CANVAS_PAD))
        }
        val positionedSubgraphs = root.subgraphs.map { ps ->
            ps.copy(
                rect = ps.rect.offsetBy(CANVAS_PAD, CANVAS_PAD),
                titlePos = MermaidPoint(ps.titlePos.x + CANVAS_PAD, ps.titlePos.y + CANVAS_PAD),
            )
        }
        val positionedSubgraphById = positionedSubgraphs.associateBy { it.subgraph.id }

        // Route all edges against final node / subgraph rects.
        val pairTotals = HashMap<Pair<String, String>, Int>()
        for (edge in edges) {
            if (edge.fromId == edge.toId) continue
            val key = if (edge.fromId <= edge.toId) edge.fromId to edge.toId else edge.toId to edge.fromId
            pairTotals[key] = (pairTotals[key] ?: 0) + 1
        }
        val pairSeen = HashMap<Pair<String, String>, Int>()

        val positionedEdges = edges.mapNotNull { edge ->
            val fromRect = positionedNodeById[edge.fromId]?.rect
                ?: positionedSubgraphById[edge.fromId]?.rect
                ?: return@mapNotNull null
            val toRect = positionedNodeById[edge.toId]?.rect
                ?: positionedSubgraphById[edge.toId]?.rect
                ?: return@mapNotNull null

            val fromChain = ancestorChain(edge.fromId)
            val toChain = ancestorChain(edge.toId)
            val sharedSgId = fromChain.firstOrNull { it in toChain }
            val edgeDirection = sharedSgId?.let { effectiveDirectionOf[it] } ?: diagram.direction

            val key = if (edge.fromId <= edge.toId) edge.fromId to edge.toId else edge.toId to edge.fromId
            val totalForPair = pairTotals[key] ?: 1
            val slotIndex = pairSeen[key] ?: 0
            pairSeen[key] = slotIndex + 1

            routeSmartEdge(
                edge = edge,
                from = fromRect,
                to = toRect,
                direction = edgeDirection,
                parallelIndex = slotIndex,
                parallelCount = totalForPair,
            )
        }

        return normalizeBounds(
            direction = diagram.direction,
            nodes = positionedNodeById.values.toList(),
            edges = positionedEdges,
            subgraphs = positionedSubgraphs.sortedBy { it.depth },
        )
    }

    private fun placeItem(
        item: LayoutItem,
        left: Float,
        top: Float,
        outNodes: MutableList<PositionedNode>,
        outSubgraphs: MutableList<PositionedSubgraph>,
    ) {
        when (item) {
            is LayoutItem.NodeItem -> {
                outNodes.add(
                    PositionedNode(
                        node = item.node,
                        rect = MermaidRect(left, top, left + item.width, top + item.height),
                        wrappedLines = item.measured.wrappedLines,
                    ),
                )
            }
            is LayoutItem.SubgraphItem -> {
                for (pn in item.block.nodes) {
                    outNodes.add(pn.copy(rect = pn.rect.offsetBy(left, top)))
                }
                for (ps in item.block.subgraphs) {
                    outSubgraphs.add(
                        ps.copy(
                            rect = ps.rect.offsetBy(left, top),
                            titlePos = MermaidPoint(ps.titlePos.x + left, ps.titlePos.y + top),
                        ),
                    )
                }
            }
        }
    }

    internal fun routeSmartEdge(
        edge: MermaidEdge,
        from: MermaidRect,
        to: MermaidRect,
        direction: MermaidFlowDirection,
        parallelIndex: Int = 0,
        parallelCount: Int = 1,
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

        val verticalOverlap = to.top < from.bottom && from.top < to.bottom
        val horizontalOverlap = to.left < from.right && from.left < to.right
        val connectHorizontally = when {
            direction.isHorizontal && !horizontalOverlap -> true
            !direction.isHorizontal && !verticalOverlap -> false
            verticalOverlap && !horizontalOverlap -> true
            horizontalOverlap && !verticalOverlap -> false
            else -> direction.isHorizontal
        }

        val start: MermaidPoint
        val end: MermaidPoint
        if (connectHorizontally) {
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

        val forward = when (direction) {
            MermaidFlowDirection.LEFT_RIGHT -> to.centerX >= from.centerX
            MermaidFlowDirection.RIGHT_LEFT -> to.centerX <= from.centerX
            MermaidFlowDirection.TOP_DOWN -> to.centerY >= from.centerY
            MermaidFlowDirection.BOTTOM_TOP -> to.centerY <= from.centerY
        }

        val midX = (start.x + end.x) / 2f
        val midY = (start.y + end.y) / 2f
        val canonicalSign = if (edge.fromId <= edge.toId) 1f else -1f
        val parallelOffset = if (parallelCount > 1) {
            (parallelIndex - (parallelCount - 1) / 2f) * 26f * canonicalSign
        } else {
            0f
        }
        val backBend = if (!forward && parallelCount == 1) 28f else 0f
        val totalBend = backBend + parallelOffset

        val dx = end.x - start.x
        val dy = end.y - start.y
        val len = max(1f, hypot(dx, dy))
        val control = if (abs(totalBend) > 0.1f) {
            val perpX = -dy / len
            val perpY = dx / len
            MermaidPoint(midX + perpX * totalBend, midY + perpY * totalBend)
        } else {
            MermaidPoint(midX, midY)
        }

        val labelPt = edge.label?.takeIf(String::isNotBlank)?.let {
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

    internal fun normalizeBounds(
        direction: MermaidFlowDirection,
        nodes: List<PositionedNode>,
        edges: List<PositionedEdge>,
        subgraphs: List<PositionedSubgraph>,
    ): MermaidLayout.GraphLayout {
        var minX = Float.POSITIVE_INFINITY
        var minY = Float.POSITIVE_INFINITY
        var maxX = Float.NEGATIVE_INFINITY
        var maxY = Float.NEGATIVE_INFINITY

        fun includeRect(r: MermaidRect) {
            minX = min(minX, r.left)
            minY = min(minY, r.top)
            maxX = max(maxX, r.right)
            maxY = max(maxY, r.bottom)
        }

        fun includePoint(p: MermaidPoint, padX: Float = 8f, padY: Float = 8f) {
            minX = min(minX, p.x - padX)
            minY = min(minY, p.y - padY)
            maxX = max(maxX, p.x + padX)
            maxY = max(maxY, p.y + padY)
        }

        for (n in nodes) includeRect(n.rect)
        for (sg in subgraphs) includeRect(sg.rect)
        for (e in edges) {
            includePoint(e.start)
            includePoint(e.control)
            includePoint(e.end)
            val lbl = e.edge.label
            val lc = e.labelCenter
            if (!lbl.isNullOrBlank() && lc != null) {
                val lines = lbl.split('\n')
                val halfW = (lines.maxOfOrNull {
                    MermaidTextMeasure.estimateTextWidth(it, MermaidTextMeasure.EDGE_LABEL_FONT_SIZE)
                } ?: 24f) / 2f + 10f
                val halfH = (lines.size * MermaidTextMeasure.EDGE_LABEL_LINE_HEIGHT) / 2f + 6f
                includePoint(lc, halfW, halfH)
            }
        }

        if (!minX.isFinite() || !minY.isFinite()) {
            return MermaidLayout.GraphLayout(
                width = 200f,
                height = 96f,
                direction = direction,
                nodes = nodes,
                edges = edges,
                subgraphs = subgraphs,
            )
        }

        val shiftX = CANVAS_PAD - minX
        val shiftY = CANVAS_PAD - minY
        val needsShift = abs(shiftX) > 0.5f || abs(shiftY) > 0.5f

        val finalNodes = if (needsShift) {
            nodes.map { it.copy(rect = it.rect.offsetBy(shiftX, shiftY)) }
        } else {
            nodes
        }
        val finalSubgraphs = if (needsShift) {
            subgraphs.map {
                it.copy(
                    rect = it.rect.offsetBy(shiftX, shiftY),
                    titlePos = MermaidPoint(it.titlePos.x + shiftX, it.titlePos.y + shiftY),
                )
            }
        } else {
            subgraphs
        }
        val finalEdges = if (needsShift) {
            edges.map { e ->
                e.copy(
                    start = MermaidPoint(e.start.x + shiftX, e.start.y + shiftY),
                    control = MermaidPoint(e.control.x + shiftX, e.control.y + shiftY),
                    end = MermaidPoint(e.end.x + shiftX, e.end.y + shiftY),
                    labelCenter = e.labelCenter?.let { MermaidPoint(it.x + shiftX, it.y + shiftY) },
                )
            }
        } else {
            edges
        }

        val totalW = ceil(max((maxX - minX) + CANVAS_PAD * 2f, 160f))
        val totalH = ceil(max((maxY - minY) + CANVAS_PAD * 2f, 96f))

        return MermaidLayout.GraphLayout(
            width = totalW,
            height = totalH,
            direction = direction,
            nodes = finalNodes,
            edges = finalEdges,
            subgraphs = finalSubgraphs,
        )
    }
}
