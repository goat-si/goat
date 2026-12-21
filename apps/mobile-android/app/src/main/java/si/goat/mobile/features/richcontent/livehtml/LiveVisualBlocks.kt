package si.goat.mobile.features.richcontent.livehtml

import java.util.Locale
import si.goat.mobile.features.richcontent.RustWave2RichContentAdapter
import si.goat.mobile.features.richcontent.Wave2RichBlockKind
import si.goat.mobile.features.richcontent.Wave2RichDocumentSegment
import si.goat.mobile.features.richcontent.Wave2RichSegmentsExtraction
import si.goat.mobile.features.richcontent.markdown.MARKDOWN_FENCE_OPEN
import si.goat.mobile.features.richcontent.markdown.fenceInfoLanguage
import si.goat.mobile.features.richcontent.markdown.fenceInfoMeta
import si.goat.mobile.features.richcontent.markdown.isClosingFence
import si.goat.mobile.features.richcontent.markdown.isEcmaScriptWhitespace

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

    data class GenUi(
        val code: String,
        val language: String,
        val title: String? = null,
        val closed: Boolean,
        val isFinal: Boolean,
        override val sourceOffset: Int,
    ) : LiveVisualBlockSegment
}

const val MAX_GENUI_CARDS_PER_MESSAGE: Int = 8
const val MAX_GENUI_SOURCE_BYTES_PER_MESSAGE: Int = 262_144

/** GenUI cards (and UTF-8 source bytes) a message may still render; the rest stay code blocks. */
data class GenUiBudget(
    val cards: Int,
    val bytes: Int,
)

/** A whole message's GenUI budget. */
val GENUI_MESSAGE_BUDGET: GenUiBudget = GenUiBudget(
    cards = MAX_GENUI_CARDS_PER_MESSAGE,
    bytes = MAX_GENUI_SOURCE_BYTES_PER_MESSAGE,
)

/**
 * UTF-8 length of [text] (as String.encodeToByteArray and JS TextEncoder count it), counted
 * without allocating and stopping once it passes [limit].
 */
fun utf8ByteCountUpTo(text: String, limit: Int): Int {
    if (text.length > limit) return limit + 1
    var bytes = 0
    var i = 0
    while (i < text.length) {
        val c = text[i]
        bytes += when {
            c.code < 0x80 -> 1
            c.code < 0x800 -> 2
            c.isHighSurrogate() && i + 1 < text.length && text[i + 1].isLowSurrogate() -> {
                i += 1
                4
            }
            else -> 3
        }
        if (bytes > limit) return bytes
        i += 1
    }
    return bytes
}

/** The budget left after [markdown]'s GenUI cards. Mirrors RN `liveVisualBlocks.ts:genUiBudgetAfter`. */
fun genUiBudgetAfter(
    markdown: String,
    budget: GenUiBudget,
    streaming: Boolean = false,
): GenUiBudget {
    var cards = budget.cards
    var bytes = budget.bytes
    for (segment in splitLiveVisualBlocks(markdown, streaming, budget)) {
        if (segment !is LiveVisualBlockSegment.GenUi) continue
        cards -= 1
        bytes -= utf8ByteCountUpTo(segment.code, Int.MAX_VALUE - 1)
    }
    return GenUiBudget(cards = cards, bytes = bytes)
}

private val BACKTICK_RUN_REGEX = Regex("`+")
private val FENCE_INFO_STRIP_REGEX = Regex("[`\\r\\n]")
private val LIVE_VISUAL_QUICK_CHECK =
    Regex("""live[-_]?html|chart(?:[-_]?json)?|genui|interactive[-_]card""", RegexOption.IGNORE_CASE)
private val TRAILING_NEWLINE_REGEX = Regex("""\r?\n$""")

/**
 * A fenced code block that [code] cannot close early: the fence is longer than any backtick run
 * inside it, and backticks/CR/LF are stripped from [language].
 */
fun fencedCodeBlock(language: String, code: String): String {
    var longest = 0
    for (match in BACKTICK_RUN_REGEX.findAll(code)) {
        if (match.value.length > longest) longest = match.value.length
    }
    val fence = "`".repeat(maxOf(3, longest + 1))
    val info = language.replace(FENCE_INFO_STRIP_REGEX, "")
    return "$fence$info\n$code\n$fence"
}

/**
 * Parses the info string after a ```live-html / ```chart-json / ```genui fence's language token.
 * Delegates to Rust Wave-2 `rich_route_fence_json` when bound, with an O(n) linear scanner fallback.
 */
fun parseLiveVisualFenceMeta(meta: String): LiveVisualFenceMeta {
    val trimmed = meta.trim(::isEcmaScriptWhitespace)
    if (trimmed.isEmpty()) {
        return LiveVisualFenceMeta(mode = LiveVisualMode.INLINE, compact = false, title = null)
    }
    val local = parseFenceMetaLinear(trimmed)
    RustWave2RichContentAdapter.routeFenceOrNull(
        info = "live-html $trimmed",
        isClosed = true,
        mathEnabled = false,
        genUiBudgeted = false,
    )?.let { routed ->
        return routed.meta.copy(compact = routed.meta.compact || local.compact)
    }
    return local
}

internal fun parseFenceMetaLinear(trimmed: String): LiveVisualFenceMeta {
    var mode = LiveVisualMode.INLINE
    var compact = false
    var title: String? = null
    var pos = 0
    val len = trimmed.length
    while (pos < len) {
        while (pos < len && isEcmaScriptWhitespace(trimmed[pos])) pos++
        if (pos >= len) break
        val keyStart = pos
        while (pos < len && !isEcmaScriptWhitespace(trimmed[pos]) && trimmed[pos] != '=') pos++
        val key = trimmed.substring(keyStart, pos)
        if (pos < len && trimmed[pos] == '=') {
            pos++
            val value = if (pos < len && (trimmed[pos] == '"' || trimmed[pos] == '\'')) {
                val quote = trimmed[pos++]
                val valStart = pos
                while (pos < len && trimmed[pos] != quote) pos++
                val slice = trimmed.substring(valStart, pos)
                if (pos < len && trimmed[pos] == quote) pos++
                slice
            } else {
                val valStart = pos
                while (pos < len && !isEcmaScriptWhitespace(trimmed[pos])) pos++
                trimmed.substring(valStart, pos)
            }
            when {
                key.equals("mode", ignoreCase = true) && value.equals("wide", ignoreCase = true) ->
                    mode = LiveVisualMode.WIDE
                key.equals("density", ignoreCase = true) && value.equals("compact", ignoreCase = true) ->
                    compact = true
                key.equals("compact", ignoreCase = true) && (value.equals("true", ignoreCase = true) || value == "1") ->
                    compact = true
                key.equals("title", ignoreCase = true) && title == null ->
                    title = value.trim(::isEcmaScriptWhitespace).takeIf { it.isNotEmpty() }
            }
        } else {
            when {
                key.equals("wide", ignoreCase = true) -> mode = LiveVisualMode.WIDE
                key.equals("compact", ignoreCase = true) -> compact = true
            }
        }
    }
    return LiveVisualFenceMeta(mode = mode, compact = compact, title = title)
}

/**
 * Extracts fenced `live-html`, `chart-json`, `genui`, and `interactive-card` blocks ahead of
 * Markdown rendering while respecting outer code fences, enforcing per-message GenUI budgets,
 * and preserving exact UTF-16 `sourceOffset`s. Routes through Rust Wave-2 `rich_extract_segments_json`
 * when bound.
 */
fun splitLiveVisualBlocks(
    markdown: String,
    streaming: Boolean = false,
    budget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): List<LiveVisualBlockSegment> {
    if (!LIVE_VISUAL_QUICK_CHECK.containsMatchIn(markdown)) {
        return listOf(LiveVisualBlockSegment.Markdown(markdown = markdown, sourceOffset = 0))
    }
    RustWave2RichContentAdapter.extractSegmentsOrNull(markdown)?.let { extracted ->
        return projectRustSegmentsToLiveVisualBlocks(markdown, extracted, streaming, budget)
    }

    val segments = mutableListOf<LiveVisualBlockSegment>()
    var cursor = 0
    var markdownStart = 0
    var outerFenceChar: Char? = null
    var outerFenceLen = 0
    var genUiCardCount = 0
    var genUiSourceBytes = 0L

    while (cursor < markdown.length) {
        val lineStart = cursor
        val newlineIdx = markdown.indexOf('\n', cursor)
        val lineEnd = if (newlineIdx == -1) markdown.length else newlineIdx
        val nextCursor = if (newlineIdx == -1) markdown.length else newlineIdx + 1
        val line = markdown.substring(lineStart, lineEnd).removeSuffix("\r")

        val activeOuterChar = outerFenceChar
        if (activeOuterChar != null) {
            if (isClosingFence(line, activeOuterChar, outerFenceLen)) {
                outerFenceChar = null
                outerFenceLen = 0
            }
            cursor = nextCursor
            continue
        }

        val openMatch = MARKDOWN_FENCE_OPEN.matchEntire(line)
        if (openMatch == null) {
            cursor = nextCursor
            continue
        }

        val fence = openMatch.groupValues[1]
        val fenceChar = fence[0]
        val rawInfo = openMatch.groupValues[2]
        if (fenceChar == '`' && rawInfo.contains('`')) {
            cursor = nextCursor
            continue
        }

        val lang = fenceInfoLanguage(rawInfo)
        if (lang != "live-html" && lang != "chart-json" && lang != "genui" && lang != "interactive-card") {
            outerFenceChar = fenceChar
            outerFenceLen = fence.length
            cursor = nextCursor
            continue
        }

        val parsedMeta = parseLiveVisualFenceMeta(fenceInfoMeta(rawInfo))
        val bodyStart = nextCursor
        var bodyEnd = markdown.length
        var closed = false
        var scan = bodyStart

        while (scan < markdown.length) {
            val scanNewline = markdown.indexOf('\n', scan)
            val scanLineEnd = if (scanNewline == -1) markdown.length else scanNewline
            val scanNext = if (scanNewline == -1) markdown.length else scanNewline + 1
            val scanLine = markdown.substring(scan, scanLineEnd).removeSuffix("\r")
            if (isClosingFence(scanLine, fenceChar, fence.length)) {
                bodyEnd = scan
                closed = true
                scan = scanNext
                break
            }
            scan = scanNext
        }

        if (lineStart > markdownStart) {
            segments.add(LiveVisualBlockSegment.Markdown(markdown.substring(markdownStart, lineStart), markdownStart))
        }

        val body = markdown.substring(bodyStart, bodyEnd).replace(TRAILING_NEWLINE_REGEX, "")
        val isFinal = closed || !streaming
        when (lang) {
            "genui", "interactive-card" -> {
                val room = (budget.bytes.toLong() - genUiSourceBytes).coerceIn(-1L, Int.MAX_VALUE.toLong() - 1).toInt()
                val sourceBytes = if (room < 0) 1 else utf8ByteCountUpTo(body, room)
                if (genUiCardCount >= budget.cards || room < 0 || sourceBytes > room) {
                    segments.add(LiveVisualBlockSegment.Markdown(markdown.substring(lineStart, scan), lineStart))
                } else {
                    genUiCardCount += 1
                    genUiSourceBytes += sourceBytes.toLong()
                    segments.add(
                        LiveVisualBlockSegment.GenUi(body, lang, parsedMeta.title, closed, isFinal, lineStart),
                    )
                }
            }
            "chart-json" -> segments.add(
                LiveVisualBlockSegment.ChartJson(body, parsedMeta.title, closed, isFinal, lineStart),
            )
            else -> segments.add(
                LiveVisualBlockSegment.LiveHtml(
                    body,
                    parsedMeta.mode,
                    parsedMeta.compact,
                    parsedMeta.title,
                    closed,
                    isFinal,
                    lineStart,
                ),
            )
        }

        markdownStart = scan
        cursor = scan
    }

    if (segments.isEmpty()) return listOf(LiveVisualBlockSegment.Markdown(markdown, 0))
    if (markdownStart < markdown.length) {
        segments.add(LiveVisualBlockSegment.Markdown(markdown.substring(markdownStart), markdownStart))
    }
    return segments
}

private fun projectRustSegmentsToLiveVisualBlocks(
    markdown: String,
    extracted: Wave2RichSegmentsExtraction,
    streaming: Boolean,
    budget: GenUiBudget,
): List<LiveVisualBlockSegment> {
    val lineStarts = computeLineStartOffsets(markdown)
    val segments = mutableListOf<LiveVisualBlockSegment>()
    var markdownStart = 0
    var genUiCards = 0
    var genUiBytes = 0L

    for (seg in extracted.segments) {
        val block = seg as? Wave2RichDocumentSegment.RichBlock ?: continue
        if (block.kind != Wave2RichBlockKind.LIVE_HTML &&
            block.kind != Wave2RichBlockKind.CHART_JSON &&
            block.kind != Wave2RichBlockKind.GEN_UI
        ) {
            continue
        }
        val blockStart = RustWave2RichContentAdapter.utf8ByteOffsetToUtf16Index(markdown, block.sourceByteOffset)
        val blockEnd = lineStarts.getOrElse(block.endLine + 1) { markdown.length }.coerceIn(blockStart, markdown.length)
        if (blockStart > markdownStart) {
            segments.add(LiveVisualBlockSegment.Markdown(markdown.substring(markdownStart, blockStart), markdownStart))
        }
        val isFinal = block.isClosed || !streaming
        when (block.kind) {
            Wave2RichBlockKind.GEN_UI -> {
                val room = (budget.bytes.toLong() - genUiBytes).coerceIn(-1L, Int.MAX_VALUE.toLong() - 1).toInt()
                val sourceBytes = if (room < 0) 1 else utf8ByteCountUpTo(block.rawContent, room)
                if (genUiCards >= budget.cards || room < 0 || sourceBytes > room) {
                    segments.add(LiveVisualBlockSegment.Markdown(markdown.substring(blockStart, blockEnd), blockStart))
                } else {
                    genUiCards += 1
                    genUiBytes += sourceBytes.toLong()
                    segments.add(
                        LiveVisualBlockSegment.GenUi(
                            code = block.rawContent,
                            language = block.languageTag.lowercase(Locale.ROOT).ifEmpty { "genui" },
                            title = block.meta.title,
                            closed = block.isClosed,
                            isFinal = isFinal,
                            sourceOffset = blockStart,
                        ),
                    )
                }
            }
            Wave2RichBlockKind.CHART_JSON -> segments.add(
                LiveVisualBlockSegment.ChartJson(
                    rawJson = block.rawContent,
                    title = block.meta.title,
                    closed = block.isClosed,
                    isFinal = isFinal,
                    sourceOffset = blockStart,
                ),
            )
            Wave2RichBlockKind.LIVE_HTML -> {
                val openerEnd = markdown.indexOf('\n', blockStart).let { if (it < 0) markdown.length else it }
                val openerLine = markdown.substring(blockStart, openerEnd).removeSuffix("\r")
                val openerCompact = MARKDOWN_FENCE_OPEN.matchEntire(openerLine)
                    ?.groupValues?.getOrNull(2)
                    ?.let { parseFenceMetaLinear(fenceInfoMeta(it)).compact } == true
                segments.add(
                    LiveVisualBlockSegment.LiveHtml(
                        html = block.rawContent,
                        mode = block.meta.mode,
                        compact = block.meta.compact || openerCompact,
                        title = block.meta.title,
                        closed = block.isClosed,
                        isFinal = isFinal,
                        sourceOffset = blockStart,
                    ),
                )
            }
            else -> Unit
        }
        markdownStart = blockEnd
    }

    if (segments.isEmpty()) return listOf(LiveVisualBlockSegment.Markdown(markdown, 0))
    if (markdownStart < markdown.length) {
        segments.add(LiveVisualBlockSegment.Markdown(markdown.substring(markdownStart), markdownStart))
    }
    return segments
}

private fun computeLineStartOffsets(text: String): List<Int> {
    val starts = ArrayList<Int>()
    starts.add(0)
    var i = 0
    while (i < text.length) {
        if (text[i] == '\n') starts.add(i + 1)
        i++
    }
    return starts
}
