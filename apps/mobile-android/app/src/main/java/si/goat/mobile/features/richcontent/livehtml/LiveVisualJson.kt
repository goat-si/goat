package si.goat.mobile.features.richcontent.livehtml

/**
 * Pure-Kotlin strict RFC 8259 JSON parser & inline-script-safe JSON serializer so bridge message
 * parsing, patch script escaping, and theme script serialization run identically in JVM unit tests
 * and on Android without `org.json` leniency or Android stub failures.
 */
internal fun serializeScriptValue(value: Any?): String {
    val sb = StringBuilder()
    appendJsonValue(sb, value)
    return sb.toString()
}

private fun appendJsonValue(sb: StringBuilder, value: Any?) {
    when (value) {
        null -> sb.append("null")
        is Boolean -> sb.append(if (value) "true" else "false")
        is Int -> sb.append(value)
        is Long -> sb.append(value)
        is Float -> {
            if (value.isFinite()) sb.append(formatNumber(value.toDouble())) else sb.append("null")
        }
        is Double -> {
            if (value.isFinite()) sb.append(formatNumber(value)) else sb.append("null")
        }
        is String -> appendEscapedScriptJsonString(sb, value)
        is Map<*, *> -> {
            sb.append('{')
            var first = true
            for ((k, v) in value) {
                if (k !is String) continue
                if (!first) sb.append(',')
                first = false
                appendEscapedScriptJsonString(sb, k)
                sb.append(':')
                appendJsonValue(sb, v)
            }
            sb.append('}')
        }
        is Iterable<*> -> {
            sb.append('[')
            var first = true
            for (item in value) {
                if (!first) sb.append(',')
                first = false
                appendJsonValue(sb, item)
            }
            sb.append(']')
        }
        else -> appendEscapedScriptJsonString(sb, value.toString())
    }
}

private fun formatNumber(value: Double): String {
    val asLong = value.toLong()
    return if (value == asLong.toDouble() && !value.toString().contains('E')) {
        asLong.toString()
    } else {
        value.toString()
    }
}

private fun appendEscapedScriptJsonString(sb: StringBuilder, value: String) {
    sb.append('"')
    for (ch in value) {
        when (ch) {
            '"' -> sb.append("\\\"")
            '\\' -> sb.append("\\\\")
            '\b' -> sb.append("\\b")
            '\u000C' -> sb.append("\\f")
            '\n' -> sb.append("\\n")
            '\r' -> sb.append("\\r")
            '\t' -> sb.append("\\t")
            '<' -> sb.append("\\u003c")
            '\u2028' -> sb.append("\\u2028")
            '\u2029' -> sb.append("\\u2029")
            else -> {
                val code = ch.code
                if (code < 0x20) {
                    sb.append("\\u")
                    sb.append(code.toString(16).padStart(4, '0'))
                } else {
                    sb.append(ch)
                }
            }
        }
    }
    sb.append('"')
}

internal fun parseStrictJsonObject(raw: String): Map<String, Any?>? {
    val parser = StrictJsonParser(raw)
    val value = parser.parseRootObject() ?: return null
    parser.skipWhitespace()
    return if (parser.isAtEnd()) value else null
}

private class StrictJsonParser(private val text: String) {
    private var pos = 0

    fun isAtEnd(): Boolean = pos >= text.length

    fun skipWhitespace() {
        while (pos < text.length) {
            when (text[pos]) {
                ' ', '\t', '\r', '\n' -> pos++
                else -> return
            }
        }
    }

    fun parseRootObject(): Map<String, Any?>? {
        skipWhitespace()
        if (pos >= text.length || text[pos] != '{') return null
        return parseObject(depth = 0)
    }

    private fun parseValue(depth: Int): Any? {
        if (depth > 32) return PARSE_ERROR
        skipWhitespace()
        if (pos >= text.length) return PARSE_ERROR
        return when (text[pos]) {
            '{' -> parseObject(depth + 1) ?: PARSE_ERROR
            '[' -> parseArray(depth + 1) ?: PARSE_ERROR
            '"' -> parseString() ?: PARSE_ERROR
            't' -> parseLiteral("true", true)
            'f' -> parseLiteral("false", false)
            'n' -> parseLiteral("null", null)
            '-', in '0'..'9' -> parseNumber() ?: PARSE_ERROR
            else -> PARSE_ERROR
        }
    }

    private fun parseObject(depth: Int): Map<String, Any?>? {
        if (depth > 32 || pos >= text.length || text[pos] != '{') return null
        pos++ // '{'
        skipWhitespace()
        val result = LinkedHashMap<String, Any?>()
        if (pos < text.length && text[pos] == '}') {
            pos++
            return result
        }
        while (true) {
            skipWhitespace()
            if (pos >= text.length || text[pos] != '"') return null
            val key = parseString() ?: return null
            skipWhitespace()
            if (pos >= text.length || text[pos] != ':') return null
            pos++
            val value = parseValue(depth + 1)
            if (value === PARSE_ERROR) return null
            result[key] = value
            skipWhitespace()
            if (pos >= text.length) return null
            when (text[pos]) {
                ',' -> pos++
                '}' -> {
                    pos++
                    return result
                }
                else -> return null
            }
        }
    }

    private fun parseArray(depth: Int): List<Any?>? {
        if (depth > 32 || pos >= text.length || text[pos] != '[') return null
        pos++ // '['
        skipWhitespace()
        val result = mutableListOf<Any?>()
        if (pos < text.length && text[pos] == ']') {
            pos++
            return result
        }
        while (true) {
            val value = parseValue(depth + 1)
            if (value === PARSE_ERROR) return null
            result.add(value)
            skipWhitespace()
            if (pos >= text.length) return null
            when (text[pos]) {
                ',' -> pos++
                ']' -> {
                    pos++
                    return result
                }
                else -> return null
            }
        }
    }

    private fun parseString(): String? {
        if (pos >= text.length || text[pos] != '"') return null
        pos++ // opening quote
        val sb = StringBuilder()
        while (pos < text.length) {
            val ch = text[pos++]
            when {
                ch == '"' -> return sb.toString()
                ch == '\\' -> {
                    if (pos >= text.length) return null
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
                            if (pos + 4 > text.length) return null
                            val hex = text.substring(pos, pos + 4)
                            val code = hex.toIntOrNull(16) ?: return null
                            pos += 4
                            sb.append(code.toChar())
                        }
                        else -> return null
                    }
                }
                ch.code < 0x20 -> return null
                else -> sb.append(ch)
            }
        }
        return null
    }

    private fun parseLiteral(literal: String, value: Any?): Any? {
        if (!text.regionMatches(pos, literal, 0, literal.length)) return PARSE_ERROR
        pos += literal.length
        return value
    }

    private fun parseNumber(): Double? {
        val start = pos
        if (pos < text.length && text[pos] == '-') pos++
        if (pos >= text.length) return null
        if (text[pos] == '0') {
            pos++
        } else if (text[pos] in '1'..'9') {
            while (pos < text.length && text[pos] in '0'..'9') pos++
        } else {
            return null
        }
        if (pos < text.length && text[pos] == '.') {
            pos++
            if (pos >= text.length || text[pos] !in '0'..'9') return null
            while (pos < text.length && text[pos] in '0'..'9') pos++
        }
        if (pos < text.length && (text[pos] == 'e' || text[pos] == 'E')) {
            pos++
            if (pos < text.length && (text[pos] == '+' || text[pos] == '-')) pos++
            if (pos >= text.length || text[pos] !in '0'..'9') return null
            while (pos < text.length && text[pos] in '0'..'9') pos++
        }
        val parsed = text.substring(start, pos).toDoubleOrNull() ?: return null
        return if (parsed.isFinite()) parsed else null
    }

    private companion object {
        val PARSE_ERROR = Any()
    }
}
