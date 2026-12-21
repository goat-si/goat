package si.goat.mobile.features.richcontent.markdown

import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import si.goat.mobile.core.ffi.DirectRichMarkdownUniFfi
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
        return DirectRichMarkdownUniFfi.parseRichMarkdownOrNull(markdown, options)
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
