package si.goat.mobile.features.richcontent.chart

/**
 * Strict RFC 8259 pure-Kotlin JSON reader (no Android `org.json` dependency so JVM unit tests run
 * without Robolectric and strict JS `JSON.parse` semantics hold) plus the O(n) streaming
 * partial-JSON repairer ported from `packages/shared/src/chartJson.ts`.
 */

internal sealed interface ChartJsonValue {
    data class Obj(val entries: Map<String, ChartJsonValue>) : ChartJsonValue
    data class Arr(val items: List<ChartJsonValue>) : ChartJsonValue
    data class Str(val value: String) : ChartJsonValue
    data class Num(val value: Double) : ChartJsonValue
    data class Bool(val value: Boolean) : ChartJsonValue
    data object Null : ChartJsonValue
}

internal sealed interface RawJsonReadResult {
    data class Ok(val value: ChartJsonValue) : RawJsonReadResult
    data class Error(val message: String) : RawJsonReadResult
}

private val BANNED_KEYS: Set<String> = setOf("__proto__", "constructor", "prototype")
private const val MAX_JSON_DEPTH = 32

internal fun safeReadJson(raw: String): RawJsonReadResult {
    val reader = StrictJsonReader(raw)
    return try {
        val value = reader.parseRoot()
        RawJsonReadResult.Ok(value)
    } catch (e: StrictJsonException) {
        RawJsonReadResult.Error(e.message ?: "Invalid JSON")
    }
}

private class StrictJsonException(message: String) : RuntimeException(message)

private class StrictJsonReader(private val text: String) {
    private var pos = 0
    private val len = text.length

    fun parseRoot(): ChartJsonValue {
        skipWhitespace()
        if (pos >= len) throw StrictJsonException("Unexpected end of JSON input")
        val value = readValue(0)
        skipWhitespace()
        if (pos < len) {
            throw StrictJsonException("Unexpected trailing character '${text[pos]}' at position $pos")
        }
        return value
    }

    private fun readValue(depth: Int): ChartJsonValue {
        if (depth > MAX_JSON_DEPTH) {
            return ChartJsonValue.Null
        }
        skipWhitespace()
        if (pos >= len) throw StrictJsonException("Unexpected end of JSON input")
        return when (val ch = text[pos]) {
            '{' -> readObject(depth + 1)
            '[' -> readArray(depth + 1)
            '"' -> ChartJsonValue.Str(readString())
            't' -> readLiteral("true", ChartJsonValue.Bool(true))
            'f' -> readLiteral("false", ChartJsonValue.Bool(false))
            'n' -> readLiteral("null", ChartJsonValue.Null)
            '-', in '0'..'9' -> readNumber()
            else -> throw StrictJsonException("Unexpected character '$ch' at position $pos")
        }
    }

    private fun readObject(depth: Int): ChartJsonValue.Obj {
        pos++ // '{'
        skipWhitespace()
        val map = LinkedHashMap<String, ChartJsonValue>()
        if (pos < len && text[pos] == '}') {
            pos++
            return ChartJsonValue.Obj(map)
        }
        while (true) {
            skipWhitespace()
            if (pos >= len || text[pos] != '"') {
                throw StrictJsonException("Expected string key at position $pos")
            }
            val key = readString()
            skipWhitespace()
            if (pos >= len || text[pos] != ':') {
                throw StrictJsonException("Expected ':' after key at position $pos")
            }
            pos++ // ':'
            val value = readValue(depth)
            if (key !in BANNED_KEYS) {
                map[key] = value
            }
            skipWhitespace()
            if (pos >= len) throw StrictJsonException("Unterminated object")
            when (text[pos]) {
                ',' -> pos++
                '}' -> {
                    pos++
                    return ChartJsonValue.Obj(map)
                }
                else -> throw StrictJsonException("Expected ',' or '}' at position $pos")
            }
        }
    }

    private fun readArray(depth: Int): ChartJsonValue.Arr {
        pos++ // '['
        skipWhitespace()
        val items = ArrayList<ChartJsonValue>()
        if (pos < len && text[pos] == ']') {
            pos++
            return ChartJsonValue.Arr(items)
        }
        while (true) {
            items.add(readValue(depth))
            skipWhitespace()
            if (pos >= len) throw StrictJsonException("Unterminated array")
            when (text[pos]) {
                ',' -> pos++
                ']' -> {
                    pos++
                    return ChartJsonValue.Arr(items)
                }
                else -> throw StrictJsonException("Expected ',' or ']' at position $pos")
            }
        }
    }

    private fun readString(): String {
        pos++ // '"'
        val sb = StringBuilder()
        while (pos < len) {
            val ch = text[pos++]
            when {
                ch == '"' -> return sb.toString()
                ch == '\\' -> {
                    if (pos >= len) throw StrictJsonException("Unterminated escape sequence")
                    when (val esc = text[pos++]) {
                        '"' -> sb.append('"')
                        '\\' -> sb.append('\\')
                        '/' -> sb.append('/')
                        'b' -> sb.append('\b')
                        'f' -> sb.append('\u000C')
                        'n' -> sb.append('\n')
                        'r' -> sb.append('\r')
                        't' -> sb.append('\t')
                        'u' -> {
                            if (pos + 4 > len) throw StrictJsonException("Incomplete unicode escape")
                            var code = 0
                            for (i in 0 until 4) {
                                val digit = Character.digit(text[pos++], 16)
                                if (digit < 0) throw StrictJsonException("Invalid unicode escape")
                                code = (code shl 4) or digit
                            }
                            sb.append(code.toChar())
                        }
                        else -> throw StrictJsonException("Invalid escape '\\$esc'")
                    }
                }
                ch.code < 0x20 -> throw StrictJsonException("Unescaped control character in string")
                else -> sb.append(ch)
            }
        }
        throw StrictJsonException("Unterminated string")
    }

    private fun readLiteral(expected: String, value: ChartJsonValue): ChartJsonValue {
        if (!text.regionMatches(pos, expected, 0, expected.length)) {
            throw StrictJsonException("Invalid token at position $pos")
        }
        pos += expected.length
        return value
    }

    private fun readNumber(): ChartJsonValue.Num {
        val start = pos
        if (pos < len && text[pos] == '-') pos++
        if (pos >= len) throw StrictJsonException("Incomplete number at position $start")
        if (text[pos] == '0') {
            pos++
        } else if (text[pos] in '1'..'9') {
            while (pos < len && text[pos] in '0'..'9') pos++
        } else {
            throw StrictJsonException("Invalid number at position $start")
        }
        if (pos < len && text[pos] == '.') {
            pos++
            if (pos >= len || text[pos] !in '0'..'9') {
                throw StrictJsonException("Incomplete fractional part at position $start")
            }
            while (pos < len && text[pos] in '0'..'9') pos++
        }
        if (pos < len && (text[pos] == 'e' || text[pos] == 'E')) {
            pos++
            if (pos < len && (text[pos] == '+' || text[pos] == '-')) pos++
            if (pos >= len || text[pos] !in '0'..'9') {
                throw StrictJsonException("Incomplete exponent at position $start")
            }
            while (pos < len && text[pos] in '0'..'9') pos++
        }
        val num = text.substring(start, pos).toDoubleOrNull()
            ?: throw StrictJsonException("Invalid number literal at position $start")
        return ChartJsonValue.Num(num)
    }

    private fun skipWhitespace() {
        while (pos < len && isAsciiWhitespace(text[pos])) {
            pos++
        }
    }
}

private fun isAsciiWhitespace(ch: Char): Boolean =
    ch == ' ' || ch == '\t' || ch == '\n' || ch == '\r'

private fun countPrecedingBackslashes(text: String, idx: Int): Int {
    var count = 0
    var j = idx - 1
    while (j >= 0 && text[j] == '\\') {
        count++
        j--
    }
    return count
}

/**
 * Finds the matching unescaped opening `"` for the closing `"` at [closeQuoteIdx]
 * in strict O(n) worst-case time (each index visited at most once).
 */
private fun findMatchingOpenQuoteBackward(text: String, closeQuoteIdx: Int): Int {
    if ((countPrecedingBackslashes(text, closeQuoteIdx) and 1) == 1) return -1
    var i = closeQuoteIdx - 1
    while (i >= 0) {
        if (text[i] == '"') {
            val backslashes = countPrecedingBackslashes(text, i)
            if ((backslashes and 1) == 0) {
                return i
            }
            i -= backslashes + 1
            continue
        }
        i--
    }
    return -1
}

/** Strips a trailing dangling object key with colon (`[ , ] "key" :`) in strict O(n) time. */
private fun stripTrailingDanglingKeyColon(text: String): String {
    var end = text.length - 1
    while (end >= 0 && isAsciiWhitespace(text[end])) end--
    if (end < 0 || text[end] != ':') return text
    end--
    while (end >= 0 && isAsciiWhitespace(text[end])) end--
    if (end < 0 || text[end] != '"') return text
    val openQuote = findMatchingOpenQuoteBackward(text, end)
    if (openQuote < 0) return text
    var before = openQuote - 1
    while (before >= 0 && isAsciiWhitespace(text[before])) before--
    if (before >= 0 && text[before] == ',') {
        return text.substring(0, before)
    }
    if (before < 0 || text[before] == '{') {
        return text.substring(0, before + 1)
    }
    return text
}

/** Strips a trailing bare object key string without colon (`{ "key"` or `, "key"`) in strict O(n) time. */
private fun stripTrailingBareObjectKey(text: String): String {
    var end = text.length - 1
    while (end >= 0 && isAsciiWhitespace(text[end])) end--
    if (end < 0 || text[end] != '"') return text
    val openQuote = findMatchingOpenQuoteBackward(text, end)
    if (openQuote < 0) return text
    var before = openQuote - 1
    while (before >= 0 && isAsciiWhitespace(text[before])) before--
    if (before < 0) return text
    val prevChar = text[before]
    if (prevChar == '{' || prevChar == ',') {
        return text.substring(0, before + 1)
    }
    return text
}

/**
 * Strips a trailing incomplete number (`-`, `12.`, `-12e`, `1e+`) preceded by `,`, `:`, or `[`
 * and optional whitespace, in strict O(n) time with zero regex backtracking.
 */
private fun stripTrailingIncompleteNumber(text: String): String {
    val end = text.length - 1
    if (end < 0) return text
    var i = end
    val last = text[i]
    var matchedStart = -1
    if (last == '+' || last == '-') {
        // Could be lone `-` or exponent sign `1e+` / `1e-`
        val prevIdx = i - 1
        if (prevIdx >= 0 && (text[prevIdx] == 'e' || text[prevIdx] == 'E')) {
            var k = prevIdx - 1
            if (k >= 0 && text[k] in '0'..'9') {
                while (k >= 0 && text[k] in '0'..'9') k--
                if (k >= 0 && text[k] == '-') k--
                matchedStart = k + 1
            }
        } else if (last == '-') {
            matchedStart = i
        }
    } else if (last == '.') {
        var k = i - 1
        if (k >= 0 && text[k] in '0'..'9') {
            while (k >= 0 && text[k] in '0'..'9') k--
            if (k >= 0 && text[k] == '-') k--
            matchedStart = k + 1
        }
    } else if (last == 'e' || last == 'E') {
        var k = i - 1
        if (k >= 0 && text[k] in '0'..'9') {
            while (k >= 0 && text[k] in '0'..'9') k--
            if (k >= 0 && text[k] == '-') k--
            matchedStart = k + 1
        }
    }
    if (matchedStart < 0) return text
    var before = matchedStart - 1
    while (before >= 0 && isAsciiWhitespace(text[before])) before--
    if (before >= 0 && (text[before] == ',' || text[before] == ':' || text[before] == '[')) {
        return text.substring(0, before + 1)
    }
    return text
}

/**
 * Strips a trailing partial keyword token (`tru`, `fa`, `nu`, `NaN`, etc.) preceded by `,`, `:`, or `[`
 * in strict O(n) time.
 */
private fun stripTrailingPartialKeyword(text: String): String {
    var i = text.length - 1
    if (i < 0) return text
    while (i >= 0 && (text[i] in 'a'..'z' || text[i] in 'A'..'Z' || text[i] == '_')) {
        i--
    }
    val tokenStart = i + 1
    if (tokenStart >= text.length) return text
    val token = text.substring(tokenStart)
    if (token == "true" || token == "false" || token == "null") return text
    var before = tokenStart - 1
    while (before >= 0 && isAsciiWhitespace(text[before])) before--
    if (before >= 0 && (text[before] == ',' || text[before] == ':' || text[before] == '[')) {
        return text.substring(0, before + 1)
    }
    return text
}

private fun stripTrailingComma(text: String): String {
    var end = text.length - 1
    while (end >= 0 && isAsciiWhitespace(text[end])) end--
    if (end >= 0 && text[end] == ',') {
        return text.substring(0, end)
    }
    return text
}

/**
 * O(n) partial-JSON repairer for streaming `chart-json` fences.
 * Closes open strings/arrays/objects and trims dangling commas, colons,
 * partial keys, or incomplete numeric/literal tokens.
 */
fun tryRepairPartialJson(raw: String): String? {
    val input = raw.trim()
    if (input.isEmpty() || (input[0] != '{' && input[0] != '[')) {
        return null
    }

    val stack = ArrayList<Char>()
    var inString = false
    var escaped = false

    for (i in input.indices) {
        val ch = input[i]
        if (inString) {
            if (escaped) {
                escaped = false
            } else if (ch == '\\') {
                escaped = true
            } else if (ch == '"') {
                inString = false
            }
            continue
        }
        when (ch) {
            '"' -> inString = true
            '{', '[' -> stack.add(ch)
            '}', ']' -> {
                val expected = if (ch == '}') '{' else '['
                if (stack.isNotEmpty() && stack[stack.lastIndex] == expected) {
                    stack.removeAt(stack.lastIndex)
                }
            }
        }
    }

    var candidate = input
    if (inString) {
        if (escaped) {
            candidate = candidate.substring(0, candidate.length - 1)
        }
        candidate += "\""
    }

    for (pass in 0 until 4) {
        val prev = candidate
        candidate = candidate.trimEnd()
        candidate = stripTrailingIncompleteNumber(candidate)
        candidate = stripTrailingPartialKeyword(candidate)
        candidate = stripTrailingDanglingKeyColon(candidate)
        if (stack.isNotEmpty() && stack[stack.lastIndex] == '{') {
            candidate = stripTrailingBareObjectKey(candidate)
        }
        candidate = stripTrailingComma(candidate)
        if (candidate == prev) break
    }

    val closeStack = ArrayList<Char>()
    var sIn = false
    var sEsc = false
    for (i in candidate.indices) {
        val ch = candidate[i]
        if (sIn) {
            if (sEsc) {
                sEsc = false
            } else if (ch == '\\') {
                sEsc = true
            } else if (ch == '"') {
                sIn = false
            }
            continue
        }
        when (ch) {
            '"' -> sIn = true
            '{', '[' -> closeStack.add(ch)
            '}', ']' -> {
                val expected = if (ch == '}') '{' else '['
                if (closeStack.isNotEmpty() && closeStack[closeStack.lastIndex] == expected) {
                    closeStack.removeAt(closeStack.lastIndex)
                }
            }
        }
    }

    val sb = StringBuilder(candidate.length + closeStack.size + 1)
    sb.append(candidate)
    if (sIn) sb.append('"')
    for (i in closeStack.lastIndex downTo 0) {
        sb.append(if (closeStack[i] == '{') '}' else ']')
    }
    return sb.toString()
}
