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
 * Finds marks in one pass (iOS InlineMarkScanner.swift, same vectors). Callers blank out what a mark must not reach into,
 * such as code, and cut the original text at the ranges they get back.
 */
internal object InlineMarkScanner {
    /** A part of the text that stays, with the mark on it. */
    data class Piece(val start: Int, val end: Int, val mark: InlineMark?)

    const val BLANK = '\u0000'

    /** Stands for the backslash of an escaped opener, which the parser would take away. As long as it, so offsets stay. */
    private const val ESCAPE = '\u0001'
    private const val OPENER = ":mark["
    private const val PLAIN_BRACKET = -1

    /** False for nearly every text, which then is not scanned at all. */
    fun mayContain(text: CharSequence): Boolean {
        var previous = BLANK
        for (char in text) {
            if (char == '[' && previous == 'k') return true
            if (char == '{' && previous == ']') return true
            if (char == ESCAPE) return true
            previous = char
        }
        return false
    }

    /** "\:mark[" outside code is text. */
    fun hasEscapedOpener(source: String): Boolean = mayContain(source) && "\\$OPENER" in source

    /** The source as the parser gets it, with the backslash of every escaped opener kept for the scan of the parsed text. */
    fun guardingEscapes(source: String): String {
        if (!hasEscapedOpener(source)) return source
        val masked = InlineMarkCode.masked(source)
        val guarded = StringBuilder(source)
        var index = 0
        while (index < source.length) {
            if (masked[index] != '\\') {
                index++
                continue
            }
            if (isOpener(masked, index + 1)) guarded.setCharAt(index, ESCAPE)
            index += 2
        }
        return guarded.toString()
    }

    /** What the parser found to be code or a formula, with its backslash back. The scan takes the character out of all other text. */
    fun restoringEscapes(text: String): String = if (ESCAPE in text) text.replace("$ESCAPE:mark", "\\:mark") else text

    /** Null when the text holds no mark syntax. An opener without its bracket and a closer without its opener are cut as well. */
    fun pieces(text: CharSequence, escapes: Boolean = false): List<Piece>? {
        val cutStarts = ArrayList<Int>()
        val cutEnds = ArrayList<Int>()
        // For the cut that opens a closed mark its mark, and the cuts that close one.
        val opened = HashMap<Int, InlineMark>()
        val closers = HashSet<Int>()
        // Open brackets. A mark has the index of its cut.
        val open = ArrayDeque<Int>()
        var openMarks = 0
        fun cut(start: Int, end: Int) {
            cutStarts += start
            cutEnds += end
        }
        var index = 0
        while (index < text.length) {
            val char = text[index]
            if (char == '\\' && escapes) {
                index += 2
                continue
            }
            if (char == ESCAPE) {
                cut(index, index + 1)
                index++
                if (isOpener(text, index)) {
                    open.addLast(PLAIN_BRACKET)
                    index += OPENER.length
                }
                continue
            }
            if (char == ':' && isOpener(text, index)) {
                open.addLast(cutStarts.size)
                openMarks++
                cut(index, index + OPENER.length)
                index += OPENER.length
                continue
            }
            if (char == '[') open.addLast(PLAIN_BRACKET)
            if (char == ']') {
                val attributes = InlineMarkAttributes.after(text, index + 1, inMark = openMarks > 0)
                if (openMarks > 0 && (open.last() != PLAIN_BRACKET || attributes?.isMark == true)) {
                    while (open.last() == PLAIN_BRACKET) open.removeLast()
                    opened[open.removeLast()] = attributes?.mark ?: InlineMark()
                    openMarks--
                    closers += cutStarts.size
                    val end = attributes?.end ?: (index + 1)
                    cut(index, end)
                    index = end
                    continue
                }
                if (open.removeLastOrNull() == null && attributes?.isMark == true) {
                    cut(index, attributes.end)
                    index = attributes.end
                    continue
                }
            }
            if (char == '\n' && isBlankLineAfter(text, index)) {
                open.clear()
                openMarks = 0
            }
            index++
        }
        if (cutStarts.isEmpty()) return null

        val pieces = ArrayList<Piece>()
        // Of nested marks the outer one counts.
        val active = ArrayDeque<InlineMark>()
        var position = 0
        for (cut in cutStarts.indices) {
            if (cutStarts[cut] > position) pieces += Piece(position, cutStarts[cut], active.firstOrNull())
            opened[cut]?.let(active::addLast)
            if (cut in closers) active.removeLastOrNull()
            position = cutEnds[cut]
        }
        if (position < text.length) pieces += Piece(position, text.length, null)
        return pieces
    }

    /** The Markdown without mark syntax, for Copy, Share and one-line previews. Code keeps what it shows. */
    fun strip(source: String): String {
        if (!mayContain(source)) return source
        val pieces = pieces(InlineMarkCode.masked(source), escapes = true) ?: return source
        return buildString(source.length) { pieces.forEach { append(source, it.start, it.end) } }
    }

    /** How many characters at the end of a text being written may still become an opener: ":" to ":mark". */
    fun partialOpenerLength(text: CharSequence): Int {
        for (length in OPENER.length - 1 downTo 1) {
            if (!text.endsWith(OPENER.substring(0, length))) continue
            return if (text.getOrNull(text.length - length - 1) == ':') 0 else length
        }
        return 0
    }

    /** A text that is still being written, without the start of a mark at its end. */
    fun heldBack(text: String): String = text.dropLast(partialOpenerLength(text))

    private fun isOpener(text: CharSequence, index: Int): Boolean =
        text.startsWith(OPENER, index) && text.getOrNull(index - 1) != ':'

    internal fun isBlankLineAfter(text: CharSequence, newline: Int): Boolean {
        var next = newline + 1
        while (next < text.length && (text[next] == ' ' || text[next] == '\t' || text[next] == '\r')) next++
        return next < text.length && text[next] == '\n'
    }
}

/** The `{rank=1 tone=good}` behind a closing bracket. */
internal class InlineMarkAttributes private constructor(
    val end: Int,
    val mark: InlineMark,
    /** It names a rank or a tone, so it can only belong to a mark. */
    val isMark: Boolean,
) {
    companion object {
        /**
         * Null when there is none or its content is prose. One that nobody closed gives up only the attributes it starts with:
         * the words after them are the reply.
         */
        fun after(text: CharSequence, from: Int, inMark: Boolean): InlineMarkAttributes? {
            val isApart = text.getOrNull(from) == ' '
            val start = if (isApart) from + 1 else from
            if (text.getOrNull(start) != '{') return null
            var end = start + 1
            while (end < text.length && !isStop(text[end]) && !(text[end] == '\n' && InlineMarkScanner.isBlankLineAfter(text, end))) end++
            val isClosed = text.getOrNull(end) == '}'

            var rank = 2
            var tone = InlineMark.Tone.NEUTRAL
            var isMark = false
            var hasPair = false
            var isEmpty = true
            // Behind the last attribute of the unbroken row at the start.
            var leadingEnd = start + 1
            var isLeading = true
            var index = start + 1
            while (index < end) {
                if (isGap(text[index])) {
                    index++
                    continue
                }
                isEmpty = false
                val nameStart = index
                while (index < end && !isGap(text[index]) && !isSeparator(text[index])) index++
                val nameEnd = index
                val name = text.substring(nameStart, nameEnd).lowercase()
                // "rank = 1" is as good as "rank=1".
                var separator = nameEnd
                while (separator < end && isSpace(text[separator])) separator++
                val isPair = name.isNotEmpty() && separator < end && isSeparator(text[separator])
                var valueStart = if (isPair) separator + 1 else nameEnd
                while (isPair && valueStart < end && isSpace(text[valueStart])) valueStart++
                var valueEnd = valueStart
                while (isPair && valueEnd < end && !isGap(text[valueEnd])) valueEnd++
                // In braces nobody closed "note: call me" is prose. Only a rank or a tone may have the space there.
                val isTight = separator == nameEnd && valueStart == separator + 1 && valueStart < valueEnd
                if (!isPair || !(isClosed || isTight || name == "rank" || name == "tone")) {
                    // "ran" at the very end of the text is an attribute that is still being written.
                    if (isLeading && name.isNotEmpty() && separator == text.length && ("rank".startsWith(name) || "tone".startsWith(name))) leadingEnd = separator
                    isLeading = false
                    if (index == nameStart) index++
                    continue
                }
                index = valueEnd
                hasPair = true
                if (isLeading) leadingEnd = index
                if (!isLeading && !isClosed) continue
                val value = text.substring(valueStart, valueEnd).trim('"', '\'')
                when (name) {
                    "rank" -> {
                        isMark = true
                        value.toIntOrNull()?.takeIf { it in 1..3 }?.let { rank = it }
                    }
                    "tone" -> {
                        isMark = true
                        InlineMark.Tone.fromName(value)?.let { tone = it }
                    }
                }
            }
            if (isApart && !isMark && !(inMark && !isClosed && end == text.length && !hasPair && (isEmpty || leadingEnd > start + 1))) return null
            val mark = InlineMark(rank, tone)
            if (isClosed) return if (isEmpty || hasPair) InlineMarkAttributes(end + 1, mark, isMark) else null
            if (!inMark && !isMark) return null
            if (isEmpty) return if (end == text.length) InlineMarkAttributes(end, mark, isMark) else null
            return if (leadingEnd > start + 1) InlineMarkAttributes(leadingEnd, mark, isMark) else null
        }

        private fun isStop(char: Char) = char == '{' || char == '}' || char == '[' || char == ']' || char == InlineMarkScanner.BLANK
        private fun isSpace(char: Char) = char == ' ' || char == '\t' || char == '\n' || char == '\r'
        private fun isGap(char: Char) = isSpace(char) || char == ','
        private fun isSeparator(char: Char) = char == '=' || char == ':'
    }
}
