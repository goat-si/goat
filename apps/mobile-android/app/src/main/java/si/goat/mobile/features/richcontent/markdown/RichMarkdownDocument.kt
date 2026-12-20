package si.goat.mobile.features.richcontent.markdown

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Forum
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.em
import androidx.compose.ui.unit.sp
import androidx.compose.foundation.layout.size
import si.goat.mobile.R
import si.goat.mobile.features.richcontent.LocalRichContentScope
import si.goat.mobile.features.richcontent.RichContentScope
import si.goat.mobile.features.richcontent.genui.card.spendAssistantMarkdownGenUi
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.math.NativeMathBlock
import si.goat.mobile.features.richcontent.math.rememberInlineMathContent
import si.goat.mobile.features.richcontent.media.MarkdownImageRef
import si.goat.mobile.features.richcontent.media.RichMarkdownImage
import si.goat.mobile.navigation.GoatDeepLink
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.navigation.open
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Parsed document payload cached across 120Hz LazyColumn scroll recycles and produced incrementally
 * during append-only streaming.
 */
internal data class ParsedRichDocument(
    val blocks: List<RichBlock>,
    val images: List<MarkdownImageRef>,
)

/**
 * Bounded cross-scroll LRU cache for settled [RichMarkdownDocument] parses so 120Hz LazyColumn
 * recycling hits memory in O(1) instead of re-parsing full Markdown + inline image lists on scroll.
 */
internal object RichMarkdownBlockCache {
    internal const val MAX_ENTRIES: Int = 256
    internal const val MAX_CACHED_CHARS: Int = 65_536

    private data class CacheKey(
        val markdown: String,
        val genUiBudget: GenUiBudget,
    )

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
        synchronized(lock) {
            lru[key]?.let { return it }
        }
        val blocks = parseRichBlocks(markdown, streaming = false, genUiBudget = genUiBudget)
        val parsed = ParsedRichDocument(blocks = blocks, images = collectMarkdownImages(blocks))
        synchronized(lock) {
            parseCount += 1L
            lru[key] = parsed
        }
        return parsed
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
 *
 * Delegates to Rust `StreamingMarkdownSession` (`LANE-RS-7`) when the native UniFFI library is
 * available (and no Android-only `::artifact-template` directive is present). In pure-JVM /
 * Robolectric unit tests without `.so`, falls back cleanly to the O(L) frozen-prefix incremental
 * parser with exact [RichBlock.sourceOffset] and [GenUiBudget] accounting.
 */
internal class StreamingRichMarkdownParser(
    private val initialBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
) {
    private var lastMarkdown: String = ""
    private var frozenLength: Int = 0
    private val frozenBlocks = mutableListOf<RichBlock>()
    private val frozenImages = mutableListOf<MarkdownImageRef>()
    private var remainingBudget: GenUiBudget = initialBudget
    private var lastDocument: ParsedRichDocument = ParsedRichDocument(emptyList(), emptyList())
    private var rustSession: RustStreamingMarkdownSession? = null
    private var rustSessionAttempted: Boolean = false
    private var rustSessionMarkdown: String = ""

    internal var totalParsedCharsForTests: Long = 0L
        private set
    internal val frozenLengthForTests: Int
        get() = frozenLength

    fun update(markdown: String): ParsedRichDocument {
        if (markdown == lastMarkdown) return lastDocument
        if (markdown.isEmpty()) {
            reset()
            return lastDocument
        }
        if (!markdown.contains("::artifact-template")) {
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
                    val budgeted = collectBudgetedGenUiOffsets(markdown, streaming = true, genUiBudget = initialBudget)
                    val blocks = RustRichMarkdownBridge.projectToRichBlocks(
                        doc = rustDoc,
                        sourceMarkdown = markdown,
                        baseOffset = 0,
                        budgetedGenUiOffsets = budgeted,
                    )
                    ParsedRichDocument(blocks = blocks, images = collectMarkdownImages(blocks))
                }.getOrNull()
                if (updated != null) {
                    lastMarkdown = markdown
                    lastDocument = updated
                    return updated
                }
            }
        }
        if (!markdown.startsWith(lastMarkdown) || markdown.length < frozenLength) {
            reset()
        }

        val safeFreezeEnd = findSafeFreezeOffset(markdown, frozenLength)
        if (safeFreezeEnd > frozenLength) {
            val newlyFrozen = markdown.substring(frozenLength, safeFreezeEnd)
            totalParsedCharsForTests += newlyFrozen.length
            val parsedPrefix = parseRichBlocks(
                markdown = newlyFrozen,
                streaming = true,
                genUiBudget = remainingBudget,
            ).map { shiftRichBlockOffset(it, frozenLength) }
            if (newlyFrozen.contains("genui", ignoreCase = true) ||
                newlyFrozen.contains("interactive-card", ignoreCase = true) ||
                newlyFrozen.contains("<details", ignoreCase = true)
            ) {
                remainingBudget = spendAssistantMarkdownGenUi(
                    markdown = newlyFrozen,
                    streaming = true,
                    budget = remainingBudget,
                )
            }
            frozenBlocks.addAll(parsedPrefix)
            frozenImages.addAll(collectMarkdownImages(parsedPrefix))
            frozenLength = safeFreezeEnd
        }

        val tail = if (frozenLength < markdown.length) markdown.substring(frozenLength) else ""
        val tailBlocks = if (tail.isEmpty()) {
            emptyList()
        } else {
            totalParsedCharsForTests += tail.length
            parseRichBlocks(
                markdown = tail,
                streaming = true,
                genUiBudget = remainingBudget,
            ).map { shiftRichBlockOffset(it, frozenLength) }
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
        return lastDocument
    }

    fun close() {
        rustSession?.close()
        rustSession = null
        rustSessionAttempted = false
        rustSessionMarkdown = ""
    }

    private fun acquireRustSession(): RustStreamingMarkdownSession? {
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
            fenceChar != null -> {
                if (isClosingFence(line, fenceChar, fenceLen)) {
                    fenceChar = null
                    fenceLen = 0
                }
            }
            inDisplayMath -> {
                val trimmed = line.trimEnd()
                if (trimmed.endsWith("$$") && !isEscapedClosingDollars(trimmed)) {
                    inDisplayMath = false
                }
            }
            inHtmlComment -> {
                val closeIdx = line.indexOf("-->")
                if (closeIdx >= 0) {
                    inHtmlComment = false
                    val remainder = line.substring(closeIdx + 3)
                    val scan = scanDetailsAndComments(
                        line = remainder,
                        startDepth = detailsDepth,
                        allowBlockOpenAtZero = false,
                    )
                    if (scan.ambiguous) return safeEnd
                    detailsDepth = scan.detailsDepth
                    inHtmlComment = scan.inHtmlComment
                }
            }
            else -> {
                val fence = MARKDOWN_FENCE_OPEN.matchEntire(line)
                val fenceMarker = fence?.groupValues?.get(1)
                if (fence != null && fenceMarker != null &&
                    !(fenceMarker[0] == '`' && fence.groupValues[2].contains('`'))
                ) {
                    fenceChar = fenceMarker[0]
                    fenceLen = fenceMarker.length
                } else {
                    val mathMatch = if (detailsDepth == 0) DISPLAY_MATH_START.matchEntire(line) else null
                    if (mathMatch != null) {
                        val trimmedAfterOpen = mathMatch.groupValues[1].trimEnd()
                        val singleLineClosed = trimmedAfterOpen.endsWith("$$") &&
                            !isEscapedClosingDollars(trimmedAfterOpen) &&
                            trimmedAfterOpen.dropLast(2).trim().isNotEmpty()
                        if (!singleLineClosed) {
                            inDisplayMath = true
                        }
                    } else {
                        val scan = scanDetailsAndComments(
                            line = line,
                            startDepth = detailsDepth,
                            allowBlockOpenAtZero = true,
                        )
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

/**
 * Walks [line] left-to-right honoring inline code backtick spans and `<!-- ... -->` HTML comments
 * before matching `<details>` / `</details>` tags so comments or inline code never corrupt fold
 * depth during streaming prefix freeze.
 */
private fun scanDetailsAndComments(
    line: String,
    startDepth: Int,
    allowBlockOpenAtZero: Boolean,
): DetailsLineScan {
    if (!line.contains('<') && !line.contains('`')) {
        return DetailsLineScan(detailsDepth = startDepth, inHtmlComment = false)
    }
    var depth = startDepth
    var i = 0
    val n = line.length
    var leadingSpaces = 0
    while (leadingSpaces < n && leadingSpaces < 3 && line[leadingSpaces] == ' ') {
        leadingSpaces++
    }
    while (i < n) {
        when (line[i]) {
            '`' -> {
                var ticks = 0
                while (i + ticks < n && line[i + ticks] == '`') ticks++
                val closeIdx = findClosingBackticks(line, i + ticks, ticks)
                if (closeIdx < 0) {
                    // Unclosed inline code span while inside or opening a fold: bail out safely.
                    return DetailsLineScan(
                        detailsDepth = depth,
                        inHtmlComment = false,
                        ambiguous = depth > 0,
                    )
                }
                i = closeIdx + ticks
            }
            '<' -> {
                if (line.startsWith("<!--", i)) {
                    val closeComment = line.indexOf("-->", i + 4)
                    if (closeComment < 0) {
                        return DetailsLineScan(detailsDepth = depth, inHtmlComment = true)
                    }
                    i = closeComment + 3
                } else {
                    val match = STREAM_DETAILS_TAG_AT.find(line.substring(i))
                    if (match != null) {
                        val isClosing = match.groupValues[1].isNotEmpty()
                        if (isClosing) {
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
    return DetailsLineScan(detailsDepth = depth, inHtmlComment = false)
}

private fun shiftRichBlockOffset(block: RichBlock, delta: Int): RichBlock {
    if (delta == 0) return block
    return when (block) {
        is RichBlock.Heading -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.Paragraph -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.ListBlock -> block.copy(sourceOffset = block.sourceOffset + delta)
        is RichBlock.Quote -> block.copy(sourceOffset = block.sourceOffset + delta)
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

/**
 * True when an ancestor (such as [RichMarkdownDocument] or [si.goat.mobile.features.threads.detail.ThreadAssistantReader])
 * already owns a [SelectionContainer], preventing per-paragraph / per-cell nested SelectionContainer explosion.
 */
internal val LocalInsideSelectionContainer = staticCompositionLocalOf { false }

/**
 * A whole Markdown document drawn natively: the artifact viewer's markdown body (RN `GoatBotMarkdown`,
 * `ArtifactsBrowser.tsx:682-688`), assistant markdown (`AssistantMarkdownBlocks.tsx`), and attachment
 * previews. Fenced blocks go through [RichFenceBlock] (live-html, chart-json, mermaid, math, code),
 * `<details>` folds render via [MarkdownDetailsFold], `::artifact-template` cards render via
 * [ArtifactTemplateCard], `$$...$$` display math renders via [NativeMathBlock], and images go through
 * [RichMarkdownImage]. [visualScopeId] prefixes live visual ids like RN `visualScopeId`.
 */
@Composable
fun RichMarkdownDocument(
    markdown: String,
    modifier: Modifier = Modifier,
    streaming: Boolean = false,
    visualScopeId: String? = null,
    mathRenderingEnabled: Boolean = LocalRichContentScope.current?.mathRenderingEnabled ?: true,
    onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)? = LocalRichContentScope.current?.onUseArtifactTemplate,
    genUiBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
) {
    val streamingParser = remember(visualScopeId, genUiBudget) {
        StreamingRichMarkdownParser(initialBudget = genUiBudget)
    }
    DisposableEffect(streamingParser) {
        onDispose { streamingParser.close() }
    }
    val document = if (streaming) {
        remember(markdown, streamingParser) { streamingParser.update(markdown) }
    } else {
        remember(markdown, genUiBudget) { RichMarkdownBlockCache.getOrParse(markdown, genUiBudget) }
    }
    val blocks = document.blocks
    val images = document.images
    val alreadySelectable = LocalInsideSelectionContainer.current
    // Every block that draws Markdown text reads the document's math setting (RN passes it to the renderer,
    // EnrichedMarkdownText.tsx:314-317), not only the display-math block (N13-101).
    val renderBlocks: @Composable (Modifier) -> Unit = { contentModifier ->
        Column(contentModifier, verticalArrangement = Arrangement.spacedBy(10.dp)) {
            blocks.forEach { block ->
                key(block.sourceOffset, block::class) {
                    RichBlockView(
                        block = block,
                        streaming = streaming,
                        visualScopeId = visualScopeId,
                        gallery = images,
                        mathRenderingEnabled = mathRenderingEnabled,
                        onUseArtifactTemplate = onUseArtifactTemplate,
                    )
                }
            }
        }
    }
    CompositionLocalProvider(
        LocalDocumentMathRendering provides mathRenderingEnabled,
        LocalInsideSelectionContainer provides true,
    ) {
        if (alreadySelectable) {
            renderBlocks(modifier)
        } else {
            SelectionContainer(modifier) {
                renderBlocks(Modifier)
            }
        }
    }
}

/** The enclosing [RichMarkdownDocument]'s math setting; null outside one, where [MarkdownText] reads the scope. */
private val LocalDocumentMathRendering = staticCompositionLocalOf<Boolean?> { null }

private fun collectMarkdownImages(blocks: List<RichBlock>): List<MarkdownImageRef> = buildList {
    for (block in blocks) {
        when (block) {
            is RichBlock.Paragraph -> findInlineImages(block.text).forEach {
                add(MarkdownImageRef(it.source, it.alt, it.title))
            }
            is RichBlock.Details -> addAll(collectMarkdownImages(block.children))
            else -> Unit
        }
    }
}

@Composable
private fun RichBlockView(
    block: RichBlock,
    streaming: Boolean,
    visualScopeId: String?,
    gallery: List<MarkdownImageRef>,
    mathRenderingEnabled: Boolean,
    onUseArtifactTemplate: ((CodexArtifactTemplate) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val body = MaterialTheme.typography.bodyLarge.copy(color = colors.foreground)
    when (block) {
        is RichBlock.Heading -> {
            val headingSize = HEADING_SIZES.getOrElse(block.level - 1) { 15.sp }
            MarkdownText(
                block.text,
                body.copy(
                    fontSize = headingSize,
                    lineHeight = (headingSize.value * 1.32f).sp,
                    fontWeight = FontWeight.Bold,
                    letterSpacing = if (block.level <= 2) (-0.3).sp else TextStyle.Default.letterSpacing,
                ),
            )
        }
        is RichBlock.Paragraph -> ParagraphView(block.text, body, gallery)
        is RichBlock.ListBlock -> Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
            block.items.forEachIndexed { index, item ->
                Row {
                    Text(
                        text = if (block.ordered) "${block.start + index}." else "\u2022",
                        style = body.copy(color = colors.foregroundMuted),
                        modifier = Modifier.widthIn(min = 22.dp),
                    )
                    MarkdownText(item, body, Modifier.weight(1f))
                }
            }
        }
        is RichBlock.Quote -> Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(colors.border, RoundedCornerShape(2.dp)))
            MarkdownText(block.text, body.copy(color = colors.foregroundMuted), Modifier.padding(start = 10.dp))
        }
        is RichBlock.Rule -> HorizontalDivider(color = colors.divider, thickness = GoatTokens.BorderWidth)
        is RichBlock.Table -> TableView(block, body)
        is RichBlock.MathDisplay -> if (mathRenderingEnabled) {
            NativeMathBlock(tex = block.tex, fallbackCode = block.tex)
        } else {
            MarkdownText(block.rawSource, body)
        }
        is RichBlock.Details -> MarkdownDetailsFold(
            summary = block.summary,
            initiallyOpen = block.open,
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                block.children.forEach { child ->
                    RichBlockView(
                        block = child,
                        streaming = streaming,
                        visualScopeId = visualScopeId,
                        gallery = gallery,
                        mathRenderingEnabled = mathRenderingEnabled,
                        onUseArtifactTemplate = onUseArtifactTemplate,
                    )
                }
            }
        }
        is RichBlock.ArtifactTemplate -> ArtifactTemplateCard(
            template = block.template,
            onUse = onUseArtifactTemplate,
        )
        is RichBlock.Fence -> RichFenceBlock(
            fence = block,
            streaming = streaming,
            visualScopeId = visualScopeId,
            mathRenderingEnabled = mathRenderingEnabled,
        )
    }
}

private val HEADING_SIZES = listOf(24.sp, 20.sp, 17.sp, 16.sp, 15.sp, 15.sp)

@Composable
private fun ParagraphView(text: String, style: TextStyle, gallery: List<MarkdownImageRef>) {
    val images = remember(text) { findInlineImages(text) }
    if (images.isEmpty()) {
        MarkdownText(text, style)
        return
    }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        var cursor = 0
        images.forEach { image ->
            val before = text.substring(cursor, image.range.first).trim()
            if (before.isNotEmpty()) MarkdownText(before, style)
            RichMarkdownImage(MarkdownImageRef(image.source, image.alt, image.title), gallery = gallery)
            cursor = image.range.last + 1
        }
        val after = text.substring(cursor).trim()
        if (after.isNotEmpty()) MarkdownText(after, style)
    }
}

@Composable
private fun TableView(table: RichBlock.Table, style: TextStyle) {
    val colors = GoatTheme.colors
    val columns = maxOf(table.header.size, table.rows.maxOfOrNull { it.size } ?: 0)
    if (columns == 0) return
    val allRows = remember(table.header, table.rows) { listOf(table.header) + table.rows }
    val rowCount = allRows.size
    val shape = RoundedCornerShape(10.dp)
    Box(
        Modifier
            .clip(shape)
            .border(GoatTokens.BorderWidth, colors.border, shape)
            .horizontalScroll(rememberScrollState()),
    ) {
        Layout(
            content = {
                // 1. Row background surfaces (indices 0 until rowCount)
                for (rowIndex in 0 until rowCount) {
                    Box(Modifier.background(if (rowIndex == 0) colors.groupedCard else colors.card))
                }
                // 2. Row horizontal dividers (indices rowCount until 2 * rowCount - 1)
                for (rowIndex in 0 until (rowCount - 1)) {
                    Box(Modifier.background(colors.divider))
                }
                // 3. Synchronized table cells in row-major order
                allRows.forEachIndexed { rowIndex, row ->
                    for (column in 0 until columns) {
                        val alignment = table.alignments.getOrElse(column) { TableColumnAlignment.START }
                        val textAlign = when (alignment) {
                            TableColumnAlignment.START -> TextAlign.Start
                            TableColumnAlignment.CENTER -> TextAlign.Center
                            TableColumnAlignment.END -> TextAlign.End
                        }
                        val cellAlignment = when (alignment) {
                            TableColumnAlignment.START -> Alignment.CenterStart
                            TableColumnAlignment.CENTER -> Alignment.Center
                            TableColumnAlignment.END -> Alignment.CenterEnd
                        }
                        Box(
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                            contentAlignment = cellAlignment,
                        ) {
                            MarkdownText(
                                text = row.getOrElse(column) { "" },
                                style = style.copy(
                                    fontWeight = if (rowIndex == 0) FontWeight.SemiBold else style.fontWeight,
                                    textAlign = textAlign,
                                ),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                    }
                }
            },
        ) { measurables, _ ->
            val minColPx = 96.dp.roundToPx()
            val maxColPx = 240.dp.roundToPx()
            val dividerPx = GoatTokens.BorderWidth.roundToPx().coerceAtLeast(1)
            val dividerOffset = rowCount
            val cellOffset = rowCount + (rowCount - 1).coerceAtLeast(0)

            val colWidths = IntArray(columns) { col ->
                var maxWidth = minColPx
                for (rowIndex in 0 until rowCount) {
                    val intrinsic = measurables[cellOffset + rowIndex * columns + col]
                        .maxIntrinsicWidth(Int.MAX_VALUE)
                    if (intrinsic > maxWidth) maxWidth = intrinsic
                }
                maxWidth.coerceIn(minColPx, maxColPx)
            }

            val totalWidth = colWidths.sum()
            val cellPlaceables = Array(rowCount) { rowIndex ->
                Array(columns) { col ->
                    measurables[cellOffset + rowIndex * columns + col].measure(
                        Constraints(
                            minWidth = colWidths[col],
                            maxWidth = colWidths[col],
                            minHeight = 0,
                            maxHeight = Constraints.Infinity,
                        ),
                    )
                }
            }
            val rowHeights = IntArray(rowCount) { rowIndex ->
                cellPlaceables[rowIndex].maxOfOrNull { it.height } ?: 0
            }
            val bgPlaceables = Array(rowCount) { rowIndex ->
                measurables[rowIndex].measure(Constraints.fixed(totalWidth, rowHeights[rowIndex]))
            }
            val dividerPlaceables = Array((rowCount - 1).coerceAtLeast(0)) { idx ->
                measurables[dividerOffset + idx].measure(Constraints.fixed(totalWidth, dividerPx))
            }
            val totalHeight = rowHeights.sum() + dividerPlaceables.size * dividerPx

            layout(totalWidth, totalHeight) {
                var y = 0
                for (rowIndex in 0 until rowCount) {
                    val rowHeight = rowHeights[rowIndex]
                    bgPlaceables[rowIndex].placeRelative(0, y)
                    var x = 0
                    for (col in 0 until columns) {
                        val cell = cellPlaceables[rowIndex][col]
                        val cellY = y + ((rowHeight - cell.height) / 2).coerceAtLeast(0)
                        cell.placeRelative(x, cellY)
                        x += colWidths[col]
                    }
                    y += rowHeight
                    if (rowIndex < dividerPlaceables.size) {
                        dividerPlaceables[rowIndex].placeRelative(0, y)
                        y += dividerPx
                    }
                }
            }
        }
    }
}

/**
 * Inline Markdown with clickable links: web links open the browser, app links open their route,
 * and workspace file links open [si.goat.mobile.navigation.GoatRoute.ThreadFile] only when
 * `navigator.canOpen(GoatRouteName.ThreadFile)` and the enclosing [RichContentScope] has a thread.
 */
@Composable
internal fun MarkdownText(text: String, style: TextStyle, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val navigator = LocalGoatNavigator.current
    val scope = LocalRichContentScope.current
    val allowFileLinks = canOpenMarkdownFileLinks(navigator, scope)
    val mathEnabled = LocalDocumentMathRendering.current ?: scope?.mathRenderingEnabled ?: true
    var unavailableThread by remember { mutableStateOf<ThreadLinkTarget?>(null) }
    val annotated = remember(text, colors, allowFileLinks, navigator, scope, mathEnabled) {
        val parsed = inlineMarkdown(
            text = text,
            colors = InlineMarkdownColors(colors.link, colors.foreground, colors.groupedCard),
            allowFileLinks = allowFileLinks,
            canOpenAppLink = navigator::canOpenLink,
            canOpenThreadLink = { threadId -> navigator.canOpenThreadLink(threadId, scope?.environmentId) },
            mathEnabled = mathEnabled,
        )
        withClickableLinks(parsed) { href ->
            openMarkdownLink(context, navigator, scope, href) { target -> unavailableThread = target }
        }
    }
    val formulas = remember(annotated) {
        annotated.getStringAnnotations(INLINE_MATH_TAG, 0, annotated.length).map { it.item }
    }
    val inlineMath = rememberInlineMathContent(formulas, style.fontSize, colors.foreground)
    val threadChipLabels = remember(annotated) {
        annotated.getStringAnnotations(THREAD_CHIP_TAG, 0, annotated.length).map { it.item }.distinct()
    }
    val inlineContent = remember(inlineMath, threadChipLabels, colors) {
        if (threadChipLabels.isEmpty()) {
            inlineMath
        } else {
            inlineMath + threadChipLabels.associate { label ->
                val clipped = if (label.length > 28) label.take(27) + "…" else label
                val weightedEm = clipped.sumOf { ch -> if (isCjkOrHangulChar(ch)) 1.05 else 0.62 }.toFloat()
                val widthEm = (weightedEm + 2.6f).coerceIn(4.2f, 22.0f).em
                (THREAD_CHIP_ID_PREFIX + label) to InlineTextContent(
                    placeholder = Placeholder(
                        width = widthEm,
                        height = 1.45.em,
                        placeholderVerticalAlign = PlaceholderVerticalAlign.TextCenter,
                    ),
                ) {
                    Surface(
                        shape = RoundedCornerShape(6.dp),
                        color = colors.groupedCard,
                        border = androidx.compose.foundation.BorderStroke(GoatTokens.BorderWidth, colors.border),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Forum,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(12.dp),
                            )
                            Text(
                                text = clipped,
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                }
            }
        }
    }
    if (LocalInsideSelectionContainer.current) {
        Text(annotated, style = style, inlineContent = inlineContent, modifier = modifier)
    } else {
        SelectionContainer(modifier) { Text(annotated, style = style, inlineContent = inlineContent) }
    }
    unavailableThread?.let { target ->
        // RN onMarkdownLinkPress (useThreadFeedMarkdown.tsx:183-189): a link that resolves to no single thread opens nothing.
        AlertDialog(
            onDismissRequest = { unavailableThread = null },
            title = { Text(stringResource(R.string.rich_thread_link_unavailable_title)) },
            text = {
                Text(
                    stringResource(
                        if (target == ThreadLinkTarget.Ambiguous) R.string.rich_thread_link_ambiguous else R.string.rich_thread_link_unplaced,
                    ),
                )
            },
            confirmButton = {
                TextButton(onClick = { unavailableThread = null }) { Text(stringResource(R.string.action_ok)) }
            },
        )
    }
}

internal fun canOpenMarkdownFileLinks(navigator: GoatNavigator, scope: RichContentScope?): Boolean =
    navigator.canOpen(GoatRouteName.ThreadFile) &&
        scope != null &&
        scope.environmentId.isNotBlank() &&
        !scope.threadId.isNullOrBlank()

private fun withClickableLinks(text: AnnotatedString, onClick: (String) -> Unit): AnnotatedString {
    val links = text.getStringAnnotations(LINK_TAG, 0, text.length)
    if (links.isEmpty()) return text
    return AnnotatedString.Builder().apply {
        var cursor = 0
        links.forEach { link ->
            append(text.subSequence(cursor, link.start))
            withLink(LinkAnnotation.Clickable(link.item) { onClick(link.item) }) {
                append(text.subSequence(link.start, link.end))
            }
            cursor = link.end
        }
        append(text.subSequence(cursor, text.length))
    }.toAnnotatedString()
}

private fun openMarkdownLink(
    context: android.content.Context,
    navigator: GoatNavigator,
    scope: RichContentScope?,
    href: String,
    onThreadUnavailable: (ThreadLinkTarget) -> Unit,
) {
    if (href.startsWith("http://", ignoreCase = true) || href.startsWith("https://", ignoreCase = true)) {
        runCatching {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(href)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        }
        return
    }
    openInAppMarkdownLink(navigator, scope, href, onThreadUnavailable)
}

/**
 * Opens a link that stays in the app. A thread link resolves as RN's `resolveMobileThreadLink` does against the
 * threads the phone holds ([resolveThreadLink]) and selects that thread, or reports an ambiguous or unplaced target
 * to [onThreadUnavailable] and opens nothing (N10-201). An app link opens its route, a workspace file link the file
 * viewer. False when nothing here opened.
 */
internal fun openInAppMarkdownLink(
    navigator: GoatNavigator,
    scope: RichContentScope?,
    href: String,
    onThreadUnavailable: (ThreadLinkTarget) -> Unit,
): Boolean {
    val threadId = parseThreadLinkHref(href)
    if (threadId != null) {
        if (scope == null || !navigator.canOpenThreadLink(threadId, scope.environmentId)) return false
        val target = resolveThreadLink(
            environmentId = scope.environmentId,
            threadId = threadId,
            contextThreadId = scope.threadId,
            refs = scope.host.heldThreadRefs(),
            placeTurnThread = scope.placeTurnThread,
        )
        if (target !is ThreadLinkTarget.Thread) {
            onThreadUnavailable(target)
            return false
        }
        return navigator.selectDetail(threadLinkRoute(target.ref.threadId, target.ref.environmentId))
    }
    val appLink = GoatDeepLink.parse(href)
    if (appLink != null) {
        return navigator.canOpenLink(appLink) && navigator.open(appLink)
    }
    if (canOpenMarkdownFileLinks(navigator, scope)) {
        val route = resolveMarkdownFileLinkRoute(
            href = href,
            environmentId = scope?.environmentId,
            threadId = scope?.threadId,
        )
        if (route != null) {
            return navigator.navigate(route)
        }
    }
    return false
}
