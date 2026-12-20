package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.ffi.UniFFIReflectionSupport
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.navigation.GoatDeepLink

private val BLOCKQUOTE_LINE_PREFIX = Regex("""^ {0,3}> ?""")
private val TASK_CHECKBOX_PREFIX = Regex("""^\[[ xX]\][ \t]*""")
private val SETEXT_UNDERLINE = Regex("""^ {0,3}(?:=+|-+)[ \t]*$""")
private val DETAILS_SUMMARY_BLOCK = Regex("""^\s*<summary\b[^>]*>[\s\S]*?</summary\s*>""", RegexOption.IGNORE_CASE)
private val DETAILS_CLOSE_SUFFIX = Regex("""</details\s*>\s*$""", RegexOption.IGNORE_CASE)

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
        if (UniFFIReflectionSupport.findMethod(topLevel, "parseRichMarkdownWithOptions", 2) == null) return null
        return runCatching {
            val ffiOptions = buildFfiOptions(topLevel, options) ?: return@runCatching null
            val ffiDoc = UniFFIReflectionSupport.invokeStatic(topLevel, "parseRichMarkdownWithOptions", markdown, ffiOptions)
                ?: return@runCatching null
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
            UniFFIStreamingMarkdownSession(UniFFIReflectionSupport.constructRecord(sessionClass), topLevel)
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
        for ((idx, block) in doc.blocks.withIndex()) {
            if (block.nodes.size != 1) return null
            val kind = block.nodes[0].kind as? RustRichMarkdownNodeKind.Paragraph ?: return null
            if (idx > 0) builder.append("\n\n")
            appendRustRichText(builder, kind.text, colors, allowFileLinks, canOpenAppLink, canOpenThreadLink, mathEnabled)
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
                childrenByParent.getOrPut(block.nodes[idx].parent) { ArrayList() }.add(idx)
            }
            val roots = childrenByParent[null].orEmpty().ifEmpty { listOf(0) }
            for (rootIdx in roots) {
                projectNode(block.nodes, childrenByParent, rootIdx, sourceMarkdown, baseOffset, budgetedGenUiOffsets, out)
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
        val localStart = node.span.utf16Start.toInt().coerceAtLeast(0)
        val offset = baseOffset + localStart
        when (val kind = node.kind) {
            is RustRichMarkdownNodeKind.Heading -> out += RichBlock.Heading(
                level = kind.level.coerceIn(1, 6),
                text = extractHeadingInlineText(kind, node.span, sourceMarkdown),
                sourceOffset = offset,
            )
            is RustRichMarkdownNodeKind.Paragraph -> out += RichBlock.Paragraph(
                text = extractParagraphInlineText(kind.text, node.span, sourceMarkdown),
                sourceOffset = offset,
            )
            is RustRichMarkdownNodeKind.CodeBlock -> {
                val lineStart = lineStartOffset(sourceMarkdown, localStart) + baseOffset
                out += RichBlock.Fence(
                    info = kind.info.trim(),
                    code = kind.code,
                    closed = !kind.fenced || kind.fenceClosed,
                    sourceOffset = offset,
                    budgetedGenUi = offset in budgetedGenUiOffsets || lineStart in budgetedGenUiOffsets,
                )
            }
            is RustRichMarkdownNodeKind.BlockQuote -> {
                val body = collectDescendantProseLines(nodes, childrenByParent, nodeIndex, sourceMarkdown, true)
                    .joinToString("\n").trim()
                val text = if (!kind.alert.isNullOrBlank() && body.isNotEmpty()) "[!${kind.alert.uppercase()}]\n$body" else body
                if (text.isNotEmpty()) out += RichBlock.Quote(text = text, sourceOffset = offset)
            }
            is RustRichMarkdownNodeKind.ListBlock -> {
                val items = ArrayList<String>()
                for (childIdx in childrenByParent[nodeIndex].orEmpty()) {
                    val itemKind = nodes.getOrNull(childIdx)?.kind as? RustRichMarkdownNodeKind.ListItem ?: continue
                    val joined = collectListItemLines(nodes, childrenByParent, childIdx, sourceMarkdown, itemKind.checked != null)
                        .joinToString("\n").trim()
                    val prefixed = taskPrefix(itemKind.checked) + joined
                    if (prefixed.isNotEmpty()) items += prefixed
                }
                if (items.isNotEmpty()) {
                    out += RichBlock.ListBlock(kind.ordered, kind.start.coerceAtLeast(1), items, offset)
                }
            }
            is RustRichMarkdownNodeKind.Table -> out += RichBlock.Table(
                header = kind.header.map { extractParagraphInlineText(it.text, it.span, sourceMarkdown) },
                rows = kind.rows.map { row -> row.map { extractParagraphInlineText(it.text, it.span, sourceMarkdown) } },
                sourceOffset = offset,
                alignments = kind.alignments,
            )
            RustRichMarkdownNodeKind.ThematicBreak -> out += RichBlock.Rule(sourceOffset = offset)
            is RustRichMarkdownNodeKind.MathBlock -> out += RichBlock.MathDisplay(kind.tex, kind.raw, offset)
            is RustRichMarkdownNodeKind.Details -> {
                val childBlocks = mutableListOf<RichBlock>()
                for (childIdx in childrenByParent[nodeIndex].orEmpty()) {
                    projectNode(nodes, childrenByParent, childIdx, sourceMarkdown, baseOffset, budgetedGenUiOffsets, childBlocks)
                }
                out += RichBlock.Details(
                    summary = kind.summary ?: kind.summaryText?.text.orEmpty(),
                    body = extractDetailsInnerBody(sliceSourceUtf16(sourceMarkdown, node.span)),
                    open = kind.open,
                    children = childBlocks,
                    sourceOffset = offset,
                )
            }
            is RustRichMarkdownNodeKind.ListItem -> {
                for (childIdx in childrenByParent[nodeIndex].orEmpty()) {
                    projectNode(nodes, childrenByParent, childIdx, sourceMarkdown, baseOffset, budgetedGenUiOffsets, out)
                }
            }
        }
    }

    private fun taskPrefix(checked: Boolean?): String = when (checked) {
        true -> "[x] "
        false -> "[ ] "
        null -> ""
    }

    private fun collectDescendantProseLines(
        nodes: List<RustRichMarkdownBlockNode>,
        childrenByParent: Map<Int?, List<Int>>,
        parentIdx: Int,
        sourceMarkdown: String,
        inBlockQuote: Boolean,
    ): List<String> = buildList {
        for (childIdx in childrenByParent[parentIdx].orEmpty()) {
            val child = nodes.getOrNull(childIdx) ?: continue
            when (val kind = child.kind) {
                is RustRichMarkdownNodeKind.Paragraph -> {
                    val raw = extractParagraphInlineText(kind.text, child.span, sourceMarkdown)
                    add(if (inBlockQuote) stripBlockQuotePrefixes(raw) else raw)
                }
                is RustRichMarkdownNodeKind.Heading -> {
                    val raw = extractHeadingInlineText(kind, child.span, sourceMarkdown)
                    add(if (inBlockQuote) stripBlockQuotePrefixes(raw) else raw)
                }
                is RustRichMarkdownNodeKind.CodeBlock -> add(formatEmbeddedCodeBlock(kind))
                is RustRichMarkdownNodeKind.MathBlock -> add(kind.raw.ifBlank { "$$\n${kind.tex}\n$$" })
                is RustRichMarkdownNodeKind.Table -> add(formatEmbeddedTable(kind))
                is RustRichMarkdownNodeKind.BlockQuote ->
                    addAll(collectDescendantProseLines(nodes, childrenByParent, childIdx, sourceMarkdown, true))
                else ->
                    addAll(collectDescendantProseLines(nodes, childrenByParent, childIdx, sourceMarkdown, inBlockQuote))
            }
        }
    }

    private fun collectListItemLines(
        nodes: List<RustRichMarkdownBlockNode>,
        childrenByParent: Map<Int?, List<Int>>,
        itemIdx: Int,
        sourceMarkdown: String,
        stripLeadingTaskMarker: Boolean,
    ): List<String> = buildList {
        var isFirstParagraph = true
        for (childIdx in childrenByParent[itemIdx].orEmpty()) {
            val child = nodes.getOrNull(childIdx) ?: continue
            when (val kind = child.kind) {
                is RustRichMarkdownNodeKind.Paragraph -> {
                    var raw = normalizeListItemContinuationLines(extractParagraphInlineText(kind.text, child.span, sourceMarkdown))
                    if (isFirstParagraph && stripLeadingTaskMarker) raw = raw.replaceFirst(TASK_CHECKBOX_PREFIX, "")
                    isFirstParagraph = false
                    add(raw)
                }
                is RustRichMarkdownNodeKind.CodeBlock -> add(formatEmbeddedCodeBlock(kind))
                is RustRichMarkdownNodeKind.MathBlock -> add(kind.raw.ifBlank { "$$\n${kind.tex}\n$$" })
                is RustRichMarkdownNodeKind.Table -> add(formatEmbeddedTable(kind))
                is RustRichMarkdownNodeKind.ListBlock -> {
                    var nestedNum = kind.start.coerceAtLeast(1)
                    for (nestedIdx in childrenByParent[childIdx].orEmpty()) {
                        val nestedKind = nodes.getOrNull(nestedIdx)?.kind as? RustRichMarkdownNodeKind.ListItem
                        val nestedText = collectListItemLines(nodes, childrenByParent, nestedIdx, sourceMarkdown, nestedKind?.checked != null)
                            .joinToString("\n").trim()
                        if (nestedText.isNotEmpty()) {
                            val marker = if (kind.ordered) "${nestedNum++}. " else "- "
                            add(marker + taskPrefix(nestedKind?.checked) + nestedText)
                        }
                    }
                }
                else -> addAll(
                    collectDescendantProseLines(nodes, childrenByParent, childIdx, sourceMarkdown, kind is RustRichMarkdownNodeKind.BlockQuote),
                )
            }
        }
    }

    private fun formatEmbeddedCodeBlock(kind: RustRichMarkdownNodeKind.CodeBlock): String =
        if (kind.fenced) "```${kind.info.trim()}\n${kind.code}\n```" else kind.code

    private fun formatEmbeddedTable(kind: RustRichMarkdownNodeKind.Table): String = buildList {
        if (kind.header.isNotEmpty()) {
            add("| " + kind.header.joinToString(" | ") { it.text.text } + " |")
            add("| " + kind.header.indices.joinToString(" | ") { "---" } + " |")
        }
        for (row in kind.rows) add("| " + row.joinToString(" | ") { it.text.text } + " |")
    }.joinToString("\n")

    private fun hasStyledOrLinkedRuns(richText: RustRichMarkdownText): Boolean = richText.runs.any { run ->
        run.styleMask != 0 || run.linkIndex != null || run.imageIndex != null || run.mathIndex != null ||
            run.kind == RustRichMarkdownRunKind.CODE || run.kind == RustRichMarkdownRunKind.IMAGE ||
            run.kind == RustRichMarkdownRunKind.INLINE_MATH || run.kind == RustRichMarkdownRunKind.DISPLAY_MATH
    }

    private fun extractHeadingInlineText(
        kind: RustRichMarkdownNodeKind.Heading,
        span: RustMarkdownSpan,
        sourceMarkdown: String,
    ): String {
        if (!hasStyledOrLinkedRuns(kind.text)) return kind.text.text
        val sliced = sliceSourceUtf16(sourceMarkdown, span)
        if (sliced.isBlank()) return kind.text.text
        if (kind.setext) {
            val lines = sliced.trimEnd('\r', '\n').split('\n').map { it.removeSuffix("\r") }
            val contentLines = if (lines.size >= 2 && SETEXT_UNDERLINE.matches(lines.last())) lines.dropLast(1) else lines
            return contentLines.joinToString("\n").trim().ifEmpty { kind.text.text }
        }
        return matchAtxHeading(sliced.trim())?.text?.trim()?.ifEmpty { kind.text.text } ?: kind.text.text
    }

    private fun extractParagraphInlineText(
        richText: RustRichMarkdownText,
        span: RustMarkdownSpan,
        sourceMarkdown: String,
    ): String {
        if (!hasStyledOrLinkedRuns(richText)) return richText.text
        val sliced = sliceSourceUtf16(sourceMarkdown, span)
        return if (sliced.isBlank()) richText.text else sliced.trimEnd('\r', '\n')
    }

    private fun stripBlockQuotePrefixes(text: String): String =
        text.split('\n').joinToString("\n") { it.removeSuffix("\r").replaceFirst(BLOCKQUOTE_LINE_PREFIX, "") }

    private fun normalizeListItemContinuationLines(text: String): String {
        val lines = text.split('\n')
        if (lines.size <= 1) return text
        return buildString(text.length) {
            lines.forEachIndexed { idx, raw ->
                val clean = raw.removeSuffix("\r")
                if (idx > 0) append('\n')
                append(if (idx == 0) clean else clean.trimStart())
            }
        }
    }

    private fun extractDetailsInnerBody(fullSlice: String): String {
        if (fullSlice.isEmpty()) return ""
        val openEnd = openDetailsTagEnd(fullSlice, allowIndent = true)
        if (openEnd < 0) return fullSlice
        var body = fullSlice.substring(openEnd)
        DETAILS_SUMMARY_BLOCK.find(body)?.let { body = body.substring(it.value.length) }
        return body.replaceFirst(DETAILS_CLOSE_SUFFIX, "")
    }

    private fun lineStartOffset(source: String, offset: Int): Int {
        if (source.isEmpty()) return 0
        val clamped = offset.coerceIn(0, source.length)
        val prevNl = source.lastIndexOf('\n', (clamped - 1).coerceAtLeast(0))
        val lineStart = if (prevNl < 0) 0 else prevNl + 1
        return if (clamped - lineStart in 0..3 && (lineStart until clamped).all { source[it] == ' ' }) lineStart else clamped
    }

    private fun sliceSourceUtf16(source: String, span: RustMarkdownSpan): String {
        val start = span.utf16Start.toInt()
        val end = span.utf16End.toInt()
        return if (start < 0 || end <= start || end > source.length) "" else source.substring(start, end)
    }

    private fun isRustLinkOpenable(
        link: RustMarkdownLink,
        allowFileLinks: Boolean,
        canOpenAppLink: (GoatDeepLink) -> Boolean,
        canOpenThreadLink: (String) -> Boolean,
    ): Boolean = when (link.blockedReason) {
        null -> isOpenableMarkdownHref(link.href, allowFileLinks, canOpenAppLink, canOpenThreadLink)
        "UNSUPPORTED_SCHEME" -> GoatDeepLink.parse(link.href)?.let(canOpenAppLink) == true
        else -> false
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
        val runs = richText.runs
        var idx = 0
        while (idx < runs.size) {
            val run = runs[idx]
            val link = run.linkIndex?.let { richText.links.getOrNull(it) }
            val openableLink = link != null && isRustLinkOpenable(link, allowFileLinks, canOpenAppLink, canOpenThreadLink)
            val threadId = if (openableLink) parseThreadLinkHref(link!!.href) else null

            if (threadId != null && canOpenThreadLink(threadId)) {
                val targetLinkIndex = run.linkIndex
                val labelBuilder = StringBuilder()
                var next = idx
                while (next < runs.size && runs[next].linkIndex == targetLinkIndex) {
                    val r = runs[next]
                    if (r.kind == RustRichMarkdownRunKind.SOFT_BREAK || r.kind == RustRichMarkdownRunKind.HARD_BREAK) {
                        labelBuilder.append(' ')
                    } else {
                        val s = r.displayUtf16Start.coerceIn(0, textLen)
                        labelBuilder.append(richText.text, s, r.displayUtf16End.coerceIn(s, textLen))
                    }
                    next++
                }
                val combined = labelBuilder.toString().trim()
                val chipLabel = when {
                    combined.isEmpty() -> threadId
                    link!!.kind == RustMarkdownLinkKind.AUTOLINK && combined.equals(link.href, ignoreCase = true) -> threadId
                    else -> combined
                }
                builder.pushStringAnnotation(LINK_TAG, link!!.href)
                builder.pushStringAnnotation(THREAD_CHIP_TAG, chipLabel)
                builder.appendInlineContent(THREAD_CHIP_ID_PREFIX + chipLabel, chipLabel)
                builder.pop()
                builder.pop()
                idx = next
                continue
            }

            if (run.kind == RustRichMarkdownRunKind.INLINE_MATH || run.kind == RustRichMarkdownRunKind.DISPLAY_MATH) {
                val math = run.mathIndex?.let { richText.mathRanges.getOrNull(it) }
                if (mathEnabled && math != null && isRenderableInlineMath(math.tex)) {
                    builder.pushStringAnnotation(INLINE_MATH_TAG, math.tex)
                    builder.appendInlineContent(INLINE_MATH_ID_PREFIX + math.tex, math.tex)
                    builder.pop()
                    idx++
                    continue
                }
            }

            if (openableLink) {
                val targetLinkIndex = run.linkIndex
                builder.pushStringAnnotation(LINK_TAG, link.href)
                builder.pushStyle(SpanStyle(color = colors.link))
                var next = idx
                while (next < runs.size && runs[next].linkIndex == targetLinkIndex) {
                    appendSingleStyledRun(builder, richText.text, textLen, runs[next], colors)
                    next++
                }
                builder.pop()
                builder.pop()
                idx = next
                continue
            }

            appendSingleStyledRun(builder, richText.text, textLen, run, colors)
            idx++
        }
    }

    private fun appendSingleStyledRun(
        builder: AnnotatedString.Builder,
        fullText: String,
        textLen: Int,
        run: RustRichMarkdownInlineRun,
        colors: InlineMarkdownColors,
    ) {
        if (run.kind == RustRichMarkdownRunKind.SOFT_BREAK || run.kind == RustRichMarkdownRunKind.HARD_BREAK) {
            builder.append('\n')
            return
        }
        val start = run.displayUtf16Start.coerceIn(0, textLen)
        val segment = fullText.substring(start, run.displayUtf16End.coerceIn(start, textLen))
        if (segment.isEmpty()) return

        var pushed = 0
        if ((run.styleMask and STYLE_STRONG) != 0) { builder.pushStyle(SpanStyle(fontWeight = FontWeight.SemiBold)); pushed++ }
        if ((run.styleMask and STYLE_EMPHASIS) != 0) { builder.pushStyle(SpanStyle(fontStyle = FontStyle.Italic)); pushed++ }
        if ((run.styleMask and STYLE_STRIKETHROUGH) != 0) { builder.pushStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)); pushed++ }
        if (run.kind == RustRichMarkdownRunKind.CODE || (run.styleMask and STYLE_CODE) != 0) {
            builder.pushStyle(SpanStyle(fontFamily = FontFamily.Monospace, color = colors.code, background = colors.codeBackground))
            pushed++
        }
        builder.append(segment)
        repeat(pushed) { builder.pop() }
    }

    internal fun buildFfiOptions(topLevel: Class<*>, options: RustRichMarkdownOptions): Any? {
        val base = runCatching { UniFFIReflectionSupport.invokeStatic(topLevel, "defaultRichMarkdownOptions") }.getOrNull()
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

    internal fun readFfiDocument(raw: Any): RustRichMarkdownDocument = RustRichMarkdownDocument(
        blocks = ((UniFFIReflectionSupport.readProperty(raw, "blocks") as? List<*>).orEmpty()).mapNotNull { it?.let(::readFfiBlock) },
    )

    private fun readFfiBlock(raw: Any): RustRichMarkdownBlock = RustRichMarkdownBlock(
        id = UniFFIReflectionSupport.readLong(raw, "id", 0L),
        span = readFfiSpan(UniFFIReflectionSupport.readProperty(raw, "span")),
        nodes = ((UniFFIReflectionSupport.readProperty(raw, "nodes") as? List<*>).orEmpty()).mapNotNull { it?.let(::readFfiNode) },
    )

    private fun readFfiNode(raw: Any): RustRichMarkdownBlockNode? {
        val kind = UniFFIReflectionSupport.readProperty(raw, "kind")?.let(::readFfiNodeKind) ?: return null
        return RustRichMarkdownBlockNode(
            parent = UniFFIReflectionSupport.readNullableInt(raw, "parent"),
            depth = UniFFIReflectionSupport.readInt(raw, "depth", 0),
            span = readFfiSpan(UniFFIReflectionSupport.readProperty(raw, "span")),
            kind = kind,
        )
    }

    private fun readFfiNodeKind(raw: Any): RustRichMarkdownNodeKind? = when (raw.javaClass.simpleName) {
        "Paragraph" -> RustRichMarkdownNodeKind.Paragraph(readFfiRichText(UniFFIReflectionSupport.readProperty(raw, "text")))
        "Heading" -> RustRichMarkdownNodeKind.Heading(
            level = UniFFIReflectionSupport.readInt(raw, "level", 1) and 0xFF,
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
        "BlockQuote" -> RustRichMarkdownNodeKind.BlockQuote(UniFFIReflectionSupport.readNullableString(raw, "alert"))
        "ListBlock" -> RustRichMarkdownNodeKind.ListBlock(
            ordered = UniFFIReflectionSupport.readBoolean(raw, "ordered", false),
            start = UniFFIReflectionSupport.readLong(raw, "start", 1L).toInt(),
            tight = UniFFIReflectionSupport.readBoolean(raw, "tight", true),
            marker = UniFFIReflectionSupport.readString(raw, "marker", "-"),
        )
        "ListItem" -> RustRichMarkdownNodeKind.ListItem(
            checked = UniFFIReflectionSupport.readProperty(raw, "task")?.let { UniFFIReflectionSupport.readBoolean(it, "checked", false) },
        )
        "Table" -> RustRichMarkdownNodeKind.Table(
            alignments = ((UniFFIReflectionSupport.readProperty(raw, "alignments") as? List<*>).orEmpty()).map { a ->
                when (a?.toString()?.uppercase()) {
                    "CENTER" -> TableColumnAlignment.CENTER
                    "RIGHT" -> TableColumnAlignment.END
                    else -> TableColumnAlignment.START
                }
            },
            header = ((UniFFIReflectionSupport.readProperty(raw, "header") as? List<*>).orEmpty()).mapNotNull { it?.let(::readFfiTableCell) },
            rows = ((UniFFIReflectionSupport.readProperty(raw, "rows") as? List<*>).orEmpty()).map { rowObj ->
                ((rowObj?.let { UniFFIReflectionSupport.readProperty(it, "cells") as? List<*> }).orEmpty()).mapNotNull { it?.let(::readFfiTableCell) }
            },
        )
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
        return RustRichMarkdownText(
            text = UniFFIReflectionSupport.readString(raw, "text"),
            runs = ((UniFFIReflectionSupport.readProperty(raw, "runs") as? List<*>).orEmpty()).mapNotNull { it?.let(::readFfiRun) },
            links = ((UniFFIReflectionSupport.readProperty(raw, "links") as? List<*>).orEmpty()).mapNotNull { it?.let(::readFfiLink) },
            mathRanges = ((UniFFIReflectionSupport.readProperty(raw, "mathRanges") as? List<*>).orEmpty()).mapNotNull { it?.let(::readFfiMathRange) },
        )
    }

    private fun readFfiRun(raw: Any): RustRichMarkdownInlineRun {
        val kind = when (UniFFIReflectionSupport.readProperty(raw, "kind")?.toString()?.uppercase()) {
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
            styleMask = UniFFIReflectionSupport.readInt(raw, "style", 0) and 0xFF,
            linkIndex = UniFFIReflectionSupport.readNullableInt(raw, "linkIndex"),
            imageIndex = UniFFIReflectionSupport.readNullableInt(raw, "imageIndex"),
            mathIndex = UniFFIReflectionSupport.readNullableInt(raw, "mathIndex"),
            displayUtf16Start = display.utf16Start.toInt(),
            displayUtf16End = display.utf16End.toInt(),
        )
    }

    private fun readFfiLink(raw: Any): RustMarkdownLink {
        val kind = when (UniFFIReflectionSupport.readProperty(raw, "kind")?.toString()?.uppercase()) {
            "AUTOLINK" -> RustMarkdownLinkKind.AUTOLINK
            "IMAGE" -> RustMarkdownLinkKind.IMAGE
            else -> RustMarkdownLinkKind.INLINE
        }
        val target = UniFFIReflectionSupport.readProperty(raw, "target")
        val blockedReason = if (target?.javaClass?.simpleName == "Blocked") {
            UniFFIReflectionSupport.readProperty(target, "reason")?.toString()?.uppercase() ?: "DANGEROUS_SCHEME"
        } else null
        return RustMarkdownLink(
            kind = kind,
            href = UniFFIReflectionSupport.readString(raw, "href"),
            title = UniFFIReflectionSupport.readNullableString(raw, "title"),
            blockedReason = blockedReason,
        )
    }

    private fun readFfiMathRange(raw: Any): RustRichMarkdownMathRange = RustRichMarkdownMathRange(
        displayMode = UniFFIReflectionSupport.readBoolean(raw, "displayMode", false),
        tex = UniFFIReflectionSupport.readString(raw, "tex"),
    )

    private fun readFfiSpan(raw: Any?): RustMarkdownSpan = if (raw == null) RustMarkdownSpan() else RustMarkdownSpan(
        byteStart = UniFFIReflectionSupport.readLong(raw, "byteStart", 0L),
        byteEnd = UniFFIReflectionSupport.readLong(raw, "byteEnd", 0L),
        utf16Start = UniFFIReflectionSupport.readLong(raw, "utf16Start", 0L),
        utf16End = UniFFIReflectionSupport.readLong(raw, "utf16End", 0L),
    )

    private class UniFFIStreamingMarkdownSession(
        private val handle: Any,
        private val topLevel: Class<*>,
    ) : RustStreamingMarkdownSession {
        private var revision: Long = 0L

        override fun appendDelta(chunk: String) {
            if (chunk.isEmpty()) return
            val delta = UniFFIReflectionSupport.invokeInstance(handle, "appendDelta", revision, chunk)
            if (delta != null) revision = UniFFIReflectionSupport.readLong(delta, "revision", revision + 1L)
        }

        override fun reset(fullText: String) {
            val snap = UniFFIReflectionSupport.invokeInstance(handle, "reset", fullText)
            if (snap != null) revision = UniFFIReflectionSupport.readLong(snap, "revision", revision + 1L)
        }

        override fun richSnapshot(options: RustRichMarkdownOptions): RustRichMarkdownDocument {
            val ffiOptions = buildFfiOptions(topLevel, options) ?: error("Unable to construct FfiRichMarkdownOptions")
            val doc = UniFFIReflectionSupport.invokeInstance(handle, "richSnapshot", ffiOptions)
                ?: return RustRichMarkdownDocument(emptyList())
            return readFfiDocument(doc)
        }

        override fun close() {
            runCatching { UniFFIReflectionSupport.invokeInstance(handle, "close") }
        }
    }
}
