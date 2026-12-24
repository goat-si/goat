package si.goat.mobile.core.rpc

/** Finds values in JSON text without building objects for the rest of it. Positions are indexes into the text. */
internal object JsonTextScan {
    fun skipWhitespace(raw: String, start: Int): Int {
        var i = start; while (i < raw.length && raw[i] <= ' ') i++; return i
    }

    /** The closing quote of the string whose first character is at [startAfterQuote], or -1. */
    fun closingQuote(raw: String, startAfterQuote: Int): Int {
        var i = startAfterQuote
        while (i < raw.length) { when (raw[i]) { '\\' -> i += 2; '"' -> return i; else -> i++ } }
        return -1
    }

    /** The position after the value that starts at [start], or -1. */
    fun valueEnd(raw: String, start: Int): Int {
        val len = raw.length; if (start >= len) return -1
        return when (raw[start]) {
            '"' -> closingQuote(raw, start + 1).let { if (it < 0) -1 else it + 1 }
            '{', '[' -> {
                var depth = 1; var i = start + 1
                while (i < len && depth > 0) {
                    when (raw[i]) {
                        '"' -> { val end = closingQuote(raw, i + 1); if (end < 0) return -1; i = end + 1 }
                        '{', '[' -> { depth++; i++ }
                        '}', ']' -> { depth--; i++ }
                        else -> i++
                    }
                }
                if (depth == 0) i else -1
            }
            else -> {
                var i = start; while (i < len && raw[i] != ',' && raw[i] != '}' && raw[i] != ']' && raw[i] > ' ') i++
                if (i == start) -1 else i
            }
        }
    }

    /**
     * Start and end of each object under the top-level [key], which holds one object or an array of them. Null when the
     * text is not plain JSON or does not have exactly [count] objects there; the caller then uses the parsed objects.
     */
    fun objectRanges(raw: String, key: String, count: Int): IntArray? {
        var i = skipWhitespace(raw, 0)
        if (i >= raw.length || raw[i] != '{') return null
        i++
        var value = -1
        while (true) {
            i = skipWhitespace(raw, i)
            if (i >= raw.length) return null
            if (raw[i] == '}') break
            if (raw[i] == ',') { i++; continue }
            if (raw[i] != '"') return null
            val keyEnd = closingQuote(raw, i + 1)
            if (keyEnd < 0) return null
            val matches = keyEnd - i - 1 == key.length && raw.startsWith(key, i + 1)
            i = skipWhitespace(raw, keyEnd + 1)
            if (i >= raw.length || raw[i] != ':') return null
            i = skipWhitespace(raw, i + 1)
            // A repeated key: the parser keeps the last one too.
            if (matches) value = i
            i = valueEnd(raw, i)
            if (i < 0) return null
        }
        if (value < 0) return null
        if (raw[value] == '{') return if (count == 1) intArrayOf(value, valueEnd(raw, value)) else null
        if (raw[value] != '[') return null
        val ranges = IntArray(count * 2)
        var found = 0
        i = value + 1
        while (true) {
            i = skipWhitespace(raw, i)
            if (i >= raw.length) return null
            if (raw[i] == ']') break
            if (raw[i] == ',') { i++; continue }
            val end = valueEnd(raw, i)
            if (end < 0) return null
            if (raw[i] == '{') {
                if (found == count) return null
                ranges[found * 2] = i
                ranges[found * 2 + 1] = end
                found++
            }
            i = end
        }
        return ranges.takeIf { found == count }
    }
}
