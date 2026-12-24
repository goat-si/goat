package si.goat.mobile.features.richcontent.mermaid

import si.goat.mobile.R

/**
 * Pure-Kotlin offline Mermaid parser ported from iOS
 * `apps/mobile-ios/Sources/Features/RichRenderers/MermaidDiagramView.swift`.
 *
 * Supports flowchart/graph (with `subgraph ... end`, delegated to [MermaidFlowchartParser]),
 * sequence (with `alt`/`else`/`opt`/`loop`/`par`/`rect`/`critical`/`end` and `note`),
 * state, class, ER, and xychart diagrams. Reports a descriptive [MermaidParseResult.Error]
 * for unknown types, malformed syntax, or sources over [MAX_MERMAID_SOURCE_CHARACTERS].
 *
 * Sequence, state, class, ER and xychart sources are drawn natively only when every line is understood: the first
 * line outside the native subset (class members, ER attributes, Korean state names, names with spaces) returns
 * [unsupportedLine], and the caller lets Pele draw the whole diagram, so no part goes missing silently.
 */
object MermaidParser {
    private val SEQUENCE_MSG_REGEX =
        Regex("""^([^:\-\s]+)\s*(-->>|->>|-->|->|--x|-x|--\)|-\))[+-]?\s*([^:\-\s]+)\s*:\s*(.+)$""")

    private val SEQUENCE_NOTE_REGEX =
        Regex("""^note\s+(left\s+of|right\s+of|over)\s+([^:]+?)(?:\s*:\s*(.*))?$""", RegexOption.IGNORE_CASE)

    private val SEQUENCE_BLOCK_OPENERS = setOf("alt", "opt", "loop", "par", "rect", "critical", "break")
    private val SEQUENCE_BLOCK_DIVIDERS = setOf("else", "and", "option")

    /** Lines that change no text or shape of the native drawing. Titles, boxes and numbering go to Pele instead. */
    private val SEQUENCE_IGNORED_PREFIXES = listOf(
        "activate ",
        "deactivate ",
        "link ",
        "links ",
        "acctitle",
        "accdescr:",
    )

    private val PARTICIPANT_REGEX =
        Regex("""^(?:create\s+)?(?:participant|actor)\s+(\S.*)$""", RegexOption.IGNORE_CASE)

    private val ALIAS_REGEX = Regex("""\sas\s""", RegexOption.IGNORE_CASE)

    /** A title or a series name between the keyword and the list is not drawn natively. */
    private val XY_LIST_REGEX = Regex("""^(?:x-axis|bar|line)\s*\[[^\[\]]*]$""", RegexOption.IGNORE_CASE)

    private val STATE_EDGE_REGEX =
        Regex("""^(\[\*\]|[A-Za-z0-9_.-]+)\s*-->\s*(\[\*\]|[A-Za-z0-9_.-]+)(?:\s*:\s*(.+))?$""")

    private val CLASS_REL_REGEX =
        Regex("""^([A-Za-z0-9_]+)\s*(<\|--|\*--|o--|-->|\.\.>|--)\s*([A-Za-z0-9_]+)(?:\s*:\s*(.+))?$""")

    private val CLASS_DECLARATION_REGEX = Regex("""^class\s+([A-Za-z0-9_]+)$""")

    private val ER_ENTITY_REGEX = Regex("""^[A-Za-z0-9_-]+$""")

    private val ER_REL_REGEX =
        Regex("""^([A-Za-z0-9_-]+)\s+([|o}\]{]+[\-.]+[|o}\]{]+)\s+([A-Za-z0-9_-]+)(?:\s*:\s*(.+))?$""")

    private val RESOURCE_LIMIT_ERROR_RES_IDS = setOf(
        R.string.mermaid_error_empty,
        R.string.mermaid_error_source_limit,
        R.string.mermaid_error_participant_limit,
        R.string.mermaid_error_message_limit,
        R.string.mermaid_error_edge_limit,
        R.string.mermaid_error_node_limit,
        R.string.mermaid_error_point_limit,
    )

    /**
     * Detects any of the 33 Mermaid diagram families supported by bundled `pele 1.8.0` after
     * stripping YAML frontmatter and `%%` / `%%{...}%%` directives. Returns
     * [MermaidDiagramType.UNKNOWN] for empty or unrecognized input.
     */
    fun detectDiagramType(rawSource: String): MermaidDiagramType {
        val trimmed = rawSource.trim()
        if (trimmed.isEmpty()) return MermaidDiagramType.UNKNOWN
        val firstLine = strippedLines(trimmed).firstOrNull() ?: return MermaidDiagramType.UNKNOWN
        return detectPeleDiagramTypeFromFirstLine(firstLine)
    }

    /**
     * Returns `true` when [error] represents an empty source or hard safety budget limit (source
     * length, node/edge/participant/message/point cap) that must fail fast without launching a
     * WebView renderer.
     */
    fun isResourceLimitError(error: MermaidParseResult.Error): Boolean =
        error.messageRes in RESOURCE_LIMIT_ERROR_RES_IDS

    fun parse(rawSource: String): MermaidParseResult = parse(rawSource, counters = null)

    /** A line outside the native subset. It is no resource limit, so [computeMermaidRenderState] falls back to Pele. */
    internal fun unsupportedLine(line: String): MermaidParseResult.Error =
        MermaidParseResult.Error(R.string.mermaid_error_unsupported_type, listOf(line.take(80)))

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
        var inDirective = false
        var sawNonEmpty = false

        for (rawLine in rawLines) {
            var trimmed = rawLine.trim()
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
            if (inDirective) {
                if (!trimmed.contains("}%%")) continue
                inDirective = false
                trimmed = trimmed.substringAfter("}%%").trim()
                if (trimmed.isEmpty()) continue
            }
            sawNonEmpty = true
            while (trimmed.startsWith("%%{")) {
                if (!trimmed.contains("}%%")) {
                    inDirective = true
                    trimmed = ""
                    break
                }
                trimmed = trimmed.substringAfter("}%%").trim()
            }
            if (trimmed.isEmpty() || trimmed.startsWith("%%")) continue
            result.add(trimmed)
        }
        return result
    }

    private fun parseDirection(header: String): MermaidFlowDirection {
        val tokens = header.split(Regex("\\s+")).map { it.uppercase() }
        return parseDirectionToken(tokens.getOrNull(1)) ?: MermaidFlowDirection.TOP_DOWN
    }

    private fun parseDirectionToken(token: String?): MermaidFlowDirection? = when (token) {
        "LR" -> MermaidFlowDirection.LEFT_RIGHT
        "RL" -> MermaidFlowDirection.RIGHT_LEFT
        "BT" -> MermaidFlowDirection.BOTTOM_TOP
        "TD", "TB" -> MermaidFlowDirection.TOP_DOWN
        else -> null
    }

    private class MutableSequenceBlock(
        val id: String,
        val kind: String,
        val label: String,
        val startMessageIndex: Int,
        val depth: Int,
        val dividers: MutableList<MermaidSequenceBlockDivider> = mutableListOf(),
    )

    private class PendingMultilineNote(
        val placement: String,
        val participants: List<String>,
        val messageIndex: Int,
        val blockId: String?,
        val lines: MutableList<String> = mutableListOf(),
    )

    private fun parseSequence(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        val participants = LinkedHashSet<String>()
        val participantLabels = LinkedHashMap<String, String>()
        val messages = mutableListOf<MermaidSequenceMessage>()
        val blocks = mutableListOf<MermaidSequenceBlock>()
        val notes = mutableListOf<MermaidSequenceNote>()
        val events = mutableListOf<MermaidSequenceEvent>()
        val blockStack = ArrayDeque<MutableSequenceBlock>()
        var blockCounter = 0
        var pendingNote: PendingMultilineNote? = null

        fun addParticipant(name: String): Boolean {
            val cleaned = name.trim()
            if (cleaned.isEmpty() || cleaned in participants) return true
            if (exceedsNodeBudget(participants.size)) return false
            participants.add(cleaned)
            counters?.let { it.nodesRegistered++ }
            return true
        }

        for (rawLine in lines) {
            val line = MermaidFlowchartParser.stripInlineComment(rawLine)
            if (line.isEmpty()) continue
            val lower = line.lowercase()

            val activeNote = pendingNote
            if (activeNote != null) {
                if (lower == "end note") {
                    val text = MermaidTextMeasure.normalizeLabel(activeNote.lines.joinToString("\n"))
                    if (text.isNotEmpty() && notes.size < MAX_MERMAID_EDGES) {
                        notes.add(
                            MermaidSequenceNote(
                                id = "note-${notes.size}",
                                placement = activeNote.placement,
                                participants = activeNote.participants,
                                text = text,
                                messageIndex = activeNote.messageIndex,
                                blockId = activeNote.blockId,
                            ),
                        )
                        events.add(MermaidSequenceEvent.Note(notes.lastIndex))
                    }
                    pendingNote = null
                } else {
                    activeNote.lines.add(line)
                }
                continue
            }

            val firstWord = lower.split(Regex("\\s+"), limit = 2).firstOrNull().orEmpty()

            if (firstWord in SEQUENCE_BLOCK_OPENERS) {
                if (blockCounter >= MAX_MERMAID_SUBGRAPHS || blockStack.size >= MAX_MERMAID_SUBGRAPH_DEPTH) {
                    return MermaidParseResult.Error(
                        R.string.mermaid_error_node_limit,
                        listOf(MAX_MERMAID_NODES),
                    )
                }
                val label = line.drop(firstWord.length).trim()
                val blockId = "seq-block-${blockCounter++}"
                blockStack.addLast(
                    MutableSequenceBlock(
                        id = blockId,
                        kind = firstWord,
                        label = MermaidTextMeasure.normalizeLabel(label),
                        startMessageIndex = messages.size,
                        depth = blockStack.size,
                    ),
                )
                events.add(MermaidSequenceEvent.BlockOpen(blockId))
                continue
            }

            if (firstWord in SEQUENCE_BLOCK_DIVIDERS) {
                val activeBlock = blockStack.lastOrNull()
                if (activeBlock != null) {
                    val label = line.drop(firstWord.length).trim()
                    activeBlock.dividers.add(
                        MermaidSequenceBlockDivider(
                            kind = firstWord,
                            label = MermaidTextMeasure.normalizeLabel(label),
                            messageIndex = messages.size,
                        ),
                    )
                    events.add(MermaidSequenceEvent.BlockDivider(activeBlock.id, activeBlock.dividers.lastIndex))
                }
                continue
            }

            if (lower == "end") {
                val closed = blockStack.removeLastOrNull()
                if (closed != null) {
                    blocks.add(
                        MermaidSequenceBlock(
                            id = closed.id,
                            kind = closed.kind,
                            label = closed.label,
                            startMessageIndex = closed.startMessageIndex,
                            endMessageIndex = messages.size,
                            depth = closed.depth,
                            dividers = closed.dividers.toList(),
                        ),
                    )
                    events.add(MermaidSequenceEvent.BlockClose(closed.id))
                }
                continue
            }

            val noteMatch = SEQUENCE_NOTE_REGEX.matchEntire(line)
            if (noteMatch != null) {
                val placement = noteMatch.groupValues[1].lowercase().replace(Regex("\\s+"), " ")
                val noteTargets = noteMatch.groupValues[2]
                    .split(',')
                    .map { it.trim() }
                    .filter { it.isNotEmpty() }
                for (target in noteTargets) {
                    if (!addParticipant(target)) {
                        return MermaidParseResult.Error(
                            R.string.mermaid_error_participant_limit,
                            listOf(MAX_MERMAID_NODES),
                        )
                    }
                }
                val hasColon = line.contains(':')
                if (hasColon) {
                    val text = MermaidTextMeasure.normalizeLabel(noteMatch.groupValues[3])
                    if (text.isNotEmpty() && notes.size < MAX_MERMAID_EDGES) {
                        notes.add(
                            MermaidSequenceNote(
                                id = "note-${notes.size}",
                                placement = placement,
                                participants = noteTargets,
                                text = text,
                                messageIndex = messages.size,
                                blockId = blockStack.lastOrNull()?.id,
                            ),
                        )
                        events.add(MermaidSequenceEvent.Note(notes.lastIndex))
                    }
                } else {
                    pendingNote = PendingMultilineNote(
                        placement = placement,
                        participants = noteTargets,
                        messageIndex = messages.size,
                        blockId = blockStack.lastOrNull()?.id,
                    )
                }
                continue
            }

            val declared = PARTICIPANT_REGEX.matchEntire(line)
            if (declared != null) {
                val rest = declared.groupValues[1]
                val alias = ALIAS_REGEX.find(rest)
                val id = rest.substring(0, alias?.range?.first ?: rest.length).trim()
                if (id.contains("@{")) return unsupportedLine(line)
                if (!addParticipant(id)) {
                    return MermaidParseResult.Error(
                        R.string.mermaid_error_participant_limit,
                        listOf(MAX_MERMAID_NODES),
                    )
                }
                val label = MermaidTextMeasure.normalizeLabel(alias?.let { rest.substring(it.range.last + 1) }.orEmpty()).replace('\n', ' ')
                if (label.isNotEmpty()) participantLabels[id] = label
                continue
            }

            if (SEQUENCE_IGNORED_PREFIXES.any { lower == it.trim() || lower.startsWith(it) }) {
                continue
            }

            val match = SEQUENCE_MSG_REGEX.matchEntire(line) ?: return unsupportedLine(line)
            if (exceedsEdgeBudget(messages.size, leftGroupSize = 1, rightGroupSize = 1)) {
                return MermaidParseResult.Error(
                    R.string.mermaid_error_message_limit,
                    listOf(MAX_MERMAID_EDGES),
                )
            }
            val sender = match.groupValues[1].trim()
            val op = match.groupValues[2]
            val receiver = match.groupValues[3].trim()
            val label = MermaidTextMeasure.normalizeLabel(match.groupValues[4])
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
            events.add(MermaidSequenceEvent.Message(messages.lastIndex))
            counters?.let { it.edgesAllocated++ }
        }

        // Gracefully flush any unclosed multiline note at EOF.
        pendingNote?.let { unclosedNote ->
            val text = MermaidTextMeasure.normalizeLabel(unclosedNote.lines.joinToString("\n"))
            if (text.isNotEmpty() && notes.size < MAX_MERMAID_EDGES) {
                notes.add(
                    MermaidSequenceNote(
                        id = "note-${notes.size}",
                        placement = unclosedNote.placement,
                        participants = unclosedNote.participants,
                        text = text,
                        messageIndex = unclosedNote.messageIndex,
                        blockId = unclosedNote.blockId,
                    ),
                )
                events.add(MermaidSequenceEvent.Note(notes.lastIndex))
            }
        }

        // Gracefully close any unclosed blocks at EOF.
        while (blockStack.isNotEmpty()) {
            val unclosed = blockStack.removeLast()
            blocks.add(
                MermaidSequenceBlock(
                    id = unclosed.id,
                    kind = unclosed.kind,
                    label = unclosed.label,
                    startMessageIndex = unclosed.startMessageIndex,
                    endMessageIndex = messages.size,
                    depth = unclosed.depth,
                    dividers = unclosed.dividers.toList(),
                ),
            )
            events.add(MermaidSequenceEvent.BlockClose(unclosed.id))
        }

        if (participants.isEmpty() && messages.isEmpty() && notes.isEmpty()) {
            return MermaidParseResult.Error(R.string.mermaid_error_empty_sequence)
        }
        return MermaidParseResult.Ready(
            ParsedMermaidDiagram(
                diagramType = MermaidDiagramType.SEQUENCE,
                participants = participants.toList(),
                participantLabels = participantLabels.toMap(),
                sequenceMessages = messages,
                sequenceBlocks = blocks.sortedBy { it.depth },
                sequenceNotes = notes,
                sequenceEvents = events,
                rawSource = rawSource,
            ),
        )
    }

    private fun parseStateDiagram(
        lines: List<String>,
        rawSource: String,
        counters: MermaidParseCounters?,
    ): MermaidParseResult {
        var direction = MermaidFlowDirection.TOP_DOWN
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

        for (rawLine in lines) {
            val line = MermaidFlowchartParser.stripInlineComment(rawLine)
            if (line.isEmpty()) continue
            val lower = line.lowercase()
            if (lower.startsWith("direction ") || lower.startsWith("direction\t")) {
                val dirToken = line.split(Regex("\\s+")).getOrNull(1)?.uppercase()
                parseDirectionToken(dirToken)?.let { direction = it }
                continue
            }
            if (line.contains('{')) {
                return MermaidParseResult.Error(R.string.mermaid_error_composite_state)
            }
            val match = STATE_EDGE_REGEX.matchEntire(line) ?: return unsupportedLine(line)
            if (exceedsEdgeBudget(edges.size, leftGroupSize = 1, rightGroupSize = 1)) {
                return MermaidParseResult.Error(R.string.mermaid_error_edge_limit, listOf(MAX_MERMAID_EDGES))
            }
            val fromId = registerState(match.groupValues[1])
                ?: return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
            val toId = registerState(match.groupValues[2])
                ?: return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
            val label = MermaidTextMeasure.normalizeLabel(match.groupValues[3]).takeIf { it.isNotEmpty() }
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
                direction = direction,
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
            } else {
                val declared = CLASS_DECLARATION_REGEX.matchEntire(line) ?: return unsupportedLine(line)
                if (!registerClass(declared.groupValues[1])) {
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
            val match = ER_REL_REGEX.matchEntire(line)
            if (match == null) {
                if (!ER_ENTITY_REGEX.matches(line)) return unsupportedLine(line)
                if (!registerEntity(line)) {
                    return MermaidParseResult.Error(R.string.mermaid_error_node_limit, listOf(MAX_MERMAID_NODES))
                }
                continue
            }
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
            if (!lower.startsWith("title ") && !XY_LIST_REGEX.matches(line)) return unsupportedLine(line)
            when {
                lower.startsWith("title ") -> {
                    title = line.drop(6).trim('"', '\'', ' ')
                }
                lower.startsWith("x-axis") -> {
                    val items = extractBracketList(line) ?: return unsupportedLine(line)
                    if (items.size > MAX_MERMAID_NODES) {
                        return MermaidParseResult.Error(
                            R.string.mermaid_error_point_limit,
                            listOf(MAX_MERMAID_NODES),
                        )
                    }
                    labels.clear()
                    labels.addAll(items.map { it.trim('"', '\'', ' ') })
                }
                lower.startsWith("bar") || lower.startsWith("line") -> {
                    val kind = if (lower.startsWith("bar")) MermaidXYSeriesKind.BAR else MermaidXYSeriesKind.LINE
                    val points = extractBracketList(line).orEmpty()
                    val values = points.mapNotNull { it.trim().toDoubleOrNull() }.filter { it.isFinite() }
                    if (values.size != points.size) return unsupportedLine(line)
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
                else -> return unsupportedLine(line)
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
