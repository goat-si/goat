package si.goat.mobile.features.richcontent.marks

/** Blanks out the code of a Markdown source, so the mark scan of a source cannot reach into it (iOS InlineMarkCode.swift). */
internal object InlineMarkCode {
    /** The same length, with fences, indented code and the content of code spans blanked out. */
    fun masked(source: String): CharSequence {
        val masked = StringBuilder(source)
        var fenceMark: Char? = null
        var fenceLength = 0
        var line = 0
        var paragraph = 0
        // Four spaces after a blank line are code, but not below a list item.
        var followsBlank = true
        var isInList = false
        while (line < source.length) {
            val end = source.indexOf('\n', line).let { if (it < 0) source.length else it }
            val marker = fenceMarker(source, line, end)
            val isBlank = (line until end).all { isSpace(source[it]) }
            val isIndented = source[line] == '\t' || (end - line >= 4 && source.startsWith("    ", line))
            if (!isBlank && !isIndented) isInList = startsListItem(source, line, end) || (isInList && source[line] == ' ')
            if (fenceMark != null) {
                blank(masked, line, end)
                if (marker != null && marker.mark == fenceMark && marker.length >= fenceLength && marker.isBare) fenceMark = null
                paragraph = end + 1
            } else if (marker != null && marker.canOpen) {
                maskSpans(masked, paragraph, line)
                blank(masked, line, end)
                fenceMark = marker.mark
                fenceLength = marker.length
                paragraph = end + 1
            } else if (isBlank || (isIndented && followsBlank && !isInList)) {
                maskSpans(masked, paragraph, line)
                if (!isBlank) blank(masked, line, end)
                paragraph = end + 1
            }
            if (!isIndented || isBlank || !followsBlank) followsBlank = isBlank
            line = end + 1
        }
        maskSpans(masked, paragraph, source.length)
        return masked
    }

    private fun blank(text: StringBuilder, start: Int, end: Int) {
        for (index in start until end) text.setCharAt(index, InlineMarkScanner.BLANK)
    }

    /** Code spans of one paragraph. A run of backticks without a partner is text, and is looked for only once per length. */
    private fun maskSpans(text: StringBuilder, start: Int, end: Int) {
        val unmatched = HashSet<Int>()
        var index = start
        while (index < end) {
            if (text[index] == '\\') {
                index += 2
                continue
            }
            if (text[index] != '\u0060') {
                index++
                continue
            }
            val length = runLength(text, index, end)
            val content = index + length
            index = content
            if (length in unmatched) continue
            var close = -1
            var search = content
            while (search < end) {
                if (text[search] != '\u0060') {
                    search++
                    continue
                }
                val other = runLength(text, search, end)
                if (other == length) {
                    close = search
                    break
                }
                search += other
            }
            if (close < 0) {
                unmatched += length
                continue
            }
            blank(text, content, close)
            index = close + length
        }
    }

    private fun runLength(text: CharSequence, start: Int, end: Int): Int {
        var length = 0
        while (start + length < end && text[start + length] == text[start]) length++
        return length
    }

    private fun isSpace(char: Char) = char == ' ' || char == '\t' || char == '\r'

    private fun startsListItem(text: String, line: Int, end: Int): Boolean {
        var index = line
        while (index < end && text[index] == ' ') index++
        val start = index
        while (index < end && text[index] in '0'..'9') index++
        if (index + 1 >= end || text[index + 1] != ' ') return false
        return if (index > start) text[index] in ".)" else text[index] in "-*+"
    }

    /** [isBare]: nothing but spaces follows, as in a closing line. */
    private class FenceMarker(val mark: Char, val length: Int, val isBare: Boolean, val canOpen: Boolean)

    /** The fence of a line, also behind quote and list markers. */
    private fun fenceMarker(text: String, line: Int, end: Int): FenceMarker? {
        var index = line
        while (true) {
            while (index < end && (text[index] == ' ' || text[index] == '\t')) index++
            if (index >= end) return null
            var number = index
            while (number < end && text[number] in '0'..'9' && number - index < 9) number++
            val marker = if (number > index && number < end && text[number] in ".)") number else index
            val isListMarker = marker > index || text[index] in "-*+"
            index = when {
                text[index] == '>' -> index + 1
                isListMarker && marker + 1 < end && text[marker + 1] == ' ' -> marker + 1
                else -> break
            }
        }
        val mark = text[index]
        if (mark != '\u0060' && mark != '~') return null
        val length = runLength(text, index, end)
        if (length < 3) return null
        val rest = text.substring(index + length, end)
        return FenceMarker(mark, length, isBare = rest.all(::isSpace), canOpen = mark == '~' || '\u0060' !in rest)
    }
}
