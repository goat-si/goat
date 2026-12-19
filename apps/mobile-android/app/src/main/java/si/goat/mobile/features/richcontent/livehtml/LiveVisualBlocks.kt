package si.goat.mobile.features.richcontent.livehtml

import java.util.Locale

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
 * UTF-8 length of [text] (as String.encodeToByteArray and JS TextEncoder count it: a lone surrogate becomes
 * U+FFFD, 3 bytes), counted without allocating and stopping once it passes [limit]: returns the exact count
 * when it is at most [limit], otherwise a value greater than [limit]. Untrusted text can be huge, so byte caps
 * are checked with this instead of encoding the whole text first.
 */
fun utf8ByteCountUpTo(text: String, limit: Int): Int {
    if (text.length > limit) return limit + 1 // every UTF-16 unit is at least one UTF-8 byte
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

/**
 * The budget left after [markdown]'s GenUI cards. Mirrors RN `liveVisualBlocks.ts:genUiBudgetAfter`.
 */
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
        // A card segment already fit the budget, so this count is exact and bounded by it.
        bytes -= utf8ByteCountUpTo(segment.code, Int.MAX_VALUE - 1)
    }
    return GenUiBudget(cards = cards, bytes = bytes)
}

private val BACKTICK_RUN_REGEX = Regex("`+")
private val FENCE_INFO_STRIP_REGEX = Regex("[`\\r\\n]")

/**
 * A fenced code block that [code] cannot close early: the fence is longer than any backtick run
 * inside it, and backticks/CR/LF are stripped from [language].
 * Mirrors RN `liveVisualBlocks.ts:fencedCodeBlock`.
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
 * ECMAScript WhiteSpace and LineTerminator (ECMA-262), matching RN `liveVisualBlocks.ts:173-175`
 * and `liveVisualFence.ts:15-29` (`\s` / `String.prototype.trim`).
 */
private const val ECMASCRIPT_WS_CLASS =
    "\\t\\n\\u000B\\u000C\\r \\u00A0\\u1680\\u2000-\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000\\uFEFF"

private fun isEcmaScriptWhitespace(c: Char): Boolean = when (c) {
    '\t', '\n', '\u000B', '\u000C', '\r', ' ', '\u00A0', '\u1680',
    '\u2028', '\u2029', '\u202F', '\u205F', '\u3000', '\uFEFF',
    -> true
    else -> c in '\u2000'..'\u200A'
}

private fun trimEcmaScript(value: String): String = value.trim(::isEcmaScriptWhitespace)

private val WIDE_META_REGEX = Regex(
    "(?:^|[$ECMASCRIPT_WS_CLASS])(?:mode=)?wide(?=[$ECMASCRIPT_WS_CLASS]|$)",
    RegexOption.IGNORE_CASE,
)
private val COMPACT_META_REGEX = Regex(
    "(?:^|[$ECMASCRIPT_WS_CLASS])(?:density=)?compact(?=[$ECMASCRIPT_WS_CLASS]|$)",
    RegexOption.IGNORE_CASE,
)
private val TITLE_META_REGEX = Regex(
    "(?:^|[$ECMASCRIPT_WS_CLASS])title=(?:\"([^\"]*)\"|'([^']*)'|([^$ECMASCRIPT_WS_CLASS]+))",
    RegexOption.IGNORE_CASE,
)

private val LIVE_VISUAL_QUICK_CHECK = Regex("""live-html|chart-json|genui|interactive-card""", RegexOption.IGNORE_CASE)
// Possessive: the greedy form backtracked about N^2/2 times on N backticks, a carriage return and one more character.
private val FENCE_OPEN_REGEX = Regex("""^ {0,3}+(`{3,}+|~{3,}+)([^\r\n]*+)$""")
private val TRAILING_NEWLINE_REGEX = Regex("""\r?\n$""")

/**
 * Parses the info string after a ```live-html (or ```chart-json) fence's language token.
 * Mirrors `packages/goat2-client/src/liveVisualFence.ts:parseLiveVisualFenceMeta`.
 */
fun parseLiveVisualFenceMeta(meta: String): LiveVisualFenceMeta {
    val trimmed = trimEcmaScript(meta)
    if (trimmed.isEmpty()) {
        return LiveVisualFenceMeta(mode = LiveVisualMode.INLINE, compact = false, title = null)
    }
    val titleMatch = TITLE_META_REGEX.find(trimmed)
    val rawTitle = titleMatch?.groups?.get(1)?.value
        ?: titleMatch?.groups?.get(2)?.value
        ?: titleMatch?.groups?.get(3)?.value
    val title = rawTitle?.let(::trimEcmaScript)?.takeIf { it.isNotEmpty() }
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
 * Extracts fenced `live-html`, `chart-json`, `genui`, and `interactive-card` blocks
 * (both streaming/unclosed and closed) ahead of Markdown rendering while respecting outer
 * code fences, enforcing per-message GenUI budgets, and preserving exact `sourceOffset`s.
 * Mirrors `apps/mobile/src/features/threads/liveVisualBlocks.ts:splitLiveVisualBlocks`.
 */
fun splitLiveVisualBlocks(
    markdown: String,
    streaming: Boolean = false,
    budget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): List<LiveVisualBlockSegment> {
    if (!LIVE_VISUAL_QUICK_CHECK.containsMatchIn(markdown)) {
        return listOf(LiveVisualBlockSegment.Markdown(markdown = markdown, sourceOffset = 0))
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
        val info = trimEcmaScript(openMatch.groupValues[2])
        // CommonMark forbids backticks in a backtick fence's info string.
        if (fenceChar == '`' && info.contains('`')) {
            cursor = nextCursor
            continue
        }

        val firstSpace = info.indexOfFirst(::isEcmaScriptWhitespace)
        val lang = (if (firstSpace == -1) info else info.substring(0, firstSpace)).lowercase(Locale.ROOT)
        if (lang != "live-html" && lang != "chart-json" && lang != "genui" && lang != "interactive-card") {
            outerFenceChar = fenceChar
            outerFenceLen = fence.length
            cursor = nextCursor
            continue
        }

        val meta = if (firstSpace == -1) "" else trimEcmaScript(info.substring(firstSpace + 1))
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
        if (lang == "genui" || lang == "interactive-card") {
            val room = (budget.bytes.toLong() - genUiSourceBytes).coerceIn(-1L, Int.MAX_VALUE.toLong() - 1).toInt()
            val sourceBytes = if (room < 0) 1 else utf8ByteCountUpTo(body, room)
            val capped = genUiCardCount >= budget.cards || room < 0 || sourceBytes > room
            if (capped) {
                segments.add(
                    LiveVisualBlockSegment.Markdown(
                        markdown = markdown.substring(lineStart, scan),
                        sourceOffset = lineStart,
                    ),
                )
            } else {
                genUiCardCount += 1
                genUiSourceBytes += sourceBytes.toLong()
                segments.add(
                    LiveVisualBlockSegment.GenUi(
                        code = body,
                        language = lang,
                        title = parsedMeta.title,
                        closed = closed,
                        isFinal = isFinal,
                        sourceOffset = lineStart,
                    ),
                )
            }
        } else if (lang == "chart-json") {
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
