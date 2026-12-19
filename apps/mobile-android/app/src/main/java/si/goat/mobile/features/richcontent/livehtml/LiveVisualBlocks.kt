package si.goat.mobile.features.richcontent.livehtml

/** Display width hint for a `live-html` fenced block. Mirrors RN `LiveVisualMode`. */
enum class LiveVisualMode {
    INLINE,
    WIDE,
}

/** Parsed metadata from a ```live-html fence's info string. Mirrors `@goat2/client` `LiveVisualFenceMeta`. */
data class LiveVisualFenceMeta(
    val mode: LiveVisualMode,
    val compact: Boolean,
    val title: String?,
)

/**
 * Segments emitted by [splitLiveVisualBlocks], preserving exact [sourceOffset]s so native text
 * selection and streaming Compose keys remain stable. Mirrors RN `liveVisualBlocks.ts`.
 */
sealed interface LiveVisualBlockSegment {
    val sourceOffset: Int

    data class Markdown(
        val markdown: String,
        override val sourceOffset: Int,
    ) : LiveVisualBlockSegment

    data class LiveHtml(
        val html: String,
        val mode: LiveVisualMode,
        val compact: Boolean = false,
        val title: String? = null,
        val closed: Boolean,
        val isFinal: Boolean,
        override val sourceOffset: Int,
    ) : LiveVisualBlockSegment

    data class ChartJson(
        val rawJson: String,
        val title: String? = null,
        val closed: Boolean,
        val isFinal: Boolean,
        override val sourceOffset: Int,
    ) : LiveVisualBlockSegment
}

private val WIDE_META_REGEX = Regex("""(?:^|\s)(?:mode=)?wide(?=\s|$)""", RegexOption.IGNORE_CASE)
private val COMPACT_META_REGEX = Regex("""(?:^|\s)(?:density=)?compact(?=\s|$)""", RegexOption.IGNORE_CASE)
private val TITLE_META_REGEX = Regex("""(?:^|\s)title=(?:"([^"]*)"|'([^']*)'|(\S+))""", RegexOption.IGNORE_CASE)

private val LIVE_VISUAL_QUICK_CHECK = Regex("""live-html|chart-json""", RegexOption.IGNORE_CASE)
private val FENCE_OPEN_REGEX = Regex("""^ {0,3}(`{3,}|~{3,})([^\r\n]*)$""")
private val WHITESPACE_REGEX = Regex("""\s""")
private val TRAILING_NEWLINE_REGEX = Regex("""\r?\n$""")

/**
 * Parses the info string after a ```live-html (or ```chart-json) fence's language token.
 * Mirrors `packages/goat2-client/src/liveVisualFence.ts:parseLiveVisualFenceMeta`.
 */
fun parseLiveVisualFenceMeta(meta: String): LiveVisualFenceMeta {
    val trimmed = meta.trim()
    if (trimmed.isEmpty()) {
        return LiveVisualFenceMeta(mode = LiveVisualMode.INLINE, compact = false, title = null)
    }
    val titleMatch = TITLE_META_REGEX.find(trimmed)
    val rawTitle = titleMatch?.groups?.get(1)?.value
        ?: titleMatch?.groups?.get(2)?.value
        ?: titleMatch?.groups?.get(3)?.value
    val title = rawTitle?.trim()?.takeIf { it.isNotEmpty() }
    return LiveVisualFenceMeta(
        mode = if (WIDE_META_REGEX.containsMatchIn(trimmed)) LiveVisualMode.WIDE else LiveVisualMode.INLINE,
        compact = COMPACT_META_REGEX.containsMatchIn(trimmed),
        title = title,
    )
}

private fun isClosingFenceLine(line: String, fenceChar: Char, minLen: Int): Boolean {
    val len = line.length
    var idx = 0
    // CommonMark allows 0-3 leading ASCII spaces (never a leading tab).
    while (idx < len && idx < 3 && line[idx] == ' ') {
        idx += 1
    }
    var fenceCount = 0
    while (idx < len && line[idx] == fenceChar) {
        fenceCount += 1
        idx += 1
    }
    if (fenceCount < minLen) {
        return false
    }
    while (idx < len) {
        val ch = line[idx]
        if (ch != ' ' && ch != '\t') {
            return false
        }
        idx += 1
    }
    return true
}

/**
 * Extracts fenced `live-html` and `chart-json` blocks (both streaming/unclosed and closed)
 * ahead of Markdown rendering while respecting outer code fences and preserving exact
 * `sourceOffset`s. Mirrors `apps/mobile/src/features/threads/liveVisualBlocks.ts:splitLiveVisualBlocks`.
 */
fun splitLiveVisualBlocks(
    markdown: String,
    streaming: Boolean = false,
): List<LiveVisualBlockSegment> {
    if (!LIVE_VISUAL_QUICK_CHECK.containsMatchIn(markdown)) {
        return listOf(LiveVisualBlockSegment.Markdown(markdown = markdown, sourceOffset = 0))
    }

    val segments = mutableListOf<LiveVisualBlockSegment>()
    var cursor = 0
    var markdownStart = 0
    var outerFenceChar: Char? = null
    var outerFenceLen = 0

    while (cursor < markdown.length) {
        val lineStart = cursor
        val newlineIdx = markdown.indexOf('\n', cursor)
        val lineEnd = if (newlineIdx == -1) markdown.length else newlineIdx
        val nextCursor = if (newlineIdx == -1) markdown.length else newlineIdx + 1
        val rawLine = markdown.substring(lineStart, lineEnd)
        val line = if (rawLine.endsWith('\r')) rawLine.dropLast(1) else rawLine

        val activeOuterChar = outerFenceChar
        if (activeOuterChar != null) {
            if (isClosingFenceLine(line, activeOuterChar, outerFenceLen)) {
                outerFenceChar = null
                outerFenceLen = 0
            }
            cursor = nextCursor
            continue
        }

        val openMatch = FENCE_OPEN_REGEX.matchEntire(line)
        if (openMatch == null) {
            cursor = nextCursor
            continue
        }

        val fence = openMatch.groupValues[1]
        val fenceChar = fence[0]
        val info = openMatch.groupValues[2].trim()
        // CommonMark forbids backticks in a backtick fence's info string.
        if (fenceChar == '`' && info.contains('`')) {
            cursor = nextCursor
            continue
        }

        val firstSpaceMatch = WHITESPACE_REGEX.find(info)
        val firstSpace = firstSpaceMatch?.range?.first ?: -1
        val lang = (if (firstSpace == -1) info else info.substring(0, firstSpace)).lowercase()
        if (lang != "live-html" && lang != "chart-json") {
            outerFenceChar = fenceChar
            outerFenceLen = fence.length
            cursor = nextCursor
            continue
        }

        val meta = if (firstSpace == -1) "" else info.substring(firstSpace + 1).trim()
        val parsedMeta = parseLiveVisualFenceMeta(meta)
        val bodyStart = nextCursor
        var bodyEnd = markdown.length
        var closed = false
        var scan = bodyStart

        while (scan < markdown.length) {
            val scanLineStart = scan
            val scanNewline = markdown.indexOf('\n', scan)
            val scanLineEnd = if (scanNewline == -1) markdown.length else scanNewline
            val scanNext = if (scanNewline == -1) markdown.length else scanNewline + 1
            val scanRaw = markdown.substring(scanLineStart, scanLineEnd)
            val scanLine = if (scanRaw.endsWith('\r')) scanRaw.dropLast(1) else scanRaw
            if (isClosingFenceLine(scanLine, fenceChar, fence.length)) {
                bodyEnd = scanLineStart
                closed = true
                scan = scanNext
                break
            }
            scan = scanNext
        }

        if (lineStart > markdownStart) {
            segments.add(
                LiveVisualBlockSegment.Markdown(
                    markdown = markdown.substring(markdownStart, lineStart),
                    sourceOffset = markdownStart,
                ),
            )
        }

        val body = markdown.substring(bodyStart, bodyEnd).replace(TRAILING_NEWLINE_REGEX, "")
        val isFinal = closed || !streaming
        if (lang == "chart-json") {
            segments.add(
                LiveVisualBlockSegment.ChartJson(
                    rawJson = body,
                    title = parsedMeta.title,
                    closed = closed,
                    isFinal = isFinal,
                    sourceOffset = lineStart,
                ),
            )
        } else {
            segments.add(
                LiveVisualBlockSegment.LiveHtml(
                    html = body,
                    mode = parsedMeta.mode,
                    compact = parsedMeta.compact,
                    title = parsedMeta.title,
                    closed = closed,
                    isFinal = isFinal,
                    sourceOffset = lineStart,
                ),
            )
        }

        markdownStart = scan
        cursor = scan
    }

    if (segments.isEmpty()) {
        return listOf(LiveVisualBlockSegment.Markdown(markdown = markdown, sourceOffset = 0))
    }

    if (markdownStart < markdown.length) {
        segments.add(
            LiveVisualBlockSegment.Markdown(
                markdown = markdown.substring(markdownStart),
                sourceOffset = markdownStart,
            ),
        )
    }

    return segments
}
