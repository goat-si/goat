package si.goat.mobile.features.richcontent.markdown

/**
 * Segment produced by splitting top-level `<details>` folds out of Markdown.
 * Ported from RN `apps/mobile/src/lib/markdownDetails.ts`.
 */
sealed interface MarkdownDetailsSegment {
    val sourceOffset: Int

    data class Markdown(val markdown: String, override val sourceOffset: Int) : MarkdownDetailsSegment

    data class Details(
        val summary: String,
        val body: String,
        val open: Boolean,
        override val sourceOffset: Int,
        /** Where [body] starts in the markdown that was split (after the opening tag and the summary block). */
        val bodyOffset: Int = sourceOffset,
    ) : MarkdownDetailsSegment
}

private val HAS_DETAILS = Regex("""<details\b""", RegexOption.IGNORE_CASE)
private val DETAILS_TAG = Regex("""^<(\/?)details\b""", RegexOption.IGNORE_CASE)
private val QUOTED_ATTR = Regex(""""[^"]*"|'[^']*'""")
private val OPEN_ATTR = Regex("""\sopen\b""", RegexOption.IGNORE_CASE)
private val SUMMARY_BLOCK = Regex("""^\s*<summary\b[^>]*>([\s\S]*?)<\/summary\s*>""", RegexOption.IGNORE_CASE)
private val HTML_ENTITY = Regex("""&(?:#(\d+)|#x([0-9a-f]+)|amp|apos|gt|lt|nbsp|quot);""", RegexOption.IGNORE_CASE)
private val DETAILS_FENCE_OPEN = MARKDOWN_FENCE_OPEN

/**
 * Nested folds split at most this deep; deeper text is read as plain Markdown. Shared by the block parser and the
 * GenUI budget plan so both see the same folds.
 */
internal const val MAX_DETAILS_NESTING_DEPTH = 16

/** CommonMark closing fence: 0-3 spaces, at least [minLength] of [fenceChar], then only spaces or tabs. */
internal fun isClosingFence(line: String, fenceChar: Char, minLength: Int): Boolean {
    var index = 0
    while (index < line.length && index < 3 && line[index] == ' ') index++
    var count = 0
    while (index < line.length && line[index] == fenceChar) {
        count++
        index++
    }
    if (count < minLength) return false
    return line.substring(index).all { it == ' ' || it == '\t' }
}

private data class OpenFoldMatch(
    val start: Int,
    val openTagEnd: Int,
    val open: Boolean,
    val end: Int,
    val closeTagLength: Int,
)

/**
 * Splits top-level `<details>` blocks out of Markdown so they render as collapsible folds.
 * Tags inside fenced code, inline code spans, HTML comments, or opened inline in a paragraph
 * stay plain Markdown. A fold whose closing tag has not streamed yet runs to the end.
 * Ported from RN `splitMarkdownDetails` (`apps/mobile/src/lib/markdownDetails.ts:27-97`).
 */
fun splitMarkdownDetails(
    markdown: String,
    defaultSummary: String = "",
): List<MarkdownDetailsSegment> {
    if (!HAS_DETAILS.containsMatchIn(markdown)) {
        return listOf(MarkdownDetailsSegment.Markdown(markdown, 0))
    }

    val bomLen = if (markdown.startsWith('\uFEFF')) 1 else 0
    val source = markdown.substring(bomLen)
    val folds = findTopLevelFolds(source, bomLen)
    if (folds.isEmpty()) {
        return listOf(MarkdownDetailsSegment.Markdown(markdown, 0))
    }

    val segments = mutableListOf<MarkdownDetailsSegment>()
    var cursor = 0
    for (fold in folds) {
        if (fold.start > cursor) {
            segments += MarkdownDetailsSegment.Markdown(
                markdown = markdown.substring(cursor, fold.start),
                sourceOffset = cursor,
            )
        }
        var body = markdown.substring(fold.openTagEnd, fold.end - fold.closeTagLength)
        val summaryMatch = SUMMARY_BLOCK.find(body)
        if (summaryMatch != null) {
            body = body.substring(summaryMatch.value.length)
        }
        val label = summaryMatch?.let { match ->
            decodeHtmlEntities(stripHtmlTags(match.groupValues[1])).trim()
        }.orEmpty()
        segments += MarkdownDetailsSegment.Details(
            summary = label.ifEmpty { defaultSummary },
            body = body,
            open = fold.open,
            sourceOffset = fold.start,
            bodyOffset = fold.openTagEnd + (summaryMatch?.value?.length ?: 0),
        )
        cursor = fold.end
    }
    if (cursor < markdown.length) {
        segments += MarkdownDetailsSegment.Markdown(
            markdown = markdown.substring(cursor),
            sourceOffset = cursor,
        )
    }
    return segments
}

private fun findTopLevelFolds(source: String, bomLen: Int): List<OpenFoldMatch> {
    val folds = mutableListOf<OpenFoldMatch>()
    var depth = 0
    var currentStart = -1
    var currentOpenTagEnd = -1
    var currentOpen = false

    var activeFenceChar: Char? = null
    var activeFenceLen = 0
    var inHtmlComment = false

    var offset = 0
    val rawLines = source.split('\n')
    for (lineIdx in rawLines.indices) {
        val rawLine = rawLines[lineIdx]
        val line = rawLine.removeSuffix("\r")
        val lineStart = offset
        offset += rawLine.length + 1

        if (activeFenceChar != null) {
            if (isClosingFence(line, activeFenceChar, activeFenceLen)) {
                activeFenceChar = null
                activeFenceLen = 0
            }
            continue
        }

        val fence = DETAILS_FENCE_OPEN.matchEntire(line)
        if (fence != null) {
            val marker = fence.groupValues[1]
            val rest = fence.groupValues[2]
            if (!(marker[0] == '`' && rest.contains('`'))) {
                activeFenceChar = marker[0]
                activeFenceLen = marker.length
                continue
            }
        }

        if (inHtmlComment) {
            val commentEnd = line.indexOf("-->")
            if (commentEnd < 0) continue
            inHtmlComment = false
            // Scan any remaining part of the line after --> when already inside a fold.
            val remainder = line.substring(commentEnd + 3)
            if (depth > 0 && remainder.contains('<')) {
                val res = scanLineTags(
                    text = remainder,
                    baseOffset = bomLen + lineStart + commentEnd + 3,
                    allowBlockOpenAtZero = false,
                    depth = depth,
                    currentStart = currentStart,
                    currentOpenTagEnd = currentOpenTagEnd,
                    currentOpen = currentOpen,
                    folds = folds,
                )
                depth = res.depth
                currentStart = res.currentStart
                currentOpenTagEnd = res.currentOpenTagEnd
                currentOpen = res.currentOpen
                inHtmlComment = res.openedComment
            }
            continue
        }

        val blockOpenHere = depth == 0 && openDetailsTagEnd(line, allowIndent = true) >= 0
        if (depth == 0 && !blockOpenHere) {
            if (line.trimStart().startsWith("<!--") && !line.contains("-->")) {
                inHtmlComment = true
            }
            continue
        }

        val res = scanLineTags(
            text = line,
            baseOffset = bomLen + lineStart,
            allowBlockOpenAtZero = blockOpenHere,
            depth = depth,
            currentStart = currentStart,
            currentOpenTagEnd = currentOpenTagEnd,
            currentOpen = currentOpen,
            folds = folds,
        )
        depth = res.depth
        currentStart = res.currentStart
        currentOpenTagEnd = res.currentOpenTagEnd
        currentOpen = res.currentOpen
        inHtmlComment = res.openedComment
    }

    if (depth > 0 && currentStart >= 0) {
        folds += OpenFoldMatch(
            start = currentStart,
            openTagEnd = currentOpenTagEnd,
            open = currentOpen,
            end = bomLen + source.length,
            closeTagLength = 0,
        )
    }
    return folds
}

private data class ScanResult(
    val depth: Int,
    val currentStart: Int,
    val currentOpenTagEnd: Int,
    val currentOpen: Boolean,
    val openedComment: Boolean,
)

private fun scanLineTags(
    text: String,
    baseOffset: Int,
    allowBlockOpenAtZero: Boolean,
    depth: Int,
    currentStart: Int,
    currentOpenTagEnd: Int,
    currentOpen: Boolean,
    folds: MutableList<OpenFoldMatch>,
): ScanResult {
    var d = depth
    var cStart = currentStart
    var cOpenEnd = currentOpenTagEnd
    var cOpen = currentOpen
    var openedComment = false

    val codeRanges = inlineCodeSpanRanges(text)
    // Linear over the line: the tag scanner remembers outcomes per position, and the comment searches move forward.
    val tags = HtmlTagOrCommentScanner(text)
    val commentOpen = NextIndexOf(text, "<!--")
    val commentClose = NextIndexOf(text, "-->")
    var pos = 0
    while (pos < text.length) {
        val commentIdx = commentOpen.from(pos)
        if (commentIdx >= 0 && !isInsideRanges(commentIdx, codeRanges)) {
            val endIdx = commentClose.from(commentIdx + 4)
            if (endIdx < 0) {
                openedComment = true
                break
            }
        }
        val range = tags.find(pos) ?: break
        val match = TagMatch(range, text.substring(range.first, range.last + 1))
        pos = match.range.last + 1
        if (match.value.startsWith("<!--")) continue
        if (isInsideRanges(match.range.first, codeRanges)) continue

        val details = DETAILS_TAG.find(match.value) ?: continue
        val isClosing = details.groupValues[1] == "/"
        val absStart = baseOffset + match.range.first
        if (!isClosing) {
            if (d == 0) {
                // Only block-level <details> at the start of the line opens a fold.
                val first = match.range.first
                if (!allowBlockOpenAtZero || first > 3 || (0 until first).any { text[it] != ' ' }) {
                    continue
                }
                val stripped = QUOTED_ATTR.replace(match.value, "\"\"")
                cStart = absStart
                cOpenEnd = absStart + match.value.length
                cOpen = OPEN_ATTR.containsMatchIn(stripped)
            }
            d++
        } else if (d > 0) {
            d--
            if (d == 0 && cStart >= 0) {
                folds += OpenFoldMatch(
                    start = cStart,
                    openTagEnd = cOpenEnd,
                    open = cOpen,
                    end = absStart + match.value.length,
                    closeTagLength = match.value.length,
                )
                cStart = -1
                cOpenEnd = -1
                cOpen = false
            }
        }
    }
    return ScanResult(d, cStart, cOpenEnd, cOpen, openedComment)
}

private fun inlineCodeSpanRanges(line: String): List<IntRange> {
    if (!line.contains('`')) return emptyList()
    val ranges = mutableListOf<IntRange>()
    // Once no closing run of a length exists after a point, none exists after any later point: skip the search.
    val unclosedLengths = HashSet<Int>()
    var i = 0
    while (i < line.length) {
        if (line[i] == '`') {
            var ticks = 0
            while (i + ticks < line.length && line[i + ticks] == '`') ticks++
            if (ticks in unclosedLengths) {
                i += ticks
                continue
            }
            val needle = "`".repeat(ticks)
            var search = i + ticks
            var close = -1
            while (search < line.length) {
                val idx = line.indexOf(needle, search)
                if (idx < 0) break
                val beforeTick = idx > 0 && line[idx - 1] == '`'
                val afterTick = idx + ticks < line.length && line[idx + ticks] == '`'
                if (!beforeTick && !afterTick) {
                    close = idx
                    break
                }
                search = idx + 1
            }
            if (close >= 0) {
                ranges += i..(close + ticks - 1)
                i = close + ticks
                continue
            }
            unclosedLengths += ticks
            i += ticks
        } else {
            i++
        }
    }
    return ranges
}

/** [ranges] are sorted and disjoint (inlineCodeSpanRanges builds them left to right), so a binary search decides. */
private fun isInsideRanges(index: Int, ranges: List<IntRange>): Boolean {
    var lo = 0
    var hi = ranges.size - 1
    while (lo <= hi) {
        val mid = (lo + hi) ushr 1
        val range = ranges[mid]
        when {
            index < range.first -> hi = mid - 1
            index > range.last -> lo = mid + 1
            else -> return true
        }
    }
    return false
}

private class TagMatch(val range: IntRange, val value: String)

/** Decodes common HTML entities in `<summary>` text, matching RN `decodeHtmlEntities`. */
internal fun decodeHtmlEntities(value: String): String =
    HTML_ENTITY.replace(value) { match ->
        val entity = match.value
        val decimal = match.groupValues[1]
        val hex = match.groupValues[2]
        when {
            decimal.isNotEmpty() -> decodeCodePoint(decimal.toIntOrNull(), entity)
            hex.isNotEmpty() -> decodeCodePoint(hex.toIntOrNull(16), entity)
            else -> when (entity.lowercase()) {
                "&amp;" -> "&"
                "&apos;" -> "'"
                "&gt;" -> ">"
                "&lt;" -> "<"
                "&nbsp;" -> "\u00A0"
                "&quot;" -> "\""
                else -> entity
            }
        }
    }

private fun decodeCodePoint(codePoint: Int?, fallback: String): String {
    if (codePoint == null || codePoint !in 0..0x10FFFF) return fallback
    return runCatching { String(Character.toChars(codePoint)) }.getOrDefault(fallback)
}
