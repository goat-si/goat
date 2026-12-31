package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi
import si.goat.mobile.features.richcontent.marks.InlineMarkScanner
import si.goat.mobile.features.richcontent.marks.repairedForMarks
import si.goat.mobile.features.richcontent.marks.restoringEscapesInCode
import si.goat.mobile.features.richcontent.marks.withInlineMarks
import si.goat.mobile.features.richcontent.math.INLINE_MATH_ID_PREFIX
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.navigation.GoatDeepLink

private val TASK_CHECKBOX_PREFIX = Regex("""^\[[ xX]\][ \t]*""")
private val SETEXT_UNDERLINE = Regex("""^ {0,3}(?:=+|-+)[ \t]*$""")
/**
 * Canonical bridge to Rust `markdown_ffi` (`LANE-RS-7`: `parse_rich_markdown_with_options`,
 * `default_rich_markdown_options`, and `StreamingMarkdownSession`).
 *
 * Routes production Android builds through UniFFI `expo.modules.goatpenrs.core.*` while returning
 * `null` cleanly in pure-JVM / Robolectric unit tests where `libgoat2_client_ffi.so` is absent.
 */
internal object RustRichMarkdownBridge {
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
        val guarded = InlineMarkScanner.guardingEscapes(markdown)
        val parser = runtimeParserOverride ?: DirectRichMarkdownUniFfi::parseRichMarkdownOrNull
        val document = parser(guarded, options)
        return if (guarded == markdown) document else document?.restoringEscapesInCode()
    }

    fun openStreamingSessionOrNull(): RustStreamingMarkdownSession? {
        streamingSessionFactoryOverride?.let { return it() }
        return DirectRichMarkdownUniFfi.openStreamingSessionOrNull()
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

    /** [text] as styled inline text. Without the Rust core it is plain, without links. */
    fun parseInlineToAnnotatedString(
        text: String,
        colors: InlineMarkdownColors,
        allowFileLinks: Boolean,
        canOpenAppLink: (GoatDeepLink) -> Boolean,
        canOpenThreadLink: (String) -> Boolean,
        mathEnabled: Boolean,
    ): AnnotatedString {
        val builder = AnnotatedString.Builder()
        val paragraphs = inlineParagraphs(text, mathEnabled)
        if (paragraphs == null) builder.append(InlineMarkScanner.guardingEscapes(text))
        paragraphs?.forEachIndexed { index, paragraph ->
            if (index > 0) builder.append("\n\n")
            appendRustRichText(builder, paragraph, colors, allowFileLinks, canOpenAppLink, canOpenThreadLink, mathEnabled)
        }
        return builder.toAnnotatedString().withInlineMarks(colors.markLook)
    }

    /** The paragraphs of [text]. A text that reads as another block (`1. a` in a table cell) is one paragraph, as written. */
    private fun inlineParagraphs(text: String, mathEnabled: Boolean): List<RustRichMarkdownText>? {
        val document = parseRichMarkdownOrNull(
            markdown = text,
            options = RustRichMarkdownOptions(
                maskFrontmatter = false,
                enableDetails = false,
                enableMath = mathEnabled,
                enableGithubAlerts = false,
            ),
        ) ?: return null
        val paragraphs = document.blocks.map { (it.nodes.singleOrNull()?.kind as? RustRichMarkdownNodeKind.Paragraph)?.text }
        if (null !in paragraphs) return paragraphs.filterNotNull()
        val inline = DirectRichMarkdownUniFfi.parseInlineOrNull(InlineMarkScanner.guardingEscapes(text), mathEnabled) ?: return null
        val span = RustMarkdownSpan()
        val node = RustRichMarkdownBlockNode(null, 0, span, RustRichMarkdownNodeKind.Paragraph(inline))
        val restored = RustRichMarkdownDocument(listOf(RustRichMarkdownBlock(0, span, listOf(node)))).restoringEscapesInCode()
        return listOf((restored.blocks[0].nodes[0].kind as RustRichMarkdownNodeKind.Paragraph).text)
    }

    /** [richText] of the document parse as styled text, with the same links, chips and formulas as [inlineMarkdown]. */
    fun richTextToAnnotatedString(
        richText: RustRichMarkdownText,
        colors: InlineMarkdownColors,
        allowFileLinks: Boolean,
        canOpenAppLink: (GoatDeepLink) -> Boolean,
        canOpenThreadLink: (String) -> Boolean,
        mathEnabled: Boolean,
    ): AnnotatedString = AnnotatedString.Builder().apply {
        appendRustRichText(this, richText, colors, allowFileLinks, canOpenAppLink, canOpenThreadLink, mathEnabled)
    }.toAnnotatedString().withInlineMarks(colors.markLook)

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
            val projection = Projection(block.nodes, childrenByParent, sourceMarkdown, baseOffset, budgetedGenUiOffsets)
            for (rootIdx in roots) projection.project(rootIdx, Container(), out)
        }
        return out
    }

    /** What surrounds a block: the markers its source lines still carry and that its text must not show. */
    private data class Container(val quotes: Int = 0, val inList: Boolean = false, val taskItem: Boolean = false)

    /** Turns one top-level Rust block, a flat list of nodes with parents, into a [RichBlock] tree. */
    private class Projection(
        private val nodes: List<RustRichMarkdownBlockNode>,
        private val childrenByParent: Map<Int?, List<Int>>,
        private val source: String,
        private val baseOffset: Int,
        private val budgetedGenUiOffsets: Set<Int>,
    ) {
        private fun children(index: Int, container: Container): List<RichBlock> = buildList {
            childrenByParent[index].orEmpty().forEachIndexed { position, child ->
                project(child, if (position == 0) container else container.copy(taskItem = false), this)
            }
        }

        fun project(nodeIndex: Int, container: Container, out: MutableList<RichBlock>) {
            val node = nodes.getOrNull(nodeIndex) ?: return
            val localStart = node.span.utf16Start.toInt().coerceAtLeast(0)
            val offset = baseOffset + localStart
            when (val kind = node.kind) {
                is RustRichMarkdownNodeKind.Heading -> out += RichBlock.Heading(
                    level = kind.level.coerceIn(1, 6),
                    text = withoutContainerMarkers(extractHeadingInlineText(kind, node.span, source), container),
                    sourceOffset = offset,
                    inline = kind.text.takeIf(::readsDifferentlyTwice),
                )
                is RustRichMarkdownNodeKind.Paragraph -> out += RichBlock.Paragraph(
                    text = withoutContainerMarkers(extractParagraphInlineText(kind.text, node.span, source), container),
                    sourceOffset = offset,
                    inline = kind.text.takeIf(::readsDifferentlyTwice),
                )
                is RustRichMarkdownNodeKind.CodeBlock -> {
                    val lineStart = lineStartOffset(source, localStart) + baseOffset
                    out += RichBlock.Fence(
                        info = kind.info.trim(),
                        code = kind.code,
                        closed = !kind.fenced || kind.fenceClosed,
                        sourceOffset = offset,
                        budgetedGenUi = offset in budgetedGenUiOffsets || lineStart in budgetedGenUiOffsets,
                    )
                }
                is RustRichMarkdownNodeKind.BlockQuote -> {
                    val quoted = children(nodeIndex, Container(container.quotes + 1, container.inList))
                    val alert = MarkdownAlertKind.fromName(kind.alert)
                    if (quoted.isNotEmpty() || alert != null) out += RichBlock.Quote(quoted, offset, alert)
                }
                is RustRichMarkdownNodeKind.ListBlock -> {
                    val items = childrenByParent[nodeIndex].orEmpty().mapNotNull { child ->
                        val item = nodes.getOrNull(child)?.kind as? RustRichMarkdownNodeKind.ListItem ?: return@mapNotNull null
                        val inItem = Container(container.quotes, inList = true, taskItem = item.checked != null)
                        RichListItem(children(child, inItem), item.checked)
                    }
                    if (items.isNotEmpty()) out += RichBlock.ListBlock(kind.ordered, kind.start.coerceAtLeast(0), items, offset)
                }
                is RustRichMarkdownNodeKind.Table -> out += RichBlock.Table(
                    header = kind.header.map { extractParagraphInlineText(it.text, it.span, source) },
                    rows = kind.rows.map { row -> row.map { extractParagraphInlineText(it.text, it.span, source) } },
                    sourceOffset = offset,
                    alignments = kind.alignments,
                    inlineRows = (listOf(kind.header) + kind.rows).map { row -> row.map { it.text.takeIf(::readsDifferentlyTwice) } },
                )
                RustRichMarkdownNodeKind.ThematicBreak -> out += RichBlock.Rule(sourceOffset = offset)
                is RustRichMarkdownNodeKind.MathBlock -> out += RichBlock.MathDisplay(kind.tex, kind.raw, offset)
                is RustRichMarkdownNodeKind.Details -> out += RichBlock.Details(
                    summary = kind.summary ?: kind.summaryText?.text.orEmpty(),
                    body = extractDetailsInnerBody(sliceSourceUtf16(source, node.span)),
                    open = kind.open,
                    children = children(nodeIndex, container.copy(taskItem = false)),
                    sourceOffset = offset,
                )
                is RustRichMarkdownNodeKind.ListItem -> out += children(nodeIndex, container)
            }
        }
    }

    /**
     * A block's source lines inside quotes and lists start with `>` markers and indentation, and a task item's text with
     * its `[x]`. None of them is part of the text.
     */
    private fun withoutContainerMarkers(text: String, container: Container): String {
        if (container.quotes == 0 && !container.inList) return text
        val unmarked = text.split('\n').mapIndexed { index, raw ->
            var line = raw.removeSuffix("\r")
            repeat(container.quotes) {
                val marked = line.trimStart()
                if (marked.startsWith('>')) line = marked.substring(1)
            }
            if (index == 0 && container.quotes == 0) line else line.trimStart()
        }.joinToString("\n")
        return if (container.taskItem) unmarked.replaceFirst(TASK_CHECKBOX_PREFIX, "") else unmarked
    }

    /**
     * Whether drawing [richText] from its source again could show something else. Text of letters, digits and single
     * spaces cannot, so it carries no second copy.
     */
    private fun readsDifferentlyTwice(richText: RustRichMarkdownText): Boolean =
        hasStyledOrLinkedRuns(richText) || richText.text.any { it.code < 0x80 && it != ' ' && !it.isLetterOrDigit() }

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
        if (!readsDifferentlyTwice(kind.text)) return kind.text.text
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
        if (!readsDifferentlyTwice(richText)) return richText.text
        val sliced = sliceSourceUtf16(sourceMarkdown, span)
        return if (sliced.isBlank()) richText.text else sliced.trimEnd('\r', '\n')
    }

    private fun extractDetailsInnerBody(fullSlice: String): String =
        (splitMarkdownDetails(fullSlice).firstOrNull() as? MarkdownDetailsSegment.Details)?.body ?: fullSlice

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
        // Rust does not know the app's own scheme and refuses all of it. Links to threads and pages still open.
        "UNSUPPORTED_SCHEME" -> messageAppLink(link.href)?.let(canOpenAppLink) == true
        // Rust `markdown_ffi::security::classify_link_strict` blocks `file:` as `DANGEROUS_SCHEME`
        // for generic web/image safety; permit clean `file:` workspace links only when `allowFileLinks`
        // is active and zero raw/percent-encoded control or invisible obfuscation chars are present.
        "DANGEROUS_SCHEME" -> allowFileLinks && isSafeWorkspaceFileUrlFromRust(link.href)
        else -> false
    }

    private fun isSafeWorkspaceFileUrlFromRust(href: String): Boolean {
        val trimmed = href.trim().let {
            if (it.startsWith('<') && it.endsWith('>') && it.length >= 2) it.substring(1, it.length - 1) else it
        }
        if (!trimmed.startsWith("file:", ignoreCase = true)) return false
        if (containsControlOrInvisibleChar(trimmed)) return false
        val decoded = percentDecodeWithoutControls(trimmed) ?: return false
        if (containsControlOrInvisibleChar(decoded)) return false
        return parseMarkdownFileLink(trimmed)?.let { resolveFileLinkPath(it.path) } != null
    }

    private fun containsControlOrInvisibleChar(value: String): Boolean = value.any { ch ->
        ch.isISOControl() || isInvisibleFormatChar(ch)
    }

    private fun isInvisibleFormatChar(ch: Char): Boolean = when (ch) {
        '\u00AD', '\u034F', '\u061C', '\u180E', '\uFEFF' -> true
        in '\u200B'..'\u200F', in '\u202A'..'\u202E', in '\u2060'..'\u206F' -> true
        else -> false
    }

    /** Percent-decodes UTF-8 bytes, returning null immediately if any `%XX` decodes to a control byte (`<0x20` or `0x7F`). */
    private fun percentDecodeWithoutControls(raw: String): String? {
        if (!raw.contains('%')) return raw
        val bytes = raw.toByteArray(Charsets.UTF_8)
        val out = java.io.ByteArrayOutputStream(bytes.size)
        var i = 0
        while (i < bytes.size) {
            if (bytes[i] == '%'.code.toByte() && i + 2 < bytes.size) {
                val hi = Character.digit(bytes[i + 1].toInt() and 0xFF, 16)
                val lo = Character.digit(bytes[i + 2].toInt() and 0xFF, 16)
                if (hi >= 0 && lo >= 0) {
                    val value = (hi shl 4) or lo
                    if (value < 0x20 || value == 0x7F) return null
                    out.write(value)
                    i += 3
                    continue
                }
            }
            out.write(bytes[i].toInt() and 0xFF)
            i++
        }
        return String(out.toByteArray(), Charsets.UTF_8)
    }

    private fun appendRustRichText(
        builder: AnnotatedString.Builder,
        parsed: RustRichMarkdownText,
        colors: InlineMarkdownColors,
        allowFileLinks: Boolean,
        canOpenAppLink: (GoatDeepLink) -> Boolean,
        canOpenThreadLink: (String) -> Boolean,
        mathEnabled: Boolean,
    ) {
        val richText = parsed.repairedForMarks()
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
            val artifact = if (openableLink) parseArtifactLinkHref(link!!.href) else null

            if (artifact != null || threadId != null && canOpenThreadLink(threadId)) {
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
                if (artifact != null) {
                    appendArtifactChip(builder, link!!.href, artifact, combined.takeUnless { it == link.href }.orEmpty())
                    idx = next
                    continue
                }
                val chipLabel = when {
                    combined.isEmpty() -> threadId!!
                    link!!.kind == RustMarkdownLinkKind.AUTOLINK && combined.equals(link.href, ignoreCase = true) -> threadId!!
                    else -> threadChipItem(combined).ifBlank { threadId!! }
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
                val parsedFile = if (allowFileLinks) {
                    parseMarkdownFileLink(link.href)?.takeIf { resolveFileLinkPath(it.path) != null }
                } else {
                    null
                }
                if (parsedFile != null) {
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
                    appendFileLinkChip(builder, link.href, parsedFile, labelBuilder.toString().trim())
                    idx = next
                    continue
                }
                builder.pushStringAnnotation(LINK_TAG, link.href)
                builder.pushStyle(SpanStyle(color = colors.link))
                appendSourceControlLinkIcon(builder, link.href)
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

            if (allowFileLinks && run.linkIndex == null &&
                (run.kind == RustRichMarkdownRunKind.CODE || (run.styleMask and STYLE_CODE) != 0)
            ) {
                val start = run.displayUtf16Start.coerceIn(0, textLen)
                val segment = richText.text.substring(start, run.displayUtf16End.coerceIn(start, textLen))
                val candidate = inlineCodeFilePathCandidate(segment)
                val parsedFile = candidate?.let(::parseMarkdownFileLink)?.takeIf { resolveFileLinkPath(it.path) != null }
                if (candidate != null && parsedFile != null) {
                    appendFileLinkChip(builder, candidate, parsedFile, segment)
                    idx++
                    continue
                }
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
}
