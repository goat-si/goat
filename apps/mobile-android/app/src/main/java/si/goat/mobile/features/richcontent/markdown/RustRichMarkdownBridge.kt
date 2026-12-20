package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.core.UniFFINativeClientBridge
import si.goat.mobile.core.UniFFIReflectionSupport
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.navigation.GoatDeepLink

/** Options mirror of Rust `FfiRichMarkdownOptions` (`LANE-RS-7`). */
internal data class RustRichMarkdownOptions(
    val maskFrontmatter: Boolean = true,
    val enableDetails: Boolean = true,
    val enableMath: Boolean = true,
    val enableGithubAlerts: Boolean = true,
)

/** Span mirror of Rust `FfiMarkdownSpan` (half-open UTF-8 bytes & UTF-16 code units). */
internal data class RustMarkdownSpan(
    val byteStart: Long = 0L,
    val byteEnd: Long = 0L,
    val utf16Start: Long = 0L,
    val utf16End: Long = 0L,
)

internal enum class RustRichMarkdownRunKind {
    TEXT,
    CODE,
    SOFT_BREAK,
    HARD_BREAK,
    IMAGE,
    INLINE_MATH,
    DISPLAY_MATH,
}

internal enum class RustMarkdownLinkKind {
    INLINE,
    AUTOLINK,
    IMAGE,
}

internal data class RustRichMarkdownInlineRun(
    val kind: RustRichMarkdownRunKind,
    val styleMask: Int = 0,
    val linkIndex: Int? = null,
    val imageIndex: Int? = null,
    val mathIndex: Int? = null,
    val displayUtf16Start: Int = 0,
    val displayUtf16End: Int = 0,
)

internal data class RustMarkdownLink(
    val kind: RustMarkdownLinkKind,
    val href: String,
    val title: String? = null,
    val isBlocked: Boolean = false,
)

internal data class RustRichMarkdownMathRange(
    val displayMode: Boolean,
    val tex: String,
)

internal data class RustRichMarkdownText(
    val text: String,
    val runs: List<RustRichMarkdownInlineRun> = emptyList(),
    val links: List<RustMarkdownLink> = emptyList(),
    val mathRanges: List<RustRichMarkdownMathRange> = emptyList(),
)

internal data class RustRichMarkdownTableCell(
    val text: RustRichMarkdownText,
    val span: RustMarkdownSpan = RustMarkdownSpan(),
)

internal sealed interface RustRichMarkdownNodeKind {
    data class Paragraph(val text: RustRichMarkdownText) : RustRichMarkdownNodeKind
    data class Heading(val level: Int, val setext: Boolean, val text: RustRichMarkdownText) : RustRichMarkdownNodeKind
    data class CodeBlock(
        val fenced: Boolean,
        val fenceClosed: Boolean,
        val info: String,
        val language: String?,
        val code: String,
    ) : RustRichMarkdownNodeKind
    data class BlockQuote(val alert: String? = null) : RustRichMarkdownNodeKind
    data class ListBlock(
        val ordered: Boolean,
        val start: Int,
        val tight: Boolean,
        val marker: String,
    ) : RustRichMarkdownNodeKind
    data class ListItem(val checked: Boolean? = null) : RustRichMarkdownNodeKind
    data class Table(
        val alignments: List<TableColumnAlignment>,
        val header: List<RustRichMarkdownTableCell>,
        val rows: List<List<RustRichMarkdownTableCell>>,
    ) : RustRichMarkdownNodeKind
    data object ThematicBreak : RustRichMarkdownNodeKind
    data class MathBlock(val tex: String, val raw: String, val closed: Boolean) : RustRichMarkdownNodeKind
    data class Details(
        val summary: String?,
        val summaryText: RustRichMarkdownText?,
        val open: Boolean,
        val closed: Boolean,
    ) : RustRichMarkdownNodeKind
}

internal data class RustRichMarkdownBlockNode(
    val parent: Int?,
    val depth: Int,
    val span: RustMarkdownSpan,
    val kind: RustRichMarkdownNodeKind,
)

internal data class RustRichMarkdownBlock(
    val id: Long,
    val span: RustMarkdownSpan,
    val nodes: List<RustRichMarkdownBlockNode>,
)

internal data class RustRichMarkdownDocument(
    val blocks: List<RustRichMarkdownBlock>,
)

/** Abstraction over Rust `StreamingMarkdownSession` (`LANE-RS-7`) for streaming assistant feeds. */
internal interface RustStreamingMarkdownSession {
    fun appendDelta(chunk: String)
    fun reset(fullText: String)
    fun richSnapshot(options: RustRichMarkdownOptions = RustRichMarkdownOptions()): RustRichMarkdownDocument
    fun close()
}

/**
 * Canonical bridge to Rust `markdown_ffi` (`LANE-RS-7`: `parse_rich_markdown_with_options`,
 * `default_rich_markdown_options`, and `StreamingMarkdownSession`).
 *
 * Routes production Android builds through UniFFI `expo.modules.goatpenrs.core.*` while returning
 * `null` cleanly in pure-JVM / Robolectric unit tests where `libgoat2_client_ffi.so` is absent.
 */
internal object RustRichMarkdownBridge {
    private const val TOP_LEVEL_CLASS: String = "${UniFFINativeClientBridge.PKG}.Goat_client_coreKt"
    private const val OPTIONS_CLASS: String = "${UniFFINativeClientBridge.PKG}.FfiRichMarkdownOptions"
    private const val SESSION_CLASS: String = "${UniFFINativeClientBridge.PKG}.StreamingMarkdownSession"

    internal const val STYLE_STRONG: Int = 1
    internal const val STYLE_EMPHASIS: Int = 2
    internal const val STYLE_STRIKETHROUGH: Int = 4
    internal const val STYLE_CODE: Int = 8

    @Volatile
    private var runtimeParserOverride: ((String, RustRichMarkdownOptions) -> RustRichMarkdownDocument?)? = null

    @Volatile
    private var streamingSessionFactoryOverride: (() -> RustStreamingMarkdownSession?)? = null

    internal fun setRuntimeParserOverrideForTests(
        parser: ((String, RustRichMarkdownOptions) -> RustRichMarkdownDocument?)?,
    ) {
        runtimeParserOverride = parser
    }

    internal fun setStreamingSessionFactoryOverrideForTests(
        factory: (() -> RustStreamingMarkdownSession?)?,
    ) {
        streamingSessionFactoryOverride = factory
    }

    internal fun resetForTests() {
        runtimeParserOverride = null
        streamingSessionFactoryOverride = null
    }

    fun parseRichMarkdownOrNull(
        markdown: String,
        options: RustRichMarkdownOptions = RustRichMarkdownOptions(),
    ): RustRichMarkdownDocument? {
        runtimeParserOverride?.let { return it(markdown, options) }
        if (!UniFFINativeClientBridge.isAvailable()) return null
        val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS) ?: return null
        if (UniFFIReflectionSupport.findMethod(topLevel, "parseRichMarkdownWithOptions", 2) == null) {
            return null
        }
        return runCatching {
            val ffiOptions = buildFfiOptions(topLevel, options) ?: return@runCatching null
            val ffiDoc = UniFFIReflectionSupport.invokeStatic(
                topLevel,
                "parseRichMarkdownWithOptions",
                markdown,
                ffiOptions,
            ) ?: return@runCatching null
            readFfiDocument(ffiDoc)
        }.getOrNull()
    }

    fun openStreamingSessionOrNull(): RustStreamingMarkdownSession? {
        streamingSessionFactoryOverride?.let { return it() }
        if (!UniFFINativeClientBridge.isAvailable()) return null
        val topLevel = UniFFIReflectionSupport.loadClassOrNull(TOP_LEVEL_CLASS) ?: return null
        val sessionClass = UniFFIReflectionSupport.loadClassOrNull(SESSION_CLASS) ?: return null
        if (UniFFIReflectionSupport.findMethod(sessionClass, "richSnapshot", 1) == null) return null
        return runCatching {
            val handle = UniFFIReflectionSupport.constructRecord(sessionClass)
            UniFFIStreamingMarkdownSession(handle, topLevel)
        }.getOrNull()
    }

    fun parseRichBlocksOrNull(
        markdown: String,
        baseOffset: Int,
        budgetedGenUiOffsets: Set<Int>,
        options: RustRichMarkdownOptions = RustRichMarkdownOptions(),
    ): List<RichBlock>? {
        val doc = parseRichMarkdownOrNull(markdown, options) ?: return null
        return projectToRichBlocks(doc, markdown, baseOffset, budgetedGenUiOffsets)
    }

    fun extractOpenFenceCode(doc: RustRichMarkdownDocument): String? {
        val lastBlock = doc.blocks.lastOrNull() ?: return null
        for (i in lastBlock.nodes.indices.reversed()) {
            val kind = lastBlock.nodes[i].kind
            if (kind is RustRichMarkdownNodeKind.CodeBlock) {
                return if (kind.fenced && !kind.fenceClosed) kind.code else null
            }
        }
        return null
    }

    fun parseInlineToAnnotatedStringOrNull(
        text: String,
        colors: InlineMarkdownColors,
        allowFileLinks: Boolean,
        canOpenAppLink: (GoatDeepLink) -> Boolean,
        canOpenThreadLink: (String) -> Boolean,
        mathEnabled: Boolean,
    ): AnnotatedString? {
        val doc = parseRichMarkdownOrNull(
            markdown = text,
            options = RustRichMarkdownOptions(
                maskFrontmatter = false,
                enableDetails = false,
                enableMath = mathEnabled,
                enableGithubAlerts = false,
            ),
        ) ?: return null
        if (doc.blocks.isEmpty()) return AnnotatedString("")
        val builder = AnnotatedString.Builder()
        var paragraphCount = 0
        for (block in doc.blocks) {
            if (block.nodes.size != 1) return null
            val kind = block.nodes[0].kind as? RustRichMarkdownNodeKind.Paragraph ?: return null
            if (paragraphCount > 0) builder.append("\n\n")
            appendRustRichText(
                builder = builder,
                richText = kind.text,
                colors = colors,
                allowFileLinks = allowFileLinks,
                canOpenAppLink = canOpenAppLink,
                canOpenThreadLink = canOpenThreadLink,
                mathEnabled = mathEnabled,
            )
            paragraphCount++
        }
        return builder.toAnnotatedString()
    }

    fun projectToRichBlocks(
        doc: RustRichMarkdownDocument,
        sourceMarkdown: String,
        baseOffset: Int,
        budgetedGenUiOffsets: Set<Int>,
    ): List<RichBlock> {
        val out = ArrayList<RichBlock>(doc.blocks.size)
        for (block in doc.blocks) {
            if (block.nodes.isEmpty()) continue
            val childrenByParent = HashMap<Int?, MutableList<Int>>()
            for (idx in block.nodes.indices) {
                val parent = block.nodes[idx].parent
                childrenByParent.getOrPut(parent) { ArrayList() }.add(idx)
            }
            val roots = childrenByParent[null].orEmpty().ifEmpty { listOf(0) }
            for (rootIdx in roots) {
                projectNode(
                    nodes = block.nodes,
                    childrenByParent = childrenByParent,
                    nodeIndex = rootIdx,
                    sourceMarkdown = sourceMarkdown,
                    baseOffset = baseOffset,
                    budgetedGenUiOffsets = budgetedGenUiOffsets,
                    out = out,
                )
            }
        }
        return out
    }

    private fun projectNode(
        nodes: List<RustRichMarkdownBlockNode>,
        childrenByParent: Map<Int?, List<Int>>,
        nodeIndex: Int,
        sourceMarkdown: String,
        baseOffset: Int,
        budgetedGenUiOffsets: Set<Int>,
        out: MutableList<RichBlock>,
    ) {
        val node = nodes.getOrNull(nodeIndex) ?: return
        val offset = baseOffset + node.span.utf16Start.toInt().coerceAtLeast(0)
        when (val kind = node.kind) {
            is RustRichMarkdownNodeKind.Heading -> {
                val raw = extractInlineText(kind.text, node.span, sourceMarkdown, stripHeadingPrefix = true)
                out += RichBlock.Heading(
                    level = kind.level.coerceIn(1, 6),
                    text = raw,
                    sourceOffset = offset,
                )
            }
            is RustRichMarkdownNodeKind.Paragraph -> {
                val raw = extractInlineText(kind.text, node.span, sourceMarkdown, stripHeadingPrefix = false)
                out += RichBlock.Paragraph(text = raw, sourceOffset = offset)
            }
            is RustRichMarkdownNodeKind.CodeBlock -> {
                out += RichBlock.Fence(
                    info = kind.info.trim(),
                    code = kind.code,
                    closed = !kind.fenced || kind.fenceClosed,
                    sourceOffset = offset,
                    budgetedGenUi = offset in budgetedGenUiOffsets,
                )
            }
            is RustRichMarkdownNodeKind.BlockQuote -> {
                val childTexts = collectDescendantProseLines(nodes, childrenByParent, nodeIndex, sourceMarkdown)
                val body = childTexts.joinToString("\n").trim()
                val text = if (!kind.alert.isNullOrBlank() && body.isNotEmpty()) {
                    "[!${kind.alert.uppercase()}]\n$body"
                } else {
                    body
                }
                if (text.isNotEmpty()) {
                    out += RichBlock.Quote(text = text, sourceOffset = offset)
                }
            }
            is RustRichMarkdownNodeKind.ListBlock -> {
                val items = ArrayList<String>()
                for (childIdx in childrenByParent[nodeIndex].orEmpty()) {
                    val itemNode = nodes.getOrNull(childIdx) ?: continue
                    val itemKind = itemNode.kind as? RustRichMarkdownNodeKind.ListItem ?: continue
                    val lines = collectListItemLines(nodes, childrenByParent, childIdx, sourceMarkdown)
                    val joined = lines.joinToString("\n").trim()
                    val prefixed = when (itemKind.checked) {
                        true -> "[x] $joined"
                        false -> "[ ] $joined"
                        null -> joined
                    }
                    if (prefixed.isNotEmpty()) items += prefixed
                }
                if (items.isNotEmpty()) {
                    out += RichBlock.ListBlock(
                        ordered = kind.ordered,
                        start = kind.start.coerceAtLeast(1),
                        items = items,
                        sourceOffset = offset,
                    )
                }
            }
            is RustRichMarkdownNodeKind.Table -> {
                val header = kind.header.map { cell ->
                    extractInlineText(cell.text, cell.span, sourceMarkdown, stripHeadingPrefix = false)
                }
                val rows = kind.rows.map { row ->
                    row.map { cell ->
                        extractInlineText(cell.text, cell.span, sourceMarkdown, stripHeadingPrefix = false)
                    }
                }
                out += RichBlock.Table(
                    header = header,
                    rows = rows,
                    sourceOffset = offset,
                    alignments = kind.alignments,
                )
            }
            RustRichMarkdownNodeKind.ThematicBreak -> {
                out += RichBlock.Rule(sourceOffset = offset)
            }
            is RustRichMarkdownNodeKind.MathBlock -> {
                out += RichBlock.MathDisplay(
                    tex = kind.tex,
                    rawSource = kind.raw,
                    sourceOffset = offset,
                )
            }
            is RustRichMarkdownNodeKind.Details -> {
                val childBlocks = mutableListOf<RichBlock>()
                for (childIdx in childrenByParent[nodeIndex].orEmpty()) {
                    projectNode(
                        nodes = nodes,
                        childrenByParent = childrenByParent,
                        nodeIndex = childIdx,
                        sourceMarkdown = sourceMarkdown,
                        baseOffset = baseOffset,
                        budgetedGenUiOffsets = budgetedGenUiOffsets,
                        out = childBlocks,
                    )
                }
                val summary = kind.summary ?: kind.summaryText?.text.orEmpty()
                val body = sliceSourceUtf16(sourceMarkdown, node.span)
                out += RichBlock.Details(
                    summary = summary,
                    body = body,
                    open = kind.open,
                    children = childBlocks,
                    sourceOffset = offset,
                )
            }
            is RustRichMarkdownNodeKind.ListItem -> {
                for (childIdx in childrenByParent[nodeIndex].orEmpty()) {
                    projectNode(
                        nodes = nodes,
                        childrenByParent = childrenByParent,
                        nodeIndex = childIdx,
                        sourceMarkdown = sourceMarkdown,
                        baseOffset = baseOffset,
                        budgetedGenUiOffsets = budgetedGenUiOffsets,
                        out = out,
                    )
                }
            }
        }
    }

    private fun collectDescendantProseLines(
        nodes: List<RustRichMarkdownBlockNode>,
        childrenByParent: Map<Int?, List<Int>>,
        parentIdx: Int,
        sourceMarkdown: String,
    ): List<String> {
        val out = mutableListOf<String>()
        for (childIdx in childrenByParent[parentIdx].orEmpty()) {
            val child = nodes.getOrNull(childIdx) ?: continue
            when (val kind = child.kind) {
                is RustRichMarkdownNodeKind.Paragraph -> {
                    out += extractInlineText(kind.text, child.span, sourceMarkdown, stripHeadingPrefix = false)
                }
                is RustRichMarkdownNodeKind.Heading -> {
                    out += extractInlineText(kind.text, child.span, sourceMarkdown, stripHeadingPrefix = true)
                }
                else -> {
                    out += collectDescendantProseLines(nodes, childrenByParent, childIdx, sourceMarkdown)
                }
            }
        }
        return out
    }

    private fun collectListItemLines(
        nodes: List<RustRichMarkdownBlockNode>,
        childrenByParent: Map<Int?, List<Int>>,
        itemIdx: Int,
        sourceMarkdown: String,
    ): List<String> {
        val out = mutableListOf<String>()
        for (childIdx in childrenByParent[itemIdx].orEmpty()) {
            val child = nodes.getOrNull(childIdx) ?: continue
            when (val kind = child.kind) {
                is RustRichMarkdownNodeKind.Paragraph -> {
                    out += extractInlineText(kind.text, child.span, sourceMarkdown, stripHeadingPrefix = false)
                }
                is RustRichMarkdownNodeKind.ListBlock -> {
                    var nestedNum = kind.start.coerceAtLeast(1)
                    for (nestedItemIdx in childrenByParent[childIdx].orEmpty()) {
                        val nestedText = collectListItemLines(nodes, childrenByParent, nestedItemIdx, sourceMarkdown)
                            .joinToString("\n")
                            .trim()
                        if (nestedText.isNotEmpty()) {
                            val prefix = if (kind.ordered) "${nestedNum++}. " else "- "
                            out += prefix + nestedText
                        }
                    }
                }
                else -> {
                    out += collectDescendantProseLines(nodes, childrenByParent, childIdx, sourceMarkdown)
                }
            }
        }
        return out
    }

    private fun extractInlineText(
        richText: RustRichMarkdownText,
        span: RustMarkdownSpan,
        sourceMarkdown: String,
        stripHeadingPrefix: Boolean,
    ): String {
        val hasRichRuns = richText.runs.any { run ->
            run.styleMask != 0 ||
                run.linkIndex != null ||
                run.imageIndex != null ||
                run.mathIndex != null ||
                run.kind != RustRichMarkdownRunKind.TEXT
        }
        if (!hasRichRuns) return richText.text
        val sliced = sliceSourceUtf16(sourceMarkdown, span)
        if (sliced.isBlank()) return richText.text
        return if (stripHeadingPrefix) {
            matchAtxHeading(sliced.trim())?.text?.trim() ?: richText.text
        } else {
            sliced.trimEnd('\r', '\n')
        }
    }

    private fun sliceSourceUtf16(source: String, span: RustMarkdownSpan): String {
        val start = span.utf16Start.toInt()
        val end = span.utf16End.toInt()
        if (start < 0 || end <= start || end > source.length) return ""
        return source.substring(start, end)
    }

    private fun appendRustRichText(
        builder: AnnotatedString.Builder,
        richText: RustRichMarkdownText,
        colors: InlineMarkdownColors,
        allowFileLinks: Boolean,
        canOpenAppLink: (GoatDeepLink) -> Boolean,
        canOpenThreadLink: (String) -> Boolean,
        mathEnabled: Boolean,
    ) {
        if (richText.runs.isEmpty()) {
            builder.append(richText.text)
            return
        }
        val textLen = richText.text.length
        for (run in richText.runs) {
            when (run.kind) {
                RustRichMarkdownRunKind.SOFT_BREAK -> {
                    builder.append(' ')
                    continue
                }
                RustRichMarkdownRunKind.HARD_BREAK -> {
                    builder.append('\n')
                    continue
                }
                RustRichMarkdownRunKind.INLINE_MATH,
                RustRichMarkdownRunKind.DISPLAY_MATH,
                -> {
                    val math = run.mathIndex?.let { richText.mathRanges.getOrNull(it) }
                    if (mathEnabled && math != null && isRenderableInlineMath(math.tex)) {
                        builder.pushStringAnnotation(INLINE_MATH_TAG, math.tex)
                        builder.appendInlineContent(INLINE_MATH_ID_PREFIX + math.tex, math.tex)
                        builder.pop()
                        continue
                    }
                }
                RustRichMarkdownRunKind.TEXT,
                RustRichMarkdownRunKind.CODE,
                RustRichMarkdownRunKind.IMAGE,
                -> Unit
            }

            val start = run.displayUtf16Start.coerceIn(0, textLen)
            val end = run.displayUtf16End.coerceIn(start, textLen)
            val segment = richText.text.substring(start, end)
            if (segment.isEmpty()) continue

            val link = run.linkIndex?.let { richText.links.getOrNull(it) }
            val openableLink = link != null &&
                !link.isBlocked &&
                isOpenableMarkdownHref(link.href, allowFileLinks, canOpenAppLink, canOpenThreadLink)
            val threadId = if (openableLink) parseThreadLinkHref(link!!.href) else null
            if (threadId != null && canOpenThreadLink(threadId)) {
                val label = segment.ifBlank { threadId }
                builder.pushStringAnnotation(LINK_TAG, link!!.href)
                builder.pushStringAnnotation(THREAD_CHIP_TAG, label)
                builder.appendInlineContent(THREAD_CHIP_ID_PREFIX + label, label)
                builder.pop()
                builder.pop()
                continue
            }

            var pushedAnnotations = 0
            var pushedStyles = 0
            if (openableLink) {
                builder.pushStringAnnotation(LINK_TAG, link!!.href)
                pushedAnnotations++
                builder.pushStyle(SpanStyle(color = colors.link))
                pushedStyles++
            }
            if ((run.styleMask and STYLE_STRONG) != 0) {
                builder.pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold))
                pushedStyles++
            }
            if ((run.styleMask and STYLE_EMPHASIS) != 0) {
                builder.pushStyle(SpanStyle(fontStyle = FontStyle.Italic))
                pushedStyles++
            }
            if ((run.styleMask and STYLE_STRIKETHROUGH) != 0) {
                builder.pushStyle(SpanStyle(textDecoration = TextDecoration.LineThrough))
                pushedStyles++
            }
            if (run.kind == RustRichMarkdownRunKind.CODE || (run.styleMask and STYLE_CODE) != 0) {
                builder.pushStyle(
                    SpanStyle(
                        fontFamily = FontFamily.Monospace,
                        color = colors.code,
                        background = colors.codeBackground,
                    ),
                )
                pushedStyles++
            }
            builder.append(segment)
            repeat(pushedStyles) { builder.pop() }
            repeat(pushedAnnotations) { builder.pop() }
        }
    }

    internal fun buildFfiOptions(topLevel: Class<*>, options: RustRichMarkdownOptions): Any? {
        val base = runCatching {
            UniFFIReflectionSupport.invokeStatic(topLevel, "defaultRichMarkdownOptions")
        }.getOrNull()
        if (base != null &&
            UniFFIReflectionSupport.hasWritableProperty(base, "maskFrontmatter") &&
            UniFFIReflectionSupport.hasWritableProperty(base, "enableDetails") &&
            UniFFIReflectionSupport.hasWritableProperty(base, "enableMath") &&
            UniFFIReflectionSupport.hasWritableProperty(base, "enableGithubAlerts")
        ) {
            UniFFIReflectionSupport.writeProperty(base, "maskFrontmatter", options.maskFrontmatter)
            UniFFIReflectionSupport.writeProperty(base, "enableDetails", options.enableDetails)
            UniFFIReflectionSupport.writeProperty(base, "enableMath", options.enableMath)
            UniFFIReflectionSupport.writeProperty(base, "enableGithubAlerts", options.enableGithubAlerts)
            return base
        }
        val optClass = UniFFIReflectionSupport.loadClassOrNull(OPTIONS_CLASS) ?: return base
        return UniFFIReflectionSupport.constructRecord(
            optClass,
            options.maskFrontmatter,
            options.enableDetails,
            options.enableMath,
            options.enableGithubAlerts,
        )
    }

    internal fun readFfiDocument(raw: Any): RustRichMarkdownDocument {
        val rawBlocks = (UniFFIReflectionSupport.readProperty(raw, "blocks") as? List<*>).orEmpty()
        val blocks = rawBlocks.mapNotNull { blk -> blk?.let(::readFfiBlock) }
        return RustRichMarkdownDocument(blocks = blocks)
    }

    private fun readFfiBlock(raw: Any): RustRichMarkdownBlock {
        val id = UniFFIReflectionSupport.readLong(raw, "id", 0L)
        val span = readFfiSpan(UniFFIReflectionSupport.readProperty(raw, "span"))
        val rawNodes = (UniFFIReflectionSupport.readProperty(raw, "nodes") as? List<*>).orEmpty()
        val nodes = rawNodes.mapNotNull { n -> n?.let(::readFfiNode) }
        return RustRichMarkdownBlock(id = id, span = span, nodes = nodes)
    }

    private fun readFfiNode(raw: Any): RustRichMarkdownBlockNode? {
        val rawKind = UniFFIReflectionSupport.readProperty(raw, "kind") ?: return null
        val kind = readFfiNodeKind(rawKind) ?: return null
        return RustRichMarkdownBlockNode(
            parent = UniFFIReflectionSupport.readNullableInt(raw, "parent"),
            depth = UniFFIReflectionSupport.readInt(raw, "depth", 0),
            span = readFfiSpan(UniFFIReflectionSupport.readProperty(raw, "span")),
            kind = kind,
        )
    }

    private fun readFfiNodeKind(raw: Any): RustRichMarkdownNodeKind? = when (raw.javaClass.simpleName) {
        "Paragraph" -> RustRichMarkdownNodeKind.Paragraph(
            text = readFfiRichText(UniFFIReflectionSupport.readProperty(raw, "text")),
        )
        "Heading" -> RustRichMarkdownNodeKind.Heading(
            level = UniFFIReflectionSupport.readInt(raw, "level", 1),
            setext = UniFFIReflectionSupport.readBoolean(raw, "setext", false),
            text = readFfiRichText(UniFFIReflectionSupport.readProperty(raw, "text")),
        )
        "CodeBlock" -> RustRichMarkdownNodeKind.CodeBlock(
            fenced = UniFFIReflectionSupport.readBoolean(raw, "fenced", true),
            fenceClosed = UniFFIReflectionSupport.readBoolean(raw, "fenceClosed", true),
            info = UniFFIReflectionSupport.readString(raw, "info"),
            language = UniFFIReflectionSupport.readNullableString(raw, "language"),
            code = UniFFIReflectionSupport.readString(raw, "code"),
        )
        "BlockQuote" -> RustRichMarkdownNodeKind.BlockQuote(
            alert = UniFFIReflectionSupport.readNullableString(raw, "alert"),
        )
        "ListBlock" -> RustRichMarkdownNodeKind.ListBlock(
            ordered = UniFFIReflectionSupport.readBoolean(raw, "ordered", false),
            start = UniFFIReflectionSupport.readLong(raw, "start", 1L).toInt(),
            tight = UniFFIReflectionSupport.readBoolean(raw, "tight", true),
            marker = UniFFIReflectionSupport.readString(raw, "marker", "-"),
        )
        "ListItem" -> {
            val task = UniFFIReflectionSupport.readProperty(raw, "task")
            val checked = task?.let { UniFFIReflectionSupport.readBoolean(it, "checked", false) }
            RustRichMarkdownNodeKind.ListItem(checked = checked)
        }
        "Table" -> {
            val rawAlignments = (UniFFIReflectionSupport.readProperty(raw, "alignments") as? List<*>).orEmpty()
            val alignments = rawAlignments.map { a ->
                when (a?.toString()?.uppercase()) {
                    "CENTER" -> TableColumnAlignment.CENTER
                    "RIGHT" -> TableColumnAlignment.END
                    else -> TableColumnAlignment.START
                }
            }
            val rawHeader = (UniFFIReflectionSupport.readProperty(raw, "header") as? List<*>).orEmpty()
            val header = rawHeader.mapNotNull { c -> c?.let(::readFfiTableCell) }
            val rawRows = (UniFFIReflectionSupport.readProperty(raw, "rows") as? List<*>).orEmpty()
            val rows = rawRows.map { rowObj ->
                val cells = rowObj?.let { UniFFIReflectionSupport.readProperty(it, "cells") as? List<*> }.orEmpty()
                cells.mapNotNull { c -> c?.let(::readFfiTableCell) }
            }
            RustRichMarkdownNodeKind.Table(alignments = alignments, header = header, rows = rows)
        }
        "ThematicBreak" -> RustRichMarkdownNodeKind.ThematicBreak
        "MathBlock" -> RustRichMarkdownNodeKind.MathBlock(
            tex = UniFFIReflectionSupport.readString(raw, "tex"),
            raw = UniFFIReflectionSupport.readString(raw, "raw"),
            closed = UniFFIReflectionSupport.readBoolean(raw, "closed", true),
        )
        "Details" -> RustRichMarkdownNodeKind.Details(
            summary = UniFFIReflectionSupport.readNullableString(raw, "summary"),
            summaryText = UniFFIReflectionSupport.readProperty(raw, "summaryText")?.let(::readFfiRichText),
            open = UniFFIReflectionSupport.readBoolean(raw, "open", false),
            closed = UniFFIReflectionSupport.readBoolean(raw, "closed", true),
        )
        else -> null
    }

    private fun readFfiTableCell(raw: Any): RustRichMarkdownTableCell = RustRichMarkdownTableCell(
        text = readFfiRichText(UniFFIReflectionSupport.readProperty(raw, "text")),
        span = readFfiSpan(UniFFIReflectionSupport.readProperty(raw, "span")),
    )

    private fun readFfiRichText(raw: Any?): RustRichMarkdownText {
        if (raw == null) return RustRichMarkdownText("")
        val text = UniFFIReflectionSupport.readString(raw, "text")
        val rawRuns = (UniFFIReflectionSupport.readProperty(raw, "runs") as? List<*>).orEmpty()
        val runs = rawRuns.mapNotNull { r -> r?.let(::readFfiRun) }
        val rawLinks = (UniFFIReflectionSupport.readProperty(raw, "links") as? List<*>).orEmpty()
        val links = rawLinks.mapNotNull { l -> l?.let(::readFfiLink) }
        val rawMath = (UniFFIReflectionSupport.readProperty(raw, "mathRanges") as? List<*>).orEmpty()
        val mathRanges = rawMath.mapNotNull { m -> m?.let(::readFfiMathRange) }
        return RustRichMarkdownText(text = text, runs = runs, links = links, mathRanges = mathRanges)
    }

    private fun readFfiRun(raw: Any): RustRichMarkdownInlineRun {
        val kindName = UniFFIReflectionSupport.readProperty(raw, "kind")?.toString()?.uppercase()
        val kind = when (kindName) {
            "CODE" -> RustRichMarkdownRunKind.CODE
            "SOFT_BREAK" -> RustRichMarkdownRunKind.SOFT_BREAK
            "HARD_BREAK" -> RustRichMarkdownRunKind.HARD_BREAK
            "IMAGE" -> RustRichMarkdownRunKind.IMAGE
            "INLINE_MATH" -> RustRichMarkdownRunKind.INLINE_MATH
            "DISPLAY_MATH" -> RustRichMarkdownRunKind.DISPLAY_MATH
            else -> RustRichMarkdownRunKind.TEXT
        }
        val display = readFfiSpan(UniFFIReflectionSupport.readProperty(raw, "display"))
        return RustRichMarkdownInlineRun(
            kind = kind,
            styleMask = UniFFIReflectionSupport.readInt(raw, "style", 0),
            linkIndex = UniFFIReflectionSupport.readNullableInt(raw, "linkIndex"),
            imageIndex = UniFFIReflectionSupport.readNullableInt(raw, "imageIndex"),
            mathIndex = UniFFIReflectionSupport.readNullableInt(raw, "mathIndex"),
            displayUtf16Start = display.utf16Start.toInt(),
            displayUtf16End = display.utf16End.toInt(),
        )
    }

    private fun readFfiLink(raw: Any): RustMarkdownLink {
        val kindName = UniFFIReflectionSupport.readProperty(raw, "kind")?.toString()?.uppercase()
        val kind = when (kindName) {
            "AUTOLINK" -> RustMarkdownLinkKind.AUTOLINK
            "IMAGE" -> RustMarkdownLinkKind.IMAGE
            else -> RustMarkdownLinkKind.INLINE
        }
        val target = UniFFIReflectionSupport.readProperty(raw, "target")
        val isBlocked = target?.javaClass?.simpleName == "Blocked"
        return RustMarkdownLink(
            kind = kind,
            href = UniFFIReflectionSupport.readString(raw, "href"),
            title = UniFFIReflectionSupport.readNullableString(raw, "title"),
            isBlocked = isBlocked,
        )
    }

    private fun readFfiMathRange(raw: Any): RustRichMarkdownMathRange = RustRichMarkdownMathRange(
        displayMode = UniFFIReflectionSupport.readBoolean(raw, "displayMode", false),
        tex = UniFFIReflectionSupport.readString(raw, "tex"),
    )

    private fun readFfiSpan(raw: Any?): RustMarkdownSpan {
        if (raw == null) return RustMarkdownSpan()
        return RustMarkdownSpan(
            byteStart = UniFFIReflectionSupport.readLong(raw, "byteStart", 0L),
            byteEnd = UniFFIReflectionSupport.readLong(raw, "byteEnd", 0L),
            utf16Start = UniFFIReflectionSupport.readLong(raw, "utf16Start", 0L),
            utf16End = UniFFIReflectionSupport.readLong(raw, "utf16End", 0L),
        )
    }

    private class UniFFIStreamingMarkdownSession(
        private val handle: Any,
        private val topLevel: Class<*>,
    ) : RustStreamingMarkdownSession {
        private var revision: Long = 0L

        override fun appendDelta(chunk: String) {
            if (chunk.isEmpty()) return
            val delta = UniFFIReflectionSupport.invokeInstance(handle, "appendDelta", revision, chunk)
            if (delta != null) {
                revision = UniFFIReflectionSupport.readLong(delta, "revision", revision + 1L)
            }
        }

        override fun reset(fullText: String) {
            val snap = UniFFIReflectionSupport.invokeInstance(handle, "reset", fullText)
            if (snap != null) {
                revision = UniFFIReflectionSupport.readLong(snap, "revision", revision + 1L)
            }
        }

        override fun richSnapshot(options: RustRichMarkdownOptions): RustRichMarkdownDocument {
            val ffiOptions = buildFfiOptions(topLevel, options)
                ?: error("Unable to construct FfiRichMarkdownOptions")
            val doc = UniFFIReflectionSupport.invokeInstance(handle, "richSnapshot", ffiOptions)
                ?: return RustRichMarkdownDocument(emptyList())
            return readFfiDocument(doc)
        }

        override fun close() {
            runCatching { UniFFIReflectionSupport.invokeInstance(handle, "close") }
        }
    }
}
