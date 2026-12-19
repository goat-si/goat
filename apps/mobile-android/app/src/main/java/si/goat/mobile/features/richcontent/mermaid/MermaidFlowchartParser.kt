package si.goat.mobile.features.richcontent.mermaid

import si.goat.mobile.R

internal object MermaidFlowchartParser {
    private val SHAPE_PATTERNS: List<Pair<Regex, MermaidNodeShape>> = listOf(
        Regex("""^([A-Za-z0-9_.-]+)\(\[([^\]]+)\]\)$""") to MermaidNodeShape.STADIUM,
        Regex("""^([A-Za-z0-9_.-]+)\(\(([^)]+)\)\)$""") to MermaidNodeShape.CIRCLE,
        Regex("""^([A-Za-z0-9_.-]+)\[([^\]]+)\]$""") to MermaidNodeShape.RECTANGLE,
        Regex("""^([A-Za-z0-9_.-]+)\(([^)]+)\)$""") to MermaidNodeShape.ROUNDED,
        Regex("""^([A-Za-z0-9_.-]+)\{([^}]+)\}$""") to MermaidNodeShape.DIAMOND,
    )

    private data class ScannedArrowOp(
        val isDashed: Boolean,
        val label: String?,
    )

    fun parse(
        lines: List<String>,
        direction: MermaidFlowDirection,
        rawSource: String,
        maxNodes: Int = MAX_MERMAID_NODES,
        maxEdges: Int = MAX_MERMAID_EDGES,
        counters: MermaidParseCounters? = null,
    ): MermaidParseResult {
        val nodesById = LinkedHashMap<String, MermaidNode>()
        val edges = mutableListOf<MermaidEdge>()

        fun register(node: MermaidNode): Boolean {
            val existing = nodesById[node.id]
            if (existing != null) {
                if (existing.label == existing.id && node.label != node.id) {
                    nodesById[node.id] = node
                }
                return true
            }
            if (exceedsNodeBudget(nodesById.size, additionalNodes = 1, maxNodes = maxNodes)) {
                return false
            }
            nodesById[node.id] = node
            counters?.let { it.nodesRegistered++ }
            return true
        }

        for (line in lines) {
            for (rawStatement in splitTopLevelStatements(line, ';')) {
                val trimmed = rawStatement.trim()
                if (trimmed.isEmpty()) continue
                val lower = trimmed.lowercase()
                if (lower.startsWith("subgraph")) {
                    return MermaidParseResult.Error(R.string.mermaid_error_unsupported_subgraph)
                }
                if (
                    lower == "end" ||
                    lower.startsWith("classdef ") ||
                    lower.startsWith("style ") ||
                    lower.startsWith("linkstyle ") ||
                    lower.startsWith("direction ")
                ) {
                    continue
                }

                if (!hasBalancedDelimiters(trimmed)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_unbalanced, listOf(trimmed))
                }

                val (segments, ops) = scanTopLevelArrows(trimmed)
                if (ops.isNotEmpty()) {
                    if (segments.size != ops.size + 1 || segments.any { it.isBlank() }) {
                        return MermaidParseResult.Error(R.string.mermaid_error_incomplete_edge, listOf(trimmed))
                    }
                    for (step in ops.indices) {
                        val lhsGroup = splitTopLevelStatements(segments[step], '&').filter { it.isNotEmpty() }
                        val rhsGroup = splitTopLevelStatements(segments[step + 1], '&').filter { it.isNotEmpty() }
                        if (lhsGroup.isEmpty() || rhsGroup.isEmpty()) {
                            return MermaidParseResult.Error(R.string.mermaid_error_missing_node, listOf(trimmed))
                        }
                        if (exceedsEdgeBudget(edges.size, lhsGroup.size, rhsGroup.size, maxEdges = maxEdges)) {
                            return MermaidParseResult.Error(R.string.mermaid_error_edge_limit, listOf(maxEdges))
                        }

                        val leftNodes = ArrayList<MermaidNode>(lhsGroup.size)
                        for (lhsToken in lhsGroup) {
                            val leftNode = parseNodeToken(lhsToken)
                            if (!register(leftNode)) {
                                return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(maxNodes))
                            }
                            leftNodes.add(leftNode)
                        }

                        val rightNodes = ArrayList<MermaidNode>(rhsGroup.size)
                        for (rhsToken in rhsGroup) {
                            val rightNode = parseNodeToken(rhsToken)
                            if (!register(rightNode)) {
                                return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(maxNodes))
                            }
                            rightNodes.add(rightNode)
                        }

                        val op = ops[step]
                        for (leftNode in leftNodes) {
                            for (rightNode in rightNodes) {
                                edges.add(
                                    MermaidEdge(
                                        id = "edge-${edges.size}",
                                        fromId = leftNode.id,
                                        toId = rightNode.id,
                                        label = op.label,
                                        isDashed = op.isDashed,
                                    ),
                                )
                                counters?.let { it.edgesAllocated++ }
                            }
                        }
                    }
                } else if (!trimmed.contains(' ') || trimmed.contains('[') || trimmed.contains('(') || trimmed.contains('{')) {
                    val node = parseNodeToken(trimmed)
                    if (node.id.isNotEmpty() && !register(node)) {
                        return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(maxNodes))
                    }
                }
            }
        }

        val orderedNodes = nodesById.values.toList()
        if (orderedNodes.isEmpty() && edges.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_flowchart)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.FLOWCHART,
                direction = direction,
                nodes = orderedNodes,
                edges = edges,
                rawSource = rawSource,
            ),
        )
    }

    fun splitTopLevelStatements(raw: String, separator: Char): List<String> {
        val parts = mutableListOf<String>()
        val current = StringBuilder()
        var quote: Char? = null
        var depth = 0
        var idx = 0
        while (idx < raw.length) {
            val ch = raw[idx]
            if (quote != null) {
                current.append(ch)
                if (ch == '\\' && idx + 1 < raw.length) {
                    idx++
                    current.append(raw[idx])
                } else if (ch == quote) {
                    quote = null
                }
                idx++
                continue
            }
            if (ch == '"' || ch == '\'') {
                quote = ch
                current.append(ch)
                idx++
                continue
            }
            if (ch == '[' || ch == '(' || ch == '{') depth++
            else if (ch == ']' || ch == ')' || ch == '}') depth = maxOf(0, depth - 1)

            if (ch == separator && depth == 0) {
                parts.add(current.toString().trim())
                current.clear()
            } else {
                current.append(ch)
            }
            idx++
        }
        parts.add(current.toString().trim())
        return parts
    }

    private fun hasBalancedDelimiters(line: String): Boolean {
        var quote: Char? = null
        val stack = ArrayDeque<Char>()
        var i = 0
        while (i < line.length) {
            val ch = line[i]
            if (quote != null) {
                if (ch == '\\' && i + 1 < line.length) {
                    i += 2
                    continue
                }
                if (ch == quote) quote = null
                i++
                continue
            }
            when (ch) {
                '"', '\'' -> quote = ch
                '[', '(', '{' -> stack.addLast(ch)
                ']' -> if (stack.removeLastOrNull() != '[') return false
                ')' -> if (stack.removeLastOrNull() != '(') return false
                '}' -> if (stack.removeLastOrNull() != '{') return false
            }
            i++
        }
        return quote == null && stack.isEmpty()
    }

    private fun scanTopLevelArrows(line: String): Pair<List<String>, List<ScannedArrowOp>> {
        val segments = mutableListOf<String>()
        val ops = mutableListOf<ScannedArrowOp>()
        val current = StringBuilder()
        var quote: Char? = null
        var bracketDepth = 0
        var idx = 0
        val count = line.length

        fun matchOperator(pos: Int): Pair<Int, Boolean>? {
            if (pos + 4 <= count && line.startsWith("-.->", pos)) return 4 to true
            if (pos + 3 <= count && line.startsWith("-->", pos)) return 3 to false
            if (pos + 3 <= count && line.startsWith("==>", pos)) return 3 to false
            if (pos + 3 <= count && line.startsWith("---", pos)) return 3 to false
            return null
        }

        while (idx < count) {
            val ch = line[idx]
            if (quote != null) {
                current.append(ch)
                if (ch == '\\' && idx + 1 < count) {
                    idx++
                    current.append(line[idx])
                } else if (ch == quote) {
                    quote = null
                }
                idx++
                continue
            }
            if (ch == '"' || ch == '\'') {
                quote = ch
                current.append(ch)
                idx++
                continue
            }
            if (ch == '[' || ch == '(' || ch == '{') {
                bracketDepth++
                current.append(ch)
                idx++
                continue
            }
            if (ch == ']' || ch == ')' || ch == '}') {
                bracketDepth = maxOf(0, bracketDepth - 1)
                current.append(ch)
                idx++
                continue
            }
            if (bracketDepth == 0) {
                val matched = matchOperator(idx)
                if (matched != null) {
                    segments.add(current.toString().trim())
                    current.clear()
                    idx += matched.first
                    while (idx < count && line[idx].isWhitespace()) idx++
                    var edgeLabel: String? = null
                    if (idx < count && line[idx] == '|') {
                        idx++
                        val lbl = StringBuilder()
                        while (idx < count && line[idx] != '|') {
                            lbl.append(line[idx])
                            idx++
                        }
                        if (idx < count && line[idx] == '|') idx++
                        val cleaned = lbl.toString().trim()
                        if (cleaned.isNotEmpty()) edgeLabel = cleaned
                    }
                    ops.add(ScannedArrowOp(isDashed = matched.second, label = edgeLabel))
                    continue
                }
            }
            current.append(ch)
            idx++
        }
        segments.add(current.toString().trim())
        return segments to ops
    }

    private fun parseNodeToken(raw: String): MermaidNode {
        val trimmed = raw.trim().trim(';')
        for ((regex, shape) in SHAPE_PATTERNS) {
            val match = regex.matchEntire(trimmed)
            if (match != null) {
                val id = match.groupValues[1]
                val label = match.groupValues[2].trim('"', '\'', ' ')
                return MermaidNode(id = id, label = label.ifEmpty { id }, shape = shape)
            }
        }
        val cleanId = trimmed.trim('"', '\'', ' ')
        return MermaidNode(id = cleanId, label = cleanId, shape = MermaidNodeShape.RECTANGLE)
    }
}
