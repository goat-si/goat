package si.goat.mobile.features.richcontent.mermaid

import si.goat.mobile.R

internal object MermaidFlowchartParser {
    private val IGNORED_DIRECTIVE_PREFIXES = listOf(
        "classdef ",
        "classdef\t",
        "style ",
        "style\t",
        "linkstyle ",
        "linkstyle\t",
        "class ",
        "class\t",
        "click ",
        "click\t",
        "callback ",
        "callback\t",
        "acctitle",
        "accdescr",
    )

    private class MutableSubgraph(
        val id: String,
        val title: String,
        val parentId: String?,
        var direction: MermaidFlowDirection? = null,
    )

    fun splitTopLevelStatements(raw: String, separator: Char): List<String> =
        MermaidFlowchartTokenizer.splitTopLevelStatements(raw, separator)

    fun stripInlineComment(line: String): String =
        MermaidFlowchartTokenizer.stripInlineComment(line)

    fun parse(
        lines: List<String>,
        direction: MermaidFlowDirection,
        rawSource: String,
        maxNodes: Int = MAX_MERMAID_NODES,
        maxEdges: Int = MAX_MERMAID_EDGES,
        counters: MermaidParseCounters? = null,
    ): MermaidParseResult {
        var rootDirection = direction
        val nodesById = LinkedHashMap<String, MermaidNode>()
        val explicitlyDeclaredNodeIds = HashSet<String>()
        val edges = mutableListOf<MermaidEdge>()
        val subgraphs = mutableListOf<MutableSubgraph>()
        val subgraphById = LinkedHashMap<String, MutableSubgraph>()
        val subgraphStack = ArrayDeque<MutableSubgraph>()
        val nodeSubgraphOwner = LinkedHashMap<String, String>()
        val explicitlyOwnedNodes = HashSet<String>()

        fun register(parsed: MermaidFlowchartTokenizer.ParsedNodeToken, isStandalone: Boolean): Boolean {
            val node = parsed.node
            if (node.id.isEmpty()) return true
            val existing = nodesById[node.id]
            if (existing != null) {
                if (parsed.isExplicitDeclaration && node.id !in explicitlyDeclaredNodeIds) {
                    nodesById[node.id] = node
                    explicitlyDeclaredNodeIds.add(node.id)
                } else if (existing.label == existing.id && node.label != node.id && node.id !in explicitlyDeclaredNodeIds) {
                    nodesById[node.id] = node
                    explicitlyDeclaredNodeIds.add(node.id)
                }
            } else {
                if (exceedsNodeBudget(nodesById.size, additionalNodes = 1, maxNodes = maxNodes)) {
                    return false
                }
                nodesById[node.id] = node
                if (parsed.isExplicitDeclaration) {
                    explicitlyDeclaredNodeIds.add(node.id)
                }
                counters?.let { it.nodesRegistered++ }
            }

            val activeSubgraph = subgraphStack.lastOrNull()
            val explicitHere = parsed.isExplicitDeclaration || isStandalone
            if (activeSubgraph != null) {
                val existingOwner = nodeSubgraphOwner[node.id]
                if (existingOwner == null && node.id !in explicitlyOwnedNodes) {
                    nodeSubgraphOwner[node.id] = activeSubgraph.id
                    if (explicitHere) explicitlyOwnedNodes.add(node.id)
                } else if (existingOwner != activeSubgraph.id && node.id !in explicitlyOwnedNodes && explicitHere) {
                    nodeSubgraphOwner[node.id] = activeSubgraph.id
                    explicitlyOwnedNodes.add(node.id)
                }
            } else if (explicitHere && node.id !in explicitlyOwnedNodes) {
                nodeSubgraphOwner.remove(node.id)
                explicitlyOwnedNodes.add(node.id)
            }
            return true
        }

        for (line in lines) {
            val withoutComment = stripInlineComment(line)
            if (withoutComment.isEmpty()) continue

            for (rawStatement in splitTopLevelStatements(withoutComment, ';')) {
                val trimmed = rawStatement.trim()
                if (trimmed.isEmpty()) continue
                val lower = trimmed.lowercase()

                if (lower == "subgraph" || lower.startsWith("subgraph ") || lower.startsWith("subgraph\t")) {
                    if (subgraphs.size >= MAX_MERMAID_SUBGRAPHS || subgraphStack.size >= MAX_MERMAID_SUBGRAPH_DEPTH) {
                        return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(maxNodes))
                    }
                    val (rawId, title) = parseSubgraphHeader(trimmed, subgraphs.size)
                    var uniqueId = rawId
                    var suffix = subgraphs.size
                    while (uniqueId in subgraphById) {
                        uniqueId = "$rawId-${suffix++}"
                    }
                    val sg = MutableSubgraph(
                        id = uniqueId,
                        title = title,
                        parentId = subgraphStack.lastOrNull()?.id,
                    )
                    subgraphs.add(sg)
                    subgraphById[uniqueId] = sg
                    subgraphStack.addLast(sg)
                    continue
                }

                if (lower == "end") {
                    if (subgraphStack.isNotEmpty()) {
                        subgraphStack.removeLast()
                    }
                    continue
                }

                if (lower.startsWith("direction ") || lower.startsWith("direction\t")) {
                    val dirToken = trimmed.split(Regex("\\s+")).getOrNull(1)?.uppercase()
                    val parsedDir = parseFlowDirectionToken(dirToken)
                    if (parsedDir != null) {
                        if (subgraphStack.isNotEmpty()) {
                            subgraphStack.last().direction = parsedDir
                        } else {
                            rootDirection = parsedDir
                        }
                    }
                    continue
                }

                if (isIgnoredDirective(lower)) {
                    continue
                }

                if (!MermaidFlowchartTokenizer.hasBalancedDelimiters(trimmed)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_unbalanced, listOf(trimmed))
                }

                val (segments, ops) = MermaidFlowchartTokenizer.scanTopLevelArrows(trimmed)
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

                        val leftNodes = ArrayList<MermaidFlowchartTokenizer.ParsedNodeToken>(lhsGroup.size)
                        for (lhsToken in lhsGroup) {
                            val leftNode = MermaidFlowchartTokenizer.parseNodeToken(lhsToken)
                            if (!register(leftNode, isStandalone = false)) {
                                return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(maxNodes))
                            }
                            leftNodes.add(leftNode)
                        }

                        val rightNodes = ArrayList<MermaidFlowchartTokenizer.ParsedNodeToken>(rhsGroup.size)
                        for (rhsToken in rhsGroup) {
                            val rightNode = MermaidFlowchartTokenizer.parseNodeToken(rhsToken)
                            if (!register(rightNode, isStandalone = false)) {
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
                                        fromId = leftNode.node.id,
                                        toId = rightNode.node.id,
                                        label = op.label,
                                        isDashed = op.isDashed,
                                        isThick = op.isThick,
                                        hasArrowhead = op.hasArrowhead,
                                    ),
                                )
                                counters?.let { it.edgesAllocated++ }
                            }
                        }
                    }
                } else if (isStandaloneNodeStatement(trimmed)) {
                    val parsed = MermaidFlowchartTokenizer.parseNodeToken(trimmed)
                    if (parsed.node.id.isNotEmpty() && !register(parsed, isStandalone = true)) {
                        return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(maxNodes))
                    }
                } else {
                    return MermaidParser.unsupportedLine(trimmed)
                }
            }
        }

        // Remove bare auto-created nodes that actually refer to a declared subgraph ID as an edge endpoint.
        val bareSubgraphRefs = nodesById.keys.filter { id ->
            id !in explicitlyDeclaredNodeIds && id in subgraphById
        }
        for (refId in bareSubgraphRefs) {
            nodesById.remove(refId)
            nodeSubgraphOwner.remove(refId)
        }

        val orderedNodes = nodesById.values.toList()
        val memberIdsBySubgraph = LinkedHashMap<String, MutableList<String>>()
        for (node in orderedNodes) {
            val ownerId = nodeSubgraphOwner[node.id] ?: continue
            memberIdsBySubgraph.getOrPut(ownerId) { mutableListOf() }.add(node.id)
        }
        val finalSubgraphs = subgraphs.map { sg ->
            MermaidSubgraph(
                id = sg.id,
                title = sg.title,
                parentId = sg.parentId,
                direction = sg.direction,
                nodeIds = memberIdsBySubgraph[sg.id].orEmpty(),
            )
        }

        if (orderedNodes.isEmpty() && edges.isEmpty() && finalSubgraphs.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_flowchart)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.FLOWCHART,
                direction = rootDirection,
                nodes = orderedNodes,
                edges = edges,
                subgraphs = finalSubgraphs,
                rawSource = rawSource,
            ),
        )
    }

    private fun parseSubgraphHeader(statement: String, index: Int): Pair<String, String> {
        val rest = statement.drop("subgraph".length).trim()
        if (rest.isEmpty()) return "subgraph-$index" to ""

        if ((rest.startsWith('"') || rest.startsWith('\'')) &&
            MermaidTextMeasure.stripMatchingOuterQuotes(rest) != rest
        ) {
            return "subgraph-$index" to MermaidTextMeasure.normalizeLabel(rest)
        }

        val openBracket = MermaidFlowchartTokenizer.findTopLevelChar(rest, '[')
        if (openBracket > 0) {
            val idPart = rest.substring(0, openBracket).trim()
            val bracketPart = rest.substring(openBracket).trim()
            if (idPart.isNotEmpty() &&
                !idPart.any { it.isWhitespace() } &&
                MermaidFlowchartTokenizer.matchesOuterDelimiter(bracketPart, "[", "]")
            ) {
                val rawTitle = bracketPart.substring(1, bracketPart.length - 1)
                val title = MermaidTextMeasure.normalizeLabel(rawTitle).ifEmpty { idPart }
                return idPart to title
            }
        }

        if (!rest.any { it.isWhitespace() }) {
            val cleanId = rest.trim('"', '\'', ' ')
            return cleanId.ifEmpty { "subgraph-$index" } to cleanId
        }

        return "subgraph-$index" to MermaidTextMeasure.normalizeLabel(rest)
    }

    private fun parseFlowDirectionToken(token: String?): MermaidFlowDirection? = when (token) {
        "LR" -> MermaidFlowDirection.LEFT_RIGHT
        "RL" -> MermaidFlowDirection.RIGHT_LEFT
        "BT" -> MermaidFlowDirection.BOTTOM_TOP
        "TD", "TB" -> MermaidFlowDirection.TOP_DOWN
        else -> null
    }

    private fun isIgnoredDirective(lower: String): Boolean =
        IGNORED_DIRECTIVE_PREFIXES.any { lower.startsWith(it) }

    private fun isStandaloneNodeStatement(trimmed: String): Boolean =
        (!trimmed.contains(' ') && !trimmed.contains('\t')) ||
            trimmed.contains('[') || trimmed.contains('(') || trimmed.contains('{')
}
