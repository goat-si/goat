package si.goat.mobile.features.richcontent.marks

/** Reads the marks of every paragraph, list item, heading and table row of a source, and skips its code (iOS InlineMarkBlocks.swift). */
internal fun InlineMarkScan.readBlocks() {
    var block = -1
    var fence: InlineMarkLine? = null
    // The column a line of the innermost list item starts at, 0 outside lists.
    var column = 0
    var next = 0
    while (next < text.length) {
        val start = next
        val end = text.indexOf('\n', start).let { if (it < 0) text.length else it + 1 }
        next = end
        val line = InlineMarkLine(this, start, end)
        val open = fence
        if (open != null) {
            if (line.quotes >= open.quotes) {
                if (line.closes(open)) fence = null
                continue
            }
            fence = null
        }
        if (line.kind != InlineMarkLine.Kind.BLANK && !line.isItem && line.indent >= column + 4) {
            // Without a paragraph to continue this is indented code.
            if (block < 0) continue
            line.kind = InlineMarkLine.Kind.TEXT
        }
        val continues = block >= 0 && line.kind == InlineMarkLine.Kind.TEXT
        if (line.isItem) column = line.indent else if (line.kind != InlineMarkLine.Kind.BLANK && !continues) column = minOf(column, line.indent)
        if ((line.isItem || line.kind != InlineMarkLine.Kind.TEXT) && block >= 0) {
            readBlock(block, start)
            block = -1
        }
        when (line.kind) {
            InlineMarkLine.Kind.TEXT -> if (block < 0) block = start
            InlineMarkLine.Kind.HEADING -> readBlock(start, end)
            InlineMarkLine.Kind.TABLE_ROW -> readBlock(start, end, isTableRow = true)
            InlineMarkLine.Kind.FENCE -> fence = line
            InlineMarkLine.Kind.BLANK, InlineMarkLine.Kind.RULE -> Unit
        }
    }
    if (block >= 0) readBlock(block, text.length)
}

/** What a line of a source is, as far as marks need to know. */
internal class InlineMarkLine(scan: InlineMarkScan, start: Int, lineEnd: Int) {
    /** [RULE]: a thematic break or the underline of a heading. */
    enum class Kind { BLANK, TEXT, HEADING, TABLE_ROW, RULE, FENCE }

    /** Block quote markers in front. */
    var quotes = 0
        private set

    /** Columns in front of the content, after the quote markers. */
    var indent = 0
        private set
    var isItem = false
        private set
    var kind = Kind.BLANK
    private var fenceMark = ' '
    private var fenceLength = 0

    /** Nothing after the fence, so it can close one. */
    private var isBareFence = false

    init {
        val text = scan.text
        var end = lineEnd
        while (end > start && isSpace(text[end - 1])) end--
        val rule = ruleStart(text, start, end)
        var index = start
        while (true) {
            while (index < end && (text[index] == ' ' || text[index] == '\t')) {
                indent += if (text[index] == '\t') 4 else 1
                index++
            }
            if (index < end && text[index] == '>' && (indent < 4 || isItem)) {
                quotes++
                indent = 0
                index += if (index + 1 < end && text[index + 1] == ' ') 2 else 1
                continue
            }
            if (index >= rule && hasThreeMarks(text, index, end)) {
                kind = Kind.RULE
                break
            }
            val marker = listMarker(text, index, end)
            if (marker == 0) {
                kind = readKind(scan, index, end)
                break
            }
            isItem = true
            indent += marker
            index += marker
        }
    }

    private fun readKind(scan: InlineMarkScan, index: Int, end: Int): Kind {
        if (index >= end) return Kind.BLANK
        val text = scan.text
        return when (val first = text[index]) {
            '|' -> Kind.TABLE_ROW
            '#' -> {
                val level = scan.runLength(index, end)
                if (level <= 6 && (index + level == end || isSpace(text[index + level]))) Kind.HEADING else Kind.TEXT
            }
            '\u0060', '~' -> {
                val length = scan.runLength(index, end)
                if (length < 3 || (first == '\u0060' && (index + length until end).any { text[it] == '\u0060' })) return Kind.TEXT
                fenceMark = first
                fenceLength = length
                isBareFence = index + length == end
                Kind.FENCE
            }
            else -> Kind.TEXT
        }
    }

    fun closes(open: InlineMarkLine): Boolean = kind == Kind.FENCE && isBareFence && !isItem && fenceMark == open.fenceMark &&
        fenceLength >= open.fenceLength && quotes == open.quotes && indent <= open.indent + 3

    private fun isSpace(char: Char) = char == ' ' || char in '\t'..'\r'

    /**
     * Where the end of the line is one rule character and blanks. Read once per line: every list marker in front asks again whether the
     * rest is a rule.
     */
    private fun ruleStart(text: CharSequence, start: Int, end: Int): Int {
        if (end == start || text[end - 1] !in "-=*_") return end
        val mark = text[end - 1]
        var rule = end
        while (rule > start && (text[rule - 1] == mark || text[rule - 1] == ' ' || text[rule - 1] == '\t')) rule--
        return rule
    }

    private fun hasThreeMarks(text: CharSequence, start: Int, end: Int): Boolean {
        var count = 0
        for (index in start until end) if (text[index] != ' ' && text[index] != '\t' && ++count == 3) return true
        return false
    }

    /** The length of the list marker in front without the space after it, 0 when there is none. */
    private fun listMarker(text: CharSequence, start: Int, end: Int): Int {
        if (start >= end) return 0
        var length = 1
        if (text[start] in '0'..'9') {
            while (start + length < end && text[start + length] in '0'..'9') length++
            if (length > 9 || start + length >= end || text[start + length] !in ".)") return 0
            length++
        } else if (text[start] !in "-*+") {
            return 0
        }
        return if (start + length == end || isSpace(text[start + length])) length else 0
    }
}
