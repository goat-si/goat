package si.goat.mobile.features.richcontent.mermaid

import si.goat.mobile.R

/**
 * Pure-Kotlin offline Mermaid parser ported from iOS
 * `apps/mobile-ios/Sources/Features/RichRenderers/MermaidDiagramView.swift`.
 *
 * Supports flowchart/graph (delegated to [MermaidFlowchartParser]), sequence, state, class, ER,
 * and xychart diagrams. Reports a descriptive [MermaidParseResult.Error] for unknown types,
 * malformed syntax, unsupported block constructs, or sources over [MAX_MERMAID_SOURCE_CHARACTERS].
 */
object MermaidParser {
    private val SEQUENCE_MSG_REGEX =
        Regex("""^([^:\-\s]+)\s*(-->>|->>|-->|->)\s*([^:\-\s]+)\s*:\s*(.+)$""")

    private val STATE_EDGE_REGEX =
        Regex("""^(\[\*\]|[A-Za-z0-9_.-]+)\s*-->\s*(\[\*\]|[A-Za-z0-9_.-]+)(?:\s*:\s*(.+))?$""")

    private val CLASS_REL_REGEX =
        Regex("""^([A-Za-z0-9_]+)\s*(<\|--|\*--|o--|-->|\.\.>|--)\s*([A-Za-z0-9_]+)(?:\s*:\s*(.+))?$""")

    private val ER_REL_REGEX =
        Regex("""^([A-Za-z0-9_-]+)\s+([|o}\]{]+[\-.]+[|o}\]{]+)\s+([A-Za-z0-9_-]+)(?:\s*:\s*(.+))?$""")

    fun parse(rawSource: String): MermaidParseResult = parse(rawSource, counters = null)

    internal fun parse(
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        val trimmed = rawSource.trim()
        if (trimmed.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty)
        }
        if (trimmed.length > MAX_MERMAID_SOURCE_CHARACTERS) {
            return MermaidParseResult.Error(
                R.string.mermaid_error_source_limit,
                listOf(MAX_MERMAID_SOURCE_CHARACTERS),
            )
        }

        val cleanLines = strippedLines(trimmed)
        val rawFirstLine = cleanLines.firstOrNull()
            ?: return MermaidParseResult.Error(R.string.mermaid_error_empty)

        val headerParts = MermaidFlowchartParser.splitTopLevelStatements(rawFirstLine, ';')
            .filter { it.isNotEmpty() }
        val firstLine = headerParts.firstOrNull()
            ?: return MermaidParseResult.Error(R.string.mermaid_error_empty)
        val headerLower = firstLine.lowercase()
        val bodyLines = headerParts.drop(1) + cleanLines.drop(1)

        return when {
            headerLower.startsWith("flowchart") || headerLower.startsWith("graph") -> {
                val direction = parseDirection(firstLine)
                MermaidFlowchartParser.parse(
                    lines = bodyLines,
                    direction = direction,
                    rawSource = rawSource,
                    counters = counters,
                )
            }
            headerLower.startsWith("sequencediagram") -> parseSequence(bodyLines, rawSource, counters)
            headerLower.startsWith("statediagram") -> parseStateDiagram(bodyLines, rawSource, counters)
            headerLower.startsWith("classdiagram") -> parseClassDiagram(bodyLines, rawSource, counters)
            headerLower.startsWith("erdiagram") -> parseERDiagram(bodyLines, rawSource, counters)
            headerLower.startsWith("xychart") -> parseXYChart(bodyLines, rawSource, counters)
            else -> {
                val token = firstLine.split(Regex("\\s+")).firstOrNull().orEmpty()
                MermaidParseResult.Error(R.string.mermaid_error_unsupported_type, listOf(token))
            }
        }
    }

    private fun strippedLines(source: String): List<String> {
        val rawLines = source.replace("\r\n", "\n").replace('\r', '\n').split('\n')
        val result = mutableListOf<String>()
        var inFrontmatter = false
        var sawNonEmpty = false

        for (rawLine in rawLines) {
            val trimmed = rawLine.trim()
            if (trimmed.isEmpty()) continue
            if (!sawNonEmpty && trimmed == "---") {
                inFrontmatter = true
                sawNonEmpty = true
                continue
            }
            if (inFrontmatter) {
                if (trimmed == "---") inFrontmatter = false
                continue
            }
            sawNonEmpty = true
            if (trimmed.startsWith("%%")) continue
            result.add(trimmed)
        }
        return result
    }

    private fun parseDirection(header: String): MermaidFlowDirection {
        val tokens = header.split(Regex("\\s+")).map { it.uppercase() }
        if (tokens.size >= 2) {
            return when (tokens[1]) {
                "LR" -> MermaidFlowDirection.LEFT_RIGHT
                "RL" -> MermaidFlowDirection.RIGHT_LEFT
                "BT" -> MermaidFlowDirection.BOTTOM_TOP
                "TD", "TB" -> MermaidFlowDirection.TOP_DOWN
                else -> MermaidFlowDirection.TOP_DOWN
            }
        }
        return MermaidFlowDirection.TOP_DOWN
    }

    private fun parseSequence(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        val participants = LinkedHashSet<String>()
        val messages = mutableListOf<MermaidSequenceMessage>()

        fun addParticipant(name: String): Boolean {
            val cleaned = name.trim()
            if (cleaned.isEmpty() || cleaned in participants) return true
            if (exceedsNodeBudget(participants.size)) return false
            participants.add(cleaned)
            counters?.let { it.nodesRegistered++ }
            return true
        }

        for (line in lines) {
            val lower = line.lowercase()
            if (
                lower.startsWith("alt ") || lower.startsWith("opt ") ||
                lower.startsWith("loop ") || lower.startsWith("par ") ||
                lower.startsWith("rect ") || lower.startsWith("critical ")
            ) {
                return MermaidParseResult.Error(
                    R.string.mermaid_error_unsupported_sequence_block,
                    listOf(line),
                )
            }
            if (lower.startsWith("participant ") || lower.startsWith("actor ")) {
                val rest = line.split(Regex("\\s+"), limit = 2).getOrNull(1).orEmpty()
                val aliasFirst = rest.split(" as ", ignoreCase = true).firstOrNull().orEmpty()
                if (!addParticipant(aliasFirst.ifEmpty { rest })) {
                    return MermaidParseResult.Error(
                        R.string.mermaid_error_participant_limit,
                        listOf(MAX_MERMAID_NODES),
                    )
                }
                continue
            }
            val match = SEQUENCE_MSG_REGEX.matchEntire(line)
            if (match != null) {
                if (exceedsEdgeBudget(messages.size, leftGroupSize = 1, rightGroupSize = 1)) {
                    return MermaidParseResult.Error(
                        R.string.mermaid_error_message_limit,
                        listOf(MAX_MERMAID_EDGES),
                    )
                }
                val sender = match.groupValues[1].trim()
                val op = match.groupValues[2]
                val receiver = match.groupValues[3].trim()
                val label = match.groupValues[4].trim()
                if (!addParticipant(sender) || !addParticipant(receiver)) {
                    return MermaidParseResult.Error(
                        R.string.mermaid_error_participant_limit,
                        listOf(MAX_MERMAID_NODES),
                    )
                }
                messages.add(
                    MermaidSequenceMessage(
                        id = "seq-${messages.size}",
                        sender = sender,
                        receiver = receiver,
                        label = label,
                        isDashed = op.startsWith("--"),
                    ),
                )
                counters?.let { it.edgesAllocated++ }
            }
        }

        if (participants.isEmpty() && messages.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_sequence)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.SEQUENCE,
                participants = participants.toList(),
                sequenceMessages = messages,
                rawSource = rawSource,
            ),
        )
    }

    private fun parseStateDiagram(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        val nodesById = LinkedHashMap<String, MermaidNode>()
        val edges = mutableListOf<MermaidEdge>()

        fun registerState(raw: String): String? {
            val id = if (raw == "[*]") "Start/End" else raw
            if (id !in nodesById) {
                if (exceedsNodeBudget(nodesById.size)) return null
                nodesById[id] = MermaidNode(
                    id = id,
                    label = id,
                    shape = if (raw == "[*]") MermaidNodeShape.CIRCLE else MermaidNodeShape.ROUNDED,
                )
                counters?.let { it.nodesRegistered++ }
            }
            return id
        }

        for (line in lines) {
            if (line.contains('{')) {
                return MermaidParseResult.Error(R.string.mermaid_error_composite_state)
            }
            val match = STATE_EDGE_REGEX.matchEntire(line) ?: continue
            if (exceedsEdgeBudget(edges.size, leftGroupSize = 1, rightGroupSize = 1)) {
                return MermaidParseResult.Error(R.string.mermaid_error_edge_limit, listOf(MAX_MERMAID_EDGES))
            }
            val fromId = registerState(match.groupValues[1])
                ?: return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
            val toId = registerState(match.groupValues[2])
                ?: return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
            val label = match.groupValues[3].trim().takeIf { it.isNotEmpty() }
            edges.add(
                MermaidEdge(
                    id = "state-${edges.size}",
                    fromId = fromId,
                    toId = toId,
                    label = label,
                ),
            )
            counters?.let { it.edgesAllocated++ }
        }

        val nodes = nodesById.values.toList()
        if (nodes.isEmpty() && edges.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_state)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.STATE,
                nodes = nodes,
                edges = edges,
                rawSource = rawSource,
            ),
        )
    }

    private fun parseClassDiagram(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        val nodesById = LinkedHashMap<String, MermaidNode>()
        val edges = mutableListOf<MermaidEdge>()

        fun registerClass(name: String): Boolean {
            val cleaned = name.trim()
            if (cleaned.isEmpty() || cleaned in nodesById) return true
            if (exceedsNodeBudget(nodesById.size)) return false
            nodesById[cleaned] = MermaidNode(
                id = cleaned,
                label = cleaned,
                shape = MermaidNodeShape.RECTANGLE,
            )
            counters?.let { it.nodesRegistered++ }
            return true
        }

        for (line in lines) {
            val match = CLASS_REL_REGEX.matchEntire(line)
            if (match != null) {
                if (exceedsEdgeBudget(edges.size, leftGroupSize = 1, rightGroupSize = 1)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_edge_limit, listOf(MAX_MERMAID_EDGES))
                }
                val left = match.groupValues[1]
                val op = match.groupValues[2]
                val right = match.groupValues[3]
                val label = match.groupValues[4].trim().takeIf { it.isNotEmpty() }
                if (!registerClass(left) || !registerClass(right)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
                }
                edges.add(
                    MermaidEdge(
                        id = "cls-${edges.size}",
                        fromId = left,
                        toId = right,
                        label = label ?: op,
                        isDashed = op.contains('.'),
                    ),
                )
                counters?.let { it.edgesAllocated++ }
            } else if (line.startsWith("class ")) {
                val name = line.drop(6).split(Regex("""[\s{]""")).firstOrNull().orEmpty()
                if (!registerClass(name)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
                }
            } else if (line.contains(':')) {
                val name = line.substringBefore(':')
                if (!registerClass(name)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
                }
            }
        }

        val nodes = nodesById.values.toList()
        if (nodes.isEmpty() && edges.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_class)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.CLASS_DIAGRAM,
                nodes = nodes,
                edges = edges,
                rawSource = rawSource,
            ),
        )
    }

    private fun parseERDiagram(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        val nodesById = LinkedHashMap<String, MermaidNode>()
        val edges = mutableListOf<MermaidEdge>()

        fun registerEntity(name: String): Boolean {
            val cleaned = name.trim()
            if (cleaned.isEmpty() || cleaned in nodesById) return true
            if (exceedsNodeBudget(nodesById.size)) return false
            nodesById[cleaned] = MermaidNode(
                id = cleaned,
                label = cleaned,
                shape = MermaidNodeShape.RECTANGLE,
            )
            counters?.let { it.nodesRegistered++ }
            return true
        }

        for (line in lines) {
            val match = ER_REL_REGEX.matchEntire(line) ?: continue
            if (exceedsEdgeBudget(edges.size, leftGroupSize = 1, rightGroupSize = 1)) {
                return MermaidParseResult.Error(R.string.mermaid_error_edge_limit, listOf(MAX_MERMAID_EDGES))
            }
            val left = match.groupValues[1]
            val rel = match.groupValues[2]
            val right = match.groupValues[3]
            val label = match.groupValues[4].trim('"', '\'', ' ').takeIf { it.isNotEmpty() }
            if (!registerEntity(left) || !registerEntity(right)) {
                return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
            }
            edges.add(
                MermaidEdge(
                    id = "er-${edges.size}",
                    fromId = left,
                    toId = right,
                    label = label ?: rel,
                    isDashed = rel.contains('.'),
                ),
            )
            counters?.let { it.edgesAllocated++ }
        }

        val nodes = nodesById.values.toList()
        if (nodes.isEmpty() && edges.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_er)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.ER_DIAGRAM,
                nodes = nodes,
                edges = edges,
                rawSource = rawSource,
            ),
        )
    }

    private fun parseXYChart(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        var title: String? = null
        val labels = mutableListOf<String>()
        val series = mutableListOf<MermaidXYSeries>()
        var totalPoints = 0

        for (line in lines) {
            val lower = line.lowercase()
            when {
                lower.startsWith("title ") -> {
                    title = line.drop(6).trim('"', '\'', ' ')
                }
                lower.startsWith("x-axis") -> {
                    extractBracketList(line)?.let { items ->
                        if (items.size > MAX_MERMAID_NODES) {
                            return MermaidParseResult.Error(
                                R.string.mermaid_error_point_limit,
                                listOf(MAX_MERMAID_NODES),
                            )
                        }
                        labels.clear()
                        labels.addAll(items.map { it.trim('"', '\'', ' ') })
                    }
                }
                lower.startsWith("bar") || lower.startsWith("line") -> {
                    val kind = if (lower.startsWith("bar")) MermaidXYSeriesKind.BAR else MermaidXYSeriesKind.LINE
                    val values = extractBracketList(line)
                        ?.mapNotNull { it.trim().toDoubleOrNull() }
                        ?.filter { it.isFinite() }
                        .orEmpty()
                    if (values.isNotEmpty()) {
                        if (exceedsNodeBudget(totalPoints, additionalNodes = values.size)) {
                            return MermaidParseResult.Error(
                                R.string.mermaid_error_point_limit,
                                listOf(MAX_MERMAID_NODES),
                            )
                        }
                        totalPoints += values.size
                        counters?.let { it.nodesRegistered += values.size }
                        series.add(MermaidXYSeries("xy-${series.size}", kind, values))
                    }
                }
            }
        }

        if (series.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_xy)
        }

        val maxCount = series.maxOf { it.values.size }
        if (maxCount > MAX_MERMAID_NODES) {
            return MermaidParseResult.Error(R.string.mermaid_error_point_limit, listOf(MAX_MERMAID_NODES))
        }
        while (labels.size < maxCount) {
            labels.add("#${labels.size + 1}")
        }

        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.XY_CHART,
                title = title,
                xyLabels = labels,
                xySeries = series,
                rawSource = rawSource,
            ),
        )
    }

    private fun extractBracketList(line: String): List<String>? {
        val open = line.indexOf('[')
        if (open == -1) return null
        val close = line.indexOf(']', open + 1)
        if (close <= open) return null
        return line.substring(open + 1, close).split(',').map { it.trim() }
    }
}
