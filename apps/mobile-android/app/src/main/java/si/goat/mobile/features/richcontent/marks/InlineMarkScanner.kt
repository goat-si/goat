package si.goat.mobile.features.richcontent.marks

/** The emphasis of `:mark[text]{rank=1..3 tone=neutral|good|warn|danger}`. Rank 1 is the strongest. */
data class InlineMark(val rank: Int = 2, val tone: Tone = Tone.NEUTRAL) {
    enum class Tone(val wireName: String) {
        NEUTRAL("neutral"),
        GOOD("good"),
        WARN("warn"),
        DANGER("danger"),
        ;

        companion object {
            fun fromName(name: String): Tone? = entries.firstOrNull { it.wireName.equals(name, ignoreCase = true) }
        }
    }
}

/**
 * Reads marks as the host does (crates/goat2-contracts/src/inline_marks/parse.rs, iOS InlineMarkScanner.swift, same vectors), in
 * one pass. A source has its blocks and code read first. Parsed text has no code left in it: callers blank out what a mark must
 * not reach into, and cut the original text at the ranges they get back.
 */
internal object InlineMarkScanner {
    /** A part of the text that stays, with the mark on it. */
    data class Piece(val start: Int, val end: Int, val mark: InlineMark?)

    const val BLANK = '\u0000'

    /** Stands for the backslash of an escaped opener, which the parser would take away. As long as it, so offsets stay. */
    const val ESCAPE = '\u0001'
    const val OPENER = ":mark["

    /** False for nearly every text, which then is not scanned at all. */
    fun mayContain(text: CharSequence): Boolean {
        var previous = BLANK
        for (char in text) {
            if (char == '[' && previous == 'k') return true
            if (char == ESCAPE) return true
            previous = char
        }
        return false
    }

    /**
     * The Markdown without mark syntax, for Copy, Share and one-line previews. Code keeps what it shows. An [excerpt] of a message
     * may start inside a mark.
     */
    fun strip(source: String, excerpt: Boolean = false): String {
        if (!mayContain(source) && !(excerpt && ']' in source)) return source
        val scan = InlineMarkScan(source, isSource = true, isExcerpt = excerpt)
        scan.readBlocks()
        val pieces = scan.pieces() ?: return source
        return buildString(source.length) { pieces.forEach { append(source, it.start, it.end) } }
    }

    /** A source that is still being written, without the start of a mark or of its attributes at the end. */
    fun live(source: String): String {
        if (source.isEmpty() || (!mayContain(source) && source.last() !in OPENER)) return source
        val scan = InlineMarkScan(source, isSource = true, isLive = true)
        scan.readBlocks()
        val (start, shown) = scan.unfinished ?: return source
        return source.substring(0, start) + shown
    }

    /** The marks of parsed text. Null when it holds no mark syntax. */
    fun pieces(parsed: CharSequence): List<Piece>? {
        val scan = InlineMarkScan(parsed)
        var start = 0
        for (index in parsed.indices) {
            if (parsed[index] != '\n' || !isBlankLineAfter(parsed, index)) continue
            scan.readBlock(start, index)
            start = index
        }
        scan.readBlock(start, parsed.length)
        return scan.pieces()
    }

    /** The marks of a source, for the vectors. */
    fun sourcePieces(source: String): List<Piece>? = InlineMarkScan(source, isSource = true).apply { readBlocks() }.pieces()

    /** "\:mark[" outside code is text. */
    fun hasEscapedOpener(source: String): Boolean = mayContain(source) && "\\$OPENER" in source

    /** The source as the parser gets it, with the backslash of every escaped opener kept for the scan of the parsed text. */
    fun guardingEscapes(source: String): String {
        if (!hasEscapedOpener(source)) return source
        val scan = InlineMarkScan(source, isSource = true)
        scan.readBlocks()
        val guarded = StringBuilder(source)
        for (index in scan.escapes) guarded.setCharAt(index, ESCAPE)
        return guarded.toString()
    }

    /** What the parser found to be code or a formula, with its backslash back. The scan takes the character out of all other text. */
    fun restoringEscapes(text: String): String = if (ESCAPE in text) text.replace("$ESCAPE:mark", "\\:mark") else text

    private fun isBlankLineAfter(text: CharSequence, newline: Int): Boolean {
        var next = newline + 1
        while (next < text.length && (text[next] == ' ' || text[next] == '\t' || text[next] == '\r')) next++
        return next < text.length && text[next] == '\n'
    }
}

/**
 * One reading of a text. [isLive]: the source is still being written. [isExcerpt]: the text was cut out of a message, so a closer
 * may have lost its opener.
 */
internal class InlineMarkScan(
    val text: CharSequence,
    private val isSource: Boolean = false,
    private val isLive: Boolean = false,
    private val isExcerpt: Boolean = false,
) {
    private class Open(val cut: Int, var brackets: Int = 0)

    private val cutStarts = ArrayList<Int>()
    private val cutEnds = ArrayList<Int>()

    /** For the cut that opens a closed mark its mark, and the cuts that close one. */
    private val opened = HashMap<Int, InlineMark>()
    private val closers = HashSet<Int>()

    /** Where the unfinished end of a live source starts, and what stands there until the rest arrives. */
    var unfinished: Pair<Int, String>? = null
        private set

    /** The backslashes of escaped openers outside code. */
    val escapes = ArrayList<Int>()

    fun pieces(): List<InlineMarkScanner.Piece>? {
        if (cutStarts.isEmpty()) return null
        val pieces = ArrayList<InlineMarkScanner.Piece>()
        // Of nested marks the outer one counts.
        val active = ArrayDeque<InlineMark>()
        var position = 0
        for (cut in cutStarts.indices) {
            if (cutStarts[cut] > position) pieces += InlineMarkScanner.Piece(position, cutStarts[cut], active.firstOrNull())
            opened[cut]?.let(active::addLast)
            if (cut in closers) active.removeLastOrNull()
            position = cutEnds[cut]
        }
        if (position < text.length) pieces += InlineMarkScanner.Piece(position, text.length, null)
        return pieces
    }

    /** Reads the marks of one paragraph, list item, heading or table row. A mark cannot leave it. */
    fun readBlock(start: Int, end: Int, isTableRow: Boolean = false) {
        val isLast = isLive && end == text.length
        val open = ArrayDeque<Open>()
        var lastRuns: IntArray? = null
        // Backticks came that later text may close, so what follows may turn out to be code.
        var maybeCode = false
        var index = start
        while (index < end) {
            val char = text[index]
            when {
                char == '\\' && isSource && index + 1 < end && isPunctuation(text[index + 1]) -> {
                    if (isOpener(index + 1, end)) escapes += index
                    index += 2
                }
                char == InlineMarkScanner.ESCAPE -> {
                    cut(index, index + 1)
                    index += if (index + 1 < end && text[index + 1] == ':') 2 else 1
                }
                char == '\u0060' && isSource -> {
                    val length = runLength(index, end)
                    val runs = lastRuns ?: lastBacktickRuns(index, end).also { lastRuns = it }
                    if (length < runs.size && runs[length] > index) {
                        index = endOfRun(length, index + length, end)
                    } else {
                        if (isLast) maybeCode = true
                        index += length
                    }
                }
                char == ':' && (index == 0 || text[index - 1] != ':') -> {
                    val isOpener = isOpener(index, end)
                    if ((isOpener && maybeCode) || (isLast && end - index < OPENER.length && OPENER.startsWith(text.substring(index, end)))) {
                        hold(index)
                        index = end
                    } else if (isOpener) {
                        open.addLast(Open(cutStarts.size))
                        cut(index, index + OPENER.length)
                        index += OPENER.length
                    } else {
                        index++
                    }
                }
                char == '[' -> {
                    open.lastOrNull()?.let { it.brackets++ }
                    index++
                }
                char == ']' && maybeCode && open.isNotEmpty() -> {
                    hold(index)
                    index = end
                }
                char == ']' && (open.isNotEmpty() || isExcerpt) -> index = closeBracket(index, end, isLast, open)
                char == '|' && isTableRow -> {
                    open.clear()
                    index++
                }
                else -> index++
            }
        }
    }

    /** The "]" at [index] inside a mark: where to go on. */
    private fun closeBracket(index: Int, end: Int, isLast: Boolean, open: ArrayDeque<Open>): Int {
        val attributes = InlineMarkAttributes.read(text, index + 1, end, isLast)
        val mark = open.lastOrNull()
        if (mark == null) {
            if (!attributes.isRecognized) return index + 1
            cut(index, attributes.end)
            return attributes.end
        }
        // "]{rank=1}" ends the mark even when the label left a bracket open.
        if (mark.brackets > 0 && !attributes.isRecognized) {
            if (attributes.isCutOff) {
                hold(index)
                return end
            }
            mark.brackets--
            return index + 1
        }
        open.removeLast()
        opened[mark.cut] = attributes.mark
        closers += cutStarts.size
        cut(index, attributes.end)
        if (attributes.isCutOff) unfinished = index to "]{rank=${attributes.mark.rank} tone=${attributes.mark.tone.wireName}}"
        return attributes.end
    }

    /** Holds back the rest of a live source: what it means depends on what comes next. */
    private fun hold(index: Int) {
        unfinished = index to ""
        cut(index, text.length)
    }

    private fun cut(start: Int, end: Int) {
        cutStarts += start
        cutEnds += end
    }

    private fun isOpener(index: Int, end: Int): Boolean = index + OPENER.length <= end && text.startsWith(OPENER, index)

    private fun isPunctuation(char: Char) = char in '!'..'/' || char in ':'..'@' || char in '['..'\u0060' || char in '{'..'~'

    fun runLength(index: Int, end: Int): Int {
        var length = 1
        while (index + length < end && text[index + length] == text[index]) length++
        return length
    }

    /** Where the last run of each number of backticks starts, so a run nothing closes costs no search. */
    private fun lastBacktickRuns(start: Int, end: Int): IntArray {
        val last = IntArray(MAX_BACKTICKS + 1) { -1 }
        var index = start
        while (index < end) {
            if (text[index] != '\u0060') {
                index++
                continue
            }
            val length = runLength(index, end)
            if (length < last.size) last[length] = index
            index += length
        }
        return last
    }

    private fun endOfRun(length: Int, start: Int, end: Int): Int {
        var index = start
        while (index < end) {
            if (text[index] != '\u0060') {
                index++
                continue
            }
            val run = runLength(index, end)
            index += run
            if (run == length) return index
        }
        return end
    }

    private companion object {
        const val OPENER = InlineMarkScanner.OPENER

        /** Code spans with longer backtick runs are read as text. */
        const val MAX_BACKTICKS = 32
    }
}
