package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.features.richcontent.genui.card.budgetedGenUiFenceOffsets
import si.goat.mobile.features.richcontent.genui.card.spendAssistantMarkdownGenUi
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.media.MarkdownImageRef

/** Parsed document payload cached across 120Hz LazyColumn scroll recycles and streaming updates. */
internal data class ParsedRichDocument(
    val blocks: List<RichBlock>,
    val images: List<MarkdownImageRef>,
)

/** Single-pass sanitized & parsed streaming assistant reply computed off the Main thread. */
internal data class StreamingReplyProjection(
    val raw: String,
    val suppressed: Boolean,
    val visibleMarkdown: String,
    val document: ParsedRichDocument,
) {
    companion object {
        val EMPTY = StreamingReplyProjection(
            raw = "",
            suppressed = false,
            visibleMarkdown = "",
            document = ParsedRichDocument(emptyList(), emptyList()),
        )
    }
}

/** Bounded cross-scroll LRU cache for settled [RichMarkdownDocument] parses. */
internal object RichMarkdownBlockCache {
    internal const val MAX_ENTRIES: Int = 512
    internal const val MAX_CACHED_CHARS: Int = 65_536

    private data class CacheKey(val markdown: String, val genUiBudget: GenUiBudget)

    private val lock = Any()
    private val lru = object : LinkedHashMap<CacheKey, ParsedRichDocument>(64, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<CacheKey, ParsedRichDocument>?): Boolean =
            size > MAX_ENTRIES
    }

    internal var parseCount: Long = 0L
        private set

    fun getOrParse(
        markdown: String,
        genUiBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
    ): ParsedRichDocument {
        if (markdown.isEmpty()) return EMPTY_DOCUMENT
        if (markdown.length > MAX_CACHED_CHARS) {
            synchronized(lock) { parseCount += 1L }
            val blocks = parseRichBlocks(markdown, streaming = false, genUiBudget = genUiBudget)
            return ParsedRichDocument(blocks = blocks, images = collectMarkdownImages(blocks))
        }
        val key = CacheKey(markdown = markdown, genUiBudget = genUiBudget)
        synchronized(lock) { lru[key]?.let { return it } }
        val blocks = parseRichBlocks(markdown, streaming = false, genUiBudget = genUiBudget)
        val parsed = ParsedRichDocument(blocks = blocks, images = collectMarkdownImages(blocks))
        synchronized(lock) {
            parseCount += 1L
            lru[key] = parsed
        }
        return parsed
    }

    fun clear() {
        synchronized(lock) {
            lru.clear()
        }
    }

    internal fun cachedEntryCountForTests(): Int = synchronized(lock) { lru.size }

    internal fun clearForTests() {
        synchronized(lock) {
            lru.clear()
            parseCount = 0L
        }
    }

    private val EMPTY_DOCUMENT = ParsedRichDocument(emptyList(), emptyList())
}

private val STREAM_DETAILS_TAG_AT = Regex("""^<(/?)details(?:\s|>|/|$)""", RegexOption.IGNORE_CASE)

/**
 * Append-only incremental Markdown block parser for streaming assistant replies.
 * Delegates to Rust `StreamingMarkdownSession` (`LANE-RS-7`) when available, falling back to an
 * O(L) frozen-prefix incremental parser with exact [RichBlock.sourceOffset] and [GenUiBudget].
 */
internal class StreamingRichMarkdownParser(
    private val initialBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
    private val clockMs: () -> Long = { System.nanoTime() / 1_000_000L },
) {
    private val lock = Any()
    private val gateLock = Any()
    private var lastMarkdown: String = ""
    private var frozenLength: Int = 0
    private val frozenBlocks = mutableListOf<RichBlock>()
    private val frozenImages = mutableListOf<MarkdownImageRef>()
    private var remainingBudget: GenUiBudget = initialBudget
    private var lastDocument: ParsedRichDocument = ParsedRichDocument(emptyList(), emptyList())
    private var rustSession: RustStreamingMarkdownSession? = null
    private var rustSessionAttempted: Boolean = false
    private var rustSessionMarkdown: String = ""
    private var lastGateAtMs: Long = Long.MIN_VALUE
    private var lastGateInput: String = ""
    private var lastReplyProjection: StreamingReplyProjection = StreamingReplyProjection.EMPTY
    @Volatile private var closed: Boolean = false

    @Volatile var totalParsedCharsForTests: Long = 0L
        private set
    @Volatile var reprojectCountForTests: Long = 0L
        private set
    internal val frozenLengthForTests: Int
        get() = synchronized(lock) { frozenLength }

    /**
     * Returns 0 when [input] should project now (first non-empty chunk, empty reset, or non-prefix reset),
     * or the remaining milliseconds in the 48ms throttle window BEFORE invoking Rust FFI or parsing.
     */
    fun throttleRemainingMs(
        input: String,
        nowMs: Long = clockMs(),
        minIntervalMs: Long = STREAMING_REPROJECT_THROTTLE_MS,
    ): Long = synchronized(gateLock) {
        if (input.isEmpty() || minIntervalMs <= 0L || lastGateAtMs == Long.MIN_VALUE || !input.startsWith(lastGateInput)) {
            return@synchronized 0L
        }
        val elapsed = nowMs - lastGateAtMs
        if (elapsed in 0L until minIntervalMs) minIntervalMs - elapsed else 0L
    }

    private fun recordGate(input: String, nowMs: Long) = synchronized(gateLock) {
        if (input.isEmpty()) {
            lastGateAtMs = Long.MIN_VALUE
            lastGateInput = ""
        } else {
            lastGateAtMs = nowMs
            lastGateInput = input
        }
    }

    /**
     * Runs suppression check, protocol-tag sanitization, inline mark live-trimming, and incremental
     * Markdown AST projection ONCE per throttled batch (intended for a background dispatcher).
     */
    fun projectStreamingReply(
        raw: String,
        isStreaming: Boolean,
        checkSuppressed: (String, Boolean) -> Boolean,
        sanitizeVisible: (String, Boolean) -> String,
        nowMs: Long = clockMs(),
    ): StreamingReplyProjection {
        recordGate(raw, nowMs)
        return synchronized(lock) {
            if (raw.isEmpty()) {
                reset()
                lastReplyProjection = StreamingReplyProjection.EMPTY
                return@synchronized StreamingReplyProjection.EMPTY
            }
            if (raw == lastReplyProjection.raw && !isStreaming && lastReplyProjection.document.blocks.isNotEmpty()) {
                return@synchronized lastReplyProjection
            }
            val suppressed = checkSuppressed(raw, isStreaming)
            if (suppressed) {
                lastReplyProjection = StreamingReplyProjection(
                    raw = raw,
                    suppressed = true,
                    visibleMarkdown = "",
                    document = ParsedRichDocument(emptyList(), emptyList()),
                )
                return@synchronized lastReplyProjection
            }
            val visible = sanitizeVisible(raw, isStreaming)
            val written = if (visible.isBlank()) "" else InlineMarkScanner.live(visible)
            val doc = if (written.isBlank()) ParsedRichDocument(emptyList(), emptyList()) else update(written)
            StreamingReplyProjection(raw = raw, suppressed = false, visibleMarkdown = visible, document = doc).also {
                lastReplyProjection = it
            }
        }
    }

    fun updateWithLiveScan(markdown: String, nowMs: Long = clockMs()): ParsedRichDocument {
        recordGate(markdown, nowMs)
        return synchronized(lock) {
            if (markdown.isEmpty()) {
                reset()
                return@synchronized lastDocument
            }
            update(InlineMarkScanner.live(markdown))
        }
    }

    fun update(markdown: String): ParsedRichDocument = synchronized(lock) {
        if (markdown == lastMarkdown) return@synchronized lastDocument
        if (markdown.isEmpty()) {
            reset()
            return@synchronized lastDocument
        }
        reprojectCountForTests += 1L
        // The session takes backslashes away that marks depend on, so a text with one is parsed without it.
        if (!markdown.contains("::artifact-template") && !InlineMarkScanner.hasEscapes(markdown)) {
            val session = acquireRustSession()
            if (session != null) {
                val updated = runCatching {
                    if (markdown.startsWith(rustSessionMarkdown)) {
                        val delta = markdown.substring(rustSessionMarkdown.length)
                        totalParsedCharsForTests += delta.length
                        session.appendDelta(delta)
                    } else {
                        totalParsedCharsForTests += markdown.length
                        session.reset(markdown)
                    }
                    rustSessionMarkdown = markdown
                    val rustDoc = session.richSnapshot(RustRichMarkdownOptions())
                    val budgeted = budgetedGenUiFenceOffsets(markdown, streaming = true, initialBudget = initialBudget)
                    val blocks = resolveReferenceLinks(RustRichMarkdownBridge.projectToRichBlocks(rustDoc, markdown, 0, budgeted))
                    ParsedRichDocument(blocks = blocks, images = collectMarkdownImages(blocks))
                }.getOrNull()
                if (updated != null) {
                    lastMarkdown = markdown
                    lastDocument = updated
                    return@synchronized updated
                }
            }
        }
        if (!markdown.startsWith(lastMarkdown) || markdown.length < frozenLength) reset()

        val safeFreezeEnd = findSafeFreezeOffset(markdown, frozenLength)
        if (safeFreezeEnd > frozenLength) {
            val newlyFrozen = markdown.substring(frozenLength, safeFreezeEnd)
            totalParsedCharsForTests += newlyFrozen.length
            val parsedPrefix = parseRichBlocks(newlyFrozen, streaming = true, genUiBudget = remainingBudget)
                .map { shiftRichBlockOffset(it, frozenLength) }
            if (newlyFrozen.contains("genui", ignoreCase = true) ||
                newlyFrozen.contains("interactive-card", ignoreCase = true) ||
                newlyFrozen.contains("<details", ignoreCase = true)
            ) {
                remainingBudget = spendAssistantMarkdownGenUi(newlyFrozen, streaming = true, budget = remainingBudget)
            }
            frozenBlocks.addAll(parsedPrefix)
            frozenImages.addAll(collectMarkdownImages(parsedPrefix))
            frozenLength = safeFreezeEnd
        }

        val tail = if (frozenLength < markdown.length) markdown.substring(frozenLength) else ""
        val tailBlocks = if (tail.isEmpty()) emptyList() else {
            totalParsedCharsForTests += tail.length
            parseRichBlocks(tail, streaming = true, genUiBudget = remainingBudget)
                .map { shiftRichBlockOffset(it, frozenLength) }
        }
        val allBlocks = when {
            frozenBlocks.isEmpty() -> tailBlocks
            tailBlocks.isEmpty() -> frozenBlocks.toList()
            else -> ArrayList<RichBlock>(frozenBlocks.size + tailBlocks.size).apply {
                addAll(frozenBlocks)
                addAll(tailBlocks)
            }
        }
        val tailImages = collectMarkdownImages(tailBlocks)
        val allImages = when {
            frozenImages.isEmpty() -> tailImages
            tailImages.isEmpty() -> frozenImages.toList()
            else -> ArrayList<MarkdownImageRef>(frozenImages.size + tailImages.size).apply {
                addAll(frozenImages)
                addAll(tailImages)
            }
        }
        lastMarkdown = markdown
        lastDocument = ParsedRichDocument(blocks = allBlocks, images = allImages)
        lastDocument
    }

    fun close() {
        closed = true
        synchronized(gateLock) {
            lastGateAtMs = Long.MIN_VALUE
            lastGateInput = ""
        }
        synchronized(lock) {
            rustSession?.close()
            rustSession = null
            rustSessionAttempted = false
            rustSessionMarkdown = ""
            lastReplyProjection = StreamingReplyProjection.EMPTY
        }
    }

    private fun acquireRustSession(): RustStreamingMarkdownSession? {
        if (closed) return null
        if (!rustSessionAttempted) {
            rustSessionAttempted = true
            rustSession = RustRichMarkdownBridge.openStreamingSessionOrNull()
        }
        return rustSession
    }

    private fun reset() {
        rustSession?.let { runCatching { it.reset("") } }
        rustSessionMarkdown = ""
        lastMarkdown = ""
        frozenLength = 0
        frozenBlocks.clear()
        frozenImages.clear()
        remainingBudget = initialBudget
        lastDocument = ParsedRichDocument(emptyList(), emptyList())
    }

    companion object {
        internal const val STREAMING_REPROJECT_THROTTLE_MS: Long = 48L
    }
}

private fun findSafeFreezeOffset(markdown: String, startOffset: Int): Int {
    var cursor = startOffset
    var safeEnd = startOffset
    var fenceChar: Char? = null
    var fenceLen = 0
    var inDisplayMath = false
    var inHtmlComment = false
    var detailsDepth = 0

    while (cursor < markdown.length) {
        val nl = markdown.indexOf('\n', cursor)
        if (nl < 0) break
        val lineEnd = if (nl > cursor && markdown[nl - 1] == '\r') nl - 1 else nl
        val line = markdown.substring(cursor, lineEnd)
        val nextCursor = nl + 1

        when {
            fenceChar != null -> if (isClosingFence(line, fenceChar, fenceLen)) {
                fenceChar = null
                fenceLen = 0
            }
            inDisplayMath -> {
                val trimmed = line.trimEnd()
                if (trimmed.endsWith("$$") && !isEscapedClosingDollars(trimmed)) inDisplayMath = false
            }
            inHtmlComment -> {
                val closeIdx = line.indexOf("-->")
                if (closeIdx >= 0) {
                    inHtmlComment = false
                    val scan = scanDetailsAndComments(line.substring(closeIdx + 3), detailsDepth, false)
                    if (scan.ambiguous) return safeEnd
                    detailsDepth = scan.detailsDepth
                    inHtmlComment = scan.inHtmlComment
                }
            }
            else -> {
                val fence = MARKDOWN_FENCE_OPEN.matchEntire(line)
                val fenceMarker = fence?.groupValues?.get(1)
                if (fence != null && fenceMarker != null && !(fenceMarker[0] == '`' && fence.groupValues[2].contains('`'))) {
                    fenceChar = fenceMarker[0]
                    fenceLen = fenceMarker.length
                } else {
                    val mathMatch = if (detailsDepth == 0) DISPLAY_MATH_START.matchEntire(line) else null
                    if (mathMatch != null) {
                        val after = mathMatch.groupValues[1].trimEnd()
                        val singleLineClosed = after.endsWith("$$") && !isEscapedClosingDollars(after) && after.dropLast(2).trim().isNotEmpty()
                        if (!singleLineClosed) inDisplayMath = true
                    } else {
                        val scan = scanDetailsAndComments(line, detailsDepth, true)
                        if (scan.ambiguous) return safeEnd
                        detailsDepth = scan.detailsDepth
                        inHtmlComment = scan.inHtmlComment
                        if (!inHtmlComment && detailsDepth == 0 && line.isBlank() &&
                            nextCursor > startOffset && nextCursor < markdown.length
                        ) {
                            safeEnd = nextCursor
                        }
                    }
                }
            }
        }
        cursor = nextCursor
    }
    return safeEnd
}

private data class DetailsLineScan(
    val detailsDepth: Int,
    val inHtmlComment: Boolean,
    val ambiguous: Boolean = false,
)

private fun scanDetailsAndComments(
    line: String,
    startDepth: Int,
    allowBlockOpenAtZero: Boolean,
): DetailsLineScan {
    if (!line.contains('<') && !line.contains('`')) return DetailsLineScan(startDepth, false)
    var depth = startDepth
    var i = 0
    val n = line.length
    var leadingSpaces = 0
    while (leadingSpaces < n && leadingSpaces < 3 && line[leadingSpaces] == ' ') leadingSpaces++
    while (i < n) {
        when (line[i]) {
            '`' -> {
                var ticks = 0
                while (i + ticks < n && line[i + ticks] == '`') ticks++
                val closeIdx = findClosingBackticks(line, i + ticks, ticks)
                if (closeIdx < 0) return DetailsLineScan(depth, false, ambiguous = depth > 0)
                i = closeIdx + ticks
            }
            '<' -> {
                if (line.startsWith("<!--", i)) {
                    val closeComment = line.indexOf("-->", i + 4)
                    if (closeComment < 0) return DetailsLineScan(depth, inHtmlComment = true)
                    i = closeComment + 3
                } else {
                    val match = STREAM_DETAILS_TAG_AT.find(line.substring(i))
                    if (match != null) {
                        if (match.groupValues[1].isNotEmpty()) {
                            if (depth > 0) depth -= 1
                        } else if (depth > 0 || (allowBlockOpenAtZero && i == leadingSpaces)) {
                            depth += 1
                        }
                        i += match.value.length
                    } else {
                        i++
                    }
                }
            }
            else -> i++
        }
    }
    return DetailsLineScan(depth, false)
}

private fun shiftRichBlockOffset(block: RichBlock, delta: Int): RichBlock {
    if (delta == 0) return block
    return when (block) {
        is RichBlock.Heading -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.Paragraph -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.ListBlock -> block.copy(
            sourceOffset = block.sourceOffset + delta,
            items = block.items.map { item -> item.copy(blocks = item.blocks.map { shiftRichBlockOffset(it, delta) }) },
        )
        is RichBlock.Quote -> block.copy(
            sourceOffset = block.sourceOffset + delta,
            children = block.children.map { shiftRichBlockOffset(it, delta) },
        )
        is RichBlock.Rule -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.Table -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.MathDisplay -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.Details -> block.copy(
            sourceOffset = block.sourceOffset + delta,
            children = block.children.map { shiftRichBlockOffset(it, delta) },
        )
        is RichBlock.ArtifactTemplate -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.Fence -> block.copy(sourceOffset = block.sourceOffset + delta)
    }
}
